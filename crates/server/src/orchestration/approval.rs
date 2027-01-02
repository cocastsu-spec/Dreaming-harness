//! Broker approvals never become provider commands. Private proposals survive
//! restart with the original delivery and exact patch, without resending a turn.
use super::*;
use dreaming_ui_contract::MissionApproval;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Proposal {
    pub head: String,
    pub edits: BTreeMap<String, String>,
    pub patch: String,
    pub delivery: LaunchReceipt,
    pub turn: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Approvals {
    pub proposals: BTreeMap<String, Proposal>,
    decisions: Vec<(String, bool)>,
}

// Display proof only. It is deliberately not serializable and is never used
// to authorize or execute a setup. A later owner projection may copy these
// already-declared facts; the setup gate and its hash stay unchanged.
#[allow(dead_code)] // no display consumer until the separate projection is wired
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TaskReviewSetupProof<'a> {
    pub(crate) base_commit: &'a str,
    pub(crate) candidate_commit: &'a str,
    pub(crate) candidate_digest: &'a str,
}

impl Plan {
    #[allow(dead_code)] // source-only prerequisite for a subsequent projection
    pub(crate) fn task_review_setup_proof<'a>(
        &'a self,
        m: &'a Mission,
        profiles: &ProfileService,
    ) -> Option<TaskReviewSetupProof<'a>> {
        let [job] = self.jobs.as_slice() else {
            return None;
        };
        if self.phase != "awaiting_approval"
            || m.status() != Status::Running
            || self.stage.is_some()
            || m.pending().len() != 1
            || self.team.len() != 3
            || !self.approvals.proposals.is_empty()
            || job.intent.kind != "review.start"
            || !matches!(self.base.len(), 40 | 64)
            || !self.base.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }

        // Recheck the exact historical team, not the current edited profile.
        // mission_profile also excludes archived profiles; a digest alone is
        // not evidence of an admitted, still-unarchived profile revision.
        let mut identities = std::collections::BTreeSet::new();
        for (key, role) in [
            ("lead", Role::Lead),
            ("engineer", Role::Engineer),
            ("reviewer", Role::Reviewer),
        ] {
            let member = self.team.get(key)?;
            let pin = member.pin();
            let tree = tree_id(m, if role == Role::Lead { m.lead() } else { key });
            let profile = profiles.mission_profile(pin).ok()?;
            if !identities.insert(pin.profile_id.as_str())
                || !Self::exact_team_pin(member, role, &tree)
                || !Self::matches_worker_profile(member, profile, role)
            {
                return None;
            }
        }
        let lead = self.team.get("lead")?;
        let saved = profiles.lead_view(m)?;
        let pin = lead.pin();
        let snapshot = lead.snapshot();
        let mode = match snapshot.mode {
            Mode::Supervised => "supervised",
            Mode::Ask => "ask",
            Mode::FullAccess => "full_access",
        };
        if saved.profile_id != pin.profile_id
            || saved.profile_version != pin.profile_version
            || saved.manifest_digest != pin.manifest_digest
            || saved.runtime != snapshot.runtime
            || saved.provider != snapshot.provider_instance
            || saved.model != snapshot.requested_model
            || saved.permission_mode != mode
            || saved.requested_reasoning() != Some(snapshot.reasoning.as_deref())
        {
            return None;
        }

        // The immutable Reviewer seed may allocate only the actual actor's
        // derived tree. No new resolution, filesystem read or role fallback.
        let seed = self.team.get("reviewer")?;
        let job_pin = job.manifest.pin();
        let mut expected = seed.snapshot().clone();
        expected.worktree = tree_id(m, &job.actor);
        if seed.snapshot().mode != Mode::Supervised
            || job_pin.profile_id != seed.pin().profile_id
            || job_pin.profile_version != seed.pin().profile_version
            || job.manifest.snapshot() != &expected
            || !Self::exact_team_pin(&job.manifest, Role::Reviewer, &expected.worktree)
        {
            return None;
        }

        // The native workflow::writer derives the task actor independently
        // from the mission/task identity (never from the stored assignment).
        // Mirror that exact nonempty TASK formula here: a mutually consistent
        // alternate actor/tree/pin is not the actor assigned by this broker.
        // The integration writer is intentionally excluded.
        let task_id = job.intent.payload.get("task_id")?.as_str()?;
        if task_id.is_empty() {
            return None;
        }
        let task = m.task(task_id)?;
        let engineer_actor = format!(
            "engineer:{}",
            sha256(format!("{}\0{task_id}", m.id()).as_bytes())
        );
        if task.engineer()? != engineer_actor.as_str() {
            return None;
        }
        let engineer_tree = tree_id(m, &engineer_actor);
        // The SLP companion then compares the exact current private
        // assignment and attempt; no receipt chronology, skills reread
        // or synthetic authority Manifest.
        let engineer_seed = self.team.get("engineer")?;
        let candidate = m.pending_review_candidate_with_engineer(
            &job.intent, &job.actor, &job.manifest,
            &engineer_actor, &engineer_tree, engineer_seed,
        )?;
        if candidate.commit.len() != self.base.len() {
            return None;
        }
        let gate = self.approval(m)?;
        if self.approvals.decisions.iter().any(|(id, _)| id == &gate.id) {
            return None;
        }
        Some(TaskReviewSetupProof {
            base_commit: &self.base,
            candidate_commit: &candidate.commit,
            candidate_digest: &candidate.digest,
        })
    }

    fn gate(&self, m: &Mission) -> Result<Option<MissionApproval>> {
        if self.jobs.is_empty() {
            return Ok(None);
        }
        let proposals = &self.approvals.proposals;
        let setup = proposals.is_empty()
            && self.jobs.iter().any(|j| {
                j.manifest.snapshot().mode == Mode::Supervised
                    && matches!(
                        j.intent.kind.as_str(),
                        "engineer.start"
                            | "integration.stage"
                            | "review.start"
                            | "integration.review"
                    )
            });
        if !setup && proposals.is_empty() {
            return Ok(None);
        }
        let mut summary = String::new();
        for j in &self.jobs {
            let task = j.intent.payload["task_id"]
                .as_str()
                .unwrap_or("integration");
            let tree = &j.manifest.snapshot().worktree;
            if setup {
                summary.push_str(&format!(
                    "Create private Git checkout {tree} for {task:?}.\nBase: {}\n",
                    self.base
                ));
                for key in ["dependencies", "inputs", "candidate"] {
                    if let Some(value) = j.intent.payload.get(key) {
                        summary.push_str(&format!("{key}: {value}\n"));
                    }
                }
                if matches!(
                    j.intent.kind.as_str(),
                    "integration.stage" | "engineer.start"
                ) {
                    summary.push_str("Merge the listed inputs on this branch only. File edits need a separate decision.\n");
                }
            } else {
                let p = proposals.get(&j.intent.id).ok_or(STALE)?;
                summary.push_str(&format!(
                    "Apply and commit the following patch to {tree} for {task:?} at {}.\n{}\n",
                    p.head, p.patch
                ));
            }
        }
        let id = sha256(
            &serde_json::to_vec(&(
                "slp:approval:v1",
                m.id(),
                m.generation(),
                &self.base,
                &self.jobs,
                proposals,
                &summary,
            ))
            .map_err(|_| STALE)?,
        );
        Ok(Some(MissionApproval { id, summary }))
    }

    fn permission_checkpoint(&self, m: &mut Mission) -> Result<()> {
        m.permission_checkpoint(
            m.generation(),
            &self.jobs.iter().map(|j| j.intent.id.clone()).collect(),
        )
        .map_err(|_| STALE)
    }

    pub(crate) fn approval(&self, m: &Mission) -> Option<MissionApproval> {
        if self.phase != "awaiting_approval"
            || !matches!(m.status(), Status::Running | Status::Integrating)
        {
            return None;
        }
        self.gate(m).ok().flatten()
    }

    pub(crate) fn decide(&mut self, m: &mut Mission, id: &str, allow: bool) -> Result<()> {
        let gate = self.approval(m).ok_or(STALE)?;
        if gate.id != id
            || self
                .approvals
                .decisions
                .iter()
                .any(|(previous, _)| previous == id)
        {
            return Err(STALE);
        }
        self.permission_checkpoint(m)?;
        self.approvals.decisions.push((gate.id, allow));
        self.phase = if allow { "approved" } else { "declined" }.into();
        if !allow {
            self.approvals.proposals.clear();
        }
        Ok(())
    }

    pub(super) fn require_approval(&self, m: &Mission) -> Result<()> {
        if let Some(gate) = self.gate(m)? {
            if self.phase != "approved" || self.approvals.decisions.last() != Some(&(gate.id, true))
            {
                return Err(DENIED);
            }
        }
        Ok(())
    }

    pub(super) fn suspend(&mut self, m: &mut Mission) -> Result<bool> {
        if self.gate(m)?.is_none() {
            return Ok(false);
        }
        if !self.approvals.proposals.is_empty() {
            self.permission_checkpoint(m)?;
        }
        self.phase = "awaiting_approval".into();
        Ok(true)
    }
}

