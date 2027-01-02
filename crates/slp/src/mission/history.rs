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

/// Borrowed owner presentation metadata, not a serialized domain/provider
/// history field and not evidence that a new action or check ran.
pub struct CriterionReceiptLine<'a> {
    pub criterion_id: &'a str,
    pub receipt_digest: &'a str,
}

impl std::fmt::Debug for CriterionReceiptLine<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CriterionReceiptLine(<owner metadata>)")
    }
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
    // Workflow prompts still serialize the original ReviewLine exactly.
    // Only the paired owner service uses this separate borrowed accessor.
    #[serde(skip)]
    criterion_receipts: Option<Vec<CriterionReceiptLine<'a>>>,
    /// A reviewer PASS alone never constitutes acceptance.
    pub accepted: bool,
}

impl<'a> ReviewLine<'a> {
    pub fn criterion_receipts(&self) -> Option<&[CriterionReceiptLine<'a>]> {
        self.criterion_receipts.as_deref()
    }
}

fn lines<'a>(
    reviews: &'a [Review],
    accepted: Option<&Artifact>,
    criteria: &[Criterion],
) -> Vec<ReviewLine<'a>> {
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
                criterion_receipts: None,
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
                    // Validate the entire historical verdict against this
                    // exact scoped, immutable criterion set. Never zip
                    // independently ordered ID and receipt arrays. A valid
                    // repeated receipt for distinct criteria stays explicit.
                    if reviews.len() <= MAX_REVIEW_ROUNDS as usize
                        && (1..=12).contains(&criteria.len())
                        && review.artifact.valid()
                        && check_criteria(criteria).is_ok()
                        && check_evidence(evidence, &review.artifact, criteria).is_ok()
                    {
                        line.criterion_receipts = Some(evidence.iter().map(|e| CriterionReceiptLine {
                            criterion_id: &e.criterion,
                            receipt_digest: &e.receipt,
                        }).collect());
                    }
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
        lines(&self.reviews, accepted, &self.spec.criteria)
    }
}

fn valid_manifest_pin(manifest: &crate::Manifest) -> bool {
    let pin = manifest.pin();
    // Same typed digest input used by Profiles::resolve_version. A deserialized
    // pin alone is not evidence that the embedded snapshot matches that pin.
    pin.valid()
        && serde_json::to_vec(&(&pin.profile_id, pin.profile_version, manifest.snapshot()))
            .is_ok_and(|bytes| sha256(&bytes) == pin.manifest_digest)
}

// Check the actual sequence of prior task review transitions. An interruption
// can re-request only the same attempt and artifact; RequestChanges consumes
// that attempt and Revise mints a new one. A Pass can never precede a new
// pending review of this task. Do not repair contradictory restored history.
fn consistent_prior_reviews(
    task: &Task,
    pending: &Intent,
    lead: &str,
    assignment: &Binding,
) -> bool {
    let mut closed_attempts = Set::new();
    let mut intent_ids = Set::from([pending.id.as_str()]);
    let mut receipt_digests = Set::new();
    for pair in task.reviews.windows(2) {
        let [old, next] = pair else { return false };
        if !old.attempt_id.starts_with("sha256:")
            || !digest(&old.attempt_id)
            || closed_attempts.contains(old.attempt_id.as_str())
            || !old.artifact.valid()
            || !text(&old.reviewer.actor)
            || !text(&old.reviewer.worktree)
            || !old.reviewer.manifest.valid()
            || old.reviewer.actor == lead
            || old.reviewer.actor == assignment.actor
            || old.reviewer.worktree == assignment.worktree
        {
            return false;
        }
        match (&old.decision, &old.interrupted) {
            (None, Some(pause))
                if old.attempt_id == next.attempt_id
                    && old.artifact == next.artifact
                    && pause.intent_id.starts_with("sha256:")
                    && digest(&pause.intent_id)
                    && intent_ids.insert(pause.intent_id.as_str())
                    && digest(&pause.receipt_digest)
                    && receipt_digests.insert(
                        pause.receipt_digest.strip_prefix("sha256:").unwrap_or(&pause.receipt_digest),
                    ) => {}
            (Some(Verdict::RequestChanges { finding }), None)
                if text(finding)
                    && old.attempt_id != next.attempt_id
                    && closed_attempts.insert(old.attempt_id.as_str()) => {}
            _ => return false,
        }
        if closed_attempts.contains(next.attempt_id.as_str()) {
            return false;
        }
    }
    true
}

