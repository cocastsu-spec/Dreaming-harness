//! One-shot in-memory staged preview admission and release. Session, grant and
//! ticket identities are process-local, not serializable or accepted from IPC.
//! No acquisition, UI, delivery, or provider wiring.
use super::staged_diff::{Binding, Grant, Preview, Rejection};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

pub(super) struct Session(Arc<()>);
pub(super) struct Ticket(Arc<Proof>);

struct Proof {
    grant: Arc<Grant>,
    binding: Binding,
}

struct Running {
    proof: Arc<Proof>,
    cancelled: bool,
}

struct State {
    session: Arc<()>,
    grant: Option<Arc<Grant>>,
    pending: Option<Weak<Proof>>,
    running: Option<Running>,
}

pub(super) struct TicketGuard(Mutex<State>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Denied,
    Busy,
    Unavailable,
}

fn active(state: &State, session: &Session) -> Result<(), Refusal> {
    if Arc::ptr_eq(&state.session, &session.0) {
        Ok(())
    } else {
        Err(Refusal::Denied)
    }
}

impl TicketGuard {
    pub(super) fn new() -> (Self, Session) {
        let session = Arc::new(());
        let guard = Self(Mutex::new(State {
            session: session.clone(),
            grant: None,
            pending: None,
            running: None,
        }));
        (guard, Session(session))
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, Refusal> {
        self.0.lock().map_err(|_| Refusal::Unavailable)
    }

    /// Replacing the trusted host/session discards pending authorization and
    /// logically cuts any running attempt. Keep its slot until it unwinds.
    pub(super) fn rotate(&self, session: &Session) -> Result<Session, Refusal> {
        let mut state = self.lock()?;
        active(&state, session)?;
        let next = Arc::new(());
        state.session = next.clone();
        state.grant = None;
        state.pending = None;
        Ok(Session(next))
    }

    /// Only the trusted host can update independent content authority. Every
    /// update installs a fresh identity, even if the Grant fields are equal.
    pub(super) fn set_grant(&self, session: &Session, grant: Option<Grant>) -> Result<(), Refusal> {
        let mut state = self.lock()?;
        active(&state, session)?;
        state.grant = grant.map(Arc::new);
        state.pending = None;
        Ok(())
    }

    pub(super) fn issue(&self, session: &Session, binding: Binding) -> Result<Ticket, Refusal> {
        let mut state = self.lock()?;
        active(&state, session)?;
        let grant = state.grant.as_ref().ok_or(Refusal::Denied)?;
        if **grant != binding.grant {
            return Err(Refusal::Denied);
        }
        if state.pending.as_ref().and_then(Weak::upgrade).is_some() || state.running.is_some() {
            return Err(Refusal::Busy);
        }
        let proof = Arc::new(Proof { grant: grant.clone(), binding });
        state.pending = Some(Arc::downgrade(&proof));
        Ok(Ticket(proof))
    }

    pub(super) fn claim(&self, session: &Session, ticket: &Ticket) -> Result<Claim<'_>, Refusal> {
        let mut state = self.lock()?;
        active(&state, session)?;
        if state.running.is_some() {
            return Err(Refusal::Denied);
        }
        let proof = state.pending.as_ref().and_then(Weak::upgrade)
            .filter(|p| Arc::ptr_eq(p, &ticket.0))
            .ok_or(Refusal::Denied)?;
        // Updates to authority and session discard the pending slot. Retain
        // no pending authority after claim or after the owner drops its ticket.
        state.pending = None;
        state.running = Some(Running { proof: proof.clone(), cancelled: false });
        Ok(Claim { guard: self, proof: Some(proof) })
    }

    pub(super) fn cancel(&self, session: &Session, ticket: &Ticket) -> Result<(), Refusal> {
        let mut state = self.lock()?;
        active(&state, session)?;
        if state.pending.as_ref().and_then(Weak::upgrade)
            .is_some_and(|p| Arc::ptr_eq(&p, &ticket.0)) {
            state.pending = None;
            return Ok(());
        }
        if let Some(r) = state.running.as_mut().filter(|r| Arc::ptr_eq(&r.proof, &ticket.0)) {
            r.cancelled = true;
            return Ok(());
        }
        Err(Refusal::Denied)
    }
}

/// A move-only lease. The lease holds no state lock across reader work.
pub(super) struct Claim<'a> {
    guard: &'a TicketGuard,
    proof: Option<Arc<Proof>>,
}

impl Claim<'_> {
    pub(super) fn binding(&self) -> Binding {
        self.proof.as_ref().expect("live internal claim").binding
    }

    /// Completion linearizes at the shared mutex, regardless of success or
    /// any reader-derived error. A prior revoke, rotation or cancel suppresses
    /// the private result; a later revoke cannot recall an admitted result.
    /// No external delivery or I/O is performed under this lock.
    pub(super) fn release(
        mut self,
        private: Result<Preview, Rejection>,
    ) -> Result<Result<Preview, Rejection>, Refusal> {
        let proof = self.proof.take().ok_or(Refusal::Denied)?;
        let mut state = self.guard.lock()?;
        if !state.running.as_ref().is_some_and(|r| Arc::ptr_eq(&r.proof, &proof)) {
            return Err(Refusal::Denied);
        }
        let running = state.running.take().ok_or(Refusal::Denied)?;
        let permitted = !running.cancelled
            && state.grant.as_ref().is_some_and(|g| Arc::ptr_eq(g, &proof.grant));
        drop(state);
        if permitted { Ok(private) } else { Err(Refusal::Denied) }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Some(proof) = self.proof.take() {
            if let Ok(mut state) = self.guard.lock() {
                if state.running.as_ref().is_some_and(|r| Arc::ptr_eq(&r.proof, &proof)) {
                    state.running = None;
                }
            }
        }
    }
}
