//! The SQLite claim is committed before handing an entire bounded SLP step
//! to the runtime. Never hold the service mutex during Git or provider I/O.
use super::*;
use crate::orchestration::{self, Outcome, Plan, UNCERTAIN};
use dreaming_store::{Mutation, Replay};
use dreaming_ui_contract::{ExecutionRow, TaskReviewSetupTarget};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tokio::{
    sync::mpsc,
    task::{JoinHandle, JoinSet},
    time::Instant,
};

mod parallel;
mod recovery;
pub(super) use parallel::Limits;
use parallel::{Budget, EXPIRED, TIME};
pub use recovery::{StopEvidence, StopTarget};

const KIND: &str = "native.slp.step.v1";
const REVOKED: &str = "A pinned profile was revoked. No further turns will run.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Execution {
    plan: Plan,
    receipt: Option<String>,
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    budget: Option<Budget>,
}

impl Execution {
    pub(super) fn begin(tx: &Mutation<'_>, mission: &Mission, plan: Plan) -> Result<Self, Error> {
        enqueue(tx, mission)?;
        Ok(Self {
            plan,
            receipt: None,
            error: None,
            budget: None,
        })
    }
}

fn key(m: &Mission) -> String {
    format!("slp:{}:{}:{}", m.id(), m.generation(), m.revision())
}
fn enqueue(tx: &Mutation<'_>, m: &Mission) -> Result<(), Error> {
    tx.enqueue(m.id(), m.generation(), &key(m), KIND, &m.revision())
}

fn revoked_queued(
    m: &Mission,
    exec: &Execution,
    profiles: &ProfileService,
) -> Option<(dreaming_slp::ManifestPin, u64)> {
    if !matches!(
        m.status(),
        Status::Planning | Status::Running | Status::Integrating
    ) || exec.error.is_some()
    {
        return None;
    }
    exec.plan.archived_lead_pin(m, profiles)
}

fn expired_queued(m: &Mission, exec: &Execution, profiles: &ProfileService) -> bool {
    matches!(
        m.status(),
        Status::Planning | Status::Running | Status::Integrating
    ) && exec.error.is_none()
        && exec.elapsed_budget_exhausted()
        && exec.plan.current(profiles)
}

struct Active {
    cancel: Arc<AtomicBool>,
    parallel: bool,
}

const SLOTS: usize = 2;

// The channel is a capacity-one doorbell; only the owner under its Service
// mutex can merge/drain reasons. Force dominates any coalesced tail appends.
#[derive(Clone, Copy)]
enum Reason {
    Append { first: u64, last: u64 },
    Force,
}

