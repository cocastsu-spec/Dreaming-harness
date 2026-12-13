//! A narrowly supported file capability, not a filesystem sandbox. The host
//! delegates one already-open ordinary file under an unguessable resource ID.
//! There is no path, directory, shell, browser or environment API.
use crate::{
    require, sha256, text, Capability, Decisions, Error, Grant, Manifest, Outcome, Request,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

const LIMIT: usize = 1024 * 1024;

/// Trusted live session, resolved afresh by the host on each request and dispatch.
pub struct Caller<'a> {
    pub owner: &'a str,
    pub actor: &'a str,
    pub run: &'a str,
    pub generation: u64,
    pub live: &'a BTreeSet<Grant>,
}

#[derive(Clone, Copy)]
pub enum Operation<'a> {
    Read,
    Append(&'a [u8]),
}

/// Data is returned only to the authorized actor. Do not log or serialize contents.
pub struct FileResult {
    pub content: Option<Vec<u8>>,
    pub count: usize,
    pub digest: String,
}
#[derive(Debug, PartialEq, Eq)]
pub enum DispatchError {
    Refused(Error),
    /// The descriptor may have received some or all bytes. Reconcile, never retry.
    Unknown,
}
impl From<Error> for DispatchError {
    fn from(e: Error) -> Self {
        Self::Refused(e)
    }
}

/// The descriptor and its approvals die together. No Deserialize or Clone.
/// After restart require fresh authorization and a new host binding, not reopen.
pub struct HeldFile {
    owner: String,
    actor: String,
    resource: String,
    file: Option<File>,
    manifest: Manifest,
    decisions: Decisions,
    ready: BTreeMap<String, Request>,
}
impl HeldFile {
    /// The trusted host must own the file and retain an exclusive lease. No pathname
    /// or descriptor may come from an agent. This broker supports only a single
    /// document's read / append grants and rejects mixed enforcement manifests.
    pub fn bind(
        owner: &str,
        actor: &str,
        run: &str,
        generation: u64,
        resource: &str,
        file: File,
        manifest: Manifest,
    ) -> Result<Self, Error> {
        require(
            text(owner) && text(actor) && text(resource) && generation > 0,
            Error::Invalid,
        )?;
        let grants = &manifest.snapshot().effective;
        require(
            !grants.is_empty()
                && grants.iter().all(|g| {
                    g.resource == resource
                        && matches!(g.capability, Capability::Read | Capability::Write)
                }),
            Error::Unsupported,
        )?;
        require(
            file.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() <= LIMIT as u64),
            Error::Unsupported,
        )?;
        let decisions = Decisions::new(run.to_string(), generation, manifest.pin().clone())?;
        Ok(Self {
            owner: owner.into(),
            actor: actor.into(),
            resource: resource.into(),
            file: Some(file),
            manifest,
            decisions,
            ready: Default::default(),
        })
    }
    /// Called inside the same serialized owner policy as Stop / grant revocation.
    pub fn revoke(&mut self) {
        self.decisions.revoke();
        self.ready.clear();
        self.file = None;
    }
    fn request(
        &self,
        caller: &Caller<'_>,
        id: &str,
        operation: Operation<'_>,
    ) -> Result<Request, Error> {
        require(
            caller.owner == self.owner && caller.actor == self.actor,
            Error::Denied,
        )?;
        require(text(id), Error::Invalid)?;
        require(
            self.decisions
                .bound_to(caller.run, caller.generation, self.manifest.pin()),
            Error::Stale,
        )?;
        let (capability, body) = match operation {
            Operation::Read => (Capability::Read, None),
            Operation::Append(data) => {
                require(!data.is_empty() && data.len() <= LIMIT, Error::Invalid)?;
                (Capability::Write, Some(sha256(data)))
            }
        };
        let target = Grant {
            capability,
            resource: self.resource.clone(),
        };
        require(
            self.manifest.snapshot().effective.contains(&target) && caller.live.contains(&target),
            Error::Denied,
        )?;
        let file = self.file.as_ref().ok_or(Error::Stale)?;
        let size = file.metadata().map_err(|_| Error::Unavailable)?.len();
        let extra = match operation {
            Operation::Read => 0,
            Operation::Append(bytes) => bytes.len() as u64,
        };
        require(size <= LIMIT as u64 - extra, Error::Unsupported)?;
        let binding = serde_json::to_vec(&(
            "slp:file:v1",
            &self.owner,
            &self.actor,
            caller.run,
            caller.generation,
            self.manifest.pin(),
            id,
            &target,
            size,
            body,
        ))
        .map_err(|_| Error::Invalid)?;
        Ok(Request {
            request_id: id.into(),
            run: caller.run.into(),
            generation: caller.generation,
            action_digest: sha256(&binding),
            target,
        })
    }

    pub fn propose(
        &mut self,
        caller: &Caller<'_>,
        id: &str,
        operation: Operation<'_>,
        confirmation: bool,
    ) -> Result<(Request, Outcome), Error> {
        let request = self.request(caller, id, operation)?;
        let outcome =
            self.decisions
                .authorize(&self.manifest, request.clone(), caller.live, confirmation)?;
        if outcome == Outcome::Permit {
            self.ready.insert(id.into(), request.clone());
        }
        Ok((request, outcome))
    }

    /// The owner and live grants are independently supplied by the host.
    pub fn decide(
        &mut self,
        owner: &str,
        request: &Request,
        live: &BTreeSet<Grant>,
        allow: bool,
    ) -> Result<Outcome, Error> {
        require(owner == self.owner, Error::Denied)?;
        let result = self
            .decisions
            .decide(&self.manifest, request, live, allow)?;
        if result == Outcome::Permit {
            self.ready
                .insert(request.request_id.clone(), request.clone());
        }
        Ok(result)
    }

    /// Invoke only from a durably claimed effect under the host's ownership lock.
    /// Recompute exact action, scope, session, live grant and prior file length.
    /// Consume before I/O, even on a partial-write failure.
    pub fn dispatch(
        &mut self,
        caller: &Caller<'_>,
        claim: &Request,
        operation: Operation<'_>,
    ) -> Result<FileResult, DispatchError> {
        let actual = self.request(caller, &claim.request_id, operation)?;
        require(
            actual == *claim && self.ready.get(&claim.request_id) == Some(claim),
            Error::Stale,
        )?;
        self.ready.remove(&claim.request_id);
        let file = self.file.as_mut().ok_or(Error::Stale)?;
        match operation {
            Operation::Read => {
                file.rewind().map_err(|_| Error::Unavailable)?;
                let mut buffer = Vec::new();
                file.take((LIMIT + 1) as u64)
                    .read_to_end(&mut buffer)
                    .map_err(|_| Error::Unavailable)?;
                require(buffer.len() <= LIMIT, Error::Unsupported)?;
                Ok(FileResult {
                    count: buffer.len(),
                    digest: sha256(&buffer),
                    content: Some(buffer),
                })
            }
            Operation::Append(bytes) => {
                file.seek(SeekFrom::End(0))
                    .map_err(|_| Error::Unavailable)?;
                if file
                    .write_all(bytes)
                    .and_then(|()| file.sync_data())
                    .is_err()
                {
                    self.revoke();
                    return Err(DispatchError::Unknown);
                }
                Ok(FileResult {
                    count: bytes.len(),
                    digest: sha256(bytes),
                    content: None,
                })
            }
        }
    }
}
