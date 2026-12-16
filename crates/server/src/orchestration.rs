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
    Intent, LaunchContext, LaunchPayload, LaunchReceipt, LaunchScope, Manifest, Mission, Mode,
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
type EventSink = dyn Fn(&str, &str, &str, &str) + Send + Sync;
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
            event: Arc::new(|_, _, _, _| {}),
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
