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

impl Plan {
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
