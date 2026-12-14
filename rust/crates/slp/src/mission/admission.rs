//! Host admission above the pure reducer. No Deserialize implementation here:
//! the transport cannot select its role, observation, or another actor's receipt.
use super::*;
use crate::{LaunchPayload, LaunchReceipt, Manifest, Role};

pub enum Principal<'a> {
    Operator,
    Reconciler,
    Native(NativeCommand<'a>),
}

pub struct NativeCommand<'a> {
    /// Revalidated by the host against the active provider session and live grants.
    pub launch: &'a LaunchPayload,
    pub delivery: &'a LaunchReceipt,
    /// Only the provider callback origin, never a string in a model response.
    pub reply_to: Option<&'a str>,
    pub observation: Observation<'a>,
}

pub type InputChecks = Map<String, Vec<Evidence>>;

/// The repository/process broker supplies observations from its own evidence store.
/// Receipt hashes must identify immutable, successful checks, not model assertions.
pub enum Observation<'a> {
    None,
    SlotYielded,
    Dispatch {
        actor: &'a str,
        manifest: &'a Manifest,
        inputs: &'a Map<String, Artifact>,
        candidate: Option<&'a Artifact>,
    },
    Candidate {
        artifact: &'a Artifact,
        inputs: &'a Map<String, Artifact>,
        checks: &'a [Evidence],
        /// Per-task criteria rerun on the integrated candidate, not the old inputs.
        input_checks: &'a InputChecks,
    },
}

impl Observation<'_> {
    fn dispatch(
        &self,
        target: (&str, &ManifestPin, &str, Role),
        dependencies: &Map<String, Artifact>,
        expected: Option<&Artifact>,
    ) -> Result<(), Error> {
        let Self::Dispatch {
            actor,
            manifest,
            inputs,
            candidate,
        } = self
        else {
            return Err(Error::MissingReceipt);
        };
        let (identity, pin, tree, role) = target;
        require(
            *actor == identity
                && manifest.pin() == pin
                && manifest.snapshot().role == role
                && manifest.snapshot().worktree == tree,
            Error::Denied,
        )?;
        require(
            *inputs == dependencies && *candidate == expected,
            Error::Stale,
        )
    }

    fn candidate(
        &self,
        expected: &Artifact,
        dependencies: &Map<String, Artifact>,
        decision: Option<&Verdict>,
    ) -> Result<&InputChecks, Error> {
        let Self::Candidate {
            artifact,
            inputs,
            checks,
            input_checks,
        } = self
        else {
            return Err(Error::MissingReceipt);
        };
        require(
            *artifact == expected && *inputs == dependencies,
            Error::Stale,
        )?;
        if let Some(Verdict::Pass { evidence }) = decision {
            require(*checks == evidence.as_slice(), Error::Stale)?;
        }
        Ok(input_checks)
    }
}

impl Mission {
    /// Runtime entry point. GUI, API and MCP must share this admission path.
    /// Keep the application owner lock through observation validation + state CAS.
    pub fn apply_as(
        &mut self,
        principal: Principal<'_>,
        expected_revision: u64,
        action: Action,
    ) -> Result<Vec<Intent>, Error> {
        require(self.revision == expected_revision, Error::Conflict)?;
        match principal {
            Principal::Operator if matches!(action, Action::Start { .. } | Action::Stop) => {
                self.apply(&self.lead.clone(), expected_revision, action)
            }
            Principal::Reconciler if matches!(action, Action::Quiesced { .. }) => {
                self.apply(&self.lead.clone(), expected_revision, action)
            }
            Principal::Native(source) => {
                let checks = self.verify_native(&source, &action)?;
                let intents =
                    self.apply(&source.launch.scope().actor, expected_revision, action)?;
                if let (Some(verified), Some(stage)) = (checks, &mut self.staging) {
                    stage.verified_inputs = verified;
                }
                Ok(intents)
            }
            _ => Err(Error::Denied),
        }
    }

