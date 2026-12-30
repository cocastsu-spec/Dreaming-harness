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
    Draining,
    Fenced,
    Stopped,
}

/// Runtime observations, not browser input. A legacy T3 run ID has its own
/// namespace and need not equal the provider turn ID or the SLP intent ID.
#[derive(Clone, Copy)]
pub struct NativeTurn<'a> {
    pub binding: &'a Binding,
    pub intent_id: &'a str,
    pub run_id: Option<&'a str>,
    pub turn_id: &'a str,
}

/// A terminal run immediately revokes approval actions. It does not itself
/// release the process, the allocation, or a pending Stop obligation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalStatus {
    Completed,
    Interrupted,
    Cancelled,
    Failed,
    RolledBack,
}

/// Approval IDs from native JSON-RPC may be numbers or opaque strings.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

/// A server-side request can settle before the host projects its approval.
/// Persist both outcomes. At capacity, suspend approvals on this turn rather
/// than evicting an old ID (which would let a delayed callback reopen it).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resolution {
    Recorded,
    Suspended,
}
const EARLY_RESOLUTION_LIMIT: usize = 128;
// A separate cap for projected requests, including resolved and answered
// rows. Keep their exact IDs until quiescence: eviction would let a delayed
// duplicate reopen an old action. At capacity, only new distinct admissions
// are refused; existing decisions and resolution witnesses stay valid.
const PROJECTED_APPROVAL_LIMIT: usize = 256;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal: Option<TerminalStatus>,
    approvals: Vec<Pending>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    early_resolutions: Vec<RequestId>,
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
            native_run_id: None,
            terminal: None,
            approvals: vec![],
            early_resolutions: vec![],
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
    fn approvals_suspended(&self) -> bool {
        self.early_resolutions.len() >= EARLY_RESOLUTION_LIMIT
    }
    pub fn pending_approvals(&self) -> impl Iterator<Item = &Approval> {
        self.approvals
            .iter()
            .filter(|p| {
                !p.resolved
                    && p.answered.is_none()
                    && self.phase == Phase::Running
                    && !self.approvals_suspended()
            })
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
        self.observe_start(NativeTurn {
            binding: source,
            intent_id,
            run_id: None,
            turn_id,
        })
    }

    /// Bind the run on its first authoritative observation. Never infer, URL
    /// decode, or replace a supplied run ID during delayed callbacks.
    pub fn observe_start(&mut self, turn: NativeTurn<'_>) -> Result<(), Error> {
        if turn.binding != &self.binding
            || self.intent_id != turn.intent_id
            || !valid(turn.turn_id)
            || turn.run_id.is_some_and(|id| !valid(id))
        {
            return Err(Error::Denied);
        }
        if !matches!(self.phase, Phase::Starting | Phase::Running | Phase::Fenced)
            || self.terminal.is_some()
            || self.turn_id.as_deref().is_some_and(|id| {
                id != turn.turn_id || self.native_run_id.as_deref() != turn.run_id
            })
        {
            return Err(Error::Stale);
        }
        self.native_run_id = turn.run_id.map(str::to_owned);
        self.turn_id = Some(turn.turn_id.to_owned());
        if self.phase == Phase::Starting {
            self.phase = Phase::Running;
        }
        Ok(())
    }

    pub fn native_run_id(&self) -> Option<&str> {
        self.native_run_id.as_deref()
    }

    fn owns(&self, turn: NativeTurn<'_>) -> bool {
        turn.binding == &self.binding
            && self.intent_id == turn.intent_id
            && self.turn_id.as_deref() == Some(turn.turn_id)
            && self.native_run_id.as_deref() == turn.run_id
    }

    /// Transport event or reconciled run status, never an inference from a
    /// failed read. Drain outstanding commands separately from the turn.
    pub fn observe_terminal(
        &mut self,
        turn: NativeTurn<'_>,
        status: TerminalStatus,
    ) -> Result<(), Error> {
        if !self.owns(turn) {
            return Err(Error::Stale);
        }
        if let Some(prior) = self.terminal {
            return if prior == status {
                Ok(())
            } else {
                Err(Error::DuplicateConflict)
            };
        }
        self.phase = match self.phase {
            Phase::Running => Phase::Draining,
            Phase::Fenced => Phase::Fenced,
            _ => return Err(Error::Stale),
        };
        self.terminal = Some(status);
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
        if generation != self.generation
            || !matches!(
                self.phase,
                Phase::Starting | Phase::Running | Phase::Draining
            )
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
        if self.terminal.is_some() {
            return Err(Error::Stale);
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
        if self.native_run_id.is_some()
            || source != &self.binding
            || self.turn_id.as_deref() != Some(turn_id)
        {
            return Err(Error::Stale);
        }
        self.finish(quiescent)
    }

    /// A run-aware host must retain the same identity through process reaping.
    pub fn settle_run(&mut self, turn: NativeTurn<'_>, quiescent: bool) -> Result<(), Error> {
        if !self.owns(turn) {
            return Err(Error::Stale);
        }
        self.finish(quiescent)
    }

    fn finish(&mut self, quiescent: bool) -> Result<(), Error> {
        if !quiescent {
            return Err(Error::Unknown);
        }
        self.phase = match self.phase {
            Phase::Running | Phase::Draining | Phase::Idle => Phase::Idle,
            Phase::Fenced | Phase::Stopped => Phase::Stopped,
            Phase::Starting => return Err(Error::Unknown),
        };
        self.approvals.clear();
        self.early_resolutions.clear();
        Ok(())
    }

    pub fn observe_approval(&mut self, source: &Binding, approval: Approval) -> Result<(), Error> {
        if source != &self.binding
            || self.phase != Phase::Running
            || self.turn_id.as_deref() != Some(&approval.turn_id)
        {
            return Err(Error::Stale);
        }
        if self.approvals_suspended() {
            return Err(Error::Backpressure);
        }
        if self.early_resolutions.contains(&approval.request) {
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
        // Check this only after the existing exact duplicate/conflict
        // lookup. Do not evict a resolved row to make room, or suspend a
        // known pending decision merely because history is full.
        if self.approvals.len() >= PROJECTED_APPROVAL_LIMIT {
            return Err(Error::Backpressure);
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
        if self.approvals_suspended() {
            return Err(Error::Backpressure);
        }
        if self.early_resolutions.contains(&approval.request) {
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

    /// Feed authenticated Codex serverRequest/resolved notifications here.
    /// The host must match params.threadId to the observed binding, use the
    /// requestId as typed (not itemId/approvalId), and retain the original
    /// callback's intent, turn, run and generation. Never infer these from the
    /// newest active turn. A successful suspension must also be persisted.
    pub fn resolve_codex(
        &mut self,
        turn: NativeTurn<'_>,
        generation: u64,
        id: &RequestId,
    ) -> Result<Resolution, Error> {
        if self.binding.provider != Provider::Codex {
            return Err(Error::Unsupported);
        }
        if self.phase != Phase::Running || generation != self.generation || !self.owns(turn) {
            return Err(Error::Stale);
        }
        if matches!(id, RequestId::Text(t) if !valid(t)) {
            return Err(Error::Invalid);
        }
        if !self.resolve_pending(id)
            && !self.approvals_suspended()
            && !self.early_resolutions.contains(id)
        {
            self.early_resolutions.push(id.clone());
        }
        Ok(if self.approvals_suspended() {
            Resolution::Suspended
        } else {
            Resolution::Recorded
        })
    }

    /// Compatibility only for an already projected legacy request or late
    /// cleanup after the turn closes. Never insert an unscoped early receipt.
    pub fn resolved(&mut self, binding: &Binding, id: &RequestId) -> Result<(), Error> {
        if binding != &self.binding {
            return Err(Error::Denied);
        }
        if (self.phase == Phase::Running && self.native_run_id.is_some())
            || !self.resolve_pending(id)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    fn resolve_pending(&mut self, id: &RequestId) -> bool {
        if let Some(pending) = self
            .approvals
            .iter_mut()
            .find(|p| &p.approval.request == id)
        {
            pending.resolved = true;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod approval_capacity_tests {
    use super::*;

    fn active() -> (ProviderSession, SendPermit) {
        let permit = SendPermit {
            intent_id: "intent".into(),
            generation: 1,
            mission_id: "mission".into(),
            actor: "agent".into(),
            manifest_digest: "a".repeat(64),
            binding: Binding {
                provider: Provider::Codex,
                instance_id: "instance".into(),
                session_id: "session".into(),
                thread_id: "thread".into(),
            },
            model: "fixture-model".into(),
        };
        let mut session = ProviderSession::starting(&permit);
        session.observe_start(turn(&permit)).unwrap();
        (session, permit)
    }

    fn turn(permit: &SendPermit) -> NativeTurn<'_> {
        NativeTurn {
            binding: &permit.binding,
            intent_id: &permit.intent_id,
            run_id: Some("run"),
            turn_id: "turn",
        }
    }

    fn approval(request: RequestId) -> Approval {
        Approval {
            request,
            action_digest: "1".repeat(64),
            turn_id: "turn".into(),
        }
    }

    fn saved(session: &ProviderSession) -> Vec<u8> {
        serde_json::to_vec(session).unwrap()
    }

    fn fill_resolved_prefix(session: &mut ProviderSession, permit: &SendPermit) {
        for n in 0..PROJECTED_APPROVAL_LIMIT - 1 {
            let a = approval(RequestId::Number(n as i64));
            session.observe_approval(&permit.binding, a.clone()).unwrap();
            assert_eq!(
                session.resolve_codex(turn(permit), permit.generation, &a.request),
                Ok(Resolution::Recorded)
            );
        }
        assert_eq!(session.approvals.len(), PROJECTED_APPROVAL_LIMIT - 1);
    }

    #[test]
    fn projected_capacity_preserves_exact_duplicates_and_known_decisions() {
        let (mut session, permit) = active();
        fill_resolved_prefix(&mut session, &permit);
        // The numeric ID 0 already exists. Text "0" is a distinct ID.
        let last = approval(RequestId::Text("0".into()));
        session.observe_approval(&permit.binding, last.clone()).unwrap();
        assert_eq!(session.approvals.len(), PROJECTED_APPROVAL_LIMIT);
        assert_eq!(session.pending_approvals().collect::<Vec<_>>(), vec![&last]);

        let before = saved(&session);
        let fresh = approval(RequestId::Number(PROJECTED_APPROVAL_LIMIT as i64));
        assert_eq!(
            session.observe_approval(&permit.binding, fresh.clone()),
            Err(Error::Backpressure)
        );
        let old = approval(RequestId::Number(0));
        session.observe_approval(&permit.binding, old.clone()).unwrap();
        assert_eq!(session.pending_approvals().count(), 1);
        let mut changed = old.clone();
        changed.action_digest = "2".repeat(64);
        assert_eq!(
            session.observe_approval(&permit.binding, changed),
            Err(Error::DuplicateConflict)
        );
        assert_eq!(
            session.observe_approval(
                &permit.binding,
                approval(RequestId::Text(String::new())),
            ),
            Err(Error::Invalid)
        );
        let mut foreign = permit.binding.clone();
        foreign.session_id = "foreign".into();
        assert_eq!(
            session.observe_approval(&foreign, fresh.clone()),
            Err(Error::Stale)
        );
        assert_eq!(saved(&session), before);

        assert_eq!(
            session.decide_codex(&permit.binding, permit.generation, &last, true),
            Ok(serde_json::json!({"id":"0","result":{"decision":"accept"}}))
        );
        assert_eq!(
            session.decide_codex(&permit.binding, permit.generation, &last, false),
            Err(Error::Stale)
        );
        assert_eq!(
            session.resolve_codex(turn(&permit), permit.generation, &last.request),
            Ok(Resolution::Recorded)
        );
        let settled = saved(&session);
        let mut restored: ProviderSession = serde_json::from_slice(&settled).unwrap();
        restored.observe_approval(&permit.binding, last.clone()).unwrap();
        assert_eq!(restored.pending_approvals().count(), 0);
        assert_eq!(
            restored.observe_approval(&permit.binding, fresh),
            Err(Error::Backpressure)
        );
        assert_eq!(
            restored.decide_codex(&permit.binding, permit.generation, &last, true),
            Err(Error::Stale)
        );
        assert_eq!(saved(&restored), settled);
        restored.observe_terminal(turn(&permit), TerminalStatus::Completed).unwrap();
        assert_eq!(restored.settle_run(turn(&permit), false), Err(Error::Unknown));
        assert_eq!(restored.approvals.len(), PROJECTED_APPROVAL_LIMIT);
        restored.settle_run(turn(&permit), true).unwrap();
        assert_eq!(restored.phase(), &Phase::Idle);
        assert!(restored.approvals.is_empty());
    }

    #[test]
    fn oversized_legacy_history_is_not_truncated_or_reopened() {
        let (mut session, permit) = active();
        // Model a persisted history from the prior unbounded implementation.
        // The new bound is on admission, not a destructive serde migration.
        for n in 0..=PROJECTED_APPROVAL_LIMIT {
            session.approvals.push(Pending {
                approval: approval(RequestId::Number(n as i64)),
                answered: (n == 0).then_some(true),
                resolved: n != PROJECTED_APPROVAL_LIMIT,
            });
        }
        let historical = saved(&session);
        let mut restored: ProviderSession = serde_json::from_slice(&historical).unwrap();
        assert_eq!(restored.approvals.len(), PROJECTED_APPROVAL_LIMIT + 1);
        let old = approval(RequestId::Number(0));
        restored.observe_approval(&permit.binding, old.clone()).unwrap();
        assert_eq!(
            restored.decide_codex(&permit.binding, permit.generation, &old, false),
            Err(Error::Stale)
        );
        assert_eq!(
            restored.observe_approval(
                &permit.binding,
                approval(RequestId::Number(PROJECTED_APPROVAL_LIMIT as i64 + 1)),
            ),
            Err(Error::Backpressure)
        );
        assert_eq!(saved(&restored), historical);
        let pending = approval(RequestId::Number(PROJECTED_APPROVAL_LIMIT as i64));
        assert_eq!(restored.pending_approvals().collect::<Vec<_>>(), vec![&pending]);
        restored.decide_codex(&permit.binding, permit.generation, &pending, false).unwrap();
        assert_eq!(
            restored.resolve_codex(turn(&permit), permit.generation, &pending.request),
            Ok(Resolution::Recorded)
        );
        assert_eq!(restored.approvals.len(), PROJECTED_APPROVAL_LIMIT + 1);
        assert_eq!(restored.pending_approvals().count(), 0);
        restored.observe_terminal(turn(&permit), TerminalStatus::Completed).unwrap();
        restored.settle_run(turn(&permit), true).unwrap();
        assert!(restored.approvals.is_empty());
    }

    #[test]
    fn projected_capacity_keeps_early_resolution_pressure_separate() {
        let (mut session, permit) = active();
        fill_resolved_prefix(&mut session, &permit);
        let last = approval(RequestId::Number((PROJECTED_APPROVAL_LIMIT - 1) as i64));
        session.observe_approval(&permit.binding, last.clone()).unwrap();
        for n in 0..EARLY_RESOLUTION_LIMIT - 1 {
            assert_eq!(
                session.resolve_codex(
                    turn(&permit), permit.generation, &RequestId::Number(1000 + n as i64),
                ),
                Ok(Resolution::Recorded)
            );
        }
        assert!(!session.approvals_suspended());
        assert_eq!(session.pending_approvals().count(), 1);
        session.decide_codex(&permit.binding, permit.generation, &last, false).unwrap();
        assert_eq!(
            session.resolve_codex(turn(&permit), permit.generation, &last.request),
            Ok(Resolution::Recorded)
        );
        assert_eq!(
            session.resolve_codex(
                turn(&permit), permit.generation,
                &RequestId::Number(1000 + (EARLY_RESOLUTION_LIMIT - 1) as i64),
            ),
            Ok(Resolution::Suspended)
        );
        assert!(session.approvals_suspended());
        assert_eq!(session.early_resolutions.len(), EARLY_RESOLUTION_LIMIT);
        assert_eq!(session.approvals.len(), PROJECTED_APPROVAL_LIMIT);
        let before = saved(&session);
        assert_eq!(
            session.observe_approval(&permit.binding, last),
            Err(Error::Backpressure)
        );
        assert_eq!(saved(&session), before);
    }
}
