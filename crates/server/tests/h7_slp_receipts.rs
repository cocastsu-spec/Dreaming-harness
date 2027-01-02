//! #54 leaf acceptance for L5-045 and L5-046. No live provider, UI, or network.
use dreaming_server::service::Service;
use dreaming_store::{Error, Replay, Store};
use dreaming_ui_contract::{Command, MissionRow, Workspace};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};

fn start(service: &mut Service, id: &str, objective: &str) -> Workspace {
    let before = service.view().unwrap();
    service.command(Command {
        request_id: id.into(), action: "start".into(), project_id: before.project_id,
        mission_id: None, generation: None, expected_revision: Some(before.revision),
        payload: json!({"objective":objective,"profileId":"local-planning","profileVersion":1}),
    }).unwrap()
}

fn row<'a>(view: &'a Workspace, objective: &str) -> &'a MissionRow {
    view.missions.iter().find(|m| m.objective == objective).unwrap()
}

fn stop(view: &Workspace, request: &str, objective: &str) -> Command {
    let mission = row(view, objective);
    Command {
        request_id: request.into(), action: "stop".into(), project_id: view.project_id.clone(),
        mission_id: Some(mission.id.clone()), generation: Some(mission.generation),
        expected_revision: Some(mission.revision), payload: json!({}),
    }
}

#[test]
fn receipt_cannot_jump_between_two_valid_mission_targets() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir(&project).unwrap();
    let mut service = Service::open(&data, &project).unwrap();
    start(&mut service, "first-start", "fixture target A");
    let before = start(&mut service, "second-start", "fixture target B");
    let stop_a = stop(&before, "same-request", "fixture target A");
    let mut stop_b = stop(&before, "same-request", "fixture target B");
    assert_ne!(stop_a.mission_id, stop_b.mission_id);
    let only_a = service.command(stop_a.clone()).unwrap();
    assert_eq!(only_a.revision, before.revision + 1);
    assert_eq!(row(&only_a, "fixture target A").status, "stopped");
    assert_eq!(row(&only_a, "fixture target B"), row(&before, "fixture target B"));

    drop(service);
    let mut service = Service::open(&data, &project).unwrap();
    assert!(matches!(service.command(stop_b.clone()), Err(Error::Conflict)));
    let after_conflict = service.view().unwrap();
    assert_eq!(after_conflict.revision, only_a.revision);
    assert_eq!(after_conflict.missions, only_a.missions);
    stop_b.request_id = "new-request".into();
    let both = service.command(stop_b).unwrap(); // Same target and envelope except key.
    assert_eq!(both.revision, only_a.revision + 1);
    assert_eq!(row(&both, "fixture target B").status, "stopped");

    let replay = service.command(stop_a).unwrap();
    assert_eq!(replay.revision, both.revision, "return the current projection");
    assert_eq!(replay.missions, both.missions, "accepted replay changes neither target");
}

fn append(path: &Path, label: &str) {
    let mut log = fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    writeln!(log, "{label}").unwrap();
    log.sync_all().unwrap();
}

#[test]
fn replayed_admission_does_not_requeue_an_unknown_claim_or_block_the_sibling() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let effects = temp.path().join("effects.log");
    let mut store = Store::open(&data, "project", "owner").unwrap();
    let envelope = json!({"targets":["held","next"],"action":"test-admit"});
    assert_eq!(store.mutate::<Value>("owner", "batch", &envelope, |_, tx| {
        tx.begin("held")?;
        tx.begin("next")?;
        tx.enqueue("held", 1, "held-step", "fixture-kind", &json!("held"))?;
        tx.enqueue("next", 1, "next-step", "fixture-kind", &json!("next"))
    }).unwrap(), Replay::New(1));

    assert_eq!(store.next_queued("fixture-kind").unwrap(),
               Some(("held-step".into(), "held".into())));
    let lost_result = store.dispatch("held-step", |claim| {
        assert_eq!(claim.payload, json!("held"));
        append(&effects, "held");
        Err::<(), _>("fixture acknowledgment missing")
    }).unwrap();
    assert!(lost_result.is_err());
    drop(store);

    let mut store = Store::open(&data, "project", "owner").unwrap();
    assert_eq!(store.mutate::<Value>("owner", "batch", &envelope,
        |_, _| panic!("duplicate must not re-admit effects")).unwrap(), Replay::Duplicate(1));
    assert_eq!(store.outstanding("held").unwrap(), ["held-step"]);
    assert!(store.dispatch::<()>("held-step", |_| panic!("unknown is not retryable")).is_err());
    assert_eq!(store.next_queued("fixture-kind").unwrap(),
               Some(("next-step".into(), "next".into())));
    store.dispatch("next-step", |claim| {
        assert_eq!(claim.payload, json!("next"));
        append(&effects, "next");
    }).unwrap();
    assert_eq!(store.mutate::<Value>("owner", "next-done", &json!({"step":"next-step"}),
        |_, tx| {
            assert!(tx.settle("next", "next-step", 1, "fixture-terminal")?);
            Ok(())
        }).unwrap(), Replay::New(2));
    assert!(store.outstanding("next").unwrap().is_empty());
    assert_eq!(store.outstanding("held").unwrap(), ["held-step"]);
    assert_eq!(store.next_queued("fixture-kind").unwrap(), None);
    assert_eq!(fs::read_to_string(&effects).unwrap(), "held\nnext\n");
}
