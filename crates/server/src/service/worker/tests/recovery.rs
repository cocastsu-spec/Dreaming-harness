//! Exercise production SQLite fences and Service transitions. No provider,
//! process-tree monitor, or claim of verified native execution in these tests.
use super::*;

const STREAM: &str = "work%3A1";

fn reopen(root: &TempDir, service: Service) -> Service {
    drop(service);
    Service::open(&root.path().join("data"), &root.path().join("project")).unwrap()
}

fn fenced() -> (TempDir, Service, StopTarget) {
    let (root, mut service, id) = fixture();
    service.store.dispatch(&id, |_| ()).unwrap();
    let mut service = reopen(&root, service);
    assert!(service.stop_target(STREAM).is_err());
    assert_eq!(stop(&mut service).missions[0].status, "stopping");
    let target = service.stop_target(STREAM).unwrap();
    assert_eq!(target.project_id, service.id);
    assert_eq!(target.mission_id, STREAM);
    assert_eq!((target.generation, target.revision), (1, 1));
    assert_eq!(target.step_id, id);
    (root, service, target)
}

fn settle(service: &mut Service, target: &StopTarget) -> Result<Replay, Error> {
    service.reconcile_stopped_step(
        STREAM,
        StopEvidence {
            scope_digest: &target.scope_digest,
            terminal_digest: &sha256(b"fixture terminal"),
            slots_released_digest: &sha256(b"fixture slots"),
        },
    )
}

#[test]
fn stop_after_restart_settles_only_once_even_after_second_reopen() {
    let (root, service, target) = fenced();
    let mut service = reopen(&root, service);
    assert_eq!(service.stop_target(STREAM).unwrap(), target);
    let mut revisions = service.subscribe();
    let next = service.view().unwrap().revision + 1;
    assert_eq!(settle(&mut service, &target).unwrap(), Replay::New(next));
    assert_eq!(*revisions.borrow_and_update(), next);
    assert_eq!(
        settle(&mut service, &target).unwrap(),
        Replay::Duplicate(next)
    );
    assert!(!revisions.has_changed().unwrap());
    let mut service = reopen(&root, service);
    assert_eq!(
        settle(&mut service, &target).unwrap(),
        Replay::Duplicate(next)
    );
    assert!(service.stop_target(STREAM).is_err());
    let w = service.view().unwrap();
    assert_eq!(w.revision, next);
    let m = &w.missions[0];
    assert_eq!(m.status, "stopped");
    assert_eq!((m.generation, m.revision), (2, 3));
    let exec = m.execution.as_ref().unwrap();
    assert_eq!(exec.phase, "stopped");
    assert!(exec.receipt.is_none() && exec.approval.is_none());
    assert!(service.store.outstanding(STREAM).unwrap().is_empty());
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    assert!(service
        .store
        .dispatch(&target.step_id, |_| panic!("replayed"))
        .is_err());
}

#[test]
fn unknown_delivery_needs_a_real_stop_and_two_distinct_observations() {
    let (_root, mut service, id) = fixture();
    service.store.dispatch(&id, |_| ()).unwrap();
    service
        .finish_step(&id, STREAM, 1, 1, Err(UNCERTAIN))
        .unwrap();
    assert!(service.stop_target(STREAM).is_err());
    let terminal = sha256(b"process");
    let slots = sha256(b"slots");
    fn valid<'a>(scope: &'a str, terminal: &'a str, slots: &'a str) -> StopEvidence<'a> {
        StopEvidence {
            scope_digest: scope,
            terminal_digest: terminal,
            slots_released_digest: slots,
        }
    }
    assert!(service
        .reconcile_stopped_step(STREAM, valid(&sha256(b"pre-stop"), &terminal, &slots))
        .is_err());
    let before = stop(&mut service).revision;
    let target = service.stop_target(STREAM).unwrap();
    let scope = target.scope_digest.as_str();
    let no_observation = format!("sha256:{}", "0".repeat(64));
    for (t, s) in [
        ("", slots.as_str()),
        (terminal.as_str(), ""),
        (&terminal, &terminal),
        (scope, &slots),
        (&terminal, scope),
        (&no_observation, &slots),
        (&terminal, &no_observation),
        ("shutdown timeout", &slots),
        (&terminal, "read timeout"),
        (&terminal[7..], &slots),
        (&terminal, &slots.to_ascii_uppercase()),
    ] {
        assert!(matches!(
            service.reconcile_stopped_step(STREAM, valid(scope, t, s)),
            Err(Error::Invalid)
        ));
        assert_eq!(service.stop_target(STREAM).unwrap(), target);
    }
    assert_eq!(service.view().unwrap().revision, before);
    service
        .reconcile_stopped_step(STREAM, valid(scope, &terminal, &slots))
        .unwrap();
    let w = service.view().unwrap();
    assert_eq!(w.missions[0].status, "stopped");
    assert!(w.missions[0].execution.as_ref().unwrap().error.is_none());
}

