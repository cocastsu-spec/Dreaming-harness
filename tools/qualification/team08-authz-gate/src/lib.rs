//! Independent AUTHZ qualification leaf. No product wiring or ambient authority.
//! Decision inputs belong to the authoritative local broker, not a model or UI payload.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    project: String,
    tab: String,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    tool: String,
    canonical_request: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Unknown,
    Pending,
    EnabledOnce,
    Denied,
    Revoked,
    Used,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    DuplicateId,
    Full,
    WrongScope,
    ChangedOperation,
    Inactive(State),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    AllowOnce,
    Deny,
}

struct Entry {
    scope: Scope,
    operation: Operation,
    state: State,
}

pub struct Gate {
    entries: BTreeMap<String, Entry>,
}

const MAX_ENTRIES: usize = 64;
const MAX_REQUEST: usize = 4096;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

impl Scope {
    pub fn new(project: &str, tab: &str, generation: u64) -> Result<Self, Error> {
        if !valid_id(project) || !valid_id(tab) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            project: project.into(),
            tab: tab.into(),
            generation,
        })
    }
}

impl Operation {
    /// Request bytes must come from the caller's trusted canonical parser.
    /// A display label or untrusted "readOnly" hint is not an authorization key.
    pub fn new(tool: &str, canonical_request: &[u8]) -> Result<Self, Error> {
        if !valid_id(tool) || canonical_request.is_empty() || canonical_request.len() > MAX_REQUEST {
            return Err(Error::Invalid);
        }
        Ok(Self {
            tool: tool.into(),
            canonical_request: canonical_request.into(),
        })
    }
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

impl Gate {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, id: &str, scope: Scope, operation: Operation) -> Result<(), Error> {
        if !valid_id(id) {
            return Err(Error::Invalid);
        }
        if self.entries.contains_key(id) {
            return Err(Error::DuplicateId);
        }
        if self.entries.len() == MAX_ENTRIES {
            return Err(Error::Full);
        }
        self.entries.insert(
            id.into(),
            Entry {
                scope,
                operation,
                state: State::Pending,
            },
        );
        Ok(())
    }

    pub fn state(&self, id: &str, scope: &Scope) -> State {
        self.entries
            .get(id)
            .filter(|entry| &entry.scope == scope)
            .map_or(State::Unknown, |entry| entry.state)
    }

    fn checked(&mut self, id: &str, scope: &Scope) -> Result<&mut Entry, Error> {
        let entry = self
            .entries
            .get_mut(id)
            .ok_or(Error::Inactive(State::Unknown))?;
        if &entry.scope != scope {
            return Err(Error::WrongScope);
        }
        Ok(entry)
    }

    pub fn decide(
        &mut self,
        id: &str,
        scope: &Scope,
        operation: &Operation,
        decision: Decision,
    ) -> Result<(), Error> {
        let entry = self.checked(id, scope)?;
        if &entry.operation != operation {
            return Err(Error::ChangedOperation);
        }
        if entry.state != State::Pending {
            return Err(Error::Inactive(entry.state));
        }
        entry.state = match decision {
            Decision::AllowOnce => State::EnabledOnce,
            Decision::Deny => State::Denied,
        };
        Ok(())
    }

    /// Invalidate a pending or approved request. Repeated revocation is harmless.
    pub fn revoke(&mut self, id: &str, scope: &Scope) -> Result<(), Error> {
        let entry = self.checked(id, scope)?;
        match entry.state {
            State::Pending | State::EnabledOnce => entry.state = State::Revoked,
            State::Revoked => (),
            state => return Err(Error::Inactive(state)),
        }
        Ok(())
    }

    /// The caller must obtain `active` at the actual dispatch point from its
    /// authoritative session, not from the request. The serialized borrow and
    /// synchronous invocation leave no exposed "checked now, queued later" permit.
    ///
    /// This leaf does not authorize later async work or cancellation of effects
    /// already issued; such brokers require their own execution/custody contract.
    pub fn dispatch<T>(
        &mut self,
        id: &str,
        active: &Scope,
        operation: &Operation,
        invoke: impl FnOnce(&Operation) -> T,
    ) -> Result<T, Error> {
        let entry = self.checked(id, active)?;
        if &entry.operation != operation {
            return Err(Error::ChangedOperation);
        }
        if entry.state != State::EnabledOnce {
            return Err(Error::Inactive(entry.state));
        }
        // Consume before entry so an error or unwind cannot resurrect the grant.
        entry.state = State::Used;
        Ok(invoke(&entry.operation))
    }
}

pub mod multi_resource;
