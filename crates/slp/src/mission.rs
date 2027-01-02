use crate::{digest, hex, require, sha256, text, Error, ManifestPin};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};

mod admission;
pub mod coordination_evidence;
mod history;
mod interruption;
pub mod turn_grant;
pub use admission::*;
pub use history::*;
pub use interruption::*;

pub const MAX_REVIEW_ROUNDS: u8 = 6;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    pub id: String,
    pub oracle: String,
    pub expected: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub id: String,
    pub objective: String,
    pub dependencies: Vec<String>,
    pub criteria: Vec<Criterion>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub commit: String,
    pub digest: String,
}
impl Artifact {
    fn valid(&self) -> bool {
        matches!(self.commit.len(), 40 | 64) && hex(&self.commit) && digest(&self.digest)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub criterion: String,
    pub artifact: Artifact,
    pub receipt: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "verdict", deny_unknown_fields)]
pub enum Verdict {
    Pass { evidence: Vec<Evidence> },
    RequestChanges { finding: String },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", deny_unknown_fields)]
pub enum Action {
    Start {
        manifest: ManifestPin,
    },
    Plan {
        tasks: Vec<TaskSpec>,
        integration: Vec<Criterion>,
    },
    Assign {
        task: String,
        engineer: String,
        worktree: String,
        manifest: ManifestPin,
    },
    Wait {
        task: String,
        attempt_id: String,
        reason: String,
    },
    Resume {
        task: String,
    },
    Submit {
        task: String,
        attempt_id: String,
        artifact: Artifact,
    },
    RequestReview {
        task: String,
        reviewer: String,
        checkout: String,
        manifest: ManifestPin,
        artifact: Artifact,
    },
    Review {
        task: String,
        attempt_id: String,
        artifact: Artifact,
        verdict: Verdict,
    },
    Revise {
        task: String,
    },
    Accept {
        task: String,
        artifact: Artifact,
    },
    Stage {
        writer: String,
        worktree: String,
        manifest: ManifestPin,
    },
    Staged {
        inputs: Map<String, Artifact>,
        artifact: Artifact,
    },
    RequestIntegrationReview {
        reviewer: String,
        checkout: String,
        manifest: ManifestPin,
        artifact: Artifact,
    },
    ReviewIntegration {
        artifact: Artifact,
        verdict: Verdict,
    },
    Complete {
        artifact: Artifact,
    },
    Stop,
    Quiesced {
        generation: u64,
        stopped_intents: Set<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Intent {
    pub id: String,
    pub generation: u64,
    pub kind: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    Planning,
    Running,
    Integrating,
    Completed,
    Stopping,
    Stopped,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Stopped,
    Pending,
    Running,
    Waiting,
    Handback,
    Reviewing,
    ReviewPaused,
    RevisionRequired,
    Reviewed,
    Blocked,
    Accepted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Binding {
    actor: String,
    worktree: String,
    manifest: ManifestPin,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Review {
    attempt_id: String,
    artifact: Artifact,
    reviewer: Binding,
    decision: Option<Verdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interrupted: Option<PausedReview>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub spec: TaskSpec,
    pub status: TaskStatus,
    pub assignment_id: String,
    pub attempt_id: String,
    assignment: Option<Binding>,
    pub wait_reason: Option<String>,
    pub pins: Map<String, Artifact>,
    pub artifact: Option<Artifact>,
    reviews: Vec<Review>,
}
impl Task {
    pub fn review_rounds(&self) -> usize {
        self.reviews.len()
    }
    pub fn engineer(&self) -> Option<&str> {
        self.assignment.as_ref().map(|x| x.actor.as_str())
    }
    pub fn worktree(&self) -> Option<&str> {
        self.assignment.as_ref().map(|x| x.worktree.as_str())
    }
    fn transition(&self, status: TaskStatus) -> Result<(), Error> {
        require(self.status == status, Error::Conflict)
    }
    /// A revision must still refer to this assignment's disputed handback.
    /// Recheck the immutable review after restart, not just the projected status.
    fn revision_subject(&self, lead: &str) -> Result<&Artifact, Error> {
        require(
            self.review_rounds() < MAX_REVIEW_ROUNDS as usize,
            Error::ReviewLimit,
        )?;
        self.transition(TaskStatus::RevisionRequired)?;
        let owner = self.assignment.as_ref().ok_or(Error::Stale)?;
        let handback = self.artifact.as_ref().ok_or(Error::Stale)?;
        let review = self.reviews.last().ok_or(Error::Stale)?;
        require(
            [
                &self.assignment_id,
                &self.attempt_id,
                &owner.actor,
                &owner.worktree,
                &review.reviewer.actor,
                &review.reviewer.worktree,
            ]
            .into_iter()
            .all(|id| text(id))
                && owner.actor != lead
                && owner.manifest.valid()
                && review.reviewer.manifest.valid()
                && handback.valid()
                && review.artifact == *handback
                && review.attempt_id == self.attempt_id
                && review.reviewer.actor != lead
                && review.reviewer.actor != owner.actor
                && review.reviewer.worktree != owner.worktree
                && review.interrupted.is_none()
                && matches!(&review.decision, Some(Verdict::RequestChanges { finding }) if text(finding)),
            Error::Stale,
        )?;
        Ok(handback)
    }
    fn matches(&self, artifact: &Artifact) -> Result<(), Error> {
        require(self.artifact.as_ref() == Some(artifact), Error::Stale)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stage {
    writer: Binding,
    inputs: Map<String, Artifact>,
    #[serde(default)]
    verified_inputs: InputChecks,
    artifact: Option<Artifact>,
    reviews: Vec<Review>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mission {
    id: String,
    objective: String,
    lead: String,
    concurrency: usize,
    revision: u64,
    generation: u64,
    status: Status,
    lead_manifest: Option<ManifestPin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_lead: Option<crate::Manifest>,
    tasks: Map<String, Task>,
    integration: Vec<Criterion>,
    staging: Option<Stage>,
    // A ledger of work still requiring a confirmed receipt. Waiting releases capacity,
    // not ownership or the obligation to reconcile on Stop.
    pending: Map<String, String>,
}
fn check_criteria(criteria: &[Criterion]) -> Result<(), Error> {
    let mut unique = Set::new();
    require(
        !criteria.is_empty()
            && criteria.iter().all(|c| {
                text(&c.id) && text(&c.oracle) && text(&c.expected) && unique.insert(&c.id)
            }),
        Error::Invalid,
    )
}
fn check_graph(tasks: &[TaskSpec]) -> Result<(), Error> {
    require(!tasks.is_empty(), Error::Invalid)?;
    let mut incoming = Map::new();
    let mut users = Map::<&str, Vec<&str>>::new();
    let mut ready = VecDeque::new();
    for t in tasks {
        require(text(&t.id) && text(&t.objective), Error::Invalid)?;
        check_criteria(&t.criteria)?;
        require(
            incoming
                .insert(t.id.as_str(), t.dependencies.len())
                .is_none(),
            Error::Duplicate,
        )?;
        let mut unique = Set::new();
        for d in &t.dependencies {
            require(unique.insert(d), Error::Duplicate)?;
            users.entry(d).or_default().push(&t.id);
        }
        if t.dependencies.is_empty() {
            ready.push_back(t.id.as_str());
        }
    }
    require(
        users.keys().all(|id| incoming.contains_key(id)),
        Error::Dependency,
    )?;
    let mut count = 0;
    while let Some(d) = ready.pop_front() {
        count += 1;
        for id in users.get(d).into_iter().flatten() {
            let n = incoming.get_mut(id).ok_or(Error::Dependency)?;
            *n -= 1;
            if *n == 0 {
                ready.push_back(*id);
            }
        }
    }
    require(count == tasks.len(), Error::Cycle)
}
fn check_verdict(
    verdict: &Verdict,
    artifact: &Artifact,
    criteria: &[Criterion],
) -> Result<(), Error> {
    match verdict {
        Verdict::RequestChanges { finding } => require(text(finding), Error::Invalid),
        Verdict::Pass { evidence } => check_evidence(evidence, artifact, criteria),
    }
}
fn check_evidence(
    evidence: &[Evidence],
    artifact: &Artifact,
    criteria: &[Criterion],
) -> Result<(), Error> {
    require(evidence.len() == criteria.len(), Error::MissingReceipt)?;
    let mut seen = Set::new();
    for obs in evidence {
        require(
            obs.artifact == *artifact
                && seen.insert(&obs.criterion)
                && criteria.iter().any(|c| c.id == obs.criterion)
                && digest(&obs.receipt),
            Error::Stale,
        )?;
    }
    Ok(())
}

impl Mission {
    pub fn new(
        id: String,
        objective: String,
        lead: String,
        concurrency: usize,
    ) -> Result<Self, Error> {
        require(
            text(&id) && text(&objective) && text(&lead) && concurrency > 0,
            Error::Invalid,
        )?;
        Ok(Self {
            id,
            objective,
            lead,
            concurrency,
            revision: 0,
            generation: 1,
            status: Status::Draft,
            lead_manifest: None,
            native_lead: None,
            tasks: Map::new(),
            integration: vec![],
            staging: None,
            pending: Map::new(),
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn objective(&self) -> &str {
        &self.objective
    }
    pub fn lead(&self) -> &str {
        &self.lead
    }
    pub(crate) fn lead_pin(&self) -> Option<&ManifestPin> {
        self.lead_manifest.as_ref()
    }
    pub(crate) fn native_lead(&self) -> Option<&crate::Manifest> {
        self.native_lead.as_ref()
    }
    /// Retain the resolved native manifest separately from the planning-only pin.
    pub fn start_native(&mut self, lead: crate::Manifest) -> Result<Vec<Intent>, Error> {
        require(lead.snapshot().role == crate::Role::Lead, Error::Denied)?;
        let result = self.apply_as(
            Principal::Operator,
            0,
            Action::Start {
                manifest: lead.pin().clone(),
            },
        )?;
        self.native_lead = Some(lead);
        Ok(result)
    }
    pub fn tasks(&self) -> &Map<String, Task> {
        &self.tasks
    }
    pub fn pending(&self) -> &Map<String, String> {
        &self.pending
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.get(id)
    }
    pub fn integration_criteria(&self) -> &[Criterion] {
        &self.integration
    }
    pub fn staged_artifact(&self) -> Option<&Artifact> {
        self.staging.as_ref()?.artifact.as_ref()
    }
    pub fn integration_rounds(&self) -> usize {
        self.staging.as_ref().map_or(0, |stage| stage.reviews.len())
    }
    pub fn integration_blocked(&self) -> bool {
        self.status == Status::Integrating
            && self.integration_rounds() >= MAX_REVIEW_ROUNDS as usize
            && self
                .staging
                .as_ref()
                .and_then(|stage| stage.reviews.last())
                .is_some_and(|review| {
                    review.interrupted.is_some()
                        || matches!(review.decision, Some(Verdict::RequestChanges { .. }))
                })
    }
    /// Advance the CAS token when an existing, unconsumed role turn is
    /// suspended for a broker decision. This never authorizes a role action.
    pub fn permission_checkpoint(
        &mut self,
        generation: u64,
        intents: &Set<String>,
    ) -> Result<(), Error> {
        require(
            self.generation == generation
                && self.native_lead.is_some()
                && matches!(self.status, Status::Running | Status::Integrating)
                && !intents.is_empty()
                && self.pending.values().cloned().collect::<Set<_>>() == *intents,
            Error::Stale,
        )?;
        self.revision = self.revision.checked_add(1).ok_or(Error::Conflict)?;
        Ok(())
    }

    pub fn active(&self) -> usize {
        self.tasks
            .values()
            .filter(|t| matches!(t.status, TaskStatus::Running | TaskStatus::Reviewing))
            .count()
            + usize::from(self.staging.is_some() && self.pending.contains_key(""))
    }
    /// Pure reducer for trusted, prevalidated domain actions. The public runtime
    /// must call apply_as for operator commands and provider callbacks.
    pub fn apply(
        &mut self,
        actor: &str,
        expected_revision: u64,
        action: Action,
    ) -> Result<Vec<Intent>, Error> {
        require(self.revision == expected_revision, Error::Conflict)?;
        require(text(actor), Error::Denied)?;
        let mut next = self.clone();
        next.revision = next.revision.checked_add(1).ok_or(Error::Conflict)?;
        let result = next.decide(actor, action)?;
        *self = next;
        Ok(result.into_iter().collect())
    }
    fn key(&self, kind: &str) -> String {
        sha256(
            &serde_json::to_vec(&(&self.id, self.generation, self.revision, kind))
                .expect("primitives"),
        )
    }
    fn intent(&mut self, scope: &str, kind: &str, mut payload: Value) -> Intent {
        let id = self.key(kind);
        self.pending.insert(scope.to_string(), id.clone());
        payload["mission_id"] = json!(self.id);
        payload["generation"] = json!(self.generation);
        Intent {
            id,
            generation: self.generation,
            kind: kind.into(),
            payload,
        }
    }
    fn require_lead(&self, actor: &str) -> Result<(), Error> {
        require(self.lead == actor, Error::Denied)
    }
    fn slot(&self) -> Result<(), Error> {
        require(self.active() < self.concurrency, Error::Capacity)
    }
    fn expected(&self, status: Status) -> Result<(), Error> {
        require(self.status == status, Error::Conflict)
    }
    fn current(&self, task: &str) -> Result<&Task, Error> {
        self.expected(Status::Running)?;
        let t = self.tasks.get(task).ok_or(Error::Invalid)?;
        for (id, a) in &t.pins {
            let parent = self.tasks.get(id).ok_or(Error::Dependency)?;
            require(
                parent.status == TaskStatus::Accepted && parent.artifact.as_ref() == Some(a),
                Error::Stale,
            )?;
        }
        Ok(t)
    }
    fn accepted_inputs(&self) -> Result<Map<String, Artifact>, Error> {
        self.tasks
            .iter()
            .map(|(id, t)| {
                require(t.status == TaskStatus::Accepted, Error::Outstanding)?;
                Ok((id.clone(), t.artifact.clone().ok_or(Error::MissingReceipt)?))
            })
            .collect()
    }
    fn bind(
        &self,
        actor: String,
        worktree: String,
        manifest: ManifestPin,
    ) -> Result<Binding, Error> {
        require(
            text(&actor) && text(&worktree) && manifest.valid(),
            Error::Invalid,
        )?;
        require(actor != self.lead, Error::Denied)?;
        require(
            !self.tasks.values().any(|t| {
                t.worktree() == Some(&worktree)
                    || (t.engineer() == Some(&actor) && t.status != TaskStatus::Accepted)
                    || (t.status == TaskStatus::Reviewing
                        && t.reviews.last().is_some_and(|r| {
                            r.reviewer.worktree == worktree || r.reviewer.actor == actor
                        }))
            }),
            Error::Conflict,
        )?;
        Ok(Binding {
            actor,
            worktree,
            manifest,
        })
    }
    fn engineer_intent(&mut self, task: &str, kind: &str) -> Result<Intent, Error> {
        let t = self.current(task)?;
        let b = t.assignment.as_ref().ok_or(Error::Invalid)?;
        let payload = json!({"task_id":task,"assignment_id":t.assignment_id,"attempt_id":t.attempt_id,
            "role":"engineer","actor":b.actor,"worktree":b.worktree,"manifest":b.manifest,
            "text":t.spec.objective,"criteria":t.spec.criteria,"dependencies":t.pins,
            "prior_review":t.reviews.last()});
        Ok(self.intent(task, kind, payload))
    }
    fn decide(&mut self, actor: &str, action: Action) -> Result<Option<Intent>, Error> {
        use Action::*;
        use TaskStatus as T;
        match action {
            Start { manifest } => {
                self.require_lead(actor)?;
                self.expected(Status::Draft)?;
                require(manifest.valid(), Error::Invalid)?;
                self.lead_manifest = Some(manifest.clone());
                self.status = Status::Planning;
                Ok(Some(self.intent(
                    "",
                    "lead.plan",
                    json!({"objective":self.objective,"lead":self.lead,"manifest":manifest}),
                )))
            }
            Plan { tasks, integration } => {
                self.require_lead(actor)?;
                self.expected(Status::Planning)?;
                check_graph(&tasks)?;
                check_criteria(&integration)?;
                for spec in tasks {
                    self.tasks.insert(
                        spec.id.clone(),
                        Task {
                            spec,
                            status: T::Pending,
                            assignment_id: String::new(),
                            attempt_id: String::new(),
                            assignment: None,
                            pins: Map::new(),
                            artifact: None,
                            wait_reason: None,
                            reviews: vec![],
                        },
                    );
                }
                self.pending.clear();
                self.integration = integration;
                self.status = Status::Running;
                Ok(None)
            }
            Assign {
                task,
                engineer,
                worktree,
                manifest,
            } => {
                self.require_lead(actor)?;
                self.slot()?;
                let t = self.current(&task)?;
                t.transition(T::Pending)?;
                let mut pins = Map::new();
                for d in &t.spec.dependencies {
                    let parent = self.current(d)?;
                    require(parent.status == T::Accepted, Error::Dependency)?;
                    pins.insert(d.clone(), parent.artifact.clone().ok_or(Error::Dependency)?);
                }
                let binding = self.bind(engineer, worktree, manifest)?;
                let attempt_id = self.key("attempt");
                let assignment_id = self.key("assignment");
                let t = self.tasks.get_mut(&task).ok_or(Error::Invalid)?;
                t.assignment = Some(binding);
                t.assignment_id = assignment_id;
                t.attempt_id = attempt_id;
                t.status = T::Running;
                t.pins = pins;
                self.engineer_intent(&task, "engineer.start").map(Some)
            }
            Wait {
                task,
                attempt_id,
                reason,
            } => {
                let t = self.current(&task)?;
                t.transition(T::Running)?;
                require(t.engineer() == Some(actor), Error::Denied)?;
                require(t.attempt_id == attempt_id, Error::Stale)?;
                require(text(&reason), Error::Invalid)?;
                let t = self.tasks.get_mut(&task).ok_or(Error::Invalid)?;
                t.status = T::Waiting;
                t.wait_reason = Some(reason);
                Ok(None)
            }
            Resume { task } => {
                self.require_lead(actor)?;
                self.slot()?;
                let t = self.current(&task)?;
                t.transition(T::Waiting)?;
                // Restore may preserve the assignment while losing a pin.
                // Never continue with a partial or unrelated dependency roster.
                require(
                    t.pins.len() == t.spec.dependencies.len()
                        && t.spec.dependencies.iter().all(|id| t.pins.contains_key(id))
                        && t.pins.keys().all(|id| t.spec.dependencies.contains(id)),
                    Error::Dependency,
                )?;
                let t = self.tasks.get_mut(&task).ok_or(Error::Invalid)?;
                t.status = T::Running;
                t.wait_reason = None;
                self.engineer_intent(&task, "engineer.continue").map(Some)
            }
            Submit {
                task,
                attempt_id,
                artifact,
            } => {
                let t = self.current(&task)?;
                t.transition(T::Running)?;
                require(t.engineer() == Some(actor), Error::Denied)?;
                require(t.attempt_id == attempt_id, Error::Stale)?;
                require(artifact.valid(), Error::Invalid)?;
                let t = self.tasks.get_mut(&task).ok_or(Error::Invalid)?;
                t.artifact = Some(artifact);
                t.status = T::Handback;
                self.pending.remove(&task);
                Ok(None)
            }
            RequestReview {
                task,
                reviewer,
                checkout,
                manifest,
                artifact,
            } => {
                self.require_lead(actor)?;
                self.slot()?;
                let t = self.current(&task)?;
                t.matches(&artifact)?;
                require(
                    t.review_rounds() < MAX_REVIEW_ROUNDS as usize,
                    Error::ReviewLimit,
                )?;
                require(
                    matches!(t.status, T::Handback | T::ReviewPaused),
                    Error::Conflict,
                )?;
                require(t.engineer() != Some(&reviewer), Error::Denied)?;
                let reviewer = self.bind(reviewer, checkout, manifest)?;
                let t = self.tasks.get_mut(&task).ok_or(Error::Invalid)?;
                let payload = json!({"task_id":task,"attempt_id":t.attempt_id,"assignment_id":t.assignment_id,
                    "candidate":artifact,"reviewer":reviewer,"criteria":t.spec.criteria,"dependencies":t.pins});
                t.reviews.push(crate::mission::Review {
                    artifact,
                    reviewer,
                    attempt_id: t.attempt_id.clone(),
                    decision: None,
                    interrupted: None,
                });
                t.wait_reason = None;
                t.status = T::Reviewing;
                Ok(Some(self.intent(&task, "review.start", payload)))
            }
            Review {
                task,
                attempt_id,
                artifact,
                verdict,
            } => {
                let t = self.current(&task)?;
                t.transition(T::Reviewing)?;
                t.matches(&artifact)?;
                let r = t.reviews.last().ok_or(Error::Stale)?;
                require(r.reviewer.actor == actor, Error::Denied)?;
                require(
                    r.attempt_id == attempt_id && r.artifact == artifact,
                    Error::Stale,
                )?;
                check_verdict(&verdict, &artifact, &t.spec.criteria)?;
                let t = self.tasks.get_mut(&task).ok_or(Error::Invalid)?;
                t.status = match verdict {
                    Verdict::Pass { .. } => T::Reviewed,
                    Verdict::RequestChanges { .. }
                        if t.review_rounds() >= MAX_REVIEW_ROUNDS as usize =>
                    {
                        T::Blocked
                    }
                    Verdict::RequestChanges { .. } => T::RevisionRequired,
                };
                t.reviews.last_mut().ok_or(Error::Stale)?.decision = Some(verdict);
                self.pending.remove(&task);
                Ok(None)
            }
            Revise { task } => {
                self.require_lead(actor)?;
                self.slot()?;
                self.current(&task)?.revision_subject(&self.lead)?;
                require(!self.pending.contains_key(&task), Error::Outstanding)?;
                let attempt_id = self.key("attempt");
                let t = self.tasks.get_mut(&task).ok_or(Error::Invalid)?;
                t.attempt_id = attempt_id;
                t.artifact = None;
                t.status = T::Running;
                self.engineer_intent(&task, "engineer.revise").map(Some)
            }
            Accept { task, artifact } => {
                self.require_lead(actor)?;
                let t = self.current(&task)?;
                t.transition(T::Reviewed)?;
                t.matches(&artifact)?;
                let r = t.reviews.last().ok_or(Error::MissingReceipt)?;
                require(
                    r.artifact == artifact
                        && r.attempt_id == t.attempt_id
                        && matches!(r.decision, Some(Verdict::Pass { .. })),
                    Error::Stale,
                )?;
                self.tasks.get_mut(&task).ok_or(Error::Invalid)?.status = T::Accepted;
                Ok(None)
            }
            Stage {
                writer,
                worktree,
                manifest,
            } => {
                self.require_lead(actor)?;
                self.expected(Status::Running)?;
                let writer = self.bind(writer, worktree, manifest)?;
                let inputs = self.accepted_inputs()?;
                let payload = json!({"writer":writer,"inputs":inputs,"criteria":self.integration});
                self.staging = Some(crate::mission::Stage {
                    writer,
                    inputs,
                    verified_inputs: Map::new(),
                    artifact: None,
                    reviews: vec![],
                });
                self.status = Status::Integrating;
                Ok(Some(self.intent("", "integration.stage", payload)))
            }
            Staged { inputs, artifact } => {
                self.expected(Status::Integrating)?;
                require(!self.integration_blocked(), Error::ReviewLimit)?;
                require(self.pending.contains_key(""), Error::Stale)?;
                let s = self.staging.as_mut().ok_or(Error::Invalid)?;
                require(s.writer.actor == actor, Error::Denied)?;
                require(
                    s.inputs == inputs
                        && s.artifact.is_none()
                        && !s.reviews.iter().any(|r| r.artifact == artifact),
                    Error::Stale,
                )?;
                require(artifact.valid(), Error::Invalid)?;
                s.artifact = Some(artifact);
                self.pending.clear();
                Ok(None)
            }
            RequestIntegrationReview {
                reviewer,
                checkout,
                manifest,
                artifact,
            } => {
                self.require_lead(actor)?;
                self.expected(Status::Integrating)?;
                require(
                    !self.tasks.values().any(|t| t.engineer() == Some(&reviewer)),
                    Error::Denied,
                )?;
                let reviewer = self.bind(reviewer, checkout, manifest)?;
                let attempt_id = self.key("staging-attempt");
                let s = self.staging.as_mut().ok_or(Error::Invalid)?;
                require(
                    s.writer.actor != reviewer.actor && s.writer.worktree != reviewer.worktree,
                    Error::Denied,
                )?;
                require(
                    s.artifact.as_ref() == Some(&artifact)
                        && s.reviews.last().is_none_or(|r| {
                            r.interrupted.is_some()
                                || matches!(r.decision, Some(Verdict::RequestChanges { .. }))
                        }),
                    Error::Conflict,
                )?;
                require(
                    s.reviews.len() < MAX_REVIEW_ROUNDS as usize,
                    Error::ReviewLimit,
                )?;
                let payload = json!({"reviewer":reviewer,"candidate":artifact,"inputs":s.inputs,"criteria":self.integration});
                s.reviews.push(crate::mission::Review {
                    artifact,
                    reviewer,
                    attempt_id,
                    decision: None,
                    interrupted: None,
                });
                Ok(Some(self.intent("", "integration.review", payload)))
            }
            ReviewIntegration { artifact, verdict } => {
                self.expected(Status::Integrating)?;
                let s = self.staging.as_mut().ok_or(Error::Invalid)?;
                let r = s.reviews.last_mut().ok_or(Error::MissingReceipt)?;
                require(r.reviewer.actor == actor, Error::Denied)?;
                require(
                    r.decision.is_none()
                        && r.interrupted.is_none()
                        && r.artifact == artifact
                        && s.artifact.as_ref() == Some(&artifact),
                    Error::Stale,
                )?;
                check_verdict(&verdict, &artifact, &self.integration)?;
                let changes = matches!(verdict, Verdict::RequestChanges { .. });
                r.decision = Some(verdict);
                self.pending.clear();
                if changes {
                    s.artifact = None;
                    if s.reviews.len() < MAX_REVIEW_ROUNDS as usize {
                        let payload = json!({"writer":s.writer,"inputs":s.inputs,"criteria":self.integration,"prior_review":s.reviews.last()});
                        return Ok(Some(self.intent("", "integration.revise", payload)));
                    }
                }
                Ok(None)
            }
            Complete { artifact } => {
                self.require_lead(actor)?;
                self.expected(Status::Integrating)?;
                let s = self.staging.as_ref().ok_or(Error::Invalid)?;
                let r = s.reviews.last().ok_or(Error::MissingReceipt)?;
                require(
                    s.artifact.as_ref() == Some(&artifact)
                        && r.artifact == artifact
                        && matches!(r.decision, Some(Verdict::Pass { .. })),
                    Error::Stale,
                )?;
                self.status = Status::Completed;
                Ok(None)
            }
            Stop => {
                self.require_lead(actor)?;
                require(
                    matches!(
                        self.status,
                        Status::Planning | Status::Running | Status::Integrating
                    ),
                    Error::Conflict,
                )?;
                let old = self.generation;
                self.generation = old.checked_add(1).ok_or(Error::Conflict)?;
                self.status = Status::Stopping;
                let payload =
                    json!({"mission_id":self.id,"old_generation":old,"active":self.pending});
                Ok(Some(Intent {
                    id: self.key("stop"),
                    generation: self.generation,
                    kind: "mission.interrupt".to_string(),
                    payload,
                }))
            }
            Quiesced {
                generation,
                stopped_intents,
            } => {
                self.require_lead(actor)?;
                self.expected(Status::Stopping)?;
                require(generation == self.generation, Error::Stale)?;
                require(
                    self.pending.values().cloned().collect::<Set<_>>() == stopped_intents,
                    Error::Outstanding,
                )?;
                self.pending.clear();
                for t in self.tasks.values_mut() {
                    if matches!(
                        t.status,
                        TaskStatus::Running
                            | TaskStatus::Reviewing
                            | TaskStatus::Waiting
                            | TaskStatus::ReviewPaused
                    ) {
                        t.status = TaskStatus::Stopped;
                        t.wait_reason = None;
                    }
                }
                self.status = Status::Stopped;
                Ok(None)
            }
        }
    }
}
