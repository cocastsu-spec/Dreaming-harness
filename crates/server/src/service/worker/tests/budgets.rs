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
    let mut m = Mission::new(id.into(), "Another goal".into(), format!("lead:{id}"), 2).unwrap();
    let state = service.store.read::<Project>().unwrap().state;
    let plan = orchestration::start(
        &mut m,
        &state.profiles,
        "lead",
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

#[tokio::test]
async fn exhausted_clock_survives_reopen_and_refuses_dispatch_before_git() {
    let (root, mut s, _) = fixture();
    configure(&mut s, limits()).unwrap();
    s.store
        .mutate::<Project>(OWNER, "old-clock", &"expired", |snap, _| {
            let e = snap.state.executions.get_mut(FIRST).unwrap();
            let mut v = serde_json::to_value(&*e)?;
            v["budget"]["started_ms"] = json!(1);
            *e = serde_json::from_value(v)?;
            Ok(())
        })
        .unwrap();
    drop(s);
    let mut s = Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    let mut job = claim(&mut s).unwrap();
    let result = job.outcome().await;
    assert!(matches!(result, Err(TIME)));
    s.finish_step(&job.id, &job.stream, job.generation, job.revision, result)
        .unwrap();
    assert!(s.store.outstanding(FIRST).unwrap().is_empty());
    assert!(s.store.next_queued(KIND).unwrap().is_none());
    let row = s.view().unwrap().missions.remove(0).execution.unwrap();
    assert_eq!(row.phase, "blocked");
    assert_eq!(row.error.as_deref(), Some(TIME));
    assert_eq!(stop(&mut s).missions[0].status, "stopped");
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
