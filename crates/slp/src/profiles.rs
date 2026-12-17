//! Policy evaluated before the runtime admits an effect. Resource IDs come from a
//! trusted broker (canonical file handles, not paths supplied by the model).
use crate::{digest, require, sha256, text, Error, ManifestPin};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Lead,
    Engineer,
    Reviewer,
    Supervisor,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Supervised,
    Ask,
    FullAccess,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Read,
    Write,
    Shell,
    Network,
    Tool,
    Browser,
    Context,
    Observe,
    Message,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub capability: Capability,
    pub resource: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub required: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub role: Role,
    pub provider_instance: String,
    pub runtime: String,
    pub model: String,
    pub reasoning: Option<String>,
    pub system_prompt: String,
    pub skills: Vec<Skill>,
    pub mode: Mode,
    pub grants: Set<Grant>,
    pub environment: String,
    pub worktree: String,
    pub supervisor_default: bool,
}
impl Profile {
    fn validate(&self) -> Result<(), Error> {
        require(
            [
                &self.provider_instance,
                &self.runtime,
                &self.model,
                &self.environment,
                &self.worktree,
            ]
            .into_iter()
            .all(|x| text(x))
                && text(&self.system_prompt)
                && self.system_prompt.len() <= 4000
                && self.reasoning.as_ref().is_none_or(|s| text(s))
                && self.grants.iter().all(|g| text(&g.resource)),
            Error::Invalid,
        )?;
        let mut ids = Set::new();
        require(
            self.skills
                .iter()
                .all(|s| text(&s.id) && text(&s.version) && digest(&s.digest) && ids.insert(&s.id)),
            Error::Invalid,
        )
    }
}

/// Immutable revisions survive edit/archive; no re-use of archived identities.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Profiles {
    versions: Map<String, Vec<Profile>>,
    archived: Set<String>,
}
impl Profiles {
    pub(super) fn archived_versions(&self) -> Map<String, u64> {
        self.archived
            .iter()
            .filter_map(|id| Some((id.clone(), self.versions.get(id)?.len() as u64)))
            .collect()
    }

    pub(crate) fn current_worktree_claims(&self) -> impl Iterator<Item = &str> {
        self.versions
            .keys()
            .filter_map(|id| self.current(id).map(|(_, p)| p.worktree.as_str()))
    }