// Proof of one *denial*, never a claim, retirement, permission or timer.
// Only the revisions of consecutive fresh tail inserts can advance it.
struct Denial {
    workspace: u64,
    effect: String,
    head: String,
    held: String,
    instance: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Scheduler {
    pending: Option<Reason>,
    denial: Option<Denial>,
    sender: Option<mpsc::Sender<()>>,
    active: std::collections::BTreeMap<String, Active>,
    #[cfg(test)]
    before_step: Option<Arc<dyn Fn() + Send + Sync>>,
    // Per-owner diagnostic taps. Neither is an admission or wake source.
    #[cfg(test)]
    claim_read: Option<Arc<dyn Fn(&str, usize, std::time::Duration) + Send + Sync>>,
    #[cfg(test)]
    pump_waiting: Option<Arc<dyn Fn() + Send + Sync>>,
    // Witness only a real blocked positive-budget head, never a fake claim.
    #[cfg(test)]
    blocked_head: Option<Arc<dyn Fn(&str, Instant) + Send + Sync>>,
}
impl Scheduler {
    pub(super) fn idle(&self) -> bool {
        self.active.is_empty()
    }
    fn is_active(&self, stream: &str) -> bool {
        self.active.contains_key(stream)
    }
    fn admits(&self, parallel: bool) -> bool {
        self.active.is_empty()
            || (parallel && self.active.len() < SLOTS && self.active.values().all(|a| a.parallel))
    }
    pub(super) fn invalidate_denial(&mut self) {
        self.denial = None;
        self.pending = Some(Reason::Force);
    }
    pub(super) fn wake(&mut self) {
        self.invalidate_denial();
        self.ring();
    }
    pub(super) fn wake_append(&mut self, revision: u64) {
        self.pending = Some(match self.pending {
            None => Reason::Append { first: revision, last: revision },
            Some(Reason::Append { first, last }) if last.checked_add(1) == Some(revision) =>
                Reason::Append { first, last: revision },
            _ => Reason::Force,
        });
        self.ring();
    }
    fn ring(&self) {
        if let Some(tx) = &self.sender {
            let _ = tx.try_send(());
        }
    }
    pub(super) fn interrupt(&self, id: &str) {
        if let Some(active) = self.active.get(id) {
            active.cancel.store(true, Ordering::Release);
        }
    }
    pub(super) fn revoked(&self, project: &Project) -> Vec<String> {
        self.active
            .keys()
            .filter(|id| {
                !project
                    .executions
                    .get(*id)
                    .is_some_and(|exec| exec.plan.current(&project.profiles))
            })
            .cloned()
            .collect()
    }
}
impl Drop for Scheduler {
    fn drop(&mut self) {
        for active in self.active.values() {
            active.cancel.store(true, Ordering::Release);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    id: String,
    allow: bool,
}

pub(super) fn approval(
    snap: &mut Snapshot<Project>,
    tx: &Mutation<'_>,
    project: &str,
    cmd: &Command,
) -> Result<bool, Error> {
    let body: Decision = serde_json::from_value(cmd.payload.clone())
        .map_err(|_| Error::Rejected("Invalid approval decision."))?;
    let state = &mut snap.state;
    let m = state
        .missions
        .iter_mut()
        .find(|m| Some(m.id()) == cmd.mission_id.as_deref())
        .ok_or(Error::Conflict)?;
    let exec = state.executions.get_mut(m.id()).ok_or(Error::Conflict)?;
    if Some(m.revision()) != cmd.expected_revision
        || Some(m.generation()) != cmd.generation
        || exec.error.is_some()
        || !exec.plan.current(&state.profiles)
        || !tx.quiet(m.id())?
    {
        return Err(Error::Conflict);
    }
    if body.allow {
        exec.deadline(m).map_err(Error::Rejected)?;
    }
    exec.plan
        .decide(m, &body.id, body.allow)
        .map_err(|_| Error::Conflict)?;
    if body.allow {
        enqueue(tx, m)?;
    } else {
        exec.error = Some("The owner declined this action. No further work will run.".into());
    }
    state
        .advisor
        .mission_changed(OWNER, project, &state.profiles, m);
    Ok(body.allow)
}

struct Running {
    id: String,
    stream: String,
    generation: u64,
    revision: u64,
    task: JoinHandle<Result<Outcome, &'static str>>,
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl Service {
    pub(super) fn execution_row(
        &self,
        project: &Project,
        m: &Mission,
        workspace_revision: u64,
    ) -> Result<Option<ExecutionRow>, Error> {
        let Some(exec) = project.executions.get(m.id()) else {
            return Ok(None);
        };
        let held = self.scheduler.active.get(m.id());
        let active = held.is_some();
        let expired = (exec.plan.phase() == "awaiting_approval")
            .then(|| exec.deadline(m).err())
            .flatten();
        let abandoned = !active && !self.store.outstanding(m.id())?.is_empty();
        // A scheduler-held slot survives until real settlement, including
        // cancellation. Read the same owner map and existing durable
        // abandonment witness; no additional Store query or queue inference.
        use dreaming_ui_contract::MissionLocalStepCustody as Custody;
        let custody = match held {
            Some(slot) if slot.cancel.load(Ordering::Acquire) => Custody::CancellationRequestedSlotHeld,
            Some(_) => Custody::SlotHeld,
            None if abandoned => Custody::UnconfirmedHandoff,
            None => Custody::NoLocalSlotHeld,
        };
        let phase = match m.status() {
            Status::Stopped => "stopped",
            Status::Completed => "completed",
            _ if abandoned => "recovery",
            Status::Stopping => "stopping",
            _ if exec.error.is_some()
                || expired.is_some()
                || !exec.plan.current(&project.profiles) =>
            {
                "blocked"
            }
            _ => exec.plan.phase(),
        };
        let approval = if phase == "awaiting_approval" {
            exec.plan.approval(m)
        } else {
            None
        };
        // A pending internal review.setup job is not a queued, claimed
        // or uncertain broker effect. Only the existing quiet gate in
        // this exact accepted Workspace may expose its optional subject.
        // An unavailable readback witness must not hide the old approval,
        // change the phase or become a new authority check on decisions.
        let task_review_setup_target = if approval.is_some() && !active && !abandoned
            && project.missions.iter().filter(|row| row.id() == m.id()).take(2).count() == 1
        {
            exec.plan.task_review_setup_proof(m, &project.profiles)
                .filter(|_| matches!(
                    self.store.quiet_at_revision(m.id(), m.generation(), workspace_revision),
                    Ok(true)
                ))
                .map(|proof| TaskReviewSetupTarget {
                    base_commit: proof.base_commit.into(),
                    candidate_commit: proof.candidate_commit.into(),
                    candidate_digest: proof.candidate_digest.into(),
                })
        } else {
            None
        };
        Ok(Some(ExecutionRow {
            phase: phase.into(),
            approval,
            error: if abandoned {
                Some(UNCERTAIN.into())
            } else if phase == "blocked" && !exec.plan.current(&project.profiles) {
                Some(REVOKED.into())
            } else {
                exec.error.clone().or_else(|| {
                    (phase == "blocked")
                        .then_some(expired)
                        .flatten()
                        .map(String::from)
                })
            },
            receipt: exec.receipt.clone(),
            task_review_setup_target,
            // Same exact owner-authorized native execution snapshot. This
            // reads its immutable policy; it never changes admission or time.
            mission_budget_readback: Some(exec.budget_readback()),
            mission_local_step_custody: Some(custody),
        }))
    }

    fn retire_expired_head(&mut self, id: &str, expected: &Mission) -> Result<(), Error> {
        let stream = expected.id();
        let generation = expected.generation();
        let revision = expected.revision();
        let committed = self.store.mutate(
            "slp-queue-expiry",
            id,
            &(stream, KIND, generation, revision),
            |snap: &mut Snapshot<Project>, tx| {
                let project = &mut snap.state;
                let m = project
                    .missions
                    .iter()
                    .find(|m| m.id() == stream)
                    .ok_or(Error::Conflict)?;
                let exec = project.executions.get_mut(stream).ok_or(Error::Conflict)?;
                if m.generation() != generation
                    || m.revision() != revision
                    || key(m) != id
                    || !expired_queued(m, exec, &project.profiles)
                {
                    return Err(Error::Conflict);
                }
                tx.retire_queued_head(stream, generation, id, KIND, &revision)?;
                exec.error = Some(EXPIRED.into());
                Ok(())
            },
        )?;
        if let Replay::New(revision) = committed {
            self.revisions.send_replace(revision);
            // One retirement per owner lock. The real pump consumes this
            // coalesced wake and examines the next head without a child exit.
            self.scheduler.wake();
        }
        Ok(())
    }

    fn retire_revoked_head(
        &mut self,
        id: &str,
        expected: &Mission,
        witness: &(dreaming_slp::ManifestPin, u64),
    ) -> Result<(), Error> {
        let stream = expected.id();
        let generation = expected.generation();
        let revision = expected.revision();
        if self.scheduler.is_active(stream) {
            return Err(Error::Conflict);
        }
        let committed = self.store.mutate(
            "slp-queue-revocation-v1",
            id,
            &(stream, KIND, generation, revision, witness),
            |snap: &mut Snapshot<Project>, tx| {
                let project = &mut snap.state;
                let m = project
                    .missions
                    .iter()
                    .find(|m| m.id() == stream)
                    .ok_or(Error::Conflict)?;
                let exec = project.executions.get_mut(stream).ok_or(Error::Conflict)?;
                if m.generation() != generation
                    || m.revision() != revision
                    || key(m) != id
                    || revoked_queued(m, exec, &project.profiles).as_ref() != Some(witness)
                {
                    return Err(Error::Conflict);
                }
                tx.retire_revoked_queued_head(stream, generation, id, KIND, &revision)?;
                // Preserve the pinned Mission and its prior receipts. This
                // queued step did not reach a worker or become a Stop receipt.
                exec.error = Some(REVOKED.into());
                Ok(())
            },
        )?;
        if let Replay::New(revision) = committed {
            self.revisions.send_replace(revision);
            // Re-read the exact next FIFO head; never skip or claim a
            // revoked row to make progress past an exclusive barrier.
            self.scheduler.wake();
        }
        Ok(())
    }

    #[cfg(test)]
    fn claim_step(&mut self, observe: orchestration::Observe) -> Result<Option<Running>, Error> {
        self.claim_step_with_wake(observe, &mut None, false)
    }

    fn claim_step_with_wake(
        &mut self,
        observe: orchestration::Observe,
        wake_at: &mut Option<Instant>,
        from_doorbell: bool,
    ) -> Result<Option<Running>, Error> {
        *wake_at = None;
        let reason = self.scheduler.pending.take();
        // Early return, lookup error, forced probe, or different identity all
        // discard the old certificate. Still consult the actual eligible head.
        let previous = self.scheduler.denial.take();
        let Some((id, stream)) = self.store.next_queued(KIND)? else {
            return Ok(None);
        };
        if let (true, Some(Reason::Append { first, last }), Some(mut memo)) =
            (from_doorbell, reason, previous)
        {
            if memo.workspace.checked_add(1) == Some(first)
                && memo.effect == id && memo.head == stream
                && self.scheduler.active.len() == 1
                && self.scheduler.active.get(&memo.held).is_some_and(|a| {
                    !a.parallel && Arc::ptr_eq(&a.cancel, &memo.instance)
                        && !a.cancel.load(Ordering::Acquire)
                })
                && self.store.project_notes_workspace_revision().ok() == Some(last)
            {
                memo.workspace = last;
                self.scheduler.denial = Some(memo);
                return Ok(None);
            }
        }
        #[cfg(test)]
        let read_started = self.scheduler.claim_read.as_ref().map(|_| std::time::Instant::now());
        let snapshot = self.store.read::<Project>()?;
        let workspace = snapshot.revision;
        let mut state = snapshot.state;
        #[cfg(test)]
        if let (Some(report), Some(t)) = (&self.scheduler.claim_read, read_started) {
            report(&stream, state.missions.len(), t.elapsed());
        }
        let mission = state
            .missions
            .into_iter()
            .find(|m| m.id() == stream)
            .ok_or(Error::Invalid)?;
        let exec = state.executions.remove(&stream).ok_or(Error::Invalid)?;
        if key(&mission) != id || exec.error.is_some() || self.scheduler.is_active(&stream) {
            return Err(Error::Invalid);
        }
        // An exactly archived immutable Mission Lead cannot be re-enabled.
        // Retire only this unclaimed head before checking exclusivity.
        // Unknown or inconsistent profile state remains on the old path.
        if let Some(witness) = revoked_queued(&mission, &exec, &state.profiles) {
            self.retire_revoked_head(&id, &mission, &witness)?;
            return Ok(None);
        }
        // A proven expired head is never handed off or charged a worker
        // slot, even when its legacy exclusivity would block admission.
        if expired_queued(&mission, &exec, &state.profiles) {
            self.retire_expired_head(&id, &mission)?;
            return Ok(None);
        }
        // The FIFO head is a barrier, not a row to skip. A legacy Mission
        // therefore still runs exclusively even beside opted-in Missions.
        let parallel = exec.parallel();
        if !self.scheduler.admits(parallel) {
            // Only certify the stable, unbudgeted singleton-exclusive case.
            // Unknown/finite budgets (including a failed clock read), revoked
            // policy, cancellation or ambiguous state retain full revalidation.
            if !parallel && exec.budget.is_none()
                && matches!(mission.status(), Status::Planning | Status::Running | Status::Integrating)
                && exec.plan.current(&state.profiles)
                && self.scheduler.active.len() == 1
                && id.len() <= 256 && stream.len() <= 256
            {
                if let Some((held, a)) = self.scheduler.active.first_key_value() {
                    if held.len() <= 256 && !a.parallel && !a.cancel.load(Ordering::Acquire)
                        && state.executions.get(held).is_some_and(|x| {
                            x.budget.is_none() && x.error.is_none() && x.plan.current(&state.profiles)
                        })
                    {
                        self.scheduler.denial = Some(Denial {
                            workspace, effect: id.clone(), head: stream.clone(),
                            held: held.clone(), instance: a.cancel.clone(),
                        });
                    }
                }
            }
            // There is room for one opted-in successor, but the exact
            // unclaimed exclusive FIFO head blocks it. A positive, known
            // elapsed allowance may wake the pump; it cannot retire a row.
            if !parallel
                && !self.scheduler.idle()
                && self.scheduler.admits(true)
                && matches!(mission.status(), Status::Planning | Status::Running | Status::Integrating)
                && exec.plan.current(&state.profiles)
            {
                *wake_at = exec.queued_expiry_wake_at();
                #[cfg(test)]
                if let (Some(at), Some(witness)) = (*wake_at, &self.scheduler.blocked_head) {
                    witness(&stream, at);
                }
                if wake_at.is_none() && expired_queued(&mission, &exec, &state.profiles) {
                    // Expiry can occur between the first check and deriving
                    // the wake. Re-prove it and use the same transactional CAS.
                    self.retire_expired_head(&id, &mission)?;
                }
            }
            return Ok(None);
        }
        let admission = exec.deadline(&mission);
        // The launch's deadline read may detect expiry just after the FIFO
        // check. TIME also covers clock failures, so independently verify
        // elapsed time before treating this effect as retired.
        if matches!(admission, Err(TIME)) && expired_queued(&mission, &exec, &state.profiles) {
            self.retire_expired_head(&id, &mission)?;
            return Ok(None);
        }
        let generation = mission.generation();
        let revision = mission.revision();
        let path = self.path.clone();
        let data = self.data.clone();
        let runtime = self.runtime.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        #[cfg(test)]
        let before_step = self.scheduler.before_step.clone();
        let task = self.store.dispatch(&id, |claim| {
            // Spawn under the same owner lock as dispatch and Stop. Blocking
            // checkout inspection does not occupy the HTTP runtime threads.
            tokio::task::spawn_blocking(move || {
                if claim.stream != mission.id()
                    || claim.kind != KIND
                    || claim.generation != generation
                    || claim.payload.as_u64() != Some(revision)
                {
                    return Err(UNCERTAIN);
                }
                if !exec.plan.current(&state.profiles) {
                    return Err(REVOKED);
                }
                #[cfg(test)]
                if let Some(wait) = before_step {
                    wait();
                }
                if admission?.is_some_and(|limit| Instant::now() >= limit) {
                    return Err(TIME);
                }
                tokio::runtime::Handle::current().block_on(orchestration::step(
                    mission,
                    exec.plan,
                    state.profiles,
                    Path::new(&path),
                    &data,
                    flag,
                    runtime,
                    observe,
                ))
            })
        })?;
        self.scheduler.active.insert(
            stream.clone(),
            Active {
                cancel: cancel.clone(),
                parallel,
            },
        );
        Ok(Some(Running {
            id,
            stream,
            generation,
            revision,
            task,
            cancel,
            deadline: admission.ok().flatten(),
        }))
    }

    fn finish_step(
        &mut self,
        id: &str,
        stream: &str,
        generation: u64,
        revision: u64,
        result: Result<Outcome, &'static str>,
    ) -> Result<(), Error> {
        self.scheduler.invalidate_denial();
        self.scheduler.active.remove(stream);
        let receipt = match &result {
            Ok(outcome) => outcome.receipt.clone(),
            Err(why) => sha256(why.as_bytes()),
        };
        let committed = self.store.mutate(
            "slp-worker",
            id,
            &(stream, generation, revision, &receipt),
            |snap: &mut Snapshot<Project>, tx| {
                let project = &mut snap.state;
                let m = project
                    .missions
                    .iter_mut()
                    .find(|m| m.id() == stream)
                    .ok_or(Error::Invalid)?;
                let exec = project.executions.get_mut(stream).ok_or(Error::Invalid)?;
                if matches!(result, Err(UNCERTAIN)) {
                    // No process/transport proof. Keep the claim outstanding even
                    // across Stop and restart, and never blindly retry the turn.
                    exec.error = Some(UNCERTAIN.into());
                } else if !tx.settle(stream, id, generation, &receipt)? {
                    if m.status() == Status::Stopping && tx.quiet(stream)? {
                        let action = Action::Quiesced {
                            generation: m.generation(),
                            stopped_intents: m.pending().values().cloned().collect(),
                        };
                        m.apply_as(Principal::Reconciler, m.revision(), action)
                            .map_err(decision)?;
                    }
                } else if m.generation() != generation || m.revision() != revision || key(m) != id {
                    return Err(Error::Conflict);
                } else if !exec.plan.current(&project.profiles) {
                    exec.error = Some(REVOKED.into());
                } else {
                    match result {
                        Err(why) => exec.error = Some(why.into()),
                        Ok(next) => {
                            if next.mission.id() != stream
                                || next.mission.generation() != generation
                                || next.mission.revision() <= revision
                                || !next.plan.current(&project.profiles)
                            {
                                return Err(Error::Invalid);
                            }
                            *m = next.mission;
                            exec.plan = next.plan;
                            exec.receipt = Some(receipt.clone());
                            if !next.done {
                                if let Err(reason) = exec.deadline(m) {
                                    exec.error = Some(reason.into());
                                } else if exec.plan.approval(m).is_none() {
                                    enqueue(tx, m)?;
                                }
                            }
                        }
                    }
                }
                project
                    .advisor
                    .mission_changed(OWNER, &self.id, &project.profiles, m);
                Ok(())
            },
        )?;
        if let Replay::New(revision) = committed {
            self.revisions.send_replace(revision);
        }
        Ok(())
    }
}

/// One queue owner per project. An execution step itself can join two
/// independent role turns. Idle workers do not retain the SQLite owner.
pub(crate) fn attach(
    service: &Arc<Mutex<Service>>,
    observe: orchestration::Observe,
) -> Result<(), Error> {
    #[cfg(test)]
    let waiting;
    let (sender, mut wake) = mpsc::channel(1);
    {
        let mut owner = service.lock().map_err(|_| Error::Invalid)?;
        if owner
            .scheduler
            .sender
            .as_ref()
            .is_some_and(|tx| !tx.is_closed())
        {
            return Ok(());
        }
        #[cfg(test)]
        { waiting = owner.scheduler.pump_waiting.clone(); }
        let queued = owner.store.next_queued(KIND)?.is_some();
        owner.scheduler.invalidate_denial();
        owner.scheduler.sender = Some(sender);
        if queued {
            owner.scheduler.wake();
        }
    }
    let weak = Arc::downgrade(service);
    tokio::spawn(async move {
        let mut jobs = JoinSet::new();
        let mut wake_at = None;
        loop {
            let mut from_doorbell = tokio::select! {
                event = wake.recv() => if event.is_none() { return; } else { true },
                done = jobs.join_next(), if !jobs.is_empty() => {
                    if !matches!(done, Some(Ok(Ok(())))) {
                        eprintln!("SLP settlement failed. The handoff requires recovery.");
                    }
                    false
                },
                // Exactly one optional monotonic wake. No retained owner or
                // per-row timer task. On any event re-read the real FIFO head.
                _ = async {
                    if let Some(at) = wake_at {
                        tokio::time::sleep_until(at).await;
                    }
                }, if wake_at.is_some() => false,
            };
            wake_at = None;
            while jobs.len() < SLOTS {
                let Some(owner) = weak.upgrade() else { return };
                let read = owner.clone();
                let observe = observe.clone();
                let attempt = tokio::task::spawn_blocking(move || {
                    let mut next_wake = None;
                    let job = read.lock().map_err(|_| Error::Invalid)?
                        .claim_step_with_wake(observe, &mut next_wake, from_doorbell)?;
                    Ok::<_, Error>((job, next_wake))
                })
                .await;
                from_doorbell = false;
                match attempt {
                    Ok(Ok((Some(job), _))) => { jobs.spawn(job.settle(owner)); }
                    Ok(Ok((None, next_wake))) => {
                        wake_at = next_wake;
                        #[cfg(test)]
                        if let Some(report) = &waiting { report(); }
                        break;
                    }
                    _ => {
                        eprintln!("SLP dispatch unavailable. Inspect project storage.");
                        break;
                    }
                }
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests;
