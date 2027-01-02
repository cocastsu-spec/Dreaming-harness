//! One ordinary saved Task objective read through the real Embedded path.
//! The disposable Store is seeded with a genuine local-plan domain Mission;
//! no returned intent is queued, assigned or dispatched.
#![cfg(feature = "desktop")]

use axum::http::{header, Request, Response, StatusCode};
use dreaming_server::{
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use dreaming_slp::{sha256, Action, Criterion, Mission, ProfileService, TaskSpec, LOCAL_PLANNING};
use dreaming_store::{Replay, Snapshot, Store};
use dreaming_ui_contract::Workspace;
use serde_json::{json, Value};
use std::fs;
use tempfile::tempdir;

const KNOWLEDGE: &str = "/api/v1/project-knowledge";
const MISSION_OBJECTIVE: &str = "Review saved project objectives.";
const TASK_FIRST_LINE: &str = "Đọc lại mục tiêu tác vụ.";
const TASK_SECOND_LINE: &str = "Xác minh đối-chiếu-tác-vụ đúng bản ghi.";
const TASK_MARKER: &str = "đối-chiếu-tác-vụ";
const RAW_TASK_ID: &str = "fixture-task/with:identity";
const LEAD: &str = "local-fixture-lead";

fn planned_mission(profiles: &ProfileService) -> Mission {
    let mut mission = Mission::new(
        sha256(b"knowledge-task-objective-fixture"),
        MISSION_OBJECTIVE.into(),
        LEAD.into(),
        1,
    )
    .unwrap();
    let manifest = profiles.pin(LOCAL_PLANNING, 1).unwrap();
    let start = mission.apply(LEAD, 0, Action::Start { manifest }).unwrap();
    // The pure reducer produces a plan intent, but the test never enqueues
    // or dispatches it. Supply the harmless deterministic plan locally.
    assert_eq!(start.len(), 1);
    assert_eq!(start[0].kind, "lead.plan");
    let criterion = Criterion {
        id: "objective-readback".into(),
        oracle: "Saved objective matches the local plan.".into(),
        expected: "Exact stored text.".into(),
    };
    let plan = mission
        .apply(
            LEAD,
            mission.revision(),
            Action::Plan {
                tasks: vec![TaskSpec {
                    id: RAW_TASK_ID.into(),
                    objective: format!("{TASK_FIRST_LINE}\n{TASK_SECOND_LINE}"),
                    dependencies: vec![],
                    criteria: vec![criterion.clone()],
                }],
                integration: vec![criterion],
            },
        )
        .unwrap();
    assert!(plan.is_empty());
    mission
}

fn accepted(reply: Response<Vec<u8>>) -> Value {
    assert_eq!(reply.status(), StatusCode::OK);
    assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
    serde_json::from_slice(reply.body()).unwrap()
}

async fn read_knowledge(host: &Embedded, view: &Workspace, term: Option<&str>) -> Value {
    let mut input = json!({"projectId": view.project_id, "expectedRevision": view.revision});
    if let Some(term) = term {
        input["query"] = json!(term);
    }
    let request = Request::post(format!("dreaming://localhost{KNOWLEDGE}"))
        .header("x-dreaming-view", "workspace")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(input.to_string().into_bytes())
        .unwrap();
    let response = accepted(host.handle(WINDOW, request).await);
    assert_eq!(response["projectId"], view.project_id);
    assert_eq!(response["revision"], view.revision);
    response
}

async fn read_workspace(host: &Embedded) -> Value {
    let request = Request::get("dreaming://localhost/api/v1/workspace")
        .header("x-dreaming-view", "workspace")
        .body(Vec::new())
        .unwrap();
    accepted(host.handle(WINDOW, request).await)
}

fn opaque_id(value: &Value, prefix: &str) -> bool {
    value
        .as_str()
        .and_then(|id| id.strip_prefix(prefix))
        .is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

#[tokio::test]
async fn saved_task_objective_list_search_returns_to_same_inventory() {
    // Service/Embedded can read configured executable paths and a router
    // grant on open. Keep this fixture in a clean local-planning invocation.
    assert!(
        [
            "DREAMING_CODEX_BIN",
            "DREAMING_CLAUDE_BIN",
            "DREAMING_COCKPIT_GRANT",
        ]
        .into_iter()
        .all(|key| std::env::var_os(key).is_none()),
        "run the fixture without native provider or router configuration"
    );
    let home = tempdir().unwrap();
    let root = home.path().join("project");
    let data = home.path().join("private");
    fs::create_dir(&root).unwrap();

    let service = Service::open(&data, &root).unwrap();
    let initial = service.view().unwrap();
    assert!(initial.missions.is_empty());
    drop(service);

    let profiles = ProfileService::default();
    let mission = planned_mission(&profiles);
    let mission_id = mission.id().to_owned();
    // Use the existing public Store seeding seam for the serialized real
    // Mission. No fixture endpoint, private service fields or fake host.
    let mut store = Store::open(&data, &initial.project_id, "local-owner").unwrap();
    let seeded = store
        .mutate(
            "local-owner",
            "fixture-task-objective-seed",
            &json!({"fixture": "one-local-planned-task"}),
            |snapshot: &mut Snapshot<Value>, _| {
                if snapshot.state.is_null() {
                    snapshot.state = json!({"profiles": profiles, "missions": []});
                }
                let missions = snapshot.state["missions"].as_array_mut().unwrap();
                assert!(missions.is_empty());
                missions.push(serde_json::to_value(&mission).unwrap());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(seeded, Replay::New(initial.revision + 1));
    drop(store);

    let service = Service::open(&data, &root).unwrap();
    let view = service.view().unwrap();
    assert_eq!(view.project_id, initial.project_id);
    assert_eq!(view.revision, initial.revision + 1);
    assert_eq!(view.missions.len(), 1);
    let saved = &view.missions[0];
    assert_eq!(saved.id, mission_id);
    assert_eq!(saved.objective, MISSION_OBJECTIVE);
    assert_eq!(saved.tasks.len(), 1);
    assert_eq!(saved.tasks[0].id, RAW_TASK_ID);
    assert_eq!(saved.tasks[0].status, "pending");
    assert_eq!(
        saved.tasks[0].title,
        format!("{TASK_FIRST_LINE}\n{TASK_SECOND_LINE}")
    );
    // Static assets are not fetched: these requests use the real dispatcher.
    let host = Embedded::new(service, [b"unused test assets"; 5]).unwrap();
    let before = read_workspace(&host).await;
    assert_eq!(before["projectId"], view.project_id);
    assert_eq!(before["revision"], view.revision);

    let inventory = read_knowledge(&host, &view, None).await;
    assert_eq!(inventory["mode"], "inventory");
    assert_eq!(inventory["result"]["total"], 2);
    assert_eq!(inventory["result"]["offset"], 0);
    let rows = inventory["result"]["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let mission_row = rows
        .iter()
        .find(|row| row["kind"] == "missionObjective")
        .unwrap();
    let task_row = rows
        .iter()
        .find(|row| row["kind"] == "taskObjective")
        .unwrap();
    assert_eq!(mission_row["missionId"], mission_id);
    assert!(mission_row["taskId"].is_null());
    assert!(opaque_id(&mission_row["sourceId"], "mission:sha256:"));
    assert_eq!(mission_row["lineCount"], 1);
    assert_eq!(mission_row["displayLine"], MISSION_OBJECTIVE);

    assert_eq!(task_row["missionId"], mission_id);
    assert!(opaque_id(&task_row["sourceId"], "task:sha256:"));
    assert_eq!(task_row["taskId"], task_row["sourceId"]);
    assert_ne!(task_row["taskId"].as_str().unwrap(), RAW_TASK_ID);
    assert_ne!(task_row["sourceId"], mission_row["sourceId"]);
    assert_eq!(task_row["lineCount"], 2);
    assert_eq!(task_row["displayLine"], TASK_FIRST_LINE);

    let search = read_knowledge(&host, &view, Some(TASK_MARKER)).await;
    assert_eq!(search["mode"], "search");
    let matches = search["result"]["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    let found = &matches[0];
    for key in ["kind", "missionId", "taskId", "sourceId"] {
        assert_eq!(found[key], task_row[key]);
    }
    assert_eq!(found["line"], 2);
    assert_eq!(found["excerpt"], TASK_SECOND_LINE);

    assert_eq!(read_knowledge(&host, &view, None).await, inventory);
    assert_eq!(read_workspace(&host).await, before);
}