    pub fn current(&self, id: &str) -> Option<(u64, &Profile)> {
        if self.archived.contains(id) {
            return None;
        }
        let all = self.versions.get(id)?;
        Some((all.len() as u64, all.last()?))
    }
    pub fn revision(&self, id: &str, version: u64) -> Option<&Profile> {
        self.versions
            .get(id)?
            .get(usize::try_from(version.checked_sub(1)?).ok()?)
    }
    pub fn save(
        &mut self,
        id: &str,
        expected_version: u64,
        mut profile: Profile,
    ) -> Result<u64, Error> {
        profile.validate()?;
        require(text(id) && !self.archived.contains(id), Error::Invalid)?;
        require(
            self.current(id).map_or(0, |v| v.0) == expected_version,
            Error::Conflict,
        )?;
        // Accept both lower-case SHA256 wire forms, persist a single canonical form.
        for skill in &mut profile.skills {
            if !skill.digest.starts_with("sha256:") {
                skill.digest.insert_str(0, "sha256:");
            }
        }
        self.versions.entry(id.into()).or_default().push(profile);
        Ok(expected_version + 1)
    }
    pub fn duplicate(&mut self, src: &str, dest: &str) -> Result<u64, Error> {
        self.save(
            dest,
            0,
            self.current(src).ok_or(Error::Unavailable)?.1.clone(),
        )
    }
    pub fn archive(&mut self, id: &str, expected_version: u64) -> Result<(), Error> {
        require(
            self.current(id).map(|v| v.0) == Some(expected_version),
            Error::Conflict,
        )?;
        self.archived.insert(id.to_owned());
        Ok(())
    }
    pub fn resolve(&self, id: &str, host: &LaunchContext) -> Result<Manifest, Error> {
        let (version, _) = self.current(id).ok_or(Error::Unavailable)?;
        self.resolve_version(id, version, host)
    }
    pub(super) fn resolve_version(
        &self,
        id: &str,
        version: u64,
        host: &LaunchContext,
    ) -> Result<Manifest, Error> {
        let p = self.revision(id, version).ok_or(Error::Unavailable)?;
        let snapshot = Resolved::new(p, host)?;
        let encoded = serde_json::to_vec(&(id, version, &snapshot)).map_err(|_| Error::Invalid)?;
        Ok(Manifest {
            pin: ManifestPin {
                profile_id: id.into(),
                profile_version: version,
                manifest_digest: sha256(&encoded),
            },
            snapshot,
        })
    }
    /// A context reset must re-deliver bytes; previous receipts are not valid in a new turn context.
    pub fn validate_continuation(
        &self,
        manifest: &Manifest,
        host: &LaunchContext,
        previous: &Delivery,
    ) -> Result<(), Error> {
        let pin = manifest.pin();
        let resolved = self.resolve_version(&pin.profile_id, pin.profile_version, host)?;
        require(resolved == *manifest, Error::Stale)?;
        manifest.check_delivery(previous, &host.context_id)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Injection {
    System,
    AdditionalContext,
}
/// Supplied only by the runtime, not a client request. A provider that cannot confine
/// its tools to these exact grants cannot provide a usable enforcement receipt.
pub struct LaunchContext {
    pub environment: String,
    pub worktree: String,
    pub context_id: String,
    pub provider_instance: String,
    pub runtime: String,
    pub model: String,
    pub reasoning: Option<String>,
    pub injection: Injection,
    pub system: Set<Grant>,
    pub operator: Set<Grant>,
    pub supported: Set<Grant>,
    pub enforced: Set<Grant>,
    pub approvals_supported: bool,
    pub skill_bodies: Map<(String, String), Vec<u8>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Resolved {
    pub role: Role,
    pub mode: Mode,
    pub environment: String,
    pub worktree: String,
    pub provider_instance: String,
    pub runtime: String,
    pub requested_model: String,
    pub effective_model: String,
    pub reasoning: Option<String>,
    pub prompt_digest: String,
    pub injection: Injection,
    pub skills: Vec<Skill>,
    pub omitted_optional: Vec<String>,
    pub requested: Set<Grant>,
    pub effective: Set<Grant>,
    pub supervisor_default: bool,
}
impl Resolved {
    fn new(p: &Profile, host: &LaunchContext) -> Result<Self, Error> {
        p.validate()?;
        require(
            text(&host.context_id)
                && p.provider_instance == host.provider_instance
                && p.runtime == host.runtime
                && p.environment == host.environment
                && (p.worktree == host.worktree
                    || (p.worktree == "mission"
                        && host
                            .worktree
                            .strip_prefix("slp-")
                            .is_some_and(|hash| hash.len() == 64 && crate::hex(hash)))),
            Error::Denied,
        )?;
        require(
            p.model == host.model && p.reasoning == host.reasoning,
            Error::Unavailable,
        )?;
        let effective: Set<_> = p
            .grants
            .iter()
            .filter(|g| {
                host.system.contains(g) && host.operator.contains(g) && host.supported.contains(g)
            })
            .cloned()
            .collect();
        require(
            host.enforced == effective && (p.mode == Mode::FullAccess || host.approvals_supported),
            Error::Unsupported,
        )?;
        let mut skills = Vec::new();
        let mut omitted_optional = Vec::new();
        for s in &p.skills {
            let body = host.skill_bodies.get(&(s.id.clone(), s.version.clone()));
            if let Some(data) = body {
                require(!data.is_empty() && sha256(data) == s.digest, Error::Stale)?;
                skills.push(s.clone());
            } else if s.required {
                return Err(Error::MissingSkill);
            } else {
                omitted_optional.push(s.id.clone());
            }
        }
        Ok(Self {
            role: p.role,
            mode: p.mode,
            environment: p.environment.clone(),
            worktree: host.worktree.clone(),
            provider_instance: p.provider_instance.clone(),
            runtime: p.runtime.clone(),
            requested_model: p.model.clone(),
            effective_model: host.model.clone(),
            reasoning: p.reasoning.clone(),
            prompt_digest: sha256(p.system_prompt.as_bytes()),
            injection: host.injection,
            skills,
            omitted_optional,
            requested: p.grants.clone(),
            effective,
            supervisor_default: p.supervisor_default,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pin: ManifestPin,
    snapshot: Resolved,
}
/// Trusted transport receipt for the bytes actually sent; acknowledgement is independent.
/// Neither field makes a claim about a model's comprehension.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Delivery {
    pub pin: ManifestPin,
    pub context_id: String,
    pub prompt_digest: String,
    pub skills: Map<String, String>,
    pub provider_acknowledged: Option<bool>,
}
impl Manifest {
    pub fn pin(&self) -> &ManifestPin {
        &self.pin
    }
    pub fn snapshot(&self) -> &Resolved {
        &self.snapshot
    }
    pub fn check_delivery(&self, receipt: &Delivery, context: &str) -> Result<(), Error> {
        require(
            text(context)
                && receipt.context_id == context
                && receipt.pin == self.pin
                && receipt.provider_acknowledged != Some(false)
                && receipt.prompt_digest == self.snapshot.prompt_digest
                && receipt.skills.len() == self.snapshot.skills.len()
                && self
                    .snapshot
                    .skills
                    .iter()
                    .all(|s| receipt.skills.get(&s.id) == Some(&s.digest)),
            Error::MissingReceipt,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub request_id: String,
    pub run: String,
    pub generation: u64,
    pub action_digest: String,
    pub target: Grant,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decisions {
    run: String,
    generation: u64,
    pin: ManifestPin,
    revoked: bool,
    awaiting: Map<String, Request>,
    terminal: Set<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Permit,
    AwaitApproval,
    Declined,
}
impl Decisions {
    pub fn new(run: String, generation: u64, pin: ManifestPin) -> Result<Self, Error> {
        require(text(&run) && pin.valid(), Error::Invalid)?;
        Ok(Self {
            run,
            generation,
            pin,
            revoked: false,
            awaiting: Map::new(),
            terminal: Set::new(),
        })
    }
    pub fn revoke(&mut self) {
        self.revoked = true;
        self.awaiting.clear();
    }
    pub(super) fn bound_to(&self, run: &str, generation: u64, pin: &ManifestPin) -> bool {
        !self.revoked && run == self.run && generation == self.generation && pin == &self.pin
    }
    fn verify(&self, m: &Manifest, r: &Request, live: &Set<Grant>) -> Result<(), Error> {
        require(self.bound_to(&r.run, r.generation, m.pin()), Error::Stale)?;
        require(
            text(&r.request_id) && digest(&r.action_digest),
            Error::Invalid,
        )?;
        require(
            m.snapshot.effective.contains(&r.target) && live.contains(&r.target),
            Error::Denied,
        )?;
        require(!self.terminal.contains(&r.request_id), Error::Duplicate)
    }
    /// The runtime must commit this decision together with its one-shot effect intent.
    pub fn authorize(
        &mut self,
        m: &Manifest,
        r: Request,
        live: &Set<Grant>,
        needs_confirmation: bool,
    ) -> Result<Outcome, Error> {
        self.verify(m, &r, live)?;
        require(!self.awaiting.contains_key(&r.request_id), Error::Duplicate)?;
        let read_only = matches!(r.target.capability, Capability::Read | Capability::Observe);
        if needs_confirmation || (m.snapshot.mode == Mode::Supervised && !read_only) {
            self.awaiting.insert(r.request_id.clone(), r);
            Ok(Outcome::AwaitApproval)
        } else {
            self.terminal.insert(r.request_id);
            Ok(Outcome::Permit)
        }
    }
    /// Only reachable from the authenticated operator command, never a tool callback.
    pub fn decide(
        &mut self,
        m: &Manifest,
        r: &Request,
        live: &Set<Grant>,
        allow: bool,
    ) -> Result<Outcome, Error> {
        self.verify(m, r, live)?;
        require(self.awaiting.get(&r.request_id) == Some(r), Error::Stale)?;
        self.awaiting.remove(&r.request_id);
        self.terminal.insert(r.request_id.clone());
        Ok(if allow {
            Outcome::Permit
        } else {
            Outcome::Declined
        })
    }
}
