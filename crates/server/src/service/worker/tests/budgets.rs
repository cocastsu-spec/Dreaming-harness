//! Real owner, persisted queue, Stop/revocation fences and Git. Provider
//! decisions in the Git tests are fixtures; no CLI or credentials are used.
use super::*;
use std::time::Duration;

const FIRST: &str = "work%3A1";

fn limits() -> Value {
    json!({"version":1,"maxElapsedMs":60000,"maxTurns":12,"maxDepth":3,"parallelMissions":true})
}

pub(super) fn configure(service: &mut Service, body: Value) -> Result<(), Error> {
    let limits: Limits = serde_json::from_value(body)?;
    service
        .store
        .mutate::<Project>(OWNER, "limits", &"limits", |snap, _| {
            let execution = snap
                .state
                .executions
                .remove(FIRST)
                .unwrap()
                .with_limits(Some(limits))?;
            snap.state.executions.insert(FIRST.into(), execution);
            Ok(())
        })?;
    Ok(())
}

fn add(service: &mut Service, id: &str, parallel: bool) {
    add_with_lead(service, id, parallel, "lead");
}

fn add_with_lead(service: &mut Service, id: &str, parallel: bool, lead: &str) {
    let mut m = Mission::new(id.into(), "Another goal".into(), format!("lead:{id}"), 2).unwrap();
    let state = service.store.read::<Project>().unwrap().state;
    let plan = orchestration::start(
        &mut m,
        &state.profiles,
        lead,
        1,
        Path::new(&service.path),
        &service.data,
    )
    .unwrap();
    let limits = parallel.then(|| serde_json::from_value(limits()).unwrap());
    service
        .store
        .mutate::<Project>(OWNER, id, &id, |snap, tx| {
            tx.begin(id)?;
            let e = Execution::begin(tx, &m, plan)?.with_limits(limits)?;
            snap.state.executions.insert(id.into(), e);
            snap.state.missions.push(m);
            Ok(())
        })
        .unwrap();
}

fn claim(service: &mut Service) -> Option<Running> {
    service
        .claim_step(orchestration::Observe::silent())
        .unwrap()
}

async fn finish(service: &mut Service, mut job: Running) {
    let result = job.outcome().await;
    service
        .finish_step(&job.id, &job.stream, job.generation, job.revision, result)
        .unwrap();
}

#[test]
fn owner_budget_is_versioned_strict_and_optional() {
    let mut body = json!({"objective":"Fix","profileId":"lead","profileVersion":1});
    assert!(serde_json::from_value::<Start>(body.clone())
        .unwrap()
        .budget
        .is_none());
    body["budget"] = limits();
    assert!(serde_json::from_value::<Start>(body.clone())
        .unwrap()
        .budget
        .is_some());
    body["budget"]["extra"] = json!(true);
    assert!(serde_json::from_value::<Start>(body).is_err());
    let (_root, mut service, _) = fixture();
    for (key, value) in [
        ("version", json!(2)),
        ("maxTurns", json!(0)),
        ("maxDepth", json!(0)),
        ("maxDepth", json!(33)),
        ("maxElapsedMs", json!(0)),
        ("maxElapsedMs", json!(-1)),
        ("maxTurns", json!(1.5)),
        (
            "cost",
            json!({"maxUnits":1,"lead":2,"engineer":5,"reviewer":4}),
        ),
        (
            "cost",
            json!({"maxUnits":7,"lead":2,"engineer":0,"reviewer":4}),
        ),
        (
            "cost",
            json!({"maxUnits":7,"lead":2,"engineer":5,"reviewer":4,"extra":true}),
        ),
    ] {
        let mut v = limits();
        v[key] = value;
        assert!(configure(&mut service, v).is_err(), "{key}");
        let original = service.store.read::<Project>().unwrap().state;
        assert!(serde_json::to_value(&original.executions[FIRST])
            .unwrap()
            .get("budget")
            .is_none());
    }
}

