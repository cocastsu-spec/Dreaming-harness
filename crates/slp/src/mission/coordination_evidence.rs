//! Delivery is not a decision, a diff is not a passing check, and an isolated
//! pass is not a merge result. This optional host-side audit does NOT grant
//! access, change review counts or replace Mission::apply_as.
//!
//! Only trusted adapters supply observations. Hold the owner/repository lease,
//! refresh the grant and requirement at every step, and discard this trace on
//! loss of custody. No mailbox payload, raw patch, or hidden test is exported.
//! The result describes an observed effect, not proof of model causality.
use super::{digest, require, sha256, text, Artifact, Error, Mission, Status, Task, TaskStatus};
use crate::checkout::Readback;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Transport {
    Delivered,
    Consumed,
    Replied,
}

/// Immutable, authenticated relay snapshot. A withdrawn/withheld grant is
/// represented by None, never by reusing an old snapshot. The requirement pin
/// covers the hidden test version and its policy, not just its display name.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Delivery {
    pub transport: Transport,
    pub mission: String,
    pub generation: u64,
    pub task: String,
    pub attempt: String,
    pub intent: String,
    pub sender: String,
    pub recipient: String,
    pub grant_epoch: u64,
    pub message_id: String,
    pub payload_digest: String,
    pub requirement_digest: String,
    pub receipt: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Decision {
    Adopt,
    Decline,
    Defer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Subject {
    Before,
    Handback,
    Merged,
}

pub struct Challenge<'a> {
    pub ticket: &'a str,
    pub subject: Subject,
    pub artifact: &'a Artifact,
    pub requirement_digest: &'a str,
}

/// Attested by the host oracle, not an agent's claim. A mismatch means the
/// test actually ran and failed. Timeouts and infrastructure errors are Err.
pub struct Observation {
    pub ticket: String,
    pub artifact: Artifact,
    pub receipt: String,
    pub matched: bool,
}

/// Team 07 bridge. Resolve actor from trusted runtime identity, rerun the
/// pinned assertion on the specified Git subject and authenticate each result
/// against the immutable evidence store, including its challenge ticket.
pub trait IndependentOracle {
    fn actor(&self) -> &str;
    fn check(&mut self, challenge: Challenge<'_>) -> Result<Observation, Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Outcome {
    AlreadySatisfied,
    NotImplemented,
    LostAtMerge,
    Verified,
}

#[derive(Debug, Serialize)]
pub struct Report<'a> {
    pub outcome: Outcome,
    pub candidate: &'a Artifact,
    pub checks: [String; 3],
    /// Fingerprint of the scope, inputs, decision and three ordered receipts.
    pub audit_digest: String,
}

/// No Deserialize: a provider cannot bootstrap an evidence trail with JSON.
pub struct Trace {
    delivery: Delivery,
    before: Artifact,
    base: String,
    before_tree: String,
    before_receipt: String,
    decision: Option<(Decision, String)>,
    handback: Option<(Artifact, String)>,
}

fn normalized(receipt: &str) -> &str {
    receipt.strip_prefix("sha256:").unwrap_or(receipt)
}

fn fingerprint(value: &impl Serialize) -> Result<String, Error> {
    Ok(sha256(
        &serde_json::to_vec(value).map_err(|_| Error::Invalid)?,
    ))
}

// Artifact.digest also binds the commit; a rebased no-op must NOT count as a
// content change. Use the tree from the broker's readback to distinguish it.
fn validate(snapshot: &Readback) -> Result<(), Error> {
    let m = &snapshot.manifest;
    require(
        snapshot.artifact.valid()
            && m.schema_version == 1
            && m.commit == snapshot.artifact.commit
            && m.patch_digest == sha256(snapshot.patch())
            && fingerprint(m)? == snapshot.artifact.digest
            && digest(&snapshot.receipt),
        Error::Stale,
    )
}

impl Delivery {
    fn task<'a>(&self, m: &'a Mission) -> Result<&'a Task, Error> {
        let t = m.task(&self.task).ok_or(Error::Stale)?;
        require(
            m.id() == self.mission
                && m.generation() == self.generation
                && t.attempt_id == self.attempt
                && t.engineer() == Some(&self.recipient),
            Error::Stale,
        )?;
        Ok(t)
    }

    fn running(&self, m: &Mission) -> Result<(), Error> {
        require(
            m.status() == Status::Running
                && self.task(m)?.status == TaskStatus::Running
                && m.pending().get(&self.task) == Some(&self.intent),
            Error::Stale,
        )
    }
}

impl Trace {
    /// Capture the state *before* delivering the requirement. Use the same
    /// repository base for the preimage, handback and merged readbacks.
    pub fn delivered(
        m: &Mission,
        live: Option<&Delivery>,
        before: &Readback,
    ) -> Result<Self, Error> {
        let d = live.ok_or(Error::Denied)?;
        d.running(m)?;
        require(
            d.grant_epoch > 0
                && text(&d.sender)
                && text(&d.message_id)
                && d.sender != d.recipient
                && digest(&d.payload_digest)
                && digest(&d.requirement_digest)
                && digest(&d.receipt),
            Error::Invalid,
        )?;
        validate(before)?;
        Ok(Self {
            delivery: d.clone(),
            before: before.artifact.clone(),
            base: before.manifest.base_commit.clone(),
            before_tree: before.manifest.tree.clone(),
            before_receipt: before.receipt.clone(),
            decision: None,
            handback: None,
        })
    }

