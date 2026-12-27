//! A claimed job runs one Lead decision or at most two independent role turns.
//! The worker commits the returned aggregate, pins, receipts and next job together.
mod approval;
mod policy;
mod transport;
mod workflow;
use dreaming_providers::{process::NativeRuntime, Provider};
use dreaming_slp::{
    checkout::{
        mission::{Repository, Tree},
        Accepted, Checkout,
    },
    sha256, Action, Artifact, Capability, Criterion, Evidence, Grant, Injection, InputChecks,
    Intent, LaunchContext, LaunchPayload, LaunchReceipt, LaunchScope, Manifest, ManifestPin, Mission, Mode,
    NativeCommand, Observation, Principal, Profile, ProfileService, Role, Status, TaskStatus,
    Verdict,
};
pub(crate) use policy::skill_bodies;
use policy::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

type Result<T> = std::result::Result<T, &'static str>;
pub(crate) const UNCERTAIN: &str =
    "Native delivery or process shutdown is uncertain. Reconcile before continuing.";
const STALE: &str = "Mission, role, review or pinned candidate changed. Reconciliation required.";
const CANCELLED: &str = "Mission interrupted.";
const INVALID: &str = "Native reply does not match the requested role or result schema.";
const GIT: &str = "Git could not verify the exact clean SLP checkout and its inputs. Inspect the retained branch.";

#[derive(Clone, Serialize, Deserialize)]
struct Job {
    intent: Intent,
    actor: String,
    manifest: Manifest,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Plan {
    team: Team,
    phase: String,
    base: String,
    jobs: Vec<Job>,
    stage: Option<Artifact>,
    receipts: Vec<(String, LaunchReceipt)>,
    #[serde(default)]
    approvals: approval::Approvals,
}

impl Plan {
    /// All completed role turns plus the whole next batch. A pending patch
    /// approval keeps its original job until its receipt replaces it, so it
    /// counts once across an owner decision or restart, never twice.
    pub(crate) fn reserved_roles(&self) -> impl Iterator<Item = Role> + '_ {
        self.receipts
            .iter()
            .map(|(_, receipt)| receipt.scope.role)
            .chain(self.jobs.iter().map(|job| job.manifest.snapshot().role))
            .chain(self.jobs.is_empty().then_some(Role::Lead))
    }

    pub(crate) fn phase(&self) -> &str {
        &self.phase
    }

    // Only a permanently archived Lead with the independently persisted
    // Mission/Native Lead pin may authorize retirement of a never-claimed
    // step. Worker-profile archival is not covered by this witness.
    pub(crate) fn archived_lead_pin(
        &self,
        mission: &Mission,
        profiles: &ProfileService,
    ) -> Option<(ManifestPin, u64)> {
        if self.team.len() != 3 {
            return None;
        }
        let lead = self.team.get("lead")?;
        let pin = lead.pin();
        let archived = profiles.archived_versions();
        let version = *archived.get(&pin.profile_id)?;
        if version < pin.profile_version
            || !Self::exact_team_pin(lead, Role::Lead, &tree_id(mission, mission.lead()))
        {
            return None;
        }
        // lead_view resolves the actual historical profile revision, requires
        // native_lead.pin == Mission.lead_pin, and verifies historical Lead
        // role and native selector. Match that independent saved digest to
        // the recomputed Plan snapshot; a self-hash alone is insufficient.
        // This binds the persisted pin, not a separate validation of the
        // inaccessible native_lead snapshot or arbitrary corrupt storage.
        let saved = profiles.lead_view(mission)?;
        let snapshot = lead.snapshot();
        let mode = match snapshot.mode {
            Mode::Supervised => "supervised",
            Mode::Ask => "ask",
            Mode::FullAccess => "full_access",
        };
        if saved.current
            || saved.profile_id != pin.profile_id
            || saved.profile_version != pin.profile_version
            || saved.manifest_digest != pin.manifest_digest
            || saved.runtime != snapshot.runtime
            || saved.provider != snapshot.provider_instance
            || saved.model != snapshot.requested_model
            || saved.permission_mode != mode
        {
            return None;
        }
        let mut identities = std::collections::BTreeSet::from([&pin.profile_id]);
        for (key, role) in [("engineer", Role::Engineer), ("reviewer", Role::Reviewer)] {
            let member = self.team.get(key)?;
            if !identities.insert(&member.pin().profile_id)
                || archived.contains_key(&member.pin().profile_id)
                || !Self::exact_team_pin(member, role, &tree_id(mission, key))
            {
                return None;
            }
            // Current unarchived ID, exact historical pinned profile version.
            // Ordinary edits must not alter an admitted Mission's old pin.
            let profile = profiles.mission_profile(member.pin()).ok()?;
            if !Self::matches_worker_profile(member, profile, role) {
                return None;
            }
        }
        Some((pin.clone(), version))
    }

