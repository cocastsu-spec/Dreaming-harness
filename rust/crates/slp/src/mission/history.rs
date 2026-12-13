//! Read-only owner projection. Select the authorized task or mission first.
//! Never serialize the aggregate or provider context to render a review list.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Unresolved,
    Interrupted,
    RequestChanges,
    Pass,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLine<'a> {
    pub round: usize,
    pub attempt_id: &'a str,
    pub reviewer: &'a str,
    pub commit: &'a str,
    pub digest: &'a str,
    pub decision: ReviewDecision,
    /// Human-readable finding only. Treat as untrusted text, not markup or commands.
    pub finding: Option<&'a str>,
    pub reason: Option<Interruption>,
    pub receipt_digests: Vec<&'a str>,
    /// A reviewer PASS alone never constitutes acceptance.
    pub accepted: bool,
}

fn lines<'a>(reviews: &'a [Review], accepted: Option<&Artifact>) -> Vec<ReviewLine<'a>> {
    reviews
        .iter()
        .enumerate()
        .map(|(index, review)| {
            let mut line = ReviewLine {
                round: index + 1,
                attempt_id: &review.attempt_id,
                reviewer: &review.reviewer.actor,
                commit: &review.artifact.commit,
                digest: &review.artifact.digest,
                decision: ReviewDecision::Unresolved,
                finding: None,
                reason: None,
                receipt_digests: Vec::new(),
                accepted: false,
            };
            match (&review.decision, &review.interrupted) {
                (None, Some(pause)) => {
                    line.decision = ReviewDecision::Interrupted;
                    line.reason = Some(pause.reason);
                    line.receipt_digests.push(&pause.receipt_digest);
                }
                (Some(Verdict::RequestChanges { finding }), None) => {
                    line.decision = ReviewDecision::RequestChanges;
                    line.finding = Some(finding);
                }
                (Some(Verdict::Pass { evidence }), None) => {
                    line.decision = ReviewDecision::Pass;
                    line.receipt_digests = evidence.iter().map(|e| e.receipt.as_str()).collect();
                    line.accepted =
                        line.round == reviews.len() && accepted == Some(&review.artifact);
                }
                _ => {} // No decision or inconsistent records confer no acceptance.
            }
            line
        })
        .collect()
}

impl Task {
    /// Only this task's attempts in consumed-round order, including interruptions.
    pub fn review_history(&self) -> Vec<ReviewLine<'_>> {
        let accepted = self.artifact.as_ref().filter(|_| {
            self.status == TaskStatus::Accepted
                && self
                    .reviews
                    .last()
                    .is_some_and(|r| r.attempt_id == self.attempt_id)
        });
        lines(&self.reviews, accepted)
    }
}

impl Mission {
    /// Staging only: never expand a mission into child tasks or disclose their proofs.
    pub fn integration_history(&self) -> Vec<ReviewLine<'_>> {
        let Some(stage) = &self.staging else {
            return Vec::new();
        };
        let accepted = stage
            .artifact
            .as_ref()
            .filter(|_| self.status == Status::Completed);
        lines(&stage.reviews, accepted)
    }
}