impl Host<'_> {
    pub(super) fn restore(
        &self,
        m: &Mission,
        job: &Job,
        p: &Proposal,
    ) -> Result<transport::Answer> {
        let scope = &p.delivery.scope;
        if scope.actor != job.actor
            || scope.role != Role::Engineer
            || scope.mission_id.as_deref() != Some(m.id())
            || scope.generation != m.generation()
            || &p.delivery.pin != job.manifest.pin()
        {
            return Err(STALE);
        }
        let profile = self
            .profiles
            .mission_profile(&p.delivery.pin)
            .map_err(|_| DENIED)?;
        let mut host = context(profile, &job.manifest.snapshot().worktree, self.repo.data)?;
        host.context_id = scope.context_id();
        let launch = self
            .profiles
            .prepare_launch(&p.delivery.pin, scope.clone(), &host)
            .map_err(|_| STALE)?;
        launch.check_continuation(&p.delivery).map_err(|_| STALE)?;
        Ok(transport::Answer {
            launch,
            delivery: p.delivery.clone(),
            turn: p.turn.clone(),
            text: String::new(),
        })
    }
}

#[cfg(test)]
impl Plan {
    pub(crate) async fn fixture_step(
        self,
        m: Mission,
        profiles: &ProfileService,
        repo: Repository<'_>,
        reply: fn(&str) -> String,
    ) -> Outcome {
        Host {
            profiles,
            repo,
            observe: Observe::silent(),
            cancel: Arc::new(AtomicBool::new(false)),
            runtime: NativeRuntime::from_env(),
            fixture: Some(reply),
        }
        .advance(m, self)
        .await
        .unwrap()
    }
}
