//! A provider turn ending without a verdict is not a rejection or a pass.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interruption {
    Quota,
    EndedWithoutVerdict,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PausedReview {
    pub intent_id: String,
    pub receipt_digest: String,
    pub reason: Interruption,
}

/// Supplied only by the reconciler after it has independently observed a
/// terminal turn, released slot and no remaining work. A quota warning, timeout,
/// readback failure or unverified callback is not such an observation.
pub struct TerminalReview<'a> {
    pub mission_id: &'a str,
    pub generation: u64,
    /// None selects the staging review, never a wildcard.
    pub task: Option<&'a str>,
    pub reviewer: &'a str,
    pub intent_id: &'a str,
    pub receipt_digest: &'a str,
    pub reason: Interruption,
}

impl Task {
    pub fn interrupted_review(&self) -> Option<&PausedReview> {
        self.reviews.last()?.interrupted.as_ref()
    }
}

impl Mission {
    pub fn interrupted_integration(&self) -> Option<&PausedReview> {
        self.staging.as_ref()?.reviews.last()?.interrupted.as_ref()
    }

    /// Atomically close the exact pending source. This method returns no intents:
    /// only an explicit Lead request can consume the next round.
    pub fn reconcile_review(
        &mut self,
        principal: Principal<'_>,
        revision: u64,
        end: TerminalReview<'_>,
    ) -> Result<(), Error> {
        require(matches!(principal, Principal::Reconciler), Error::Denied)?;
        require(self.revision == revision, Error::Conflict)?;
        let next_revision = self.revision.checked_add(1).ok_or(Error::Conflict)?;
        require(
            self.generation == end.generation && self.id == end.mission_id,
            Error::Stale,
        )?;
        require(
            digest(end.receipt_digest) && end.task.is_none_or(text),
            Error::Invalid,
        )?;
        let key = end.task.unwrap_or("");
        require(
            self.pending.get(key).is_some_and(|id| id == end.intent_id),
            Error::Stale,
        )?;
        fn normalized(d: &str) -> &str {
            d.strip_prefix("sha256:").unwrap_or(d)
        }
        let terminal_digest = normalized(end.receipt_digest);
        require(
            !self
                .tasks
                .values()
                .flat_map(|t| t.reviews.iter())
                .chain(self.staging.iter().flat_map(|stage| stage.reviews.iter()))
                .filter_map(|r| r.interrupted.as_ref())
                .any(|prior| normalized(&prior.receipt_digest) == terminal_digest),
            Error::Duplicate,
        )?;
        let close = |r: &mut Review| -> Result<(), Error> {
            require(r.reviewer.actor == end.reviewer, Error::Denied)?;
            require(
                r.decision.is_none() && r.interrupted.is_none(),
                Error::Stale,
            )?;
            r.interrupted = Some(PausedReview {
                intent_id: end.intent_id.to_owned(),
                receipt_digest: end.receipt_digest.to_owned(),
                reason: end.reason,
            });
            Ok(())
        };
        if let Some(task) = end.task {
            self.current(task)?.transition(TaskStatus::Reviewing)?;
            let t = self.tasks.get_mut(task).ok_or(Error::Stale)?;
            close(t.reviews.last_mut().ok_or(Error::Stale)?)?;
            t.wait_reason = Some(
                match end.reason {
                    Interruption::Quota => "review_quota",
                    Interruption::EndedWithoutVerdict => "review_ended_without_verdict",
                }
                .to_owned(),
            );
            t.status = if t.review_rounds() >= MAX_REVIEW_ROUNDS as usize {
                TaskStatus::Blocked
            } else {
                TaskStatus::ReviewPaused
            };
        } else {
            self.expected(Status::Integrating)?;
            let stage = self.staging.as_mut().ok_or(Error::Stale)?;
            require(stage.artifact.is_some(), Error::Stale)?;
            close(stage.reviews.last_mut().ok_or(Error::Stale)?)?;
        }
        self.pending.remove(key);
        self.revision = next_revision;
        Ok(())
    }
}