    fn exact_team_pin(manifest: &Manifest, role: Role, tree: &str) -> bool {
        let pin = manifest.pin();
        let snapshot = manifest.snapshot();
        if pin.profile_id.trim().is_empty()
            || pin.profile_id.len() > 4096
            || pin.profile_id.contains('\0')
            || pin.profile_version == 0
            || snapshot.role != role
            || snapshot.worktree != tree
            || snapshot.runtime != "codex"
            || snapshot.provider_instance != "codex"
            || snapshot.environment != "project"
            || snapshot.injection != Injection::AdditionalContext
            || snapshot.supervisor_default
            || snapshot.requested != snapshot.effective
            || snapshot.requested_model != snapshot.effective_model
        {
            return false;
        }
        serde_json::to_vec(&(&pin.profile_id, pin.profile_version, snapshot))
            .is_ok_and(|encoded| pin.manifest_digest == sha256(&encoded))
    }

    // The original resolve() stored this immutable profile's exact
    // metadata and a digest-pinned ordered skill subset. Verify all resolved
    // fields without reopening skills or launching anything during retirement.
    fn matches_worker_profile(manifest: &Manifest, profile: &Profile, role: Role) -> bool {
        let snapshot = manifest.snapshot();
        if profile.role != role
            || profile.worktree != "mission"
            || snapshot.mode != profile.mode
            || snapshot.environment != profile.environment
            || snapshot.provider_instance != profile.provider_instance
            || snapshot.runtime != profile.runtime
            || snapshot.requested_model != profile.model
            || snapshot.effective_model != profile.model
            || snapshot.reasoning != profile.reasoning
            || snapshot.prompt_digest != sha256(profile.system_prompt.as_bytes())
            || snapshot.requested != profile.grants
            || snapshot.effective != profile.grants
            || snapshot.supervisor_default != profile.supervisor_default
        {
            return false;
        }
        let mut loaded = snapshot.skills.iter().peekable();
        let mut omitted = snapshot.omitted_optional.iter();
        for skill in &profile.skills {
            if loaded.peek().copied() == Some(skill) {
                let _ = loaded.next();
            } else if skill.required || omitted.next() != Some(&skill.id) {
                return false;
            }
        }
        loaded.next().is_none() && omitted.next().is_none()
    }

    pub(crate) fn current(&self, profiles: &ProfileService) -> bool {
        self.team.len() == 3
            && self
                .team
                .values()
                .all(|m| profiles.mission_profile(m.pin()).is_ok())
    }
}

pub(crate) struct Outcome {
    pub(crate) mission: Mission,
    pub(crate) plan: Plan,
    pub(crate) done: bool,
    pub(crate) receipt: String,
}

pub(crate) fn eligible(
    profiles: &ProfileService,
    lead_id: &str,
    lead_version: u64,
    runtime: &NativeRuntime,
    data: &Path,
) -> Result<()> {
    for (_, _, p) in members(profiles, lead_id, lead_version)? {
        if !p.skills.is_empty() {
            // Return a useful owner-only eligibility diagnostic before Start.
            // The actual launch resolves a fresh, scoped manifest independently.
            context(p, "mission", data)?;
        }
        if !runtime.available(provider(p)?) {
            return Err(
                "Configure the approved native CLI executable before starting this mission.",
            );
        }
    }
    Ok(())
}

