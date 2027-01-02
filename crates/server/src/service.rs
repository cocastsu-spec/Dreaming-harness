//! Shared domain host. The HTTP layer never deserializes an actor, grant,
//! provider receipt, reviewer verdict or quiescence acknowledgement.
use dreaming_slp::{
    sha256, Action, Mission, Principal, ProfileService, ReviewLine, Status, TaskStatus,
};
use dreaming_store::{Error, Snapshot, Store};
use dreaming_ui_contract::{
    Command, CriterionReceiptRow, Eligibility, MissionRow, ProfileRow, RequestedReasoning,
    ReviewCriterionBudget, ReviewRow, RunProfileView, TaskRow, Workspace,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) mod options;
// Revision-anchored owner readback; exposed only by the private Desktop route.
#[allow(dead_code)]
pub(crate) mod page;
mod preflight;
#[cfg(feature = "desktop")]
mod project_knowledge;
#[cfg(feature = "desktop")]
pub(crate) mod project_notes;
pub(crate) mod router;
pub(crate) mod worker;
pub use preflight::{DiagnosticBinding, DiagnosticCheckout};
pub use worker::{StopEvidence, StopTarget};

const OWNER: &str = "local-owner";

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Project {
    profiles: ProfileService,
    #[serde(default)]
    advisor: crate::supervisor::Advisor,
    #[serde(default)]
    checks: preflight::Checks,
    missions: Vec<Mission>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    executions: std::collections::BTreeMap<String, worker::Execution>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Start {
    objective: String,
    profile_id: String,
    profile_version: u64,
    #[serde(default)]
    budget: Option<worker::Limits>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProfileQuery {
    pub project_id: String,
    pub expected_revision: u64,
    pub id: String,
    pub profile_version: u64,
}

pub struct Service {
    #[cfg(feature = "desktop")]
    archived_profiles: std::collections::BTreeMap<String, u64>,
    revisions: tokio::sync::watch::Sender<u64>,
    pub(crate) store: Store,
    clients: dreaming_providers::NativeClients,
    runtime: dreaming_providers::process::NativeRuntime,
    scheduler: worker::Scheduler,
    probe: Option<DiagnosticBinding>,
    router: Option<router::Installed>,
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) data: std::path::PathBuf,
}

fn native_budget_supported(profiles: &[ProfileRow]) -> bool {
    profiles.iter().any(|row| {
        row.role.eq_ignore_ascii_case("lead")
            && row.eligibility.as_ref().is_some_and(|e| {
                e.can_start && e.reason == "native_ready" && e.runtime == "codex"
            })
    })
}

fn decision(err: dreaming_slp::Error) -> Error {
    use dreaming_slp::Error::{Conflict, Duplicate, Stale};
    match err {
        Conflict | Stale | Duplicate => Error::Conflict,
        _ => Error::Rejected("invalid or unavailable action"),
    }
}

fn label(status: impl Serialize) -> Result<String, Error> {
    match serde_json::to_value(status)? {
        Value::String(s) => Ok(s),
        _ => Err(Error::Invalid),
    }
}

/// Project only the fields already authorized for the paired project owner.
/// Verdict and acceptance come from different transitions in the domain.
fn review_row(line: ReviewLine<'_>, budget: &mut ReviewCriterionBudget) -> Result<ReviewRow, Error> {
    // The domain accessor is intentionally absent from provider serialization.
    // Reserve this complete owner's row before cloning any new metadata.
    let criterion_receipts = line.criterion_receipts().filter(|pairs| {
        budget.reserve(pairs.iter().map(|pair| (pair.criterion_id, pair.receipt_digest)))
    }).map(|pairs| pairs.iter().map(|pair| CriterionReceiptRow {
        criterion_id: pair.criterion_id.into(),
        receipt_digest: pair.receipt_digest.into(),
    }).collect());
    Ok(ReviewRow {
        round: line.round,
        reviewer: line.reviewer.into(),
        attempt_id: line.attempt_id.into(),
        commit: line.commit.into(),
        digest: line.digest.into(),
        decision: label(line.decision)?,
        finding: line.finding.map(Into::into),
        reason: line.reason.map(label).transpose()?,
        receipt_digests: line.receipt_digests.into_iter().map(Into::into).collect(),
        criterion_receipts,
        accepted: line.accepted,
    })
}

fn review_round_count(task: &dreaming_slp::Task) -> Result<u8, Error> {
    task.review_rounds().try_into().map_err(|_| Error::Invalid)
}

// Read-only owner projection, using the same unfiltered mission task map for
// both the visible rows and predecessor lookup. The new field includes
// no hidden/missing ID or raw worker wait reason. It explains known unmet
// prerequisites only; it does not authorize or predict assignment.
fn task_rows(mission: &Mission, budget: &mut ReviewCriterionBudget) -> Result<Vec<TaskRow>, Error> {
    let visible = mission.tasks();
    visible
        .iter()
        .map(|(id, t)| {
            let waiting_on_prerequisites =
                if mission.status() == Status::Running && t.status == TaskStatus::Pending {
                    t.spec
                        .dependencies
                        .iter()
                        .filter(|dependency| {
                            dependency.as_str() != id.as_str()
                                && visible.get(dependency.as_str()).is_some_and(|parent| {
                                    parent.status != TaskStatus::Accepted
                                        || parent.artifact.is_none()
                                })
                        })
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
            Ok(TaskRow {
                id: id.clone(),
                title: t.spec.objective.clone(),
                status: label(t.status)?,
                owner: t.engineer().map(Into::into),
                worktree: t.worktree().map(Into::into),
                review_rounds: Some(review_round_count(t)?),
                reviews: t
                    .review_history()
                    .into_iter()
                    .map(|line| review_row(line, budget))
                    .collect::<Result<_, _>>()?,
                candidate: t.artifact.as_ref().map(|p| p.commit.clone()),
                waiting_on_prerequisites,
            })
        })
        .collect()
}

#[cfg(test)]
mod task_projection_tests {
    use super::*;

    fn fixture_task(id: &str, status: &str, dependencies: &[&str], artifact: bool) -> Value {
        let artifact = if artifact {
            json!({"commit":"a".repeat(40),"digest":sha256(b"tree")})
        } else {
            Value::Null
        };
        json!({
            "spec": {"id":id,"objective":"Fixture task","dependencies":dependencies,
                     "criteria":[{"id":"check","oracle":"fixture","expected":"ok"}]},
            "status":status,"assignment_id":"assignment","attempt_id":"attempt",
            "assignment":null,"wait_reason":null,"pins":{},"reviews":[],
            "artifact": artifact
        })
    }

    // Persisted-data fixture only: no host, provider, worker, grant, or
    // domain action runs. Include an absent predecessor defensively.
    fn fixture_mission(status: &str) -> Mission {
        let mut state = serde_json::to_value(
            Mission::new("m".into(), "Goal".into(), "lead".into(), 2).unwrap(),
        )
        .unwrap();
        state["status"] = json!(status);
        state["tasks"] = json!({
            "accepted": fixture_task("accepted","accepted",&[],true),
            "no-artifact": fixture_task("no-artifact","accepted",&[],false),
            "reviewed": fixture_task("reviewed","reviewed",&[],true),
            "blocked": fixture_task("blocked","pending",
                &["reviewed","UNKNOWN_ID","accepted","no-artifact"],false),
            "running": fixture_task("running","running",&["reviewed"],false),
            "unblocked-by-known-prerequisites": fixture_task(
                "unblocked-by-known-prerequisites","pending",&["accepted"],false),
            "unknown-only": fixture_task("unknown-only","pending",&["UNKNOWN_ID"],false)
        });
        serde_json::from_value(state).unwrap()
    }

    #[test]
    fn only_known_unmet_prerequisites_of_pending_tasks_are_projected() {
        let mission = fixture_mission("running");
        let before = serde_json::to_value(&mission).unwrap();
        let rows = task_rows(&mission, &mut ReviewCriterionBudget::default()).unwrap();
        let row = |id: &str| rows.iter().find(|t| t.id == id).unwrap();
        assert_eq!(row("blocked").status, "pending");
        // The declaration order survives even though the task map is sorted.
        assert_eq!(
            row("blocked")
                .waiting_on_prerequisites
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["reviewed", "no-artifact"]
        );
        assert!(rows.iter().all(|task| task.waiting_on_prerequisites.iter().all(|id| {
            id != &task.id && rows.iter().any(|visible| &visible.id == id)
        })));
        assert!(row("running").waiting_on_prerequisites.is_empty());
        assert!(row("unblocked-by-known-prerequisites")
            .waiting_on_prerequisites
            .is_empty());
        assert!(row("unknown-only").waiting_on_prerequisites.is_empty());
        let wire = serde_json::to_value(&rows).unwrap();
        assert!(!wire.to_string().contains("UNKNOWN_ID"));
        assert_eq!(serde_json::to_value(&mission).unwrap(), before);
        for status in ["planning", "stopping", "stopped", "completed"] {
            assert!(task_rows(&fixture_mission(status), &mut ReviewCriterionBudget::default())
                .unwrap()
                .iter()
                .all(|row| row.waiting_on_prerequisites.is_empty()));
        }
    }
}

impl Service {
    pub fn open(root: &Path, project: &Path) -> Result<Self, Error> {
        Self::open_with_runtime(
            root,
            project,
            dreaming_providers::process::NativeRuntime::from_env(),
        )
    }

    /// Trusted owner only. The web router cannot supply paths or change a pin.
    pub fn open_with_runtime(
        root: &Path,
        project: &Path,
        runtime: dreaming_providers::process::NativeRuntime,
    ) -> Result<Self, Error> {
        let canonical = project.canonicalize()?;
        if !canonical.is_dir() {
            return Err(Error::Invalid);
        }
        let data = if root.try_exists()? {
            root.canonicalize()?
        } else {
            let parent = root.parent().ok_or(Error::Invalid)?;
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            parent
                .canonicalize()?
                .join(root.file_name().ok_or(Error::Invalid)?)
        };
        if data.starts_with(&canonical) || canonical.starts_with(&data) {
            return Err(Error::Invalid);
        }
        let path = canonical.to_str().ok_or(Error::Invalid)?.to_owned();
        let id = sha256(path.as_bytes());
        let store = Store::open(root, &id, OWNER)?;
        let mut service = Self {
            #[cfg(feature = "desktop")]
            archived_profiles: Default::default(),
            revisions: tokio::sync::watch::Sender::new(0),
            store,
            data,
            id,
            path,
            clients: dreaming_providers::NativeClients::default(),
            runtime,
            scheduler: worker::Scheduler::default(),
            probe: None,
            router: None,
        };
        let revision = service.refresh_archives()?.revision;
        service.revisions.send_replace(revision);
        Ok(service)
    }

    pub(crate) fn can_rebind(&self) -> bool {
        self.scheduler.idle()
            && self.store.read::<Project>().is_ok_and(|snapshot| {
                let project = snapshot.state;
                project.executions.keys().all(|id| {
                    project.missions.iter().any(|m| {
                        m.id() == id && matches!(m.status(), Status::Stopped | Status::Completed)
                    })
                })
            })
    }

    // Direct chat and model discovery must use the same approved binaries.
    // Clones share the original identity stamps, never a second env lookup.
    pub(crate) fn native_runtime(&self) -> dreaming_providers::process::NativeRuntime {
        self.runtime.clone()
    }

    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.revisions.subscribe()
    }

    pub(crate) fn chat_profiles(&self) -> Result<ProfileService, Error> {
        Ok(self.store.read::<Project>()?.state.profiles)
    }

    pub fn view(&self) -> Result<Workspace, Error> {
        self.project_view(self.store.read::<Project>()?)
    }

    // Reuse the normal post-commit/startup read. Archival is irreversible;
    // never deserialize a whole project on the streaming chat read path.
    fn refresh_archives(&mut self) -> Result<Workspace, Error> {
        let snapshot = self.store.read::<Project>()?;
        #[cfg(feature = "desktop")]
        {
            self.archived_profiles = snapshot.state.profiles.archived_versions();
        }
        self.project_view(snapshot)
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn archived_profile(&self, id: &str, version: u64) -> bool {
        version > 0
            && self
                .archived_profiles
                .get(id)
                .is_some_and(|&last| version <= last)
    }

    fn project_view(&self, snapshot: Snapshot<Project>) -> Result<Workspace, Error> {
        let end = snapshot.state.missions.len();
        self.project_view_range(snapshot, 0..end, ReviewCriterionBudget::default())
    }

    fn project_view_range(
        &self,
        snapshot: Snapshot<Project>,
        mission_range: std::ops::Range<usize>,
        mut criterion_budget: ReviewCriterionBudget,
    ) -> Result<Workspace, Error> {
        let profiles: Vec<ProfileRow> = snapshot
            .state
            .profiles
            .rows()
            .into_iter()
            .map(|p| {
                let mut status = snapshot.state.profiles.eligibility(&p.id, p.version);
                if status.reason == "native_unbound"
                    && self.runtime.available(dreaming_providers::Provider::Codex)
                {
                    let check = crate::orchestration::eligible(
                        &snapshot.state.profiles,
                        &p.id,
                        p.version,
                        &self.runtime,
                        &self.data,
                    );
                    status.can_start = check.is_ok();
                    status.reason = check.err().unwrap_or("native_ready").into();
                }
                ProfileRow {
                    chat_writable: snapshot
                        .state
                        .profiles
                        .detail(&p.id, p.version)
                        .is_ok_and(crate::native::profile::eligible),
                    preflight: snapshot.state.checks.row(&p.id, p.version),
                    eligibility: Some(Eligibility {
                        can_start: status.can_start,
                        reason: status.reason,
                        runtime: status.runtime,
                        requested_grants: status.requested_grants,
                        requested_skills: status.requested_skills,
                    }),
                    id: p.id,
                    name: p.name,
                    version: p.version,
                    role: p.role,
                    provider: p.provider,
                    model: p.model,
                    permission_mode: p.permission_mode,
                }
            })
            .collect();
        let supervisor =
            snapshot
                .state
                .advisor
                .projection(OWNER, &self.id, &snapshot.state.profiles);
        let mut lead_projection = snapshot.state.profiles.lead_projection();
        let all_missions = &snapshot.state.missions;
        let selected = all_missions.get(mission_range.clone()).ok_or(Error::Invalid)?;
        let mut project_mission = |mission: &Mission| -> Result<MissionRow, Error> {
            let tasks = task_rows(mission, &mut criterion_budget)?;
            Ok(MissionRow {
                execution: self.execution_row(&snapshot.state, mission, snapshot.revision)?,
                supervisor: Some(supervisor(Some(mission))?),
                id: mission.id().to_owned(),
                objective: mission.objective().to_owned(),
                lead: mission.lead().to_owned(),
                // Resolve the actual stored pin, even when an owner archived
                // that profile. Missing metadata must not suppress Stop.
                lead_profile: lead_projection(mission).map(|pin| {
                    let requested_reasoning = pin.requested_reasoning().map(|effort| match effort {
                        Some(effort) => RequestedReasoning::Selected(effort.to_owned()),
                        None => RequestedReasoning::Unset,
                    });
                    RunProfileView {
                        profile_id: pin.profile_id,
                        profile_version: pin.profile_version,
                        manifest_digest: pin.manifest_digest,
                        runtime: pin.runtime,
                        provider: pin.provider,
                        model: pin.model,
                        requested_reasoning,
                        permission_mode: pin.permission_mode,
                        current: pin.current,
                    }
                }),
                status: label(mission.status())?,
                generation: mission.generation(),
                revision: mission.revision(),
                reviews: mission
                    .integration_history()
                    .into_iter()
                    .map(|line| review_row(line, &mut criterion_budget))
                    .collect::<Result<_, _>>()?,
                tasks,
            })
        };
        let mut missions: Vec<MissionRow> = if selected.len() == all_missions.len() {
            // The legacy full view uses the original newest-first projection.
            selected.iter().rev().map(&mut project_mission).collect::<Result<_, _>>()?
        } else {
            let mut rows = Vec::with_capacity(selected.len());
            for (index, mission) in all_missions.iter().enumerate().rev() {
                if mission_range.contains(&index) {
                    rows.push(project_mission(mission)?);
                } else {
                    // Omitting presentation must not omit a legacy read failure.
                    // Same per-Mission order: tasks, execution, Supervisor.
                    for task in mission.tasks().values() {
                        review_round_count(task)?;
                    }
                    // A native execution can require a current SQLite claim
                    // read even though its row will not be returned.
                    self.execution_row(&snapshot.state, mission, snapshot.revision)?;
                    snapshot.state.advisor.validate_mission_read(
                        OWNER, &self.id, &snapshot.state.profiles, mission,
                    )?;
                }
            }
            rows
        };
        // No partial Workspace association on an overflow. The legacy
        // rows, digest order and acceptance fields are not affected.
        if criterion_budget.exceeded() {
            for mission in &mut missions {
                for row in mission.reviews.iter_mut().chain(
                    mission.tasks.iter_mut().flat_map(|task| task.reviews.iter_mut())
                ) {
                    row.criterion_receipts = None;
                }
            }
        }
        Ok(Workspace {
            project_id: self.id.clone(),
            project_path: self.path.clone(),
            revision: snapshot.revision,
            // Only the private authenticated native transport can add this
            // presentation marker to its actual external-project readback.
            project_notes_v1: false,
            agent_enrollment_v1: false,
            agent_memory_v1: false,
            // This is the existing Start budget option, not an additional
            // action or grant. Reuse the actual projected eligibility.
            mission_budget_v1: native_budget_supported(&profiles),
            // The private authenticated transport alone advertises paging.
            mission_page_v1: false,
            profiles,
            missions,
            capabilities: [
                "start",
                "stop",
                "mission.approval",
                "profile.create",
                "profile.detail",
                "profile.preflight",
                "supervisor.attach",
                "supervisor.enable",
                "supervisor.disable",
                "supervisor.observeMission",
                "profile.edit",
                "profile.archive",
                "profile.duplicate",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            notice: Some(
                if self.runtime.available(dreaming_providers::Provider::Codex) {
                    "Codex CLI configured. Native missions use explicit tracked file grants. Local planning never launches a provider.".to_owned()
                } else {
                    self.clients.planning_notice()
                },
            ),
            router: Some(serde_json::to_value(self.router_view())?),
            supervisor: Some(supervisor(None)?),
        })
    }

    /// Owner-only: key the read to both versions so a delayed editor response
    /// cannot substitute an archived or newly edited profile.
    pub(crate) fn profile(&self, query: ProfileQuery) -> Result<dreaming_slp::Profile, Error> {
        if query.project_id != self.id {
            return Err(Error::Rejected("wrong project"));
        }
        let snapshot = self.store.read::<Project>()?;
        if snapshot.revision != query.expected_revision {
            return Err(Error::Conflict);
        }
        snapshot
            .state
            .profiles
            .detail(&query.id, query.profile_version)
            .cloned()
            .map_err(decision)
    }

    pub fn command(&mut self, cmd: Command) -> Result<Workspace, Error> {
        if cmd.project_id != self.id {
            return Err(Error::Rejected("wrong project"));
        }
        // A host may hold a single approved diagnostic checkout. Any Git
        // observation happens before the SQLite write lock; ordinary commands
        // (especially Stop) and the default unbound host never run Git here.
        let inspected = self.inspect_checkout(&cmd)?;
        let mut interrupts = Vec::new();
        let mut wake = false;
        let mut appended_native = false;
        let committed = self.store.mutate(
            OWNER,
            &cmd.request_id,
            &cmd,
            |snap: &mut Snapshot<Project>, tx| {
                let expected = cmd.expected_revision.ok_or(Error::Conflict)?;
                if cmd.action == "mission.approval" {
                    wake = worker::approval(snap, tx, &self.id, &cmd)?;
                    return Ok(());
                }
                if cmd.action == "stop" {
                    let mission = snap
                        .state
                        .missions
                        .iter_mut()
                        .find(|m| Some(m.id()) == cmd.mission_id.as_deref())
                        .ok_or(Error::Conflict)?;
                    let old = mission.generation();
                    if cmd.generation != Some(old)
                        || cmd.payload != json!({})
                        || mission.revision() != expected
                    {
                        return Err(Error::Conflict);
                    }

                    let stop_intents = mission
                        .apply_as(Principal::Operator, expected, Action::Stop)
                        .map_err(decision)?;
                    if tx.fence(mission.id(), old)? {
                        // There is no launched or uncertain process; cancelled queue
                        // entries cannot be claimed after the same transaction commits.
                        let ack = Action::Quiesced {
                            generation: mission.generation(),
                            stopped_intents: mission.pending().values().cloned().collect(),
                        };
                        mission
                            .apply_as(Principal::Reconciler, mission.revision(), ack)
                            .map_err(decision)?;
                        // Removing an exclusive FIFO head may free a parallel
                        // slot even if no active step is about to complete.
                        // Wake only after this native Stop actually commits.
                        wake = snap.state.executions.contains_key(mission.id());
                    } else if snap.state.executions.contains_key(mission.id()) {
                        // The only in-flight native handoff owns the cancellation
                        // flag. An abandoned one must stay quarantined.
                        interrupts.push(mission.id().to_owned());
                    } else {
                        for item in stop_intents {
                            tx.enqueue(
                                mission.id(),
                                item.generation,
                                &item.id,
                                &item.kind,
                                &item.payload,
                            )?;
                        }
                    }
                    // The owner may observe only their explicitly authorized
                    // Mission's committed lifecycle state. No intermediate
                    // transition, synthetic agent or second transaction.
                    snap.state.advisor.mission_changed(
                        OWNER,
                        &self.id,
                        &snap.state.profiles,
                        mission,
                    );
                    return Ok(());
                }
                if cmd.action.starts_with("supervisor.") {
                    if expected != snap.revision {
                        return Err(Error::Conflict);
                    }
                    // The paired workspace owns all of its missions. Resolve here
                    // in the same CAS transaction, never from the payload thread.
                    // A missing requested mission is not the primary chat.
                    let mission = cmd
                        .mission_id
                        .as_deref()
                        .map(|id| {
                            snap.state
                                .missions
                                .iter()
                                .find(|m| m.id() == id)
                                .ok_or(Error::Rejected("unknown Supervisor scope"))
                        })
                        .transpose()?;
                    return snap.state.advisor.execute(
                        OWNER,
                        &self.id,
                        &snap.state.profiles,
                        mission,
                        &cmd,
                    );
                }
                if expected != snap.revision || cmd.mission_id.is_some() || cmd.generation.is_some()
                {
                    return Err(Error::Conflict);
                }
                match cmd.action.as_str() {
                    "start" => {
                        let body: Start = serde_json::from_value(cmd.payload.clone())
                            .map_err(|_| Error::Rejected("invalid objective or profile"))?;
                        let id = sha256(&serde_json::to_vec(&(&cmd.project_id, &cmd.request_id))?);
                        let lead = format!("lead:{id}");
                        let profiles = &snap.state.profiles;
                        let native = profiles
                            .detail(&body.profile_id, body.profile_version)
                            .map_err(decision)?
                            .runtime
                            != "planning";
                        if !native && body.budget.is_some() {
                            return Err(Error::Rejected("Budget requires a native mission."));
                        }
                        let mut mission =
                            Mission::new(id, body.objective, lead, if native { 2 } else { 1 })
                                .map_err(decision)?;
                        tx.begin(mission.id())?;
                        if native {
                            crate::orchestration::eligible(
                                profiles,
                                &body.profile_id,
                                body.profile_version,
                                &self.runtime,
                                &self.data,
                            )
                            .map_err(Error::Rejected)?;
                            let plan = crate::orchestration::start(
                                &mut mission,
                                profiles,
                                &body.profile_id,
                                body.profile_version,
                                Path::new(&self.path),
                                &self.data,
                            )
                            .map_err(Error::Rejected)?;
                            let execution = worker::Execution::begin(tx, &mission, plan)?
                                .with_limits(body.budget)?;
                            snap.state.executions.insert(mission.id().into(), execution);
                            snap.state.missions.push(mission);
                            appended_native = true;
                            wake = true;
                            return Ok(());
                        }
                        let manifest = profiles
                            .pin(&body.profile_id, body.profile_version)
                            .map_err(decision)?;
                        let plan = mission
                            .apply_as(Principal::Operator, 0, Action::Start { manifest })
                            .map_err(decision)?;
                        if mission.status() != Status::Planning || plan.len() != 1 {
                            return Err(Error::Invalid);
                        }
                        let item = &plan[0];
                        // The planning profile carries no launch grant. Never hand this
                        // queue to a native dispatcher, including after reconfiguration.
                        tx.enqueue(
                            mission.id(),
                            item.generation,
                            &item.id,
                            dreaming_store::PLANNING_PENDING,
                            &item.payload,
                        )?;
                        snap.state.missions.push(mission);
                    }
                    "profile.preflight" => {
                        preflight::record(
                            snap,
                            &self.id,
                            cmd.payload.clone(),
                            self.probe.as_ref(),
                            inspected,
                            &self.clients,
                        )?;
                    }
                    action if action.starts_with("profile.") => {
                        snap.state
                            .profiles
                            .apply(action, cmd.payload.clone())
                            .map_err(decision)?;
                        // Revoke affected profile pins on every chat atomically.
                        // Unrelated chats keep their own generation and identity.
                        let state = &mut snap.state;
                        state.checks.retain_current(&state.profiles);
                        interrupts = self.scheduler.revoked(state);
                        // A permanently revoked, never-claimed exclusive
                        // head may now be retired even with a live parallel
                        // job. Wake only after the archive commits below.
                        wake = action == "profile.archive";
                        state
                            .advisor
                            .narrow(OWNER, &self.id, &state.profiles, None)?;
                        for mission in &state.missions {
                            state.advisor.narrow(
                                OWNER,
                                &self.id,
                                &state.profiles,
                                Some(mission),
                            )?;
                        }
                    }
                    _ => return Err(Error::Rejected("unavailable action")),
                }
                Ok(())
            },
        )?;
        // Signal from the durable commit receipt, not from the request.
        // Duplicates and rolled-back commands must not wake other clients.
        if let dreaming_store::Replay::New(revision) = committed {
            for id in interrupts {
                self.scheduler.interrupt(&id);
            }
            if appended_native {
                // Only the fresh native Start above enqueued a new stream at
                // the tail. A request, duplicate or failed transaction cannot
                // certify this transition.
                self.scheduler.wake_append(revision);
            } else if wake {
                self.scheduler.wake();
            } else {
                // Preserve the original silent non-Start commit.
                self.scheduler.invalidate_denial();
            }
            self.revisions.send_replace(revision);
        }
        if cmd.action == "profile.archive" {
            self.refresh_archives()
        } else {
            self.view()
        }
    }
}

#[cfg(test)]
#[test]
fn budget_marker_reuses_positive_native_lead_eligibility_only() {
    let row = |role: &str, ready: bool, reason: &str, runtime: &str| ProfileRow {
        role: role.into(),
        eligibility: Some(Eligibility {
            can_start: ready,
            reason: reason.into(),
            runtime: runtime.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(!native_budget_supported(&[]));
    for profile in [
        row("Lead", true, "planning_only", "planning"),
        row("Lead", false, "native_ready", "codex"),
        row("Lead", true, "native_unbound", "codex"),
        row("Lead", true, "native_ready", "claude"),
        row("Engineer", true, "native_ready", "codex"),
        ProfileRow::default(),
    ] {
        assert!(!native_budget_supported(&[profile]));
    }
    assert!(native_budget_supported(&[
        row("Lead", true, "planning_only", "planning"),
        row("Lead", true, "native_ready", "codex"),
    ]));
}

#[cfg(test)]
mod review_tests;
