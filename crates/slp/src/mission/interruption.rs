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
            let current = self.current(task)?;
            current.transition(TaskStatus::Reviewing)?;
            // The pending intent is not by itself proof that a restored
            // review still names the task's current attempt and candidate.
            // Refuse a contradictory record before closing the source.
            let review = current.reviews.last().ok_or(Error::Stale)?;
            require(
                review.attempt_id == current.attempt_id
                    && current.artifact.as_ref().is_some_and(|artifact| {
                        artifact.valid() && &review.artifact == artifact
                    }),
                Error::Stale,
            )?;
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
            let stage = self.staging.as_ref().ok_or(Error::Stale)?;
            let review = stage.reviews.last().ok_or(Error::Stale)?;
            // Staging has no task-attempt field. Its exact current artifact is
            // the candidate witness used by verdict reconciliation.
            require(
                stage.artifact.as_ref().is_some_and(|artifact| {
                    artifact.valid() && &review.artifact == artifact
                }),
                Error::Stale,
            )?;
            let stage = self.staging.as_mut().ok_or(Error::Stale)?;
            close(stage.reviews.last_mut().ok_or(Error::Stale)?)?;
        }
        self.pending.remove(key);
        self.revision = next_revision;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAD: &str = "lead";
    const ENGINEER: &str = "engineer";
    const REVIEWER: &str = "reviewer";

    fn pin() -> ManifestPin {
        ManifestPin {
            profile_id: "fixture".into(),
            profile_version: 1,
            manifest_digest: sha256(b"profile"),
        }
    }

    fn criterion() -> Criterion {
        Criterion {
            id: "check".into(),
            oracle: "fixture-check".into(),
            expected: "ok".into(),
        }
    }

    fn apply(m: &mut Mission, actor: &str, action: Action) -> Vec<Intent> {
        m.apply(actor, m.revision(), action).unwrap()
    }

    fn request(candidate: &Artifact) -> Action {
        Action::RequestReview {
            task: "x".into(),
            reviewer: REVIEWER.into(),
            checkout: "review-tree".into(),
            manifest: pin(),
            artifact: candidate.clone(),
        }
    }

    // Construct the exact pending state through normal trusted reducer
    // transitions, then round-trip it through the actual serde representation.
    fn reviewing() -> (Mission, Intent, Artifact) {
        let mut m = Mission::new("mission".into(), "objective".into(), LEAD.into(), 1).unwrap();
        apply(&mut m, LEAD, Action::Start { manifest: pin() });
        apply(&mut m, LEAD, Action::Plan {
            tasks: vec![TaskSpec {
                id: "x".into(),
                objective: "task objective".into(),
                dependencies: vec![],
                criteria: vec![criterion()],
            }],
            integration: vec![criterion()],
        });
        apply(&mut m, LEAD, Action::Assign {
            task: "x".into(),
            engineer: ENGINEER.into(),
            worktree: "engineer-tree".into(),
            manifest: pin(),
        });
        let attempt_id = m.task("x").unwrap().attempt_id.clone();
        let candidate = Artifact {
            commit: "1".repeat(40),
            digest: sha256(b"candidate"),
        };
        apply(&mut m, ENGINEER, Action::Submit {
            task: "x".into(), attempt_id, artifact: candidate.clone(),
        });
        let review = apply(&mut m, LEAD, request(&candidate)).pop().unwrap();
        assert_eq!(m.task("x").unwrap().status, TaskStatus::Reviewing);
        assert_eq!(m.task("x").unwrap().review_rounds(), 1);
        assert_eq!(m.pending().get("x"), Some(&review.id));
        (m, review, candidate)
    }

    fn ended<'a>(intent: &'a str, receipt: &'a str) -> TerminalReview<'a> {
        TerminalReview {
            mission_id: "mission",
            generation: 1,
            task: Some("x"),
            reviewer: REVIEWER,
            intent_id: intent,
            receipt_digest: receipt,
            reason: Interruption::Quota,
        }
    }

    #[test]
    fn restored_task_review_candidate_or_attempt_mismatch_cannot_close_pending() {
        let (m, intent, _) = reviewing();
        let original = serde_json::to_value(&m).unwrap();
        let receipt = sha256(b"quota");
        for case in ["attempt", "digest", "commit", "missing", "invalid_matching"] {
            let mut damaged = original.clone();
            let task = &mut damaged["tasks"]["x"];
            match case {
                "attempt" => task["reviews"][0]["attempt_id"] =
                    serde_json::json!(sha256(b"stale attempt")),
                "digest" => task["reviews"][0]["artifact"]["digest"] =
                    serde_json::json!(sha256(b"same commit wrong digest")),
                "commit" => task["reviews"][0]["artifact"]["commit"] =
                    serde_json::json!("2".repeat(40)),
                "missing" => task["artifact"] = Value::Null,
                "invalid_matching" => {
                    task["artifact"]["commit"] = serde_json::json!("invalid");
                    let invalid = task["artifact"].clone();
                    task["reviews"][0]["artifact"] = invalid;
                }
                _ => unreachable!(),
            }
            let mut restored: Mission = serde_json::from_value(damaged).unwrap();
            let before = serde_json::to_vec(&restored).unwrap();
            let revision = restored.revision();
            assert_eq!(
                restored.reconcile_review(
                    Principal::Reconciler, revision, ended(&intent.id, &receipt),
                ),
                Err(Error::Stale),
                "{case}"
            );
            assert_eq!(serde_json::to_vec(&restored).unwrap(), before, "{case}");
            assert_eq!(restored.revision(), revision);
            assert_eq!(restored.pending().get("x"), Some(&intent.id));
            assert_eq!(restored.active(), 1);
            let task = restored.task("x").unwrap();
            assert_eq!(task.status, TaskStatus::Reviewing);
            assert_eq!(task.review_rounds(), 1);
            assert!(task.interrupted_review().is_none());
        }
    }

    #[test]
    fn exact_restored_task_review_closes_once_and_explicit_rereview_keeps_attempt() {
        let (m, intent, artifact) = reviewing();
        let raw = serde_json::to_vec(&m).unwrap();
        let mut restored: Mission = serde_json::from_slice(&raw).unwrap();
        assert_eq!(serde_json::to_vec(&restored).unwrap(), raw);
        let original = restored.task("x").unwrap();
        let attempt = original.attempt_id.clone();
        let assignment = original.assignment_id.clone();
        let revision = restored.revision();
        let receipt = sha256(b"quota");
        restored.reconcile_review(
            Principal::Reconciler, revision, ended(&intent.id, &receipt),
        ).unwrap();
        let task = restored.task("x").unwrap();
        assert_eq!(task.status, TaskStatus::ReviewPaused);
        assert_eq!(task.attempt_id, attempt);
        assert_eq!(task.assignment_id, assignment);
        assert_eq!(task.artifact.as_ref(), Some(&artifact));
        assert_eq!(task.review_rounds(), 1);
        assert_eq!(task.interrupted_review().unwrap().receipt_digest, receipt);
        assert_eq!(restored.revision(), revision + 1);
        assert_eq!(restored.active(), 0);
        assert!(restored.pending().is_empty());

        let closed = serde_json::to_vec(&restored).unwrap();
        assert_eq!(
            restored.reconcile_review(
                Principal::Reconciler, revision, ended(&intent.id, &receipt),
            ),
            Err(Error::Conflict)
        );
        assert_eq!(
            restored.reconcile_review(
                Principal::Reconciler, restored.revision(), ended(&intent.id, &receipt),
            ),
            Err(Error::Stale)
        );
        assert_eq!(serde_json::to_vec(&restored).unwrap(), closed);

        let fresh = apply(&mut restored, LEAD, request(&artifact)).pop().unwrap();
        assert_ne!(fresh.id, intent.id);
        let task = restored.task("x").unwrap();
        assert_eq!(task.status, TaskStatus::Reviewing);
        assert_eq!(task.attempt_id, attempt);
        assert_eq!(task.artifact.as_ref(), Some(&artifact));
        assert_eq!(task.review_rounds(), 2);
        assert_eq!(restored.pending().get("x"), Some(&fresh.id));
    }

    fn integration_request(candidate: &Artifact) -> Action {
        Action::RequestIntegrationReview {
            reviewer: REVIEWER.into(),
            checkout: "integration-review-tree".into(),
            manifest: pin(),
            artifact: candidate.clone(),
        }
    }

    fn integrating() -> (Mission, Intent, Artifact) {
        let (mut m, _, input) = reviewing();
        let attempt_id = m.task("x").unwrap().attempt_id.clone();
        apply(&mut m, REVIEWER, Action::Review {
            task: "x".into(),
            attempt_id,
            artifact: input.clone(),
            verdict: Verdict::Pass {
                evidence: vec![Evidence {
                    criterion: "check".into(),
                    artifact: input.clone(),
                    receipt: sha256(b"task-check"),
                }],
            },
        });
        apply(&mut m, LEAD, Action::Accept {
            task: "x".into(),
            artifact: input.clone(),
        });
        apply(&mut m, LEAD, Action::Stage {
            writer: "writer".into(),
            worktree: "stage-tree".into(),
            manifest: pin(),
        });
        let candidate = Artifact {
            commit: "2".repeat(40),
            digest: sha256(b"staged"),
        };
        apply(&mut m, "writer", Action::Staged {
            inputs: Map::from([("x".into(), input)]),
            artifact: candidate.clone(),
        });
        let review = apply(&mut m, LEAD, integration_request(&candidate))
            .pop()
            .unwrap();
        assert_eq!(m.status(), Status::Integrating);
        assert_eq!(m.integration_rounds(), 1);
        assert_eq!(m.pending().get(""), Some(&review.id));
        assert_eq!(m.active(), 1);
        (m, review, candidate)
    }

    fn ended_integration<'a>(intent: &'a str, receipt: &'a str) -> TerminalReview<'a> {
        TerminalReview {
            task: None,
            reason: Interruption::EndedWithoutVerdict,
            ..ended(intent, receipt)
        }
    }

    #[test]
    fn restored_integration_review_candidate_mismatch_cannot_close_pending() {
        let (m, intent, _) = integrating();
        let original = serde_json::to_value(&m).unwrap();
        let receipt = sha256(b"staging-interrupted");
        for case in ["review_digest", "review_commit", "stage_digest", "missing", "invalid_matching"] {
            let mut damaged = original.clone();
            let stage = &mut damaged["staging"];
            match case {
                "review_digest" => stage["reviews"][0]["artifact"]["digest"] =
                    serde_json::json!(sha256(b"stale review digest")),
                "review_commit" => stage["reviews"][0]["artifact"]["commit"] =
                    serde_json::json!("3".repeat(40)),
                "stage_digest" => stage["artifact"]["digest"] =
                    serde_json::json!(sha256(b"stale stage digest")),
                "missing" => stage["artifact"] = Value::Null,
                "invalid_matching" => {
                    stage["artifact"]["commit"] = serde_json::json!("invalid");
                    let invalid = stage["artifact"].clone();
                    stage["reviews"][0]["artifact"] = invalid;
                }
                _ => unreachable!(),
            }
            let mut restored: Mission = serde_json::from_value(damaged).unwrap();
            let before = serde_json::to_vec(&restored).unwrap();
            let revision = restored.revision();
            assert_eq!(
                restored.reconcile_review(
                    Principal::Reconciler, revision, ended_integration(&intent.id, &receipt),
                ),
                Err(Error::Stale),
                "{case}"
            );
            assert_eq!(serde_json::to_vec(&restored).unwrap(), before, "{case}");
            assert_eq!(restored.revision(), revision);
            assert_eq!(restored.pending().get(""), Some(&intent.id));
            assert_eq!(restored.active(), 1);
            assert_eq!(restored.status(), Status::Integrating);
            assert_eq!(restored.integration_rounds(), 1);
            assert!(restored.interrupted_integration().is_none());
        }
    }

    #[test]
    fn exact_restored_integration_review_closes_once_and_explicit_rereview_keeps_candidate() {
        let (m, intent, candidate) = integrating();
        let raw = serde_json::to_vec(&m).unwrap();
        let mut restored: Mission = serde_json::from_slice(&raw).unwrap();
        assert_eq!(serde_json::to_vec(&restored).unwrap(), raw);
        let prior_stage = serde_json::to_value(restored.staging.as_ref().unwrap()).unwrap();
        let revision = restored.revision();
        let receipt = sha256(b"staging-interrupted");
        restored.reconcile_review(
            Principal::Reconciler, revision, ended_integration(&intent.id, &receipt),
        ).unwrap();
        assert_eq!(restored.status(), Status::Integrating);
        assert_eq!(restored.staged_artifact(), Some(&candidate));
        assert_eq!(restored.integration_rounds(), 1);
        assert_eq!(restored.interrupted_integration().unwrap().receipt_digest, receipt);
        assert_eq!(restored.task("x").unwrap().status, TaskStatus::Accepted);
        assert_eq!(restored.revision(), revision + 1);
        assert_eq!(restored.active(), 0);
        assert!(restored.pending().is_empty());
        let mut closed_stage = serde_json::to_value(restored.staging.as_ref().unwrap()).unwrap();
        // The terminal receipt is the only stage mutation; no input, writer,
        // candidate, prior attempt or verdict is replaced by interruption.
        let paused = closed_stage["reviews"][0]
            .as_object_mut()
            .unwrap()
            .remove("interrupted")
            .unwrap();
        assert_eq!(paused["intent_id"], serde_json::json!(intent.id));
        assert_eq!(paused["receipt_digest"], serde_json::json!(receipt));
        assert_eq!(
            paused["reason"],
            serde_json::json!(Interruption::EndedWithoutVerdict)
        );
        assert_eq!(closed_stage, prior_stage);

        let closed = serde_json::to_vec(&restored).unwrap();
        assert_eq!(
            restored.reconcile_review(
                Principal::Reconciler, revision, ended_integration(&intent.id, &receipt),
            ),
            Err(Error::Conflict)
        );
        assert_eq!(
            restored.reconcile_review(
                Principal::Reconciler, restored.revision(), ended_integration(&intent.id, &receipt),
            ),
            Err(Error::Stale)
        );
        assert_eq!(serde_json::to_vec(&restored).unwrap(), closed);

        let fresh = apply(&mut restored, LEAD, integration_request(&candidate))
            .pop()
            .unwrap();
        assert_ne!(fresh.id, intent.id);
        assert_eq!(restored.status(), Status::Integrating);
        assert_eq!(restored.staged_artifact(), Some(&candidate));
        assert_eq!(restored.integration_rounds(), 2);
        assert_eq!(restored.pending().get(""), Some(&fresh.id));
        assert_eq!(restored.active(), 1);
    }
}
