//! Host-only recovery of one already fenced native SLP step. This module
//! accepts no wire commands. The trusted process/slot monitors must establish
//! quiescence independently; a digest is an audit reference, not authorization.
//! In particular, never infer process exit from a timeout, a lost connection,
//! an empty local scheduler, or the absence of a pending role intent.
use super::*;

/// Read-only challenge for the trusted local reconciler. No prompt, checkout
/// path, provider reply or other Mission's pending work leaves the aggregate.
/// `generation` and `revision` identify the old handoff, before Stop.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct StopTarget {
    pub project_id: String,
    pub mission_id: String,
    pub generation: u64,
    pub revision: u64,
    pub step_id: String,
    pub scope_digest: String,
}

impl StopTarget {
    fn from_fence(project: &str, m: &Mission) -> Result<Self, Error> {
        if m.status() != Status::Stopping || m.generation() < 2 || m.revision() < 2 {
            return Err(Error::Conflict);
        }
        // Stop advances each token exactly once. Refuse unknown key formats:
        // neither choosing the first outstanding row nor guessing is safe.
        let generation = m.generation() - 1;
        let revision = m.revision() - 1;
        let step_id = format!("slp:{}:{generation}:{revision}", m.id());
        let scope_digest = sha256(&serde_json::to_vec(&(
            "slp.stop.v1",
            KIND,
            project,
            m.id(),
            generation,
            revision,
            &step_id,
            m.pending(),
        ))?);
        Ok(Self {
            project_id: project.into(),
            mission_id: m.id().into(),
            generation,
            revision,
            step_id,
            scope_digest,
        })
    }
}

/// Supply only after verifying **both** records for the exact target, including
/// all parallel turns, descendants and slot owners. The host must retain those
/// records. Omit reconciliation entirely if either observation is unavailable.
/// Deliberately not Deserialize: never accept evidence from an agent or client.
pub struct StopEvidence<'a> {
    pub scope_digest: &'a str,
    pub terminal_digest: &'a str,
    pub slots_released_digest: &'a str,
}

impl Service {
    /// Obtain a reconciliation challenge after an explicit Stop, never merely
    /// because a project reopened. This call does not release or claim work.
    pub fn stop_target(&self, stream: &str) -> Result<StopTarget, Error> {
        if self.scheduler.is_active(stream) {
            return Err(Error::Conflict);
        }
        let p = self.store.read::<Project>()?.state;
        if !p.executions.contains_key(stream) {
            return Err(Error::Conflict);
        }
        let m = p
            .missions
            .iter()
            .find(|m| m.id() == stream)
            .ok_or(Error::Conflict)?;
        let target = StopTarget::from_fence(&self.id, m)?;
        if self.store.outstanding(stream)? != [target.step_id.as_str()] {
            return Err(Error::Conflict);
        }
        Ok(target)
    }

    /// Discharge one stale, terminal handoff. The transaction cannot retry,
    /// resume, accept a result, mint an approval, or mark a live step quiet.
    /// Duplicate evidence returns the original durable revision.
    pub fn reconcile_stopped_step(
        &mut self,
        stream: &str,
        proof: StopEvidence<'_>,
    ) -> Result<Replay, Error> {
        if self.scheduler.is_active(stream) {
            return Err(Error::Conflict);
        }
        let evidence = [
            proof.scope_digest,
            proof.terminal_digest,
            proof.slots_released_digest,
        ];
        if !evidence.iter().all(|s| receipt(s))
            || proof.terminal_digest == proof.slots_released_digest
            || evidence[1..].contains(&proof.scope_digest)
        {
            return Err(Error::Invalid);
        }
        let envelope = ("slp.stop.v1", &self.id, stream, evidence);
        let receipt = sha256(&serde_json::to_vec(&envelope)?);
        // One terminal observation cannot settle a second step, or be reused
        // with a different slot observation. Derive the target again under CAS.
        let committed = self.store.mutate(
            "slp-stop-reconciler-v1",
            proof.terminal_digest,
            &envelope,
            |snap: &mut Snapshot<Project>, tx| {
                let p = &mut snap.state;
                let exec = p.executions.get_mut(stream).ok_or(Error::Conflict)?;
                let m = p
                    .missions
                    .iter_mut()
                    .find(|m| m.id() == stream)
                    .ok_or(Error::Conflict)?;
                let target = StopTarget::from_fence(&self.id, m)?;
                if proof.scope_digest != target.scope_digest
                    || tx.settle(stream, &target.step_id, target.generation, &receipt)?
                    || !tx.quiet(stream)?
                {
                    // Any outstanding sibling or a current-generation receipt
                    // rolls the attempted settlement back with the snapshot.
                    return Err(Error::Conflict);
                }
                let action = Action::Quiesced {
                    generation: m.generation(),
                    stopped_intents: m.pending().values().cloned().collect(),
                };
                m.apply_as(Principal::Reconciler, m.revision(), action)
                    .map_err(decision)?;
                if exec.error.as_deref() == Some(UNCERTAIN) {
                    exec.error = None;
                }
                p.advisor.mission_changed(OWNER, &self.id, &p.profiles, m);
                Ok(())
            },
        )?;
        if let Replay::New(revision) = committed {
            self.revisions.send_replace(revision);
        }
        Ok(committed)
    }
}

fn receipt(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && hex.bytes().any(|b| b != b'0')
    })
}