#[test]
fn different_project_or_changed_proof_cannot_consume_a_receipt() {
    let (_first, mut service, target) = fenced();
    let (_other, _different_service, foreign) = fenced();
    assert_eq!(target.step_id, foreign.step_id);
    assert_ne!(target.scope_digest, foreign.scope_digest);
    assert!(matches!(
        settle(&mut service, &foreign),
        Err(Error::Conflict)
    ));
    assert_eq!(service.stop_target(STREAM).unwrap(), target);
    let revision = service.view().unwrap().revision;
    assert_eq!(
        settle(&mut service, &target).unwrap(),
        Replay::New(revision + 1)
    );
    let reused = StopEvidence {
        scope_digest: &target.scope_digest,
        terminal_digest: &sha256(b"fixture terminal"),
        slots_released_digest: &sha256(b"substituted"),
    };
    assert!(matches!(
        service.reconcile_stopped_step(STREAM, reused),
        Err(Error::Conflict)
    ));
    assert_eq!(service.view().unwrap().revision, revision + 1);
}

#[test]
fn unexpected_outstanding_sibling_rolls_back_the_whole_transaction() {
    let (root, mut service, target) = fenced();
    service
        .store
        .mutate::<Project>(OWNER, "extra", &"fixture", |_, tx| {
            tx.enqueue(STREAM, 2, "extra", KIND, &3_u64)
        })
        .unwrap();
    service.store.dispatch("extra", |_| ()).unwrap();
    assert!(service.stop_target(STREAM).is_err());
    let before = service.view().unwrap().revision;
    assert!(matches!(
        settle(&mut service, &target),
        Err(Error::Conflict)
    ));
    let service = reopen(&root, service);
    let ids = service.store.outstanding(STREAM).unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&target.step_id));
    let w = service.view().unwrap();
    assert_eq!(w.revision, before);
    assert_eq!(w.missions[0].status, "stopping");
    assert_eq!(w.missions[0].execution.as_ref().unwrap().phase, "recovery");
}

#[test]
fn revocation_allows_only_terminal_cleanup_not_resumption_or_client_override() {
    let (_root, mut service, target) = fenced();
    let mut cmd = Command {
        request_id: "override".into(),
        action: "mission.reconcile".into(),
        project_id: service.id.clone(),
        mission_id: Some(STREAM.into()),
        generation: Some(2),
        expected_revision: Some(2),
        payload: json!({"scope":target.scope_digest,"status":"stopped"}),
    };
    assert!(service.command(cmd.clone()).is_err());
    cmd.action = "profile.archive".into();
    cmd.request_id = "archive".into();
    cmd.mission_id = None;
    cmd.generation = None;
    cmd.expected_revision = Some(service.view().unwrap().revision);
    cmd.payload = json!({"id":"lead","profileVersion":1});
    service.command(cmd).unwrap();
    assert_eq!(service.stop_target(STREAM).unwrap(), target);
    settle(&mut service, &target).unwrap();
    let p = service.store.read::<Project>().unwrap().state;
    assert!(!p.executions.get(STREAM).unwrap().plan.current(&p.profiles));
    assert_eq!(p.missions[0].status(), Status::Stopped);
    assert!(p.missions[0].pending().is_empty());
    assert!(service.store.next_queued(KIND).unwrap().is_none());
}

#[test]
fn a_live_owner_always_wins_over_out_of_band_recovery() {
    let (_root, mut service, target) = fenced();
    let flag = Arc::new(AtomicBool::new(false));
    service.scheduler.active.insert(
        STREAM.into(),
        Active {
            cancel: flag.clone(),
            parallel: false,
        },
    );
    assert!(matches!(service.stop_target(STREAM), Err(Error::Conflict)));
    assert!(matches!(
        settle(&mut service, &target),
        Err(Error::Conflict)
    ));
    assert!(!flag.load(Ordering::Acquire));
    assert_eq!(service.store.outstanding(STREAM).unwrap(), [target.step_id]);
}

#[test]
fn recheck_the_durable_intent_set_not_just_the_step_key() {
    let (_root, mut service, target) = fenced();
    // Simulate an inconsistent restore with the original revision tokens
    // but a different role obligation under the same effect key.
    service
        .store
        .mutate::<Project>(OWNER, "restore", &"fixture", |snap, _| {
            let m = &mut snap.state.missions[0];
            let mut value = serde_json::to_value(&*m)?;
            value["pending"][""] = json!(sha256(b"another-intent"));
            *m = serde_json::from_value(value)?;
            Ok(())
        })
        .unwrap();
    let after = service.stop_target(STREAM).unwrap();
    assert_eq!(after.step_id, target.step_id);
    assert_ne!(after.scope_digest, target.scope_digest);
    assert!(matches!(
        settle(&mut service, &target),
        Err(Error::Conflict)
    ));
    assert_eq!(service.stop_target(STREAM).unwrap(), after);
}

#[test]
fn recovery_neither_blocks_nor_cancels_an_unrelated_live_mission() {
    let (_root, mut service, target) = fenced();
    let flag = Arc::new(AtomicBool::new(false));
    service.scheduler.active.insert(
        "parallel".into(),
        Active {
            cancel: flag.clone(),
            parallel: true,
        },
    );
    assert_eq!(service.stop_target(STREAM).unwrap(), target);
    settle(&mut service, &target).unwrap();
    assert!(service.scheduler.is_active("parallel"));
    assert!(!flag.load(Ordering::Acquire));
    let stopped = service.view().unwrap().revision;
    assert!(matches!(
        service.finish_step(&target.step_id, STREAM, 1, 1, Err("late failure")),
        Err(Error::Conflict)
    ));
    assert_eq!(service.view().unwrap().revision, stopped);
    assert!(service.scheduler.is_active("parallel"));
}