    fn current<'a>(&self, m: &'a Mission, live: Option<&Delivery>) -> Result<&'a Task, Error> {
        require(live.ok_or(Error::Denied)? == &self.delivery, Error::Stale)?;
        self.delivery.task(m)
    }

    /// The decision receipt must identify an explicit choice referring to
    /// this message and intent in the authenticated host event stream.
    pub fn decide(
        &mut self,
        m: &Mission,
        live: Option<&Delivery>,
        actor: &str,
        choice: Decision,
        receipt: &str,
    ) -> Result<(), Error> {
        self.current(m, live)?;
        self.delivery.running(m)?;
        require(actor == self.delivery.recipient, Error::Denied)?;
        require(self.decision.is_none(), Error::Duplicate)?;
        require(
            digest(receipt) && normalized(receipt) != normalized(&self.delivery.receipt),
            Error::MissingReceipt,
        )?;
        self.decision = Some((choice, receipt.into()));
        Ok(())
    }

    /// Supply the adjacent owner snapshots bracketing an admitted Submit.
    /// Resume reuses the attempt ID but changes the pending intent, which
    /// the reducer removes on Submit. Check it against the preimage here.
    pub fn record_change(
        &mut self,
        before_submit: &Mission,
        m: &Mission,
        live: Option<&Delivery>,
        after: &Readback,
    ) -> Result<(), Error> {
        let t = self.current(m, live)?;
        require(
            matches!(self.decision, Some((Decision::Adopt, _))),
            Error::MissingReceipt,
        )?;
        require(self.handback.is_none(), Error::Duplicate)?;
        self.delivery.running(before_submit)?;
        require(
            before_submit.revision().checked_add(1) == Some(m.revision()),
            Error::Stale,
        )?;
        validate(after)?;
        require(
            m.status() == Status::Running
                && t.status == TaskStatus::Handback
                && t.artifact.as_ref() == Some(&after.artifact)
                && after.manifest.base_commit == self.base
                && after.manifest.tree != self.before_tree,
            Error::Stale,
        )?;
        self.handback = Some((after.artifact.clone(), after.receipt.clone()));
        Ok(())
    }

    /// Use Checkout::staging for merged (full accepted input/ancestry check).
    /// Never cache a positive verdict: each call checks all three subjects
    /// under a currently open independent integration review.
    pub fn verify<'a>(
        &self,
        m: &'a Mission,
        live: Option<&Delivery>,
        merged: &Readback,
        oracle: &mut impl IndependentOracle,
    ) -> Result<Report<'a>, Error> {
        let t = self.current(m, live)?;
        let (input, input_receipt) = self.handback.as_ref().ok_or(Error::MissingReceipt)?;
        let stage = m.staging.as_ref().ok_or(Error::MissingReceipt)?;
        let candidate = m.staged_artifact().ok_or(Error::MissingReceipt)?;
        let review = stage.reviews.last().ok_or(Error::MissingReceipt)?;
        validate(merged)?;
        require(
            m.status() == Status::Integrating
                && t.status == TaskStatus::Accepted
                && t.artifact.as_ref() == Some(input)
                && stage.inputs == m.accepted_inputs()?
                && !stage.inputs.values().any(|a| a.commit == candidate.commit)
                && merged.manifest.base_commit == self.base
                && &merged.artifact == candidate
                && m.pending().contains_key("")
                && &review.artifact == candidate
                && review.decision.is_none()
                && review.interrupted.is_none(),
            Error::Stale,
        )?;
        let actor = &review.reviewer.actor;
        require(
            oracle.actor() == actor
                && actor != m.lead()
                && actor != &stage.writer.actor
                && actor != &self.delivery.sender
                && !m
                    .tasks()
                    .values()
                    .any(|task| task.engineer() == Some(actor)),
            Error::Denied,
        )?;
        let scope = fingerprint(&(
            "slp:coordination-check:v1",
            &self.delivery,
            &self.decision,
            &self.before,
            (&self.before_receipt, input_receipt, &merged.receipt),
            &stage.inputs,
            candidate,
            m.revision(),
            &review.attempt_id,
            actor,
        ))?;
        let mut seen = std::collections::BTreeSet::from([
            normalized(&self.delivery.receipt).to_owned(),
            normalized(&self.before_receipt).to_owned(),
            normalized(input_receipt).to_owned(),
            normalized(&merged.receipt).to_owned(),
            normalized(&self.decision.as_ref().ok_or(Error::MissingReceipt)?.1).to_owned(),
        ]);
        // Set construction deduplicates. A repeated provenance observation
        // cannot stand for two different stages, even with different spelling.
        require(seen.len() == 5, Error::Duplicate)?;
        let mut check = |subject, artifact: &Artifact| {
            let ticket = fingerprint(&(&scope, subject, artifact))?;
            let observation = oracle.check(Challenge {
                ticket: &ticket,
                subject,
                artifact,
                requirement_digest: &self.delivery.requirement_digest,
            })?;
            require(
                oracle.actor() == actor
                    && observation.ticket == ticket
                    && &observation.artifact == artifact,
                Error::Stale,
            )?;
            require(digest(&observation.receipt), Error::MissingReceipt)?;
            require(
                seen.insert(normalized(&observation.receipt).to_owned()),
                Error::Duplicate,
            )?;
            Ok::<_, Error>((observation.matched, observation.receipt))
        };
        let (prior, a) = check(Subject::Before, &self.before)?;
        let (changed, b) = check(Subject::Handback, input)?;
        let (integrated, c) = check(Subject::Merged, candidate)?;
        let checks = [a, b, c];
        let outcome = match (prior, changed, integrated) {
            (true, _, _) => Outcome::AlreadySatisfied,
            (false, false, _) => Outcome::NotImplemented,
            (false, true, false) => Outcome::LostAtMerge,
            (false, true, true) => Outcome::Verified,
        };
        Ok(Report {
            outcome,
            candidate,
            audit_digest: fingerprint(&(&scope, &checks, outcome))?,
            checks,
        })
    }
}
