//! Offline authorization evidence. No tool, model, network, or script execution.
#![forbid(unsafe_code)]

fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope<'a> {
    project: &'a str,
    tab: &'a str,
    generation: u64,
}

impl<'a> Scope<'a> {
    pub fn new(project: &'a str, tab: &'a str, generation: u64) -> Option<Self> {
        (safe_id(project) && safe_id(tab) && generation != 0).then_some(Self {
            project,
            tab,
            generation,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key<'a> {
    namespace: &'a str,
    tool: &'a str,
}

impl<'a> Key<'a> {
    pub fn new(namespace: &'a str, tool: &'a str) -> Option<Self> {
        (safe_id(namespace) && safe_id(tool)).then_some(Self { namespace, tool })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Available,
    Deferred,
    Denied,
    Revoked,
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub scope: Scope<'a>,
    pub key: Key<'a>,
    pub state: Visibility,
}

/// Pure status lookup on a locally supplied snapshot. Never declares or dispatches tools.
/// Absent entries, other scopes, and contradictory duplicate entries disclose no state.
pub fn visibility(scope: Scope<'_>, key: Key<'_>, snapshot: &[Entry<'_>]) -> Visibility {
    let mut matches = snapshot
        .iter()
        .filter(|entry| entry.scope == scope && entry.key == key);
    match (matches.next(), matches.next()) {
        (Some(entry), None) => entry.state,
        _ => Visibility::Unknown,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiptId<'a> {
    scope: Scope<'a>,
    id: &'a str,
}

impl<'a> ReceiptId<'a> {
    pub fn new(scope: Scope<'a>, id: &'a str) -> Option<Self> {
        safe_id(id).then_some(Self { scope, id })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Completed { bytes: usize },
    Cancelled,
    RejectedOverLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    ScopeOrIdMismatch,
    AlreadyTerminal,
}

#[derive(Debug)]
pub struct Receipt<'a> {
    id: ReceiptId<'a>,
    max_bytes: usize,
    state: State,
}

impl<'a> Receipt<'a> {
    /// The limit is a qualification byte count, not a product token limit.
    /// The 64 KiB ceiling bounds the policy input, not any producer allocation.
    pub fn new(id: ReceiptId<'a>, max_bytes: usize) -> Option<Self> {
        (1..=64 * 1024).contains(&max_bytes).then_some(Self {
            id,
            max_bytes,
            state: State::Pending,
        })
    }

    pub fn state(&self, id: ReceiptId<'_>) -> Result<State, Error> {
        if self.id != id {
            return Err(Error::ScopeOrIdMismatch);
        }
        Ok(self.state)
    }

    fn pending(&self, id: ReceiptId<'_>) -> Result<(), Error> {
        match self.state(id)? {
            State::Pending => Ok(()),
            _ => Err(Error::AlreadyTerminal),
        }
    }

    /// Record the size of an already received, harmless fixture result; no body is retained.
    pub fn record_size(&mut self, id: ReceiptId<'_>, bytes: usize) -> Result<State, Error> {
        self.pending(id)?;
        self.state = if bytes <= self.max_bytes {
            State::Completed { bytes }
        } else {
            State::RejectedOverLimit
        };
        Ok(self.state)
    }

    /// Qualification witness only: does not send a cancellation to any worker.
    pub fn mark_cancelled(&mut self, id: ReceiptId<'_>) -> Result<State, Error> {
        self.pending(id)?;
        self.state = State::Cancelled;
        Ok(self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_scope_only_and_no_lookup_side_effects() {
        let scope = Scope::new("demo", "tab-1", 1).unwrap();
        let key = Key::new("local", "inspect").unwrap();
        let rows = [Entry {
            scope,
            key,
            state: Visibility::Deferred,
        }];
        for other in [
            Scope::new("another", "tab-1", 1).unwrap(),
            Scope::new("demo", "tab-2", 1).unwrap(),
            Scope::new("demo", "tab-1", 2).unwrap(),
        ] {
            assert_eq!(visibility(other, key, &rows), Visibility::Unknown);
        }
        assert_eq!(
            visibility(scope, Key::new("other", "inspect").unwrap(), &rows),
            Visibility::Unknown
        );
        assert_eq!(visibility(scope, key, &rows), Visibility::Deferred);
        assert_eq!(visibility(scope, key, &rows), Visibility::Deferred);
    }

    #[test]
    fn statuses_remain_distinct_and_duplicate_state_is_unknown() {
        let scope = Scope::new("demo", "tab-1", 1).unwrap();
        let key = Key::new("local", "inspect").unwrap();
        for state in [
            Visibility::Available,
            Visibility::Deferred,
            Visibility::Denied,
            Visibility::Revoked,
            Visibility::Unknown,
        ] {
            let row = Entry { scope, key, state };
            assert_eq!(visibility(scope, key, &[row]), state);
            assert_eq!(visibility(scope, key, &[row, row]), Visibility::Unknown);
        }
    }

    #[test]
    fn foreign_id_cannot_observe_or_modify_and_cancel_does_not_accept_late_result() {
        let scope = Scope::new("demo", "tab-1", 2).unwrap();
        let id = ReceiptId::new(scope, "request-1").unwrap();
        let mut r = Receipt::new(id, 8).unwrap();
        let stale =
            ReceiptId::new(Scope::new("demo", "tab-1", 1).unwrap(), "request-1").unwrap();
        for other in [stale, ReceiptId::new(scope, "request-2").unwrap()] {
            assert_eq!(r.state(other), Err(Error::ScopeOrIdMismatch));
            assert_eq!(r.mark_cancelled(other), Err(Error::ScopeOrIdMismatch));
            assert_eq!(r.record_size(other, 0), Err(Error::ScopeOrIdMismatch));
        }
        assert_eq!(r.state(id), Ok(State::Pending));
        assert_eq!(r.mark_cancelled(id), Ok(State::Cancelled));
        assert_eq!(r.record_size(id, 1), Err(Error::AlreadyTerminal));
        assert_eq!(r.mark_cancelled(id), Err(Error::AlreadyTerminal));
        assert_eq!(r.state(id), Ok(State::Cancelled));
    }

    #[test]
    fn byte_limit_rejects_oversized_result_and_terminal_state_stays_unchanged() {
        let id = ReceiptId::new(Scope::new("demo", "other", 1).unwrap(), "a").unwrap();
        assert!(Receipt::new(id, 0).is_none());
        assert!(Receipt::new(id, 64 * 1024 + 1).is_none());
        let mut bound = Receipt::new(id, 2).unwrap();
        assert_eq!(bound.record_size(id, "é".len()), Ok(State::Completed { bytes: 2 }));
        assert_eq!(bound.mark_cancelled(id), Err(Error::AlreadyTerminal));
        let mut over = Receipt::new(id, 2).unwrap();
        assert_eq!(over.record_size(id, usize::MAX), Ok(State::RejectedOverLimit));
        assert_eq!(over.record_size(id, 2), Err(Error::AlreadyTerminal));
        assert_eq!(over.state(id), Ok(State::RejectedOverLimit));
    }

    #[test]
    fn malformed_identity_rejected_at_the_boundary() {
        for bad in ["", "local/other", "line\nbreak", "é", &"n".repeat(65)] {
            assert!(Scope::new(bad, "tab", 1).is_none());
            assert!(Key::new("namespace", bad).is_none());
        }
        assert!(Scope::new("demo", "tab", 0).is_none());
    }
}
