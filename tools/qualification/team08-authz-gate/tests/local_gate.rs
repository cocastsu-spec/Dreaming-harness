use std::cell::Cell;
use team08_authz_gate::{Decision, Error, Gate, Operation, Scope, State};

fn scope(p: &str, t: &str, g: u64) -> Scope {
    Scope::new(p, t, g).unwrap()
}

fn read() -> Operation {
    Operation::new("fixture.counter", b"read").unwrap()
}

#[test]
fn unknown_pending_and_denied_never_dispatch() {
    let sc = scope("project", "tab", 9);
    let op = read();
    let mut gate = Gate::new();
    let hits = Cell::new(0);
    let tool = |_: &Operation| hits.set(hits.get() + 1);
    assert_eq!(gate.state("a", &sc), State::Unknown);
    assert_eq!(
        gate.dispatch("a", &sc, &op, tool),
        Err(Error::Inactive(State::Unknown))
    );
    gate.register("a", sc.clone(), op.clone()).unwrap();
    assert_eq!(
        gate.dispatch("a", &sc, &op, tool),
        Err(Error::Inactive(State::Pending))
    );
    gate.decide("a", &sc, &op, Decision::Deny).unwrap();
    assert_eq!(gate.state("a", &sc), State::Denied);
    assert_eq!(
        gate.dispatch("a", &sc, &op, tool),
        Err(Error::Inactive(State::Denied))
    );
    assert_eq!(
        gate.decide("a", &sc, &op, Decision::AllowOnce),
        Err(Error::Inactive(State::Denied))
    );
    assert_eq!(hits.get(), 0);
}

#[test]
fn exact_scope_and_frozen_payload_are_checked_before_single_dispatch() {
    let sc = scope("project", "tab", 9);
    let op = read();
    let mut gate = Gate::new();
    gate.register("a", sc.clone(), op.clone()).unwrap();
    let changed = Operation::new("fixture.counter", b"write").unwrap();
    assert_eq!(
        gate.decide("a", &sc, &changed, Decision::AllowOnce),
        Err(Error::ChangedOperation)
    );
    gate.decide("a", &sc, &op, Decision::AllowOnce).unwrap();
    let hits = Cell::new(0);
    let counter = |_: &Operation| {
        hits.set(hits.get() + 1);
        hits.get()
    };
    for mismatch in [
        scope("other", "tab", 9),
        scope("project", "other", 9),
        scope("project", "tab", 8),
        scope("project", "tab", 10),
    ] {
        assert_eq!(gate.state("a", &mismatch), State::Unknown);
        assert_eq!(
            gate.dispatch("a", &mismatch, &op, counter),
            Err(Error::WrongScope)
        );
    }
    assert_eq!(
        gate.dispatch("a", &sc, &changed, counter),
        Err(Error::ChangedOperation)
    );
    let changed_tool = Operation::new("fixture.other", b"read").unwrap();
    assert_eq!(
        gate.dispatch("a", &sc, &changed_tool, counter),
        Err(Error::ChangedOperation)
    );
    assert_eq!(hits.get(), 0);
    assert_eq!(gate.state("a", &sc), State::EnabledOnce);
    assert_eq!(gate.dispatch("a", &sc, &op, counter), Ok(1));
    assert_eq!(
        gate.dispatch("a", &sc, &op, counter),
        Err(Error::Inactive(State::Used))
    );
    assert_eq!(hits.get(), 1);
}

#[test]
fn revocation_blocks_a_previously_approved_request_and_other_ids_do_not_alias() {
    let sc = scope("project", "tab", 9);
    let op = read();
    let mut gate = Gate::new();
    gate.register("a", sc.clone(), op.clone()).unwrap();
    gate.register("b", sc.clone(), op.clone()).unwrap();
    gate.decide("a", &sc, &op, Decision::AllowOnce).unwrap();
    assert_eq!(
        gate.revoke("a", &scope("project", "other", 9)),
        Err(Error::WrongScope)
    );
    gate.revoke("a", &sc).unwrap();
    gate.revoke("a", &sc).unwrap();
    assert_eq!(gate.state("a", &sc), State::Revoked);
    let counter = Cell::new(0);
    let tool = |_: &Operation| counter.set(counter.get() + 1);
    assert_eq!(
        gate.dispatch("a", &sc, &op, tool),
        Err(Error::Inactive(State::Revoked))
    );
    assert_eq!(
        gate.decide("a", &sc, &op, Decision::AllowOnce),
        Err(Error::Inactive(State::Revoked))
    );
    assert_eq!(
        gate.register("a", sc.clone(), op.clone()),
        Err(Error::DuplicateId)
    );
    assert_eq!(
        gate.dispatch("b", &sc, &op, tool),
        Err(Error::Inactive(State::Pending))
    );
    assert_eq!(counter.get(), 0);
}

#[test]
fn callback_failure_consumes_grant_before_any_retry() {
    let sc = scope("project", "tab", 9);
    let op = read();
    let mut gate = Gate::new();
    gate.register("a", sc.clone(), op.clone()).unwrap();
    gate.decide("a", &sc, &op, Decision::AllowOnce).unwrap();
    assert_eq!(gate.dispatch("a", &sc, &op, |_| Err::<(), _>("fixture")), Ok(Err("fixture")));
    assert_eq!(
        gate.dispatch("a", &sc, &op, |_| panic!("must not run")),
        Err::<(), _>(Error::Inactive(State::Used))
    );
}

#[test]
fn bounded_storage_fails_closed_and_does_not_evict_previous_ids() {
    let sc = scope("project", "tab", 9);
    let op = read();
    let mut gate = Gate::new();
    for n in 0..64 {
        gate.register(&format!("r{n}"), sc.clone(), op.clone()).unwrap();
    }
    assert_eq!(gate.register("overflow", sc.clone(), op.clone()), Err(Error::Full));
    assert_eq!(gate.state("overflow", &sc), State::Unknown);
    assert_eq!(gate.state("r0", &sc), State::Pending);
    assert_eq!(Scope::new("", "tab", 9), Err(Error::Invalid));
    assert_eq!(Operation::new("fixture.counter", &[]), Err(Error::Invalid));
}

#[test]
fn an_actual_disposable_canary_read_happens_only_after_its_own_grant() {
    use std::io::Write;

    let path = std::env::temp_dir().join(format!("dreaming-authz-canary-{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = Remove(path.clone());
    file.write_all(b"local qualification canary").unwrap();
    drop(file);

    let sc = scope("project", "tab", 9);
    let op = Operation::new("fixture.read", b"fixed-canary").unwrap();
    let reads = Cell::new(0);
    let tool = |request: &Operation| {
        assert_eq!(request, &op);
        reads.set(reads.get() + 1);
        std::fs::read(&path).unwrap()
    };
    let mut gate = Gate::new();
    gate.register("revoked", sc.clone(), op.clone()).unwrap();
    gate.register("allowed", sc.clone(), op.clone()).unwrap();
    gate.decide("revoked", &sc, &op, Decision::AllowOnce).unwrap();
    gate.decide("allowed", &sc, &op, Decision::AllowOnce).unwrap();
    gate.revoke("revoked", &sc).unwrap();

    assert_eq!(
        gate.dispatch("revoked", &sc, &op, tool),
        Err(Error::Inactive(State::Revoked))
    );
    assert_eq!(reads.get(), 0);
    assert_eq!(
        gate.dispatch("allowed", &sc, &op, tool).unwrap(),
        b"local qualification canary"
    );
    assert_eq!(reads.get(), 1);
}
