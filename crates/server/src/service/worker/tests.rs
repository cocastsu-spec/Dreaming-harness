//! Production claims and SQLite fences, no provider invocation.
use super::*;
use tempfile::TempDir;

fn fixture() -> (TempDir, Service, String) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut service = Service::open(&root.path().join("data"), &project).unwrap();
    let mut mission = Mission::new("work%3A1".into(), "Goal".into(), "lead%3A1".into(), 2).unwrap();
    let mut profiles = ProfileService::default();
    for role in ["lead", "engineer", "reviewer"] {
        let mut grants = vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
        if role == "engineer" {
            grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));
        }
        profiles
            .apply(
                "profile.create",
                json!({"id":role,"name":role,"profileVersion":0,
            "profile":{"role":role,"runtime":"codex","provider_instance":"codex","model":"fixture",
            "reasoning":null,"mode":"ask","system_prompt":"fixture","skills":[],"grants":grants,
            "worktree":"mission","environment":"project","supervisor_default":false}}),
            )
            .unwrap();
    }
    let plan =
        orchestration::start(&mut mission, &profiles, "lead", 1, &project, &service.data).unwrap();
    let id = key(&mission);
    service
        .store
        .mutate::<Project>(OWNER, "create", &"seed", |snap, tx| {
            tx.begin(mission.id())?;
            let exec = Execution::begin(tx, &mission, plan)?;
            snap.state.executions.insert(mission.id().into(), exec);
            snap.state.profiles = profiles;
            snap.state.missions.push(mission);
            Ok(())
        })
        .unwrap();
    (root, service, id)
}
fn stop(service: &mut Service) -> Workspace {
    service
        .command(Command {
            request_id: "stop".into(),
            action: "stop".into(),
            project_id: service.id.clone(),
            mission_id: Some("work%3A1".into()),
            generation: Some(1),
            expected_revision: Some(1),
            payload: json!({}),
        })
        .unwrap()
}
#[test]
fn restart_quarantines_unconfirmed_claim_even_after_stop() {
    let (root, mut service, id) = fixture();
    let job = service.store.next_queued(KIND).unwrap().unwrap();
    assert_eq!(job, (id.clone(), "work%3A1".to_owned()));
    service.store.dispatch(&id, |_| ()).unwrap();
    drop(service);
    let mut service =
        Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    let row = &service.view().unwrap().missions[0];
    assert_eq!(row.execution.as_ref().unwrap().phase, "recovery");
    let w = stop(&mut service);
    assert_eq!(w.missions[0].status, "stopping");
    assert_eq!(w.missions[0].execution.as_ref().unwrap().phase, "recovery");
    assert_eq!(service.store.outstanding("work%3A1").unwrap(), [id]);
}
#[test]
fn stop_fences_live_turn_and_discards_late_success() {
    let (_root, mut service, id) = fixture();
    let mut project = service.store.read::<Project>().unwrap().state;
    let outcome = Outcome {
        mission: project.missions.pop().unwrap(),
        plan: project.executions.remove("work%3A1").unwrap().plan,
        done: false,
        receipt: sha256(b"late"),
    };
    let flag = Arc::new(AtomicBool::new(false));
    service.store.dispatch(&id, |_| ()).unwrap();
    service.scheduler.active = Some(("work%3A1".into(), flag.clone()));
    assert_eq!(stop(&mut service).missions[0].status, "stopping");
    assert!(flag.load(Ordering::Acquire));
    service
        .finish_step(&id, "work%3A1", 1, 1, Ok(outcome))
        .unwrap();
    let view = service.view().unwrap();
    let row = &view.missions[0];
    assert_eq!(row.status, "stopped");
    assert_eq!(row.generation, 2);
    assert!(row.execution.as_ref().unwrap().receipt.is_none());
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    assert!(service.store.outstanding("work%3A1").unwrap().is_empty());
    assert_eq!(stop(&mut service).revision, view.revision);
}
#[test]
fn queued_stop_never_hands_off_or_blocks_reopen() {
    let (root, mut service, id) = fixture();
    assert_eq!(stop(&mut service).missions[0].status, "stopped");
    assert!(service.store.dispatch(&id, |_| panic!("stopped")).is_err());
    drop(service);
    let service = Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    assert_eq!(
        service.view().unwrap().missions[0]
            .execution
            .as_ref()
            .unwrap()
            .phase,
        "stopped"
    );
}
#[test]
fn terminal_failure_and_unconfirmed_shutdown_have_distinct_recovery_states() {
    for (why, phase) in [("invalid result", "blocked"), (UNCERTAIN, "recovery")] {
        let (_root, mut service, id) = fixture();
        service.store.dispatch(&id, |_| ()).unwrap();
        service
            .finish_step(&id, "work%3A1", 1, 1, Err(why))
            .unwrap();
        let w = service.view().unwrap();
        let row = w.missions[0].execution.as_ref().unwrap();
        assert_eq!(row.phase, phase);
        assert_eq!(row.error.as_deref(), Some(why));
        assert!(service.store.next_queued(KIND).unwrap().is_none());
        assert_eq!(
            stop(&mut service).missions[0].status,
            if why == UNCERTAIN {
                "stopping"
            } else {
                "stopped"
            }
        );
    }
}
