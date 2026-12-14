//! The SQLite claim is committed before handing an entire bounded SLP step
//! to the runtime. Never hold the service mutex during Git or provider I/O.
use super::*;
use crate::orchestration::{self, Outcome, Plan, UNCERTAIN};
use dreaming_store::{Mutation, Replay};
use dreaming_ui_contract::ExecutionRow;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tokio::{sync::mpsc, task::JoinHandle};

const KIND: &str = "native.slp.step.v1";
const REVOKED: &str = "A pinned profile was revoked. No further turns will run.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Execution {
    plan: Plan,
    receipt: Option<String>,
    error: Option<String>,
}

impl Execution {
    pub(super) fn begin(tx: &Mutation<'_>, mission: &Mission, plan: Plan) -> Result<Self, Error> {
        enqueue(tx, mission)?;
        Ok(Self {
            plan,
            receipt: None,
            error: None,
        })
    }
}

fn key(m: &Mission) -> String {
    format!("slp:{}:{}:{}", m.id(), m.generation(), m.revision())
}
fn enqueue(tx: &Mutation<'_>, m: &Mission) -> Result<(), Error> {
    tx.enqueue(m.id(), m.generation(), &key(m), KIND, &m.revision())
}

#[derive(Default)]
pub(super) struct Scheduler {
    sender: Option<mpsc::Sender<()>>,
    active: Option<(String, Arc<AtomicBool>)>,
}
impl Scheduler {
    #[cfg(feature = "desktop")]
    pub(super) fn idle(&self) -> bool {
        self.active.is_none()
    }
    pub(super) fn wake(&self) {
        if let Some(tx) = &self.sender {
            let _ = tx.try_send(());
        }
    }
    pub(super) fn interrupt(&self, id: &str) {
        if let Some((_, flag)) = self.active.as_ref().filter(|(stream, _)| stream == id) {
            flag.store(true, Ordering::Release);
        }
    }
    pub(super) fn revoked(&self, project: &Project) -> Option<String> {
        let (id, _) = self.active.as_ref()?;
        (!project.executions.get(id)?.plan.current(&project.profiles)).then(|| id.clone())
    }
}
impl Drop for Scheduler {
    fn drop(&mut self) {
        if let Some((_, flag)) = &self.active {
            flag.store(true, Ordering::Release);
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
}

impl Service {
    pub(super) fn execution_row(
        &self,
        project: &Project,
        m: &Mission,
    ) -> Result<Option<ExecutionRow>, Error> {
        let Some(exec) = project.executions.get(m.id()) else {
            return Ok(None);
        };
        let active = self
            .scheduler
            .active
            .as_ref()
            .is_some_and(|(id, _)| id == m.id());
        let abandoned = !active && !self.store.outstanding(m.id())?.is_empty();
        let phase = match m.status() {
            Status::Stopped => "stopped",
            Status::Completed => "completed",
            _ if abandoned => "recovery",
            Status::Stopping => "stopping",
            _ if exec.error.is_some() || !exec.plan.current(&project.profiles) => "blocked",
            _ => exec.plan.phase(),
        };
        Ok(Some(ExecutionRow {
            phase: phase.into(),
            approval: if phase == "awaiting_approval" {
                exec.plan.approval(m)
            } else {
                None
            },
            error: if abandoned {
                Some(UNCERTAIN.into())
            } else if phase == "blocked" && !exec.plan.current(&project.profiles) {
                Some(REVOKED.into())
            } else {
                exec.error.clone()
            },
            receipt: exec.receipt.clone(),
        }))
    }

    fn claim_step(&mut self, observe: orchestration::Observe) -> Result<Option<Running>, Error> {
        let Some((id, stream)) = self.store.next_queued(KIND)? else {
            return Ok(None);
        };
        let mut state = self.store.read::<Project>()?.state;
        let mission = state
            .missions
            .into_iter()
            .find(|m| m.id() == stream)
            .ok_or(Error::Invalid)?;
        let exec = state.executions.remove(&stream).ok_or(Error::Invalid)?;
        if key(&mission) != id || exec.error.is_some() || self.scheduler.active.is_some() {
            return Err(Error::Invalid);
        }
        let generation = mission.generation();
        let revision = mission.revision();
        let path = self.path.clone();
        let data = self.data.clone();
        let runtime = self.runtime.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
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
        self.scheduler.active = Some((stream.clone(), cancel));
        Ok(Some(Running {
            id,
            stream,
            generation,
            revision,
            task,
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
        self.scheduler.active = None;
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
                            if !next.done && exec.plan.approval(m).is_none() {
                                enqueue(tx, m)?;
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
        let queued = owner.store.next_queued(KIND)?.is_some();
        owner.scheduler.sender = Some(sender);
        if queued {
            owner.scheduler.wake();
        }
    }
    let weak = Arc::downgrade(service);
    tokio::spawn(async move {
        while wake.recv().await.is_some() {
            loop {
                let Some(owner) = weak.upgrade() else { return };
                let read = owner.clone();
                let observe = observe.clone();
                let attempt = tokio::task::spawn_blocking(move || {
                    read.lock().map_err(|_| Error::Invalid)?.claim_step(observe)
                })
                .await;
                let Ok(Ok(Some(job))) = attempt else {
                    if !matches!(attempt, Ok(Ok(None))) {
                        eprintln!("SLP dispatch unavailable. Inspect project storage.");
                    }
                    break;
                };
                let outcome = job.task.await.unwrap_or(Err(UNCERTAIN));
                let settled = tokio::task::spawn_blocking(move || {
                    owner.lock().map_err(|_| Error::Invalid)?.finish_step(
                        &job.id,
                        &job.stream,
                        job.generation,
                        job.revision,
                        outcome,
                    )
                })
                .await;
                if !matches!(settled, Ok(Ok(()))) {
                    eprintln!("SLP settlement failed. The handoff requires recovery.");
                    break;
                }
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests;