impl Mission {
    /// Read-only subject of one exact, still-pending task review. The caller
    /// supplies its already-scoped job intent, actor and resolved manifest.
    /// This is not approval, repository verification or a permission grant.
    /// Legacy, integration, ambiguous or inconsistent records omit the subject.
    pub fn pending_review_candidate<'a>(
        &'a self,
        intent: &Intent,
        actor: &str,
        manifest: &crate::Manifest,
    ) -> Option<&'a Artifact> {
        let native_lead = self.native_lead.as_ref()?;
        if self.status != Status::Running
            || self.staging.is_some()
            || self.generation == 0
            || !text(&self.id)
            || !text(&self.lead)
            || self.lead_manifest.as_ref()? != native_lead.pin()
            || native_lead.snapshot().role != crate::Role::Lead
            || !valid_manifest_pin(native_lead)
            || intent.kind != "review.start"
            || intent.generation != self.generation
            || !intent.id.starts_with("sha256:")
            || !digest(&intent.id)
            || !text(actor)
            || !valid_manifest_pin(manifest)
            || manifest.snapshot().role != crate::Role::Reviewer
            || manifest.snapshot().mode != crate::Mode::Supervised
        {
            return None;
        }

        let task_id = intent.payload.get("task_id")?.as_str()?;
        if !text(task_id)
            || self.pending.get(task_id)? != &intent.id
            || self.pending.values().filter(|id| *id == &intent.id).count() != 1
        {
            return None;
        }
        // The ledger ID is retained across unrelated revisions and permission
        // checkpoints. Never mint or guess a revision-derived ID for readback.
        let task = self.current(task_id).ok()?;
        let assignment = task.assignment.as_ref()?;
        let candidate = task.artifact.as_ref()?;
        let review = task.reviews.last()?;
        let dependencies: Set<_> = task.spec.dependencies.iter().collect();
        if task.status != TaskStatus::Reviewing
            || task.spec.id != task_id
            || task.wait_reason.is_some()
            || !task.assignment_id.starts_with("sha256:")
            || !digest(&task.assignment_id)
            || !task.attempt_id.starts_with("sha256:")
            || !digest(&task.attempt_id)
            || !text(&assignment.actor)
            || !text(&assignment.worktree)
            || !assignment.manifest.valid()
            || assignment.actor == self.lead
            || assignment.actor == actor
            || self.lead == actor
            || !text(&review.reviewer.worktree)
            || review.reviewer.worktree == assignment.worktree
            || review.reviewer.actor != actor
            || review.reviewer.worktree != manifest.snapshot().worktree
            || &review.reviewer.manifest != manifest.pin()
            || !candidate.valid()
            || review.artifact != *candidate
            || review.attempt_id != task.attempt_id
            || review.decision.is_some()
            || review.interrupted.is_some()
            || task.review_rounds() > MAX_REVIEW_ROUNDS as usize
            || !consistent_prior_reviews(task, intent, &self.lead, assignment)
            || dependencies.len() != task.spec.dependencies.len()
            || dependencies.len() != task.pins.len()
            || dependencies.iter().any(|id| !task.pins.contains_key(*id))
            || task.pins.values().any(|artifact| !artifact.valid())
            || check_criteria(&task.spec.criteria).is_err()
        {
            return None;
        }

        // Compare the full typed dispatch payload with current private state;
        // no summary parsing, commit-only match or inferred identity.
        let expected = json!({
            "task_id": task_id,
            "attempt_id": task.attempt_id,
            "assignment_id": task.assignment_id,
            "candidate": candidate,
            "reviewer": review.reviewer,
            "criteria": task.spec.criteria,
            "dependencies": task.pins,
            "mission_id": self.id,
            "generation": self.generation,
        });
        (intent.payload == expected).then_some(candidate)
    }

    /// Read-only subject of an exact pending task review, additionally bound
    /// to the caller's already-pinned Engineer seed and actual actor/tree.
    /// The current attempt, review and candidate are qualified by
    /// pending_review_candidate. Derive only the expected assignment pin by
    /// the same canonical digest input as resolve_role_tree, changing only
    /// the typed seed's worktree. Do not resolve skills, mint a new Manifest
    /// or guess an attempt from receipt order or a reused actor.
    /// The Reviewer must be Supervised; the Engineer retains its admitted
    /// mode. This projection does not authorize or verify a Git checkout.
    pub fn pending_review_candidate_with_engineer<'a>(
        &'a self,
        intent: &Intent,
        reviewer_actor: &str,
        reviewer_manifest: &crate::Manifest,
        engineer_actor: &str,
        engineer_tree: &str,
        engineer_seed: &crate::Manifest,
    ) -> Option<&'a Artifact> {
        let candidate =
            self.pending_review_candidate(intent, reviewer_actor, reviewer_manifest)?;
        let task = self.current(intent.payload.get("task_id")?.as_str()?).ok()?;
        let assignment = task.assignment.as_ref()?;
        if !text(engineer_actor)
            || !text(engineer_tree)
            || engineer_seed.snapshot().role != crate::Role::Engineer
            || !valid_manifest_pin(engineer_seed)
            || assignment.actor != engineer_actor
            || assignment.worktree != engineer_tree
        {
            return None;
        }

        // Manifest's private fields stay private. Comparing this derived
        // identity to the existing private assignment is display-only.
        let seed_pin = engineer_seed.pin();
        let mut expected = engineer_seed.snapshot().clone();
        expected.worktree = engineer_tree.into();
        let expected_pin = ManifestPin {
            profile_id: seed_pin.profile_id.clone(),
            profile_version: seed_pin.profile_version,
            manifest_digest: sha256(
                &serde_json::to_vec(&(&seed_pin.profile_id, seed_pin.profile_version, &expected))
                    .ok()?,
            ),
        };
        (assignment.manifest == expected_pin).then_some(candidate)
    }

    /// Staging only: never expand a mission into child tasks or disclose their proofs.
    pub fn integration_history(&self) -> Vec<ReviewLine<'_>> {
        let Some(stage) = &self.staging else {
            return Vec::new();
        };
        let accepted = stage
            .artifact
            .as_ref()
            .filter(|_| self.status == Status::Completed);
        lines(&stage.reviews, accepted, &self.integration)
    }
}