pub(crate) fn start(
    mission: &mut Mission,
    profiles: &ProfileService,
    lead_id: &str,
    lead_version: u64,
    _checkout: &Path,
    data: &Path,
) -> Result<Plan> {
    let mut team = Team::new();
    for (id, version, p) in members(profiles, lead_id, lead_version)? {
        let key = role_key(p.role);
        let tree = tree_id(
            mission,
            if p.role == Role::Lead {
                mission.lead()
            } else {
                key
            },
        );
        let host = context(p, &tree, data)?;
        let m = profiles
            .resolve(&id, version, p.role, &host)
            .map_err(|_| DENIED)?;
        if m.snapshot().effective != p.grants {
            return Err(DENIED);
        }
        team.insert(key.to_string(), m);
    }
    let lead = team.get("lead").ok_or(DENIED)?.clone();
    let intent = mission
        .start_native(lead.clone())
        .map_err(|_| STALE)?
        .pop()
        .ok_or(STALE)?;
    let job = Job {
        intent,
        actor: mission.lead().into(),
        manifest: lead,
    };
    Ok(Plan {
        team,
        phase: "lead.plan".into(),
        jobs: vec![job],
        ..Plan::default()
    })
}

pub(crate) enum Mail<'a> {
    Claim(&'a str),
    Delivered(&'a str),
    Completed(&'a str, Option<&'a str>),
    Failed(&'a str),
}
// Observation provenance is not an authority or a receipt. Keep it private
// to the admitted host event, then store only the historical typed scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ObservationOrigin {
    Launch,
    Job,
    Proposal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ObservationRole {
    Lead,
    Engineer,
    Reviewer,
}

impl ObservationRole {
    fn from_role(role: Role) -> Option<Self> {
        match role {
            Role::Lead => Some(Self::Lead),
            Role::Engineer => Some(Self::Engineer),
            Role::Reviewer => Some(Self::Reviewer),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ObservedScopeV1 {
    origin: ObservationOrigin,
    role: ObservationRole,
    mission_generation: u64,
    mission_revision: u64,
}

impl ObservedScopeV1 {
    pub(crate) fn valid_for_kind(&self, kind: &str) -> bool {
        self.mission_generation > 0
            && self.mission_revision > 0
            && match (self.origin, self.role, kind) {
                (ObservationOrigin::Launch, _, "active" | "decision") => true,
                (ObservationOrigin::Job, ObservationRole::Engineer, "fileRead" | "fileWrite") => true,
                (ObservationOrigin::Job, ObservationRole::Reviewer, "fileRead") => true,
                (ObservationOrigin::Proposal, ObservationRole::Engineer, "approval") => true,
                _ => false,
            }
    }
}

// Not serializable or deserializable. Mission/actor are transient equality
// witnesses for the existing observation callback, not new stored identifiers.
#[derive(Clone)]
pub(crate) struct ObservationWitness {
    mission: String,
    actor: String,
    scope: ObservedScopeV1,
}

impl ObservationWitness {
    fn new(
        origin: ObservationOrigin,
        mission: &str,
        actor: &str,
        role: Role,
        generation: u64,
        revision: u64,
    ) -> Option<Self> {
        if mission.is_empty() || actor.is_empty() || generation == 0 || revision == 0 {
            return None;
        }
        Some(Self {
            mission: mission.into(),
            actor: actor.into(),
            scope: ObservedScopeV1 {
                origin,
                role: ObservationRole::from_role(role)?,
                mission_generation: generation,
                mission_revision: revision,
            },
        })
    }

    fn matches_launch(&self, scope: &LaunchScope, pin: &ManifestPin, expected: &ManifestPin) -> bool {
        scope.mission_id.as_deref() == Some(self.mission.as_str())
            && scope.actor == self.actor
            && ObservationRole::from_role(scope.role) == Some(self.scope.role)
            && scope.generation == self.scope.mission_generation
            && scope.context_epoch == self.scope.mission_revision
            && pin == expected
    }

    fn from_launch(
        m: &Mission,
        actor: &str,
        manifest: &Manifest,
        launch: &LaunchPayload,
    ) -> Option<Self> {
        let witness = Self::new(
            ObservationOrigin::Launch,
            m.id(),
            actor,
            manifest.snapshot().role,
            m.generation(),
            m.revision(),
        )?;
        witness.matches_launch(launch.scope(), launch.pin(), manifest.pin()).then_some(witness)
    }

    // The job witness is from the immutable work snapshot, not the possibly
    // advanced Mission after another result in the same batch was applied.
    fn from_proposal(mut self, delivery: &LaunchReceipt, manifest: &Manifest) -> Option<Self> {
        if self.scope.origin != ObservationOrigin::Job
            || self.scope.role != ObservationRole::Engineer
            || manifest.snapshot().role != Role::Engineer
            || !self.matches_launch(&delivery.scope, &delivery.pin, manifest.pin())
        {
            return None;
        }
        self.scope.origin = ObservationOrigin::Proposal;
        Some(self)
    }

    pub(crate) fn record_for(
        &self,
        mission: &str,
        actor: &str,
        kind: &str,
    ) -> Option<ObservedScopeV1> {
        (self.mission == mission && self.actor == actor && self.scope.valid_for_kind(kind))
            .then_some(self.scope)
    }

    #[cfg(test)]
    pub(crate) fn fixture(
        origin: ObservationOrigin,
        mission: &str,
        actor: &str,
        role: Role,
        generation: u64,
        revision: u64,
    ) -> Option<Self> {
        Self::new(origin, mission, actor, role, generation, revision)
    }
}

type EventSink = dyn Fn(&str, &str, &str, &str, Option<&ObservationWitness>) + Send + Sync;
type MailSink = dyn Fn(&Mission, &str, Mail<'_>) -> Option<String> + Send + Sync;
#[derive(Clone)]
pub(crate) struct Observe {
    pub event: Arc<EventSink>,
    pub mail: Arc<MailSink>,
}
#[cfg(test)]
impl Observe {
    pub(crate) fn silent() -> Self {
        Self {
            event: Arc::new(|_, _, _, _, _| {}),
            mail: Arc::new(|_, _, _| None),
        }
    }
}
impl std::ops::Deref for Observe {
    type Target = EventSink;
    fn deref(&self) -> &Self::Target {
        &*self.event
    }
}

struct Host<'a> {
    observe: Observe,
    profiles: &'a ProfileService,
    repo: Repository<'a>,
    cancel: Arc<AtomicBool>,
    runtime: NativeRuntime,
    #[cfg(test)]
    fixture: Option<fn(&str) -> String>,
}

impl Host<'_> {
    fn live(&self) -> Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            Err(CANCELLED)
        } else {
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn step(
    mission: Mission,
    plan: Plan,
    profiles: ProfileService,
    checkout: &Path,
    data: &Path,
    cancel: Arc<AtomicBool>,
    runtime: NativeRuntime,
    observe: Observe,
) -> Result<Outcome> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let git = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .filter_map(|dir| {
            dir.join(format!("git{}", std::env::consts::EXE_SUFFIX))
                .canonicalize()
                .ok()
        })
        .find(|exe| exe.is_file() && !exe.starts_with(checkout) && !exe.starts_with(data))
        .ok_or(GIT)?;
    let host = Host {
        observe,
        profiles: &profiles,
        repo: Repository {
            executable: &git,
            root: checkout,
            data,
        },
        cancel,
        runtime,
        #[cfg(test)]
        fixture: None,
    };
    host.advance(mission, plan).await
}

#[cfg(test)]
mod tests;