#[tokio::test]
async fn fifo_two_slots_out_of_order_settlement_and_targeted_stop() {
    let (_root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    add(&mut s, "second", true);
    add(&mut s, "third", true);
    let first = claim(&mut s).unwrap();
    let second = claim(&mut s).unwrap();
    assert_eq!(first.stream, FIRST);
    assert_eq!(second.stream, "second");
    assert!(claim(&mut s).is_none());
    assert_eq!(s.scheduler.active.len(), 2);
    assert_eq!(
        stop(&mut s)
            .missions
            .iter()
            .find(|m| m.id == FIRST)
            .unwrap()
            .status,
        "stopping"
    );
    assert!(first.cancel.load(Ordering::Acquire));
    assert!(!second.cancel.load(Ordering::Acquire));
    finish(&mut s, second).await;
    let third = claim(&mut s).unwrap();
    assert_eq!(third.stream, "third");
    assert!(s.scheduler.is_active(FIRST));
    finish(&mut s, first).await;
    assert_eq!(
        s.view()
            .unwrap()
            .missions
            .iter()
            .find(|m| m.id == FIRST)
            .unwrap()
            .status,
        "stopped"
    );
    assert!(s.scheduler.is_active("third"));
    assert!(!third.cancel.load(Ordering::Acquire));
    finish(&mut s, third).await;
    assert!(s.scheduler.active.is_empty());
}

#[tokio::test]
async fn local_step_custody_distinguishes_two_held_slots_stop_release_and_reopen() {
    use dreaming_providers::Provider;
    use dreaming_ui_contract::MissionLocalStepCustody as Custody;
    let (root, mut s, _) = fixture();
    s.runtime = s.runtime.clone().with_image(Provider::Codex,None).with_image(Provider::Claude,None);
    assert!(!s.runtime.available(Provider::Codex) && !s.runtime.available(Provider::Claude));
    configure(&mut s, limits()).unwrap();
    add(&mut s, "second", true);
    add(&mut s, "third", true);
    let custody = |w: &Workspace, id: &str| {
        let row=w.missions.iter().find(|m|m.id==id).unwrap();
        row.execution.as_ref().unwrap().mission_local_step_custody
    };
    let phase = |w: &Workspace, id: &str| {
        w.missions.iter().find(|m|m.id==id).unwrap().execution.as_ref().unwrap().phase.clone()
    };

    let before=s.view().unwrap();
    for id in [FIRST,"second","third"] {
        assert_eq!(custody(&before,id),Some(Custody::NoLocalSlotHeld));
        assert_eq!(phase(&before,id),"lead.plan");
    }
    let first=claim(&mut s).unwrap();
    let second=claim(&mut s).unwrap();
    assert_eq!(first.stream,FIRST);
    assert_eq!(second.stream,"second");
    assert!(claim(&mut s).is_none());
    let held=s.view().unwrap();
    // Claiming a real slot does not change the persisted workspace revision.
    // The owner can distinguish the same plan phase on a fresh readback.
    assert_eq!(held.revision,before.revision);
    assert_eq!(phase(&held,FIRST),phase(&held,"third"));
    assert_eq!(custody(&held,FIRST),Some(Custody::SlotHeld));
    assert_eq!(custody(&held,"second"),Some(Custody::SlotHeld));
    assert_eq!(custody(&held,"third"),Some(Custody::NoLocalSlotHeld));
    let stopped=stop(&mut s);
    assert_eq!(custody(&stopped,FIRST),Some(Custody::CancellationRequestedSlotHeld));
    assert_eq!(custody(&stopped,"second"),Some(Custody::SlotHeld));
    assert_eq!(custody(&stopped,"third"),Some(Custody::NoLocalSlotHeld));
    assert!(first.cancel.load(Ordering::Acquire) && !second.cancel.load(Ordering::Acquire));
    finish(&mut s,second).await;
    let mut third=claim(&mut s).unwrap();
    assert_eq!(third.stream,"third");
    let next=s.view().unwrap();
    assert_eq!(custody(&next,FIRST),Some(Custody::CancellationRequestedSlotHeld));
    assert_eq!(custody(&next,"second"),Some(Custody::NoLocalSlotHeld));
    assert_eq!(custody(&next,"third"),Some(Custody::SlotHeld));
    finish(&mut s,first).await;
    let released=s.view().unwrap();
    assert_eq!(custody(&released,FIRST),Some(Custody::NoLocalSlotHeld));
    assert_eq!(custody(&released,"third"),Some(Custody::SlotHeld));
    assert_eq!(released.missions.iter().find(|m|m.id==FIRST).unwrap().status,"stopped");
    let third_id=third.id.clone();
    // Let the actual bounded step return without committing settlement,
    // simulating a lost owner after a durable claim. With both images absent
    // and disposable checkout, no provider can be launched.
    let _outcome=third.outcome().await;
    assert_eq!(s.store.outstanding("third").unwrap(),[third_id.clone()]);
    let runtime=s.runtime.clone();
    drop(third);
    drop(s);
    let reopened=Service::open_with_runtime(&root.path().join("data"),&root.path().join("project"),runtime).unwrap();
    assert!(reopened.scheduler.idle());
    assert_eq!(reopened.store.outstanding("third").unwrap(),[third_id]);
    let current=reopened.view().unwrap();
    assert_eq!(custody(&current,"third"),Some(Custody::UnconfirmedHandoff));
    assert_eq!(phase(&current,"third"),"recovery");
    assert_eq!(custody(&current,FIRST),Some(Custody::NoLocalSlotHeld));
    assert_eq!(custody(&current,"second"),Some(Custody::NoLocalSlotHeld));
}

#[tokio::test]
async fn legacy_is_exclusive_in_both_directions_and_is_not_skipped() {
    let (_root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    add(&mut s, "legacy", false);
    add(&mut s, "last", true);
    let a = claim(&mut s).unwrap();
    assert!(claim(&mut s).is_none());
    finish(&mut s, a).await;
    let b = claim(&mut s).unwrap();
    assert_eq!(b.stream, "legacy");
    assert!(claim(&mut s).is_none());
    finish(&mut s, b).await;
    let c = claim(&mut s).unwrap();
    assert_eq!(c.stream, "last");
    finish(&mut s, c).await;
}

#[tokio::test]
async fn profile_archive_interrupts_every_affected_mission_only_after_commit() {
    let (_root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    add(&mut s, "second", true);
    let a = claim(&mut s).unwrap();
    let b = claim(&mut s).unwrap();
    let mut cmd = Command {
        action: "profile.archive".into(),
        request_id: "archive".into(),
        project_id: s.id.clone(),
        mission_id: None,
        generation: None,
        expected_revision: Some(0),
        payload: json!({"id":"lead","profileVersion":1}),
    };
    assert!(matches!(s.command(cmd.clone()), Err(Error::Conflict)));
    assert!(!a.cancel.load(Ordering::Acquire) && !b.cancel.load(Ordering::Acquire));
    cmd.expected_revision = Some(s.view().unwrap().revision);
    s.command(cmd).unwrap();
    assert!(a.cancel.load(Ordering::Acquire) && b.cancel.load(Ordering::Acquire));
    finish(&mut s, a).await;
    finish(&mut s, b).await;
    assert!(s.view().unwrap().missions.iter().all(|m| m
        .execution
        .as_ref()
        .unwrap()
        .error
        .as_deref()
        == Some(REVOKED)));
}

#[tokio::test]
async fn real_pump_accepts_a_wake_during_work_and_fills_only_two_slots() {
    let (_root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    let (entered, mut events) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(AtomicBool::new(false));
    let gate = release.clone();
    s.scheduler.before_step = Some(Arc::new(move || {
        let _ = entered.send(());
        let until = std::time::Instant::now() + Duration::from_secs(8);
        while !gate.load(Ordering::Acquire) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
    }));
    let service = Arc::new(Mutex::new(s));
    attach(&service, orchestration::Observe::silent()).unwrap();
    let timeout = Duration::from_secs(5);
    tokio::time::timeout(timeout, events.recv())
        .await
        .unwrap()
        .unwrap();
    {
        let mut s = service.lock().unwrap();
        add(&mut s, "next", true);
        add(&mut s, "last", true);
        s.scheduler.wake();
    }
    tokio::time::timeout(timeout, events.recv())
        .await
        .unwrap()
        .unwrap();
    {
        let s = service.lock().unwrap();
        assert!(s.scheduler.is_active(FIRST) && s.scheduler.is_active("next"));
        assert!(!s.scheduler.is_active("last"));
        assert_eq!(s.store.next_queued(KIND).unwrap().unwrap().1, "last");
    }
    release.store(true, Ordering::Release);
    tokio::time::timeout(timeout, events.recv())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(timeout, async {
        loop {
            if service.lock().unwrap().scheduler.active.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    assert!(service
        .lock()
        .unwrap()
        .store
        .next_queued(KIND)
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn expiry_joins_child_and_never_turns_unknown_shutdown_into_a_receipt() {
    for result in [UNCERTAIN, "cancelled"] {
        let cancel = Arc::new(AtomicBool::new(false));
        let child = cancel.clone();
        let mut j = Running {
            id: "test".into(),
            stream: "test".into(),
            generation: 1,
            revision: 1,
            cancel,
            deadline: Some(Instant::now()),
            task: tokio::spawn(async move {
                while !child.load(Ordering::Acquire) {
                    tokio::task::yield_now().await;
                }
                Err(result)
            }),
        };
        let why = tokio::time::timeout(Duration::from_secs(2), j.outcome())
            .await
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(why, if result == UNCERTAIN { UNCERTAIN } else { TIME });
        assert!(j.task.is_finished());
    }
}

const EXPIRED_BEFORE_DISPATCH: &str = "Mission elapsed-time budget exhausted before dispatch.";

fn put_budget_start(s: &mut Service, request: &str, stream: &str, started_ms: u64, parallel: bool) {
    s.store
        .mutate::<Project>(
            OWNER,
            request,
            &(stream, started_ms, parallel),
            |snap, _| {
                let exec = snap.state.executions.get_mut(stream).unwrap();
                let mut value = serde_json::to_value(&*exec)?;
                value["budget"] = json!({
                    "started_ms": started_ms,
                    "limits": {
                        "version": 1, "maxElapsedMs": 60000, "maxTurns": 12,
                        "maxDepth": 3, "parallelMissions": parallel
                    }
                });
                *exec = serde_json::from_value(value)?;
                Ok(())
            },
        )
        .unwrap();
}

fn pinned_work(p: &Project, stream: &str) -> (Value, Value) {
    let mission = p.missions.iter().find(|m| m.id() == stream).unwrap();
    (
        serde_json::to_value(mission).unwrap(),
        serde_json::to_value(&p.executions[stream]).unwrap(),
    )
}

fn assert_queued_expiry(s: &mut Service, stream: &str, effect: &str) {
    assert!(!s.scheduler.is_active(stream));
    assert!(s.store.outstanding(stream).unwrap().is_empty());
    assert!(
        s.store
            .dispatch(effect, |_| panic!("retired effect reached handoff"))
            .is_err(),
        "retired effect remained dispatchable"
    );
    let w = s.view().unwrap();
    let m = w.missions.iter().find(|m| m.id == stream).unwrap();
    assert_eq!((m.generation, m.revision), (1, 1));
    let row = m.execution.as_ref().unwrap();
    assert_eq!(row.phase, "blocked");
    assert_eq!(row.error.as_deref(), Some(EXPIRED_BEFORE_DISPATCH));
    assert!(row.receipt.is_none());
    assert!(row.approval.is_none());
    assert!(
        s.store
            .fresh_request("slp-worker", effect, w.revision)
            .unwrap(),
        "ordinary worker settlement was recorded for a never-handed-off effect"
    );
}

#[tokio::test]
async fn one_real_pump_wake_retires_expired_head_and_starts_successor_while_first_is_live() {
    struct ReleaseOnDrop(Arc<AtomicBool>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    const HEAD: &str = "expired-exclusive";
    const NEXT: &str = "successor";
    // The empty disposable checkout has no .git and no approved provider.
    // before_step is a barrier inside the real dispatched blocking worker,
    // not a fake claim, completion or provider response.
    let (_root, mut service, first_id) = fixture();
    configure(&mut service, limits()).unwrap();
    let (entered, mut events) = mpsc::unbounded_channel();
    let release = ReleaseOnDrop(Arc::new(AtomicBool::new(false)));
    let gate = release.0.clone();
    service.scheduler.before_step = Some(Arc::new(move || {
        let _ = entered.send(());
        while !gate.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }));
    // Claim A through the production path *before* attaching the pump.
    // An empty queue means attach sends no startup wake (or extra claim pass
    // that could otherwise hide a missing post-retirement self-wake).
    let mut first = claim(&mut service).unwrap();
    assert_eq!(first.stream, FIRST);
    assert_eq!(first.id, first_id);
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    let service = Arc::new(Mutex::new(service));
    attach(&service, orchestration::Observe::silent()).unwrap();
    let timeout = Duration::from_secs(5);
    tokio::time::timeout(timeout, events.recv())
        .await
        .expect("the first parallel mission did not enter its step")
        .unwrap();

    let (head_id, next_id, first_before, head_before, next_before, before_rev) = {
        let mut s = service.lock().unwrap();
        assert!(s.scheduler.is_active(FIRST));
        add(&mut s, HEAD, false);
        // Freeze persisted time instead of guessing how far a real clock
        // advanced while the test thread was scheduled. B gets no claim.
        put_budget_start(&mut s, "expired-head-clock", HEAD, 1, false);
        add(&mut s, NEXT, true);
        let before = s.store.read::<Project>().unwrap();
        let ids: Vec<_> = [HEAD, NEXT]
            .into_iter()
            .map(|name| {
                key(before
                    .state
                    .missions
                    .iter()
                    .find(|m| m.id() == name)
                    .unwrap())
            })
            .collect();
        assert_eq!(
            s.store.next_queued(KIND).unwrap(),
            Some((ids[0].clone(), HEAD.into()))
        );
        assert!(s.store.outstanding(HEAD).unwrap().is_empty());
        assert!(s.store.outstanding(NEXT).unwrap().is_empty());

        // The only external wake preceding C. A cannot finish or free a
        // slot by joining. The pump must continue after its own durable write.
        s.scheduler.wake();
        (
            ids[0].clone(),
            ids[1].clone(),
            pinned_work(&before.state, FIRST),
            pinned_work(&before.state, HEAD),
            pinned_work(&before.state, NEXT),
            before.revision,
        )
    };

    let successor_entered = tokio::time::timeout(timeout, events.recv()).await;
    {
        let mut s = service.lock().unwrap();
        let head = s.store.next_queued(KIND).unwrap();
        assert!(
            matches!(successor_entered, Ok(Some(()))),
            "the queue did not start a successor after one wake; FIFO head: {head:?}"
        );
        assert!(!first.task.is_finished());
        assert_eq!(s.scheduler.active.len(), 2);
        for (stream, id) in [(FIRST, &first_id), (NEXT, &next_id)] {
            assert!(s.scheduler.is_active(stream));
            assert!(!s.scheduler.active[stream].cancel.load(Ordering::Acquire));
            assert_eq!(
                s.store.outstanding(stream).unwrap().as_slice(),
                std::slice::from_ref(id)
            );
        }
        assert!(head.is_none());
        assert_queued_expiry(&mut s, HEAD, &head_id);
        let after = s.store.read::<Project>().unwrap();
        assert_eq!(after.revision, before_rev + 1);
        assert_eq!(
            (
                pinned_work(&after.state, FIRST),
                pinned_work(&after.state, NEXT)
            ),
            (first_before, next_before)
        );
        let (head_mission, mut head_execution) = pinned_work(&after.state, HEAD);
        head_execution["error"] = Value::Null;
        assert_eq!((head_mission, head_execution), head_before);
    }
    drop(release);
    let outcome = tokio::time::timeout(timeout, first.outcome())
        .await
        .expect("the independently claimed A worker did not return");
    service
        .lock()
        .unwrap()
        .finish_step(
            &first.id,
            &first.stream,
            first.generation,
            first.revision,
            outcome,
        )
        .unwrap();

    tokio::time::timeout(timeout, async {
        loop {
            if service.lock().unwrap().scheduler.active.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the two worker children did not settle after releasing the fixture");
    let (wake, settled_rev) = {
        let s = service.lock().unwrap();
        (
            s.scheduler.sender.clone().unwrap(),
            s.view().unwrap().revision,
        )
    };

    // Additional wakes only after C entered and both children settled.
    // Observe the one-slot mailbox twice to prove a duplicate tick was
    // consumed and a subsequent claim pass ran, not merely queued.
    tokio::time::timeout(timeout, wake.send(()))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(timeout, wake.reserve())
        .await
        .unwrap()
        .unwrap()
        .send(());
    drop(
        tokio::time::timeout(timeout, wake.reserve())
            .await
            .unwrap()
            .unwrap(),
    );
    let mut s = service.lock().unwrap();
    assert!(s.scheduler.active.is_empty());
    assert!(s.store.next_queued(KIND).unwrap().is_none());
    assert_eq!(s.view().unwrap().revision, settled_rev);
    assert_queued_expiry(&mut s, HEAD, &head_id);
    assert!(matches!(
        events.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn exhausted_clock_refuses_dispatch_and_never_replays_on_reopen() {
    let (root, mut s, id) = fixture();
    put_budget_start(&mut s, "expired-before-reopen", FIRST, 1, true);
    let before_rev = s.view().unwrap().revision;
    drop(s);
    let reopen = || Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    let mut s = reopen();
    assert!(
        claim(&mut s).is_none(),
        "unrunnable persisted work must not create a worker claim"
    );
    assert!(s.store.next_queued(KIND).unwrap().is_none());
    assert_queued_expiry(&mut s, FIRST, &id);
    let retired = s.view().unwrap();
    assert_eq!(retired.revision, before_rev + 1);
    drop(s);
    let mut s = reopen();
    for _ in 0..2 {
        assert!(claim(&mut s).is_none());
        assert!(s.store.next_queued(KIND).unwrap().is_none());
        assert_queued_expiry(&mut s, FIRST, &id);
        assert_eq!(s.view().unwrap().revision, retired.revision);
    }
    assert_eq!(stop(&mut s).missions[0].status, "stopped");
}

#[tokio::test]
async fn a_future_stored_start_is_not_proven_expiry_and_does_not_open_fifo() {
    let (_root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    add(&mut s, "unknown-clock", false);
    put_budget_start(&mut s, "future-clock", "unknown-clock", u64::MAX, false);
    add(&mut s, "successor", true);
    let a = claim(&mut s).unwrap();
    assert_eq!(a.stream, FIRST);
    let rev = s.view().unwrap().revision;
    assert!(claim(&mut s).is_none());
    assert!(s.scheduler.is_active(FIRST) && !a.cancel.load(Ordering::Acquire));
    assert_eq!(
        s.store.next_queued(KIND).unwrap().unwrap().1,
        "unknown-clock"
    );
    assert!(s.store.outstanding("unknown-clock").unwrap().is_empty());
    assert!(s.store.outstanding("successor").unwrap().is_empty());
    assert_eq!(s.view().unwrap().revision, rev);
    finish(&mut s, a).await;
}

#[tokio::test]
async fn unexpired_budgeted_exclusive_head_stays_a_barrier() {
    let (_root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    add(&mut s, "unexpired-exclusive", false);
    add(&mut s, "successor", true);
    let mut budget = limits();
    budget["parallelMissions"] = json!(false);
    let limits: Limits = serde_json::from_value(budget).unwrap();
    s.store
        .mutate::<Project>(OWNER, "unexpired-clock", &"exclusive", |snap, _| {
            let executions = &mut snap.state.executions;
            let existing = executions.remove("unexpired-exclusive").unwrap();
            executions.insert(
                "unexpired-exclusive".into(),
                existing.with_limits(Some(limits))?,
            );
            Ok(())
        })
        .unwrap();

    let first = claim(&mut s).unwrap();
    assert_eq!(first.stream, FIRST);
    assert!(claim(&mut s).is_none());
    assert_eq!(
        s.store.next_queued(KIND).unwrap().unwrap().1,
        "unexpired-exclusive"
    );
    assert!(s
        .store
        .outstanding("unexpired-exclusive")
        .unwrap()
        .is_empty());
    assert!(s.store.outstanding("successor").unwrap().is_empty());
    finish(&mut s, first).await;
    let barrier = claim(&mut s).unwrap();
    assert_eq!(barrier.stream, "unexpired-exclusive");
    assert!(barrier.deadline.is_some());
    assert!(claim(&mut s).is_none());
    finish(&mut s, barrier).await;
    let successor = claim(&mut s).unwrap();
    assert_eq!(successor.stream, "successor");
    finish(&mut s, successor).await;
}

// Exercise the same one-slot wake mailbox the real pump consumes. A Stop on
// a queued legacy barrier must make a free parallel slot usable immediately,
// without waiting for the already running Mission to finish.
#[tokio::test]
async fn stopping_queued_barrier_wakes_next_only_after_commit() {
    let (_root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    add(&mut s, "legacy", false);
    add(&mut s, "next", true);
    let first = claim(&mut s).unwrap();
    assert!(claim(&mut s).is_none());
    assert_eq!(s.store.next_queued(KIND).unwrap().unwrap().1, "legacy");

    let (tx, mut wakes) = mpsc::channel(1);
    s.scheduler.sender = Some(tx);
    let mut cmd = Command {
        request_id: "stop-barrier".into(),
        action: "stop".into(),
        project_id: s.id.clone(),
        mission_id: Some("legacy".into()),
        generation: Some(2),
        expected_revision: Some(1),
        payload: json!({}),
    };
    assert!(matches!(s.command(cmd.clone()), Err(Error::Conflict)));
    assert!(matches!(
        wakes.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    assert!(claim(&mut s).is_none());

    cmd.generation = Some(1);
    let stopped = s.command(cmd.clone()).unwrap();
    assert!(stopped
        .missions
        .iter()
        .any(|m| m.id == "legacy" && m.status == "stopped"));
    assert_eq!(s.store.next_queued(KIND).unwrap().unwrap().1, "next");
    assert_eq!(
        wakes.try_recv(),
        Ok(()),
        "Stop removed a barrier but the pump is asleep"
    );
    assert_eq!(s.command(cmd).unwrap().revision, stopped.revision);
    assert!(matches!(
        wakes.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));

    let next = claim(&mut s).unwrap();
    assert_eq!(next.stream, "next");
    assert!(s.scheduler.is_active(FIRST) && !first.cancel.load(Ordering::Acquire));
    finish(&mut s, next).await;
    finish(&mut s, first).await;
    assert!(s.scheduler.active.is_empty());
}


#[tokio::test]
async fn real_pump_timer_rechecks_future_exclusive_head_without_an_external_wake() {
    struct ReleaseOnDrop(Arc<AtomicBool>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    const HEAD: &str = "future-exclusive";
    const NEXT: &str = "parallel-successor";
    let (_root, mut s, first_id) = fixture();
    configure(&mut s, limits()).unwrap();
    let (entered, mut events) = mpsc::unbounded_channel();
    let (blocked, mut blocked_events) = mpsc::unbounded_channel();
    let release = ReleaseOnDrop(Arc::new(AtomicBool::new(false)));
    let gate = release.0.clone();
    s.scheduler.before_step = Some(Arc::new(move || {
        let _ = entered.send(());
        while !gate.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }));
    s.scheduler.blocked_head = Some(Arc::new(move |stream, at| {
        let _ = blocked.send((stream.to_owned(), at));
    }));
    // Independently claim A on the real path before attach, leaving no queue
    // for a startup wake. No fake worker/claim and no provider in this empty
    // fixture checkout. C must enter through the attached pump.
    let mut first = claim(&mut s).unwrap();
    assert_eq!(first.id, first_id);
    assert_eq!(first.stream, FIRST);
    assert!(s.store.next_queued(KIND).unwrap().is_none());
    let service = Arc::new(Mutex::new(s));
    attach(&service, orchestration::Observe::silent()).unwrap();
    let timeout = Duration::from_secs(10);
    tokio::time::timeout(timeout, events.recv()).await.unwrap().unwrap();

    let (head_id, next_id, before) = {
        let mut s = service.lock().unwrap();
        add(&mut s, HEAD, false);
        add(&mut s, NEXT, true);
        // The existing fixture helper gives this exclusive Mission a 60s
        // budget. Set its actual persisted start so it has 4s remaining.
        // Do not alter its clock or expiry after the first blocked read.
        let now: u64 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap()
            .as_millis().try_into().unwrap();
        put_budget_start(&mut s, "future-head-clock", HEAD,
            now.checked_sub(56_000).unwrap(), false);
        let before = s.store.read::<Project>().unwrap();
        assert!(!before.state.executions[HEAD].elapsed_budget_exhausted());
        let head_id = key(before.state.missions.iter().find(|m|m.id()==HEAD).unwrap());
        let next_id = key(before.state.missions.iter().find(|m|m.id()==NEXT).unwrap());
        assert_eq!(s.store.next_queued(KIND).unwrap(),Some((head_id.clone(),HEAD.into())));
        assert!(s.scheduler.is_active(FIRST));
        // Sole external wake between adding B/C and observing C enter.
        s.scheduler.wake();
        (head_id, next_id, before)
    };

    let (head, wake_at) = tokio::time::timeout(timeout, blocked_events.recv())
        .await.expect("missing blocked future-head read").unwrap();
    assert_eq!(head, HEAD);
    {
        let s = service.lock().unwrap();
        let state=s.store.read::<Project>().unwrap();
        // Non-vacuous barrier: the actual pump has looked at a future
        // head, not simply received its first wake after B had expired.
        assert!(Instant::now() < wake_at);
        assert!(!state.state.executions[HEAD].elapsed_budget_exhausted());
        assert_eq!(s.store.next_queued(KIND).unwrap(),Some((head_id.clone(),HEAD.into())));
        assert_eq!(s.scheduler.active.len(), 1);
        assert!(s.scheduler.is_active(FIRST) && !first.task.is_finished());
        assert!(s.store.outstanding(HEAD).unwrap().is_empty());
        assert!(s.store.outstanding(NEXT).unwrap().is_empty());
        assert_eq!(state.revision,before.revision);
        assert!(matches!(events.try_recv(),Err(mpsc::error::TryRecvError::Empty)));
    }

    // No manual claim, clock update, Stop, child release, or wake here.
    // The optional timer must cause a fresh real claim pass and the existing
    // retirement CAS must independently establish elapsed expiry.
    tokio::time::timeout(timeout, events.recv())
        .await.expect("successor did not enter after the future head elapsed").unwrap();
    {
        let mut s=service.lock().unwrap();
        assert!(!first.task.is_finished());
        assert_eq!(s.scheduler.active.len(),2);
        for (stream,id) in [(FIRST,&first_id),(NEXT,&next_id)] {
            assert!(s.scheduler.is_active(stream));
            assert!(!s.scheduler.active[stream].cancel.load(Ordering::Acquire));
            assert_eq!(s.store.outstanding(stream).unwrap().as_slice(),std::slice::from_ref(id));
        }
        assert!(s.store.next_queued(KIND).unwrap().is_none());
        assert_queued_expiry(&mut s,HEAD,&head_id);
        let after=s.store.read::<Project>().unwrap();
        assert_eq!(after.revision,before.revision+1);
        for stream in [FIRST,NEXT] {
            assert_eq!(pinned_work(&after.state,stream),pinned_work(&before.state,stream));
        }
        let (head_mission,mut head_execution)=pinned_work(&after.state,HEAD);
        head_execution["error"]=Value::Null;
        assert_eq!((head_mission,head_execution),pinned_work(&before.state,HEAD));
    }

    drop(release);
    let outcome=tokio::time::timeout(timeout,first.outcome()).await.unwrap();
    service.lock().unwrap().finish_step(&first.id,&first.stream,first.generation,first.revision,outcome).unwrap();
    tokio::time::timeout(timeout,async {
        loop {
            if service.lock().unwrap().scheduler.idle() {break;}
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let mut s=service.lock().unwrap();
    assert!(s.store.next_queued(KIND).unwrap().is_none());
    assert_queued_expiry(&mut s,HEAD,&head_id);
    assert!(matches!(events.try_recv(),Err(mpsc::error::TryRecvError::Empty)));
}

#[test]
fn permanent_archive_witness_requires_exact_immutable_complete_team_pin() {
    fn rehash(value: &mut Value) {
        let manifest: dreaming_slp::Manifest = serde_json::from_value(value.clone()).unwrap();
        let pin = manifest.pin();
        value["pin"]["manifest_digest"] = json!(sha256(
            &serde_json::to_vec(&(&pin.profile_id, pin.profile_version, manifest.snapshot())).unwrap()
        ));
    }

    let (_root, s, _) = fixture();
    let project = s.store.read::<Project>().unwrap().state;
    let mut profiles = project.profiles;
    let mission = project.missions.iter().find(|m| m.id() == FIRST).unwrap();
    let plan = &project.executions[FIRST].plan;
    assert!(plan.archived_lead_pin(mission, &profiles).is_none());
    for id in ["engineer", "reviewer"] {
        let mut worker_archived = profiles.clone();
        worker_archived
            .apply("profile.archive", json!({"id":id,"profileVersion":1}))
            .unwrap();
        assert!(plan.archived_lead_pin(mission, &worker_archived).is_none());
    }

    // The unrelated Lead is a real exact resolved pin with the same
    // host-generated tree, but never the actual saved Mission's Lead pin.
    profiles
        .apply(
            "profile.duplicate",
            json!({"id":"lead","name":"Other Lead","profileVersion":1,"destination":"unrelated"}),
        )
        .unwrap();
    let mut other = Mission::new(
        mission.id().into(),
        mission.objective().into(),
        mission.lead().into(),
        2,
    )
    .unwrap();
    let other_plan = orchestration::start(
        &mut other, &profiles, "unrelated", 1, Path::new(&s.path), &s.data,
    )
    .unwrap();
    profiles
        .apply("profile.archive", json!({"id":"unrelated","profileVersion":1}))
        .unwrap();
    assert!(other_plan.archived_lead_pin(&other, &profiles).is_some());
    let raw = serde_json::to_value(plan).unwrap();
    let mut swapped = raw.clone();
    swapped["team"]["lead"] = serde_json::to_value(&other_plan).unwrap()["team"]["lead"].clone();
    rehash(&mut swapped["team"]["lead"]);
    let candidate: Plan = serde_json::from_value(swapped).unwrap();
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());
    assert!(plan.archived_lead_pin(mission, &profiles).is_none());

    let mut edited = profiles.detail("lead", 1).unwrap().clone();
    edited.system_prompt = "Updated, not revoked".into();
    profiles
        .apply(
            "profile.edit",
            json!({"id":"lead","name":"Edited","profileVersion":1,"profile":edited}),
        )
        .unwrap();
    assert!(plan.current(&profiles));
    assert!(plan.archived_lead_pin(mission, &profiles).is_none());

    profiles
        .apply("profile.archive", json!({"id":"lead","profileVersion":2}))
        .unwrap();
    let (pin, archived_version) = plan.archived_lead_pin(mission, &profiles).unwrap();
    assert_eq!(pin.profile_id, "lead");
    assert_eq!((pin.profile_version, archived_version), (1, 2));
    assert_eq!(raw["team"]["lead"]["pin"], serde_json::to_value(pin).unwrap());
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());

    // A positive archive alone is insufficient for an incomplete team or
    // internally rehashed altered Plan snapshot/identity.
    let mut broken = raw.clone();
    broken["team"].as_object_mut().unwrap().remove("lead");
    let candidate: Plan = serde_json::from_value(broken).unwrap();
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());

    let mut changed_snapshot = raw.clone();
    changed_snapshot["team"]["lead"]["snapshot"]["prompt_digest"] = json!(sha256(b"other"));
    rehash(&mut changed_snapshot["team"]["lead"]);
    let candidate: Plan = serde_json::from_value(changed_snapshot).unwrap();
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());

    let mut wrong_version = raw.clone();
    wrong_version["team"]["lead"]["pin"]["profile_version"] = json!(3);
    rehash(&mut wrong_version["team"]["lead"]);
    let candidate: Plan = serde_json::from_value(wrong_version).unwrap();
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());

    let mut wrong_digest = raw.clone();
    wrong_digest["team"]["lead"]["pin"]["manifest_digest"] = json!(sha256(b"incorrect"));
    let candidate: Plan = serde_json::from_value(wrong_digest).unwrap();
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());

    let mut unknown = raw.clone();
    unknown["team"]["reviewer"]["pin"]["profile_id"] = json!("missing");
    rehash(&mut unknown["team"]["reviewer"]);
    let candidate: Plan = serde_json::from_value(unknown).unwrap();
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());

    let mut wrong_worker = raw;
    wrong_worker["team"]["engineer"]["snapshot"]["prompt_digest"] = json!(sha256(b"wrong-worker"));
    rehash(&mut wrong_worker["team"]["engineer"]);
    let candidate: Plan = serde_json::from_value(wrong_worker).unwrap();
    assert!(candidate.archived_lead_pin(mission, &profiles).is_none());

    for id in ["engineer", "reviewer"] {
        let mut also_archived = profiles.clone();
        also_archived
            .apply("profile.archive", json!({"id":id,"profileVersion":1}))
            .unwrap();
        assert!(plan.archived_lead_pin(mission, &also_archived).is_none());
    }

    // Adversarial persisted fixtures only, not an ordinary user mutation:
    // a historical non-Lead and inconsistent native Lead pin both refuse.
    let mut wrong_role = serde_json::to_value(&profiles).unwrap();
    wrong_role["profiles"]["versions"]["lead"][0]["role"] = json!("engineer");
    let wrong_role: ProfileService = serde_json::from_value(wrong_role).unwrap();
    assert!(plan.archived_lead_pin(mission, &wrong_role).is_none());
    let mut wrong_historical = serde_json::to_value(&profiles).unwrap();
    wrong_historical["profiles"]["versions"]["lead"][0]["model"] = json!("other-valid-model");
    let wrong_historical: ProfileService = serde_json::from_value(wrong_historical).unwrap();
    assert!(plan.archived_lead_pin(mission, &wrong_historical).is_none());
    let mut wrong_native = serde_json::to_value(mission).unwrap();
    wrong_native["native_lead"]["pin"]["manifest_digest"] = json!(sha256(b"wrong-native-pin"));
    let wrong_native: Mission = serde_json::from_value(wrong_native).unwrap();
    assert!(plan.archived_lead_pin(&wrong_native, &profiles).is_none());
    // These are pure witnesses: no queue mutation or simulated settlement.
    assert_eq!(s.store.next_queued(KIND).unwrap().unwrap().1, FIRST);
    assert!(s.store.outstanding(FIRST).unwrap().is_empty());
}

#[tokio::test]
async fn committed_archive_retires_only_never_claimed_exclusive_head_while_first_runs() {
    struct ReleaseOnDrop(Arc<AtomicBool>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    const HEAD: &str = "archived-exclusive";
    const NEXT: &str = "still-admitted";
    const ALT: &str = "alternate-lead";
    // A real blocking worker owns its slot; no Git repo, CLI or credentials.
    let (_root, mut service, first_id) = fixture();
    configure(&mut service, limits()).unwrap();
    let release = ReleaseOnDrop(Arc::new(AtomicBool::new(false)));
    let gate = release.0.clone();
    let (entered, mut events) = mpsc::unbounded_channel();
    service.scheduler.before_step = Some(Arc::new(move || {
        let _ = entered.send(());
        while !gate.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }));
    let mut first = claim(&mut service).unwrap();
    assert_eq!(first.stream, FIRST);
    assert_eq!(first.id, first_id);
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    let service = Arc::new(Mutex::new(service));
    // No startup wake: the queue is empty, A is already claimed.
    attach(&service, orchestration::Observe::silent()).unwrap();
    let timeout = Duration::from_secs(5);
    tokio::time::timeout(timeout, events.recv())
        .await
        .unwrap()
        .unwrap();

    let (head_id, next_id, first_before, head_before, next_before, archive_revision, archive) = {
        let mut s = service.lock().unwrap();
        let revision = s.view().unwrap().revision;
        let project_id = s.id.clone();
        s.command(Command {
            action: "profile.duplicate".into(),
            request_id: "distinct-lead".into(),
            project_id: project_id.clone(),
            mission_id: None,
            generation: None,
            expected_revision: Some(revision),
            payload: json!({"id":"lead","name":"Separate Lead","profileVersion":1,"destination":ALT}),
        })
        .unwrap();
        add_with_lead(&mut s, HEAD, false, ALT);
        add(&mut s, NEXT, true);
        let before = s.store.read::<Project>().unwrap();
        let ids: Vec<_> = [HEAD, NEXT]
            .into_iter()
            .map(|stream| key(before.state.missions.iter().find(|m| m.id() == stream).unwrap()))
            .collect();
        // A valid exclusive head still blocks a parallel successor, even
        // though this explicit local claim attempt sees both rows.
        assert!(claim(&mut s).is_none());
        assert_eq!(
            s.store.next_queued(KIND).unwrap(),
            Some((ids[0].clone(), HEAD.into()))
        );
        assert!(s.store.outstanding(HEAD).unwrap().is_empty());
        assert!(s.store.outstanding(NEXT).unwrap().is_empty());
        let mut archive = Command {
            action: "profile.archive".into(),
            request_id: "archive-only-head".into(),
            project_id,
            mission_id: None,
            generation: None,
            expected_revision: Some(before.revision - 1),
            payload: json!({"id":ALT,"profileVersion":1}),
        };
        assert!(matches!(s.command(archive.clone()), Err(Error::Conflict)));
        assert_eq!(s.view().unwrap().revision, before.revision);
        assert!(!first.cancel.load(Ordering::Acquire));
        archive.expected_revision = Some(before.revision);
        // The successful archive is the only external wake before C enters.
        // No hand-written scheduler wake or disposition of B's queued row.
        let archived = s.command(archive.clone()).unwrap();
        assert_eq!(archived.revision, before.revision + 1);
        (
            ids[0].clone(),
            ids[1].clone(),
            pinned_work(&before.state, FIRST),
            pinned_work(&before.state, HEAD),
            pinned_work(&before.state, NEXT),
            archived.revision,
            archive,
        )
    };

    let successor = tokio::time::timeout(timeout, events.recv()).await;
    {
        let mut s = service.lock().unwrap();
        assert!(matches!(successor, Ok(Some(()))));
        assert!(!first.task.is_finished());
        assert_eq!(s.scheduler.active.len(), 2);
        for (stream, id) in [(FIRST, &first_id), (NEXT, &next_id)] {
            assert!(s.scheduler.is_active(stream));
            assert!(!s.scheduler.active[stream].cancel.load(Ordering::Acquire));
            assert_eq!(
                s.store.outstanding(stream).unwrap().as_slice(),
                std::slice::from_ref(id)
            );
        }
        assert!(!s.scheduler.is_active(HEAD));
        assert!(s.store.outstanding(HEAD).unwrap().is_empty());
        assert!(s.store.next_queued(KIND).unwrap().is_none());
        assert!(s.store.dispatch(&head_id, |_| panic!("revoked head reached handoff")).is_err());
        let after = s.store.read::<Project>().unwrap();
        assert_eq!(after.revision, archive_revision + 1);
        assert!(!s.store.fresh_request("slp-queue-revocation-v1", &head_id, after.revision).unwrap());
        assert!(s.store.fresh_request("slp-worker", &head_id, after.revision).unwrap());
        assert_eq!(
            (pinned_work(&after.state, FIRST), pinned_work(&after.state, NEXT)),
            (first_before, next_before)
        );
        let (head_mission, mut head_execution) = pinned_work(&after.state, HEAD);
        assert_eq!(head_execution["error"], REVOKED);
        head_execution["error"] = Value::Null;
        assert_eq!((head_mission, head_execution), head_before);
        let view = s.view().unwrap();
        let row = view.missions.iter().find(|m| m.id == HEAD).unwrap();
        assert_eq!((row.generation, row.revision, row.status.as_str()), (1, 1, "planning"));
        let execution = row.execution.as_ref().unwrap();
        assert_eq!(execution.phase, "blocked");
        assert_eq!(execution.error.as_deref(), Some(REVOKED));
        assert!(execution.receipt.is_none() && execution.approval.is_none());
        assert_eq!(s.command(archive).unwrap().revision, after.revision);
    }

    drop(release);
    let outcome = tokio::time::timeout(timeout, first.outcome()).await.unwrap();
    service
        .lock()
        .unwrap()
        .finish_step(&first.id, &first.stream, first.generation, first.revision, outcome)
        .unwrap();
    tokio::time::timeout(timeout, async {
        loop {
            if service.lock().unwrap().scheduler.active.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut s = service.lock().unwrap();
    assert!(s.store.next_queued(KIND).unwrap().is_none());
    assert!(s.store.outstanding(HEAD).unwrap().is_empty());
    assert!(s.store.dispatch(&head_id, |_| panic!("retired head replayed")).is_err());
    assert!(matches!(events.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
}

#[test]
fn archived_uncertain_step_never_uses_unclaimed_queue_retirement() {
    let (root, mut s, id) = fixture();
    // An inert claim is durable before this simulated restart. No provider.
    s.store.dispatch(&id, |_| ()).unwrap();
    drop(s);
    let mut s = Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    let revision = s.view().unwrap().revision;
    s.command(Command {
        action: "profile.archive".into(),
        request_id: "archive-abandoned".into(),
        project_id: s.id.clone(),
        mission_id: None,
        generation: None,
        expected_revision: Some(revision),
        payload: json!({"id":"lead","profileVersion":1}),
    })
    .unwrap();
    assert!(claim(&mut s).is_none());
    assert_eq!(s.store.outstanding(FIRST).unwrap(), [id.clone()]);
    let current = s.view().unwrap();
    assert_eq!(current.revision, revision + 1);
    assert_eq!(current.missions[0].status, "planning");
    assert_eq!(current.missions[0].execution.as_ref().unwrap().phase, "recovery");
    assert!(s.store.fresh_request("slp-queue-revocation-v1", &id, current.revision).unwrap());
}

// An opt-in small diagnostic, NOT a cap or performance requirement. The
// companion ignored RED asserts the desired cost on precisely the same path.
#[cfg(unix)]
async fn blocked_fifo_read_baseline(expect_no_redundant_reads: bool) {
    use dreaming_providers::{process::LocalImage, Provider};
    use std::{os::unix::fs::PermissionsExt, time::Instant as Wall};
    const K: usize = 3;
    const BOUND: Duration = Duration::from_secs(12);

    for control in ["fifo", "stop", "archive"] {
        let (root, mut s, first_id) = fixture();
        // Hard pin eligibility to a disposable negative sentinel. No inherited CLI.
        let image = root.path().join("fixture-codex");
        std::fs::write(&image, b"#!/bin/sh\n: > \"$0.ran\"\nexit 81\n").unwrap();
        std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o700)).unwrap();
        s.runtime = s.runtime.clone().with_image(Provider::Claude, None)
            .with_image(Provider::Codex, Some(LocalImage::inspect(&image).unwrap()));
        let mut rev = s.view().unwrap().revision;
        let p = s.id.clone();
        let cmd = |req: &str, action: &str, revision: u64, payload: Value| Command {
            request_id: req.into(), action: action.into(), expected_revision: Some(revision),
            project_id: p.clone(), mission_id: None, generation: None, payload,
        };
        let alt = "isolated-lead";
        rev = s.command(cmd("duplicate", "profile.duplicate", rev,
            json!({"id":"lead","name":"Isolated","profileVersion":1,"destination":alt})))
            .unwrap().revision;

        let (idle_tx, mut idle) = mpsc::unbounded_channel();
        s.scheduler.pump_waiting = Some(Arc::new(move || { let _ = idle_tx.send(()); }));
        let reads = Arc::new(Mutex::new(Vec::new()));
        let log = reads.clone();
        s.scheduler.claim_read = Some(Arc::new(move |id, n, elapsed| {
            log.lock().unwrap().push((id.to_string(), n, elapsed));
        }));
        let (entered_tx, mut entered) = mpsc::unbounded_channel();
        let (release, releases) = std::sync::mpsc::sync_channel::<()>(1);
        let releases = Mutex::new(releases);
        s.scheduler.before_step = Some(Arc::new(move || {
            let _ = entered_tx.send(());
            // Drop of the test sender also releases a waiting worker on unwind.
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                releases.lock().unwrap().recv_timeout(BOUND)
            {
                panic!("BLOCKED waiting for controlled release");
            }
        }));
        let service = Arc::new(Mutex::new(s));
        attach(&service, orchestration::Observe::silent()).unwrap();
        let until = tokio::time::Instant::now() + BOUND;
        macro_rules! witness {
            ($rx:expr) => {
                tokio::time::timeout_at(until, $rx.recv()).await
                    .expect("BLOCKED waiting for pump witness").expect("witness disconnected")
            }
        }
        witness!(entered);
        witness!(idle); // initial A claimed, no head left; drain the startup cycle
        assert_eq!(reads.lock().unwrap().drain(..).map(|r|r.0).collect::<Vec<_>>(), [FIRST]);
        let mut streams: Vec<String> = Vec::new();
        let mut repeated = 0;
        for i in 0..=K {
            let req = format!("baseline-{i}");
            let id = sha256(&serde_json::to_vec(&(&p, &req)).unwrap());
            let (command_time, view_time) = {
                let mut s = service.lock().unwrap();
                assert_eq!(s.store.outstanding(FIRST).unwrap(), [first_id.clone()]);
                let t = Wall::now();
                let w = s.command(cmd(&req, "start", rev, json!({
                    "objective":req, "profileId":if i==0 {alt} else {"lead"}, "profileVersion":1
                }))).unwrap();
                let command_time = t.elapsed(); // includes mutation AND its returned Workspace
                assert_eq!(w.revision, rev+1);
                assert!(w.missions.iter().any(|m|m.id==id && m.generation==1 && m.revision==1));
                rev = w.revision;
                drop(w);
                let t = Wall::now();
                let view = s.view().unwrap();
                let view_time = t.elapsed();
                assert_eq!(view.revision, rev);
                (command_time, view_time)
            };
            streams.push(id);
            // Each accepted Start committed and issued exactly its normal signal.
            // Do not append again until the real pump reached its wait boundary.
            witness!(idle);
            let batch = std::mem::take(&mut *reads.lock().unwrap());
            for (head, size, elapsed) in &batch {
                assert_eq!(head, &streams[0]);
                assert_eq!(*size, 2+i);
                eprintln!("claim_read control={control} append={i} missions={size} ns={}", elapsed.as_nanos());
            }
            if i == 0 || !expect_no_redundant_reads {
                assert_eq!(batch.len(), 1, "original per-wake baseline changed");
            }
            if i != 0 { repeated += batch.len(); }
            eprintln!("control={control} append={i} reads={} command_including_view_ns={} standalone_view_ns={}",
                batch.len(), command_time.as_nanos(), view_time.as_nanos());
            let s = service.lock().unwrap();
            assert_eq!(s.store.next_queued(KIND).unwrap().unwrap().1, streams[0]);
            assert_eq!(s.scheduler.active.len(), 1);
            assert!(s.scheduler.is_active(FIRST));
            assert_eq!(s.store.outstanding(FIRST).unwrap(), [first_id.clone()]);
            for stream in &streams { assert!(s.store.outstanding(stream).unwrap().is_empty()); }
        }
        let skip_b = control != "fifo";
        if skip_b {
            {
                let mut s = service.lock().unwrap();
                if control == "stop" {
                    let mut stop = cmd("stop-head", "stop", 1, json!({}));
                    stop.mission_id = Some(streams[0].clone()); stop.generation = Some(1);
                    assert!(s.command(stop).unwrap().missions.iter()
                        .any(|m|m.id==streams[0] && m.status=="stopped" && m.generation==2));
                } else {
                    s.command(cmd("archive-head", "profile.archive", rev,
                        json!({"id":alt,"profileVersion":1}))).unwrap();
                }
            }
            // Archive's first pump pass may retire B and wake itself. Require
            // C at the real FIFO head AND a completed read of that head.
            loop {
                witness!(idle);
                if reads.lock().unwrap().iter().any(|r| r.0==streams[1]) { break; }
            }
            let s = service.lock().unwrap();
            let view = s.view().unwrap();
            let effect = format!("slp:{}:1:1", streams[0]);
            assert!(s.store.fresh_request("slp-worker", &effect, view.revision).unwrap());
            let row = view.missions.into_iter().find(|m|m.id==streams[0]).unwrap();
            let exec = row.execution.unwrap();
            assert!(exec.receipt.is_none() && exec.approval.is_none());
            if control=="archive" { assert_eq!(exec.error.as_deref(),Some(REVOKED)); }
            assert!(s.store.outstanding(&streams[0]).unwrap().is_empty());
            assert_eq!(s.store.next_queued(KIND).unwrap().unwrap().1,streams[1]);
            assert_eq!(s.scheduler.active.len(),1);
            assert!(s.scheduler.is_active(FIRST) && !s.scheduler.active[FIRST].cancel.load(Ordering::Acquire));
        }
        // Release exactly the held exclusive job at each step. Empty fixture
        // checkout fails before provider I/O. No manual claim/settlement/wake.
        for id in streams.iter().skip(usize::from(skip_b)) {
            release.try_send(()).unwrap();
            witness!(entered);
            let s = service.lock().unwrap();
            assert_eq!(s.scheduler.active.len(),1);
            assert!(s.scheduler.is_active(id));
            assert_eq!(s.store.outstanding(id).unwrap(),[format!("slp:{id}:1:1")]);
        }
        release.try_send(()).unwrap();
        loop {
            witness!(idle);
            let s = service.lock().unwrap();
            if s.scheduler.idle() {
                assert!(s.store.next_queued(KIND).unwrap().is_none());
                for id in streams.iter().map(String::as_str).chain(std::iter::once(FIRST)) {
                    assert!(s.store.outstanding(id).unwrap().is_empty());
                }
                break;
            }
        }
        assert!(matches!(entered.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
        assert!(!image.with_extension("ran").exists(), "unexpected provider entry");
        eprintln!("control={control} confirmed_append_wakes={K} repeated_head_hydrations={repeated}");
        if expect_no_redundant_reads {
            assert_eq!(repeated,0,"RED: stable blocked FIFO head hydrated after append-only wakes");
        } else {
            assert_eq!(repeated,K,"original diagnostic baseline changed; requalify, do not update blindly");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "small isolated source baseline; run by exact selector"]
async fn small_blocked_fifo_wake_hydration_baseline() { blocked_fifo_read_baseline(false).await }

#[cfg(unix)]
#[tokio::test]
#[ignore = "original efficiency target; expected RED before any product change"]
async fn small_blocked_fifo_wake_no_redundant_hydration() { blocked_fifo_read_baseline(true).await }

// Exercise the cap-one transport under deterministic owner serialization, not
// wall time. A has a durable inert claim and a modeled held instance (no
// process). The separate unchanged pump target exercises actual attach/join.
#[cfg(unix)]
#[test]
fn blocked_head_full_doorbell_force_and_instance_controls() {
    use dreaming_providers::{process::LocalImage, Provider};
    use std::os::unix::fs::PermissionsExt;

    for case in ["append", "archive-first", "archive-full", "archive-after-recv",
                 "cancel", "new-instance", "late-revision", "reopen"] {
        let (root, mut s, a_id) = fixture();
        let image = root.path().join("inert");
        std::fs::write(&image, b"#!/bin/sh\n: > \"$0.ran\"\nexit 81\n").unwrap();
        std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o700)).unwrap();
        s.runtime = s.runtime.clone().with_image(Provider::Claude, None)
            .with_image(Provider::Codex, Some(LocalImage::inspect(&image).unwrap()));
        let cmd = |s: &mut Service, req: &str, action: &str, payload: Value| {
            let project_id = s.id.clone();
            let rev = s.view().unwrap().revision;
            s.command(Command { request_id: req.into(), action: action.into(),
                project_id, expected_revision: Some(rev), payload, mission_id: None,
                generation: None }).unwrap();
        };
        let alt = "only-b";
        cmd(&mut s, "dup", "profile.duplicate", json!({
            "id":"lead","name":"Only B","profileVersion":1,"destination":alt
        }));
        let start = |s: &mut Service, req: &str| cmd(s, req, "start",
            json!({"objective":req,"profileId":"lead","profileVersion":1}));
        let archive = |s: &mut Service| cmd(s, "archive-b", "profile.archive",
            json!({"id":alt,"profileVersion":1}));
        s.store.dispatch(&a_id, |_| ()).unwrap();
        let instance = Arc::new(AtomicBool::new(false));
        s.scheduler.active.insert(FIRST.into(), Active { cancel: instance.clone(), parallel: false });
        let b = "head-b";
        add_with_lead(&mut s, b, false, alt);
        let head = s.store.next_queued(KIND).unwrap().unwrap();
        assert_eq!(head.1, b);

        let (sender, mut rx) = mpsc::channel(1);
        s.scheduler.sender = Some(sender);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        s.scheduler.claim_read = Some(Arc::new(move |stream, _, _| {
            log.lock().unwrap().push(stream.to_owned());
        }));
        let probe = |s: &mut Service, doorbell| {
            let mut at = None;
            assert!(s.claim_step_with_wake(orchestration::Observe::silent(), &mut at, doorbell)
                .unwrap().is_none());
            assert!(at.is_none());
        };
        probe(&mut s, false);
        assert_eq!(std::mem::take(&mut *seen.lock().unwrap()), [b]);
        assert!(s.scheduler.denial.as_ref().is_some_and(|d| Arc::ptr_eq(&d.instance, &instance)));
        let before = s.store.project_notes_workspace_revision().unwrap();
        if case == "archive-first" {
            archive(&mut s);
        }
        start(&mut s, "append-1");
        assert_eq!(s.scheduler.sender.as_ref().unwrap().capacity(), 0);
        if case == "archive-after-recv" {
            // The pump took its token but not its owner lock yet.
            rx.try_recv().unwrap();
        }
        match case {
            "archive-full" | "archive-after-recv" => archive(&mut s),
            "cancel" => instance.store(true, Ordering::Release),
            "new-instance" => {
                s.scheduler.active.get_mut(FIRST).unwrap().cancel = Arc::new(AtomicBool::new(false));
            }
            "reopen" => {
                assert!(s.scheduler.denial.is_some());
                assert!(!s.can_rebind(), "do not carry an active owner across projects");
                drop(s);
                let reopened = Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
                assert!(reopened.scheduler.denial.is_none() && reopened.scheduler.pending.is_none());
                assert!(reopened.scheduler.idle());
                assert_eq!(reopened.store.outstanding(FIRST).unwrap(), [a_id]);
                assert_eq!(reopened.store.next_queued(KIND).unwrap().unwrap(), head);
                continue;
            }
            _ => {}
        }
        start(&mut s, "append-2");
        if case == "late-revision" {
            // Legitimate revisioned transaction after last append, no signal.
            s.store.mutate::<Project>(OWNER, "unclassified", &"change", |_, _| Ok(())).unwrap();
        }
        assert_eq!(s.store.next_queued(KIND).unwrap().unwrap(), head);
        assert_eq!(s.scheduler.sender.as_ref().unwrap().capacity(), 0);
        if case.starts_with("archive") {
            assert!(matches!(s.scheduler.pending, Some(Reason::Force)),
                "a coalesced append downgraded Force: {case}");
        } else {
            assert!(matches!(s.scheduler.pending, Some(Reason::Append { first, last })
                if first == before + 1 && last == before + 2));
        }
        if case != "archive-after-recv" {
            rx.try_recv().unwrap();
            assert!(matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
        }
        probe(&mut s, true);
        let reads = std::mem::take(&mut *seen.lock().unwrap());
        if case == "append" {
            assert!(reads.is_empty());
        } else {
            assert_eq!(reads, [b], "{case}");
        }
        assert_eq!(s.scheduler.active.len(), 1);
        assert!(s.scheduler.is_active(FIRST));
        assert_eq!(s.store.outstanding(FIRST).unwrap(), [a_id]);
        assert!(s.store.outstanding(b).unwrap().is_empty());
        if case.starts_with("archive") {
            let view = s.view().unwrap();
            let exec = view.missions.iter().find(|m| m.id == b).unwrap().execution.as_ref().unwrap();
            assert_eq!(exec.error.as_deref(), Some(REVOKED));
            assert!(exec.receipt.is_none() && exec.approval.is_none());
            let c = sha256(&serde_json::to_vec(&(&s.id, "append-1")).unwrap());
            assert_eq!(s.store.next_queued(KIND).unwrap().unwrap().1, c);
            assert!(s.store.outstanding(&c).unwrap().is_empty());
            rx.try_recv().unwrap(); // retirement still rings the normal doorbell
            probe(&mut s, true);
            assert_eq!(std::mem::take(&mut *seen.lock().unwrap()), [c]);
        } else {
            assert_eq!(s.store.next_queued(KIND).unwrap().unwrap(), head);
        }
        assert!(!image.with_extension("ran").exists());
    }
}
