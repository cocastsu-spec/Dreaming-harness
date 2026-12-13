mod launch;
use crate::{protocol, valid, Binding, Dispatch, Provider, ProviderError as Error, SendPermit};
pub use launch::{LaunchInput, PreparedTurn};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Session lifecycle is separate from both SLP task and product acceptance state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Starting,
    Running,
    Fenced,
    Stopped,
}

/// Approval IDs from native JSON-RPC may be numbers or opaque strings.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub request: RequestId,
    pub action_digest: String,
    pub turn_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Pending {
    approval: Approval,
    answered: Option<bool>,
    resolved: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProviderSession {
    binding: Binding,
    intent_id: String,
    generation: u64,
    phase: Phase,
    turn_id: Option<String>,
    approvals: Vec<Pending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch: Option<launch::LaunchPin>,
    #[serde(default)]
    handoff_attempted: bool,
}

impl ProviderSession {
    /// The resulting Starting state and the host's claimed effect must commit
    /// atomically before the worker sends its frame. Restore, don't resend, on crash.
    pub fn begin(
        kind: &str,
        intent_id: &str,
        generation: u64,
        payload: &Value,
        permit: &SendPermit,
    ) -> Result<(Self, Dispatch), Error> {
        let frame = crate::dispatch(kind, intent_id, generation, payload, permit)?;
        Ok((Self::starting(permit), frame))
    }
    fn starting(permit: &SendPermit) -> Self {
        Self {
            binding: permit.binding.clone(),
            intent_id: permit.intent_id.clone(),
            generation: permit.generation,
            phase: Phase::Starting,
            turn_id: None,
            approvals: vec![],
            launch: None,
            handoff_attempted: false,
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn pending_approvals(&self) -> impl Iterator<Item = &Approval> {
        self.approvals
            .iter()
            .filter(|p| !p.resolved && p.answered.is_none() && self.phase == Phase::Running)
            .map(|p| &p.approval)
    }

    /// Only a proven native start (or equivalent reconciliation) binds a turn.
    /// A start racing with Stop may furnish the interrupt target, never a new run.
    pub fn started(
        &mut self,
        source: &Binding,
        intent_id: &str,
        turn_id: &str,
    ) -> Result<(), Error> {
        if source != &self.binding || self.intent_id != intent_id || !valid(turn_id) {
            return Err(Error::Denied);
        }
        if self.phase == Phase::Stopped || self.turn_id.as_deref().is_some_and(|id| id != turn_id) {
            return Err(Error::Stale);
        }
        self.turn_id = Some(turn_id.to_owned());
        if self.phase == Phase::Starting {
            self.phase = Phase::Running;
        }
        Ok(())
    }

    /// Commit the fence before issuing any cancellation. A retry cannot advance
    /// generation again or pretend the admitted effect is already quiescent.
    pub fn fence(&mut self, generation: u64) -> Result<(), Error> {
        if matches!(self.phase, Phase::Fenced | Phase::Stopped)
            && generation.checked_add(1) == Some(self.generation)
        {
            return Ok(());
        }
        if generation != self.generation || !matches!(self.phase, Phase::Starting | Phase::Running)
        {
            return Err(Error::Stale);
        }
        self.generation = generation.checked_add(1).ok_or(Error::Invalid)?;
        self.phase = Phase::Fenced;
        Ok(())
    }

    /// For a fresh adapter, require both a pinned start and a matching active read.
    /// A failed read returns Unknown; it never removes the Stop fence.
    pub fn interrupt(
        &self,
        source: &Binding,
        active_turn: Option<&str>,
        request_id: &str,
    ) -> Result<Dispatch, Error> {
        if self.phase != Phase::Fenced || source != &self.binding || !valid(request_id) {
            return Err(Error::Denied);
        }
        let expected = self.turn_id.as_deref().ok_or(Error::Unknown)?;
        if active_turn.ok_or(Error::Unknown)? != expected {
            return Err(Error::Stale);
        }
        protocol::interrupt(source, expected, request_id)
    }

    /// A terminal turn is not proof that its commands or children have settled.
    pub fn settle(
        &mut self,
        source: &Binding,
        turn_id: &str,
        quiescent: bool,
    ) -> Result<(), Error> {
        if source != &self.binding || self.turn_id.as_deref() != Some(turn_id) {
            return Err(Error::Stale);
        }
        if !quiescent {
            return Err(Error::Unknown);
        }
        self.phase = match self.phase {
            Phase::Running | Phase::Idle => Phase::Idle,
            Phase::Fenced | Phase::Stopped => Phase::Stopped,
            Phase::Starting => return Err(Error::Unknown),
        };
        self.approvals.clear();
        Ok(())
    }

    pub fn observe_approval(&mut self, source: &Binding, approval: Approval) -> Result<(), Error> {
        if source != &self.binding
            || self.phase != Phase::Running
            || self.turn_id.as_deref() != Some(&approval.turn_id)
        {
            return Err(Error::Stale);
        }
        if !super::protocol::pinned_digest(&approval.action_digest)
            || matches!(&approval.request,RequestId::Text(t) if !valid(t))
        {
            return Err(Error::Invalid);
        }
        if let Some(existing) = self
            .approvals
            .iter()
            .find(|p| p.approval.request == approval.request)
        {
            return if existing.approval == approval {
                Ok(())
            } else {
                Err(Error::DuplicateConflict)
            };
        }
        self.approvals.push(Pending {
            approval,
            answered: None,
            resolved: false,
        });
        Ok(())
    }

    /// A server-side decision, not mode emulation. The host must authorize the actor
    /// on the exact action. Record this once in the durable outbox *before* sending.
    pub fn decide_codex(
        &mut self,
        binding: &Binding,
        generation: u64,
        approval: &Approval,
        allow: bool,
    ) -> Result<Value, Error> {
        if self.binding.provider != Provider::Codex {
            return Err(Error::Unsupported);
        }
        if self.phase != Phase::Running || generation != self.generation || binding != &self.binding
        {
            return Err(Error::Stale);
        }
        let pending = self
            .approvals
            .iter_mut()
            .find(|p| &p.approval == approval)
            .ok_or(Error::Denied)?;
        if pending.answered.is_some() || pending.resolved {
            return Err(Error::Stale);
        }
        pending.answered = Some(allow);
        Ok(
            json!({"id":approval.request,"result":{"decision":if allow {"accept"} else {"decline"}}}),
        )
    }

    pub fn resolved(&mut self, binding: &Binding, id: &RequestId) -> Result<(), Error> {
        if binding != &self.binding {
            return Err(Error::Denied);
        }
        let pending = self
            .approvals
            .iter_mut()
            .find(|p| &p.approval.request == id)
            .ok_or(Error::Stale)?;
        pending.resolved = true;
        Ok(())
    }
}