    fn verify_native(
        &self,
        src: &NativeCommand<'_>,
        action: &Action,
    ) -> Result<Option<InputChecks>, Error> {
        use Action::*;
        src.launch.check_continuation(src.delivery)?;
        let scope = src.launch.scope();
        require(
            scope.mission_id.as_deref() == Some(self.id.as_str())
                && scope.generation == self.generation,
            Error::Stale,
        )?;
        let mut verified = None;
        let obs = &src.observation;
        let (role, pin, reply) = match action {
            Start { .. } | Stop | Quiesced { .. } => return Err(Error::Denied),
            Wait { task, .. } | Submit { task, .. } => {
                let t = self.current(task)?;
                let b = t.assignment.as_ref().ok_or(Error::Denied)?;
                match action {
                    Submit { artifact, .. } => {
                        obs.candidate(artifact, &t.pins, None)?;
                    }
                    _ => require(
                        matches!(obs, Observation::SlotYielded),
                        Error::MissingReceipt,
                    )?,
                }
                (Role::Engineer, &b.manifest, Some(task.as_str()))
            }
            Review {
                task,
                artifact,
                verdict,
                ..
            } => {
                let t = self.current(task)?;
                let r = t.reviews.last().ok_or(Error::Denied)?;
                obs.candidate(artifact, &t.pins, Some(verdict))?;
                (Role::Reviewer, &r.reviewer.manifest, Some(task.as_str()))
            }
            Staged { artifact, .. } => {
                let stage = self.staging.as_ref().ok_or(Error::Denied)?;
                obs.candidate(artifact, &stage.inputs, None)?;
                (Role::Engineer, &stage.writer.manifest, Some(""))
            }
            ReviewIntegration { artifact, verdict } => {
                let stage = self.staging.as_ref().ok_or(Error::Denied)?;
                let r = stage.reviews.last().ok_or(Error::Denied)?;
                let checks = obs.candidate(artifact, &stage.inputs, Some(verdict))?;
                if matches!(verdict, Verdict::Pass { .. }) {
                    self.verify_inputs(checks, artifact)?;
                    verified = Some(checks.clone());
                }
                (Role::Reviewer, &r.reviewer.manifest, Some(""))
            }
            _ => {
                self.require_lead(&scope.actor)?;
                self.verify_lead(action, obs)?;
                (
                    Role::Lead,
                    self.lead_manifest.as_ref().ok_or(Error::Denied)?,
                    matches!(action, Plan { .. }).then_some(""),
                )
            }
        };
        require(scope.role == role && src.launch.pin() == pin, Error::Denied)?;
        let expected = reply
            .map(|key| {
                self.pending
                    .get(key)
                    .map(String::as_str)
                    .ok_or(Error::Stale)
            })
            .transpose()?;
        require(src.reply_to == expected, Error::Stale)?;
        Ok(verified)
    }

    fn verify_lead(&self, action: &Action, obs: &Observation<'_>) -> Result<(), Error> {
        use Action::*;
        match action {
            Plan { .. } => require(matches!(obs, Observation::None), Error::Denied),
            Assign {
                task,
                engineer,
                worktree,
                manifest,
            } => {
                let task = self.current(task)?;
                let inputs = task
                    .spec
                    .dependencies
                    .iter()
                    .map(|id| {
                        let current = self
                            .current(id)?
                            .artifact
                            .clone()
                            .ok_or(Error::Dependency)?;
                        Ok((id.clone(), current))
                    })
                    .collect::<Result<_, Error>>()?;
                obs.dispatch(
                    (engineer, manifest, worktree, Role::Engineer),
                    &inputs,
                    None,
                )
            }
            Revise { task } | Resume { task } => {
                let t = self.current(task)?;
                let b = t.assignment.as_ref().ok_or(Error::Denied)?;
                // Revise must carry a fresh broker observation of the previous
                // exact artifact. Resume releases a wait on the same attempt.
                let candidate = if matches!(action, Revise { .. }) {
                    Some(t.revision_subject(&self.lead)?)
                } else {
                    None
                };
                obs.dispatch(
                    (&b.actor, &b.manifest, &b.worktree, Role::Engineer),
                    &t.pins,
                    candidate,
                )
            }
            RequestReview {
                task,
                reviewer,
                checkout,
                manifest,
                artifact,
            } => obs.dispatch(
                (reviewer, manifest, checkout, Role::Reviewer),
                &self.current(task)?.pins,
                Some(artifact),
            ),
            Accept { task, artifact } => {
                let t = self.current(task)?;
                let r = t.reviews.last().ok_or(Error::MissingReceipt)?;
                obs.candidate(artifact, &t.pins, r.decision.as_ref())?;
                Ok(())
            }
            Stage {
                writer,
                worktree,
                manifest,
            } => {
                let inputs = self.accepted_inputs()?;
                obs.dispatch((writer, manifest, worktree, Role::Engineer), &inputs, None)
            }
            RequestIntegrationReview {
                reviewer,
                checkout,
                manifest,
                artifact,
            } => {
                let stage = self.staging.as_ref().ok_or(Error::Denied)?;
                obs.dispatch(
                    (reviewer, manifest, checkout, Role::Reviewer),
                    &stage.inputs,
                    Some(artifact),
                )
            }
            Complete { artifact } => {
                let stage = self.staging.as_ref().ok_or(Error::Denied)?;
                let r = stage.reviews.last().ok_or(Error::MissingReceipt)?;
                let checks = obs.candidate(artifact, &stage.inputs, r.decision.as_ref())?;
                self.verify_inputs(checks, artifact)?;
                require(stage.verified_inputs == *checks, Error::Stale)
            }
            _ => Err(Error::Denied),
        }
    }

    fn verify_inputs(&self, checks: &InputChecks, artifact: &Artifact) -> Result<(), Error> {
        require(checks.len() == self.tasks.len(), Error::MissingReceipt)?;
        for (id, task) in &self.tasks {
            let proof = checks.get(id).ok_or(Error::MissingReceipt)?;
            check_evidence(proof, artifact, &task.spec.criteria)?;
        }
        Ok(())
    }
}
