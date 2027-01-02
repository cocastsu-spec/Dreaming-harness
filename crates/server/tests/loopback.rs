use axum::{
    body::{to_bytes, Body},
    http::{header, Request},
    Router,
};
use dreaming_server::{application, service::Service};
use serde_json::{json, Value};
use tempfile::tempdir;
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:39123";
const ORIGIN: &str = "http://127.0.0.1:39123";
const WS: &str = "/api/v1/workspace";
const PAIR: &str = "/api/v1/pair";
const CMD: &str = "/api/v1/commands";
type Reply = (u16, String, Value);

async fn request(
    app: &Router,
    path: &str,
    body: Option<Value>,
    cookie: &str,
    host: &str,
    origin: &str,
) -> Reply {
    let mut req = Request::builder()
        .method(if body.is_some() { "POST" } else { "GET" })
        .uri(path)
        .header(header::HOST, host)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json");
    if !origin.is_empty() {
        req = req.header(header::ORIGIN, origin);
    }
    let response = app
        .clone()
        .oneshot(
            req.body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .unwrap();
    let code = response.status().as_u16();
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .map(|h| h.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (
        code,
        cookie,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
fn fixture() -> (tempfile::TempDir, Router, String) {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    for name in [
        "index.html",
        "app.css",
        "boot.js",
        "dreaming_web.js",
        "dreaming_web_bg.wasm",
    ] {
        std::fs::write(dir.path().join(name), b"fixture").unwrap();
    }
    let (router, token) =
        application(Service::open(&data, &project).unwrap(), dir.path(), 39123).unwrap();
    (dir, router, token)
}
async fn pair(app: &Router, token: &str) -> String {
    let response = request(app, PAIR, Some(json!({"token":token})), "", HOST, ORIGIN).await;
    assert_eq!(response.0, 200);
    assert!(response.1.contains("HttpOnly") && response.1.contains("SameSite=Strict"));
    response.1.split(';').next().unwrap().into()
}
async fn post(app: &Router, cookie: &str, cmd: Value) -> Reply {
    request(app, CMD, Some(cmd), cookie, HOST, ORIGIN).await
}
fn start(project: &Value) -> Value {
    json!({"action":"start","requestId":"r1","projectId":project,"expectedRevision":0,
        "payload":{"objective":"Preserve 100% of 任务 %3A","profileId":"local-planning","profileVersion":1}})
}

#[tokio::test]
async fn pairs_once_requires_exact_host_and_origin_and_rejects_ambient_authority() {
    let (_dir, app, token) = fixture();
    assert_eq!(request(&app, WS, None, "", HOST, "").await.0, 401);
    let body = Some(json!({"token":token}));
    for (host, origin) in [
        (HOST, ""),
        (HOST, "null"),
        ("example.invalid", ORIGIN),
        (HOST, "http://127.0.0.1:31313"),
    ] {
        assert_eq!(
            request(&app, PAIR, body.clone(), "", host, origin).await.0,
            403
        );
    }
    let cookie = pair(&app, &token).await;
    assert_eq!(request(&app, PAIR, body, "", HOST, ORIGIN).await.0, 403);
    assert_eq!(request(&app, WS, None, &cookie, HOST, "").await.0, 200);
    assert_eq!(
        request(&app, WS, None, &cookie, HOST, "https://other.invalid")
            .await
            .0,
        403
    );
    assert_eq!(
        request(&app, CMD, Some(json!({})), &cookie, HOST, "")
            .await
            .0,
        403
    );
    assert_eq!(
        request(&app, "/data/dreaming.sqlite3", None, &cookie, HOST, "")
            .await
            .0,
        404
    );
    assert_eq!(
        request(&app, WS, None, &format!("{cookie}; {cookie}"), HOST, "")
            .await
            .0,
        401
    );
}

#[tokio::test]
async fn durable_mission_idempotent_retry_stop_and_restart() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let id = &ws["projectId"];
    let begin = start(id);
    let result = post(&app, &cookie, begin.clone()).await;
    assert_eq!(result.0, 200);
    let mission = &result.2["missions"][0];
    assert_eq!(mission["status"], "planning");
    assert_eq!(result.2["revision"], 1);
    let mut stop = json!({"action":"stop","requestId":"r2","projectId":id,"missionId":mission["id"],"expectedRevision":mission["revision"],"generation":0,"payload":{}});
    assert_eq!(post(&app, &cookie, stop.clone()).await.0, 409);
    stop["generation"] = mission["generation"].clone();
    let ended = post(&app, &cookie, stop).await;
    assert_eq!(ended.2["missions"][0]["status"], "stopped");
    assert_eq!(ended.2["missions"][0]["generation"], 2);
    assert_eq!(post(&app, &cookie, begin).await.2, ended.2);
    drop(app);
    let service = Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap();
    assert_eq!(
        serde_json::to_value(service.view().unwrap()).unwrap(),
        ended.2
    );
    let (app, _) = application(service, dir.path(), 39123).unwrap();
    assert_eq!(request(&app, WS, None, &cookie, HOST, "").await.0, 401);
}

#[tokio::test]
async fn denies_spoofing_and_rejects_stale_or_conflicting_profile_edits() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let id = &ws["projectId"];
    let mut cmd = start(id);
    cmd["actor"] = json!("admin");
    assert_eq!(post(&app, &cookie, cmd).await.0, 422);
    let mut cmd = start(id);
    cmd["payload"]["grant"] = json!(true);
    assert_eq!(post(&app, &cookie, cmd).await.0, 422);
    let mut cmd = start(id);
    cmd["action"] = json!("quiesced");
    assert_eq!(post(&app, &cookie, cmd).await.0, 422);
    assert_eq!(post(&app, &cookie, start(&json!("other"))).await.0, 422);
    let mut duplicate = json!({"requestId":"dupe","projectId":id,"action":"profile.duplicate","expectedRevision":0,
        "payload":{"id":"local-planning","profileVersion":1,"destination":"my-profile","name":"My profile"}});
    let result = post(&app, &cookie, duplicate.clone()).await;
    assert_eq!(result.0, 200);
    assert!(result.2["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == "my-profile"));
    duplicate["payload"]["destination"] = json!("new");
    assert_eq!(post(&app, &cookie, duplicate).await.0, 409);
    assert_eq!(post(&app, &cookie, start(id)).await.0, 409);
}

#[tokio::test]
async fn owner_only_profile_body_pinned_to_both_versions() {
    const DETAIL: &str = "/api/v1/profile-detail";
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    assert!(!ws.to_string().contains("system_prompt"));
    let query = json!({"projectId":ws["projectId"],"expectedRevision":0,"id":"local-planning","profileVersion":1});
    assert_eq!(
        request(&app, DETAIL, Some(query.clone()), "", HOST, ORIGIN)
            .await
            .0,
        401
    );
    let (_, _, mut profile) =
        request(&app, DETAIL, Some(query.clone()), &cookie, HOST, ORIGIN).await;
    assert!(profile["system_prompt"].is_string());
    profile["system_prompt"] = json!("Edited plan only");
    let edit = json!({"requestId":"owner/edit","action":"profile.edit","expectedRevision":0,"projectId":ws["projectId"],"payload":{"id":"local-planning","profileVersion":1,"name":"My planning","profile":profile}});
    assert_eq!(post(&app, &cookie, edit).await.0, 200);
    let mut next = query;
    assert_eq!(
        request(&app, DETAIL, Some(next.clone()), &cookie, HOST, ORIGIN)
            .await
            .0,
        409
    );
    next["expectedRevision"] = json!(1);
    assert_eq!(
        request(&app, DETAIL, Some(next.clone()), &cookie, HOST, ORIGIN)
            .await
            .0,
        409
    );
    next["profileVersion"] = json!(2);
    assert_eq!(
        request(&app, DETAIL, Some(next.clone()), &cookie, HOST, ORIGIN)
            .await
            .2["system_prompt"],
        "Edited plan only"
    );
    next["projectId"] = json!("other");
    assert_eq!(
        request(&app, DETAIL, Some(next), &cookie, HOST, ORIGIN)
            .await
            .0,
        422
    );
    assert_eq!(request(&app, "/brand.png", None, "", HOST, "").await.0, 200);
}

#[tokio::test]
async fn operator_attach_is_non_mission_local_and_profile_revocation_is_atomic() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let thread = &ws["supervisor"]["threadId"];
    let project = &ws["projectId"];
    let attach = json!({"requestId":"a","projectId":project,"action":"supervisor.attach","generation":0,"expectedRevision":0,"payload":{"threadId":thread,"profileId":"local-supervisor"}});
    let mut wrong = attach.clone();
    wrong["payload"]["threadId"] = json!("other");
    assert_eq!(post(&app, &cookie, wrong).await.0, 422);
    let attached = post(&app, &cookie, attach).await;
    assert_eq!(attached.0, 200);
    let panel = &attached.2["supervisor"];
    assert_eq!(panel["attached"], true);
    assert_eq!(panel["ceiling"], json!([]));
    assert_eq!(panel["localOnly"], true);
    assert_eq!(attached.2["missions"], json!([]));
    let mut disable = json!({"requestId":"d","projectId":project,"action":"supervisor.disable","generation":panel["generation"],"expectedRevision":0,"payload":{"threadId":thread}});
    assert_eq!(post(&app, &cookie, disable.clone()).await.0, 409);
    disable["expectedRevision"] = json!(1);
    let disabled = post(&app, &cookie, disable).await;
    assert_eq!(disabled.2["supervisor"]["enabled"], false);
    let archive = json!({"requestId":"arc","projectId":project,"action":"profile.archive","expectedRevision":2,"payload":{"id":"local-supervisor","profileVersion":1}});
    let archived = post(&app, &cookie, archive).await;
    assert_eq!(archived.2["supervisor"]["profileAvailable"], false);
    assert_eq!(archived.2["supervisor"]["enabled"], false);
}

#[tokio::test]
async fn no_broker_binding_means_no_model_catalog_and_no_claim_of_native_execution() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let notice = ws["notice"].as_str().unwrap();
    assert!(
        notice.starts_with("Local planning only.")
            && notice.contains("Plans never launch automatically.")
    );
    assert_eq!(ws["router"]["status"], "unconfigured");
    assert_eq!(ws["router"]["source"], "cockpit-tools");
    assert!(ws["router"]["pin"].is_null() && ws["router"]["quota"].is_null());
    assert!(ws["router"].get("catalog").is_none());
    assert!(ws["router"].get("credentials").is_none());
}

#[test]
fn editing_or_archiving_does_not_repin_a_mission_or_grant_native_start() {
    let first = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (dir, id, mission, pin) = first.block_on(archive_planning_profile_fixture());
    // An archive wakes the scheduler after commit. Dropping its Router does
    // not join an in-flight blocking queue read which still owns the Store.
    // End the original runtime before testing restart and reacquire the
    // unchanged exclusive lease exactly once; no retry or timing sleep.
    first.shutdown_timeout(std::time::Duration::from_secs(5));

    let restarted = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    restarted.block_on(async {
        let service = Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap();
        let (app, code) = application(service, dir.path(), 39123).unwrap();
        let cookie = pair(&app, &code).await;
        let stop = json!({"requestId":"stop","action":"stop","projectId":id,"missionId":mission["id"],
            "expectedRevision":mission["revision"],"generation":mission["generation"],"payload":{}});
        let ended = post(&app, &cookie, stop).await;
        assert_eq!(ended.0, 200);
        assert_eq!(ended.2["missions"][0]["status"], "stopped");
        assert_eq!(ended.2["missions"][0]["leadProfile"], pin);
    });
}

async fn archive_planning_profile_fixture() -> (tempfile::TempDir, Value, Value, Value) {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let eligibility = |view: &Value| {
        view["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "local-planning")
            .unwrap()["eligibility"]
            .clone()
    };
    let id = &ws["projectId"];
    assert_eq!(eligibility(&ws)["canStart"], true);
    let started = post(&app, &cookie, start(id)).await;
    assert_eq!(started.0, 200);
    let mission = &started.2["missions"][0];
    let mut pin = mission["leadProfile"].clone();
    assert_eq!(pin["current"], true);
    assert_eq!(pin["profileVersion"], 1);
    assert_eq!(pin["runtime"], "planning");
    assert!(pin["manifestDigest"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    let query =
        json!({"projectId":id,"expectedRevision":1,"id":"local-planning","profileVersion":1});
    let (_, _, mut profile) = request(
        &app,
        "/api/v1/profile-detail",
        Some(query),
        &cookie,
        HOST,
        ORIGIN,
    )
    .await;
    profile["runtime"] = json!("native");
    profile["provider_instance"] = json!("unbound");
    profile["model"] = json!("requested");
    profile["system_prompt"] = json!("private-prompt");
    profile["grants"] = json!([{"capability":"read","resource":"private-path"}]);
    let edit = json!({"requestId":"edit","action":"profile.edit","projectId":id,"expectedRevision":1,
        "payload":{"id":"local-planning","profileVersion":1,"name":"Native request","profile":profile}});
    let edited = post(&app, &cookie, edit).await;
    assert_eq!(edited.0, 200);
    let status = eligibility(&edited.2);
    assert_eq!(status["canStart"], false);
    assert_eq!(status["requestedGrants"], 1);
    assert_eq!(status["reason"], "native_unbound");
    assert!(!edited.2.to_string().contains("private-"));
    pin["current"] = json!(false);
    assert_eq!(edited.2["missions"][0]["leadProfile"], pin);

    // A forged request bypassing the disabled UI still goes through pin().
    let mut blocked = start(id);
    blocked["requestId"] = json!("unsupported");
    blocked["expectedRevision"] = json!(2);
    blocked["payload"]["profileVersion"] = json!(2);
    assert_eq!(post(&app, &cookie, blocked).await.0, 422);
    let archive = json!({"requestId":"archive","action":"profile.archive","projectId":id,"expectedRevision":2,
        "payload":{"id":"local-planning","profileVersion":2}});
    let archived = post(&app, &cookie, archive).await;
    assert_eq!(archived.0, 200);
    assert_eq!(archived.2["missions"][0]["leadProfile"], pin);
    assert_eq!(archived.2["missions"].as_array().unwrap().len(), 1);
    drop(app);
    (dir, (*id).clone(), (*mission).clone(), pin)
}

fn advisor_command(ws: &Value, id: &str, idx: Option<usize>, action: &str) -> Value {
    let scope = idx.map_or(ws, |n| &ws["missions"][n]);
    let pane = &scope["supervisor"];
    let mut command = json!({
        "requestId":id,"projectId":ws["projectId"],"expectedRevision":ws["revision"],
        "generation":pane["generation"].as_u64().unwrap_or(0),
        "payload":{"threadId":pane["threadId"]},"action":action
    });
    if idx.is_some() {
        command["missionId"] = scope["id"].clone();
    }
    if action == "supervisor.attach" {
        command["payload"]["profileId"] = json!("local-supervisor");
    }
    command
}

async fn two_missions(app: &Router, cookie: &str) -> Value {
    let ws = request(app, WS, None, cookie, HOST, "").await.2;
    let first = start(&ws["projectId"]);
    let mut second = first.clone();
    let started = post(app, cookie, first).await;
    assert_eq!(started.0, 200);
    second["requestId"] = json!("第二 %3A");
    second["expectedRevision"] = started.2["revision"].clone();
    let next = post(app, cookie, second).await;
    assert_eq!(next.0, 200);
    next.2
}

#[tokio::test]
async fn advisory_target_requires_cookie_project_workspace_revision_and_exact_mission() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = two_missions(&app, &cookie).await;
    let second = &ws["missions"][1];
    let attach = advisor_command(&ws, "attach", Some(0), "supervisor.attach");
    assert_eq!(post(&app, "", attach.clone()).await.0, 401);
    let forged = [
        ("projectId", json!("wrong"), 422),
        ("missionId", json!("unknown"), 422),
        ("missionId", second["id"].clone(), 422),
        ("missionId", Value::Null, 422),
        ("generation", json!(7), 409),
        ("expectedRevision", json!(1), 409),
        (
            "payload",
            json!({"threadId":ws["supervisor"]["threadId"],"profileId":"local-supervisor"}),
            422,
        ),
    ];
    for (key, value, code) in forged {
        let mut request = attach.clone();
        request[key] = value;
        assert_eq!(post(&app, &cookie, request).await.0, code);
    }
    assert_eq!(request(&app, WS, None, &cookie, HOST, "").await.2, ws);
    let saved = post(&app, &cookie, attach.clone()).await;
    assert_eq!(saved.0, 200);
    assert_eq!(post(&app, &cookie, attach).await.2, saved.2);
    let stale = advisor_command(&ws, "different", Some(1), "supervisor.attach");
    assert_eq!(post(&app, &cookie, stale).await.0, 409);
    let current = &saved.2["missions"][0];
    assert_eq!(current["supervisor"]["missionId"], current["id"]);
    assert_eq!(current["supervisor"]["enabled"], true);
    assert_eq!(current["revision"], ws["missions"][0]["revision"]);
    assert_eq!(&saved.2["missions"][1], second);
    assert_eq!(saved.2["supervisor"], ws["supervisor"]);
}

#[tokio::test]
async fn three_advisors_keep_separate_identity_through_stop_restart_and_profile_archive() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let mut ws = two_missions(&app, &cookie).await;
    for (scope, id) in [(None, "main"), (Some(0), "A"), (Some(1), "B")] {
        let cmd = advisor_command(&ws, id, scope, "supervisor.attach");
        let saved = post(&app, &cookie, cmd).await;
        assert_eq!(saved.0, 200);
        ws = saved.2;
    }
    let a = &ws["missions"][0];
    let b = &ws["missions"][1];
    let descriptor = |scope: &Value| {
        scope["supervisor"]["conversationId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for scope in [&ws, a, b] {
        assert_eq!(
            scope["supervisor"]["availableProfileIds"],
            json!(["local-supervisor"])
        );
    }
    let identities = [descriptor(&ws), descriptor(a), descriptor(b)];
    assert_eq!(
        identities
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    let disable = advisor_command(&ws, "disable", Some(1), "supervisor.disable");
    let saved = post(&app, &cookie, disable).await;
    assert_eq!(saved.0, 200);
    assert_eq!(saved.2["missions"][1]["supervisor"]["enabled"], false);
    let stop = json!({"action":"stop","requestId":"stop","projectId":ws["projectId"],
        "missionId":a["id"],"expectedRevision":a["revision"],"generation":a["generation"],"payload":{}});
    let stopped = post(&app, &cookie, stop).await;
    assert_eq!(stopped.0, 200);
    assert_eq!(stopped.2["missions"][0]["status"], "stopped");
    assert_eq!(stopped.2["missions"][0]["supervisor"], a["supervisor"]);
    assert_eq!(stopped.2["missions"][1]["status"], "planning");
    assert_eq!(stopped.2["supervisor"], ws["supervisor"]);
    drop(app);
    let service = Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap();
    let (app, code) = application(service, dir.path(), 39123).unwrap();
    assert_eq!(request(&app, WS, None, &cookie, HOST, "").await.0, 401);
    let cookie = pair(&app, &code).await;
    let prior = request(&app, WS, None, &cookie, HOST, "").await.2;
    assert_eq!(prior, stopped.2);
    let enable = advisor_command(&prior, "resume-B", Some(1), "supervisor.enable");
    let resumed = post(&app, &cookie, enable).await;
    assert_eq!(resumed.0, 200);
    let archive = json!({"requestId":"archive","action":"profile.archive",
        "projectId":prior["projectId"],"expectedRevision":resumed.2["revision"],
        "payload":{"id":"local-supervisor","profileVersion":1}});
    let final_ws = post(&app, &cookie, archive).await;
    assert_eq!(final_ws.0, 200);
    for (n, scope) in [
        &final_ws.2,
        &final_ws.2["missions"][0],
        &final_ws.2["missions"][1],
    ]
    .into_iter()
    .enumerate()
    {
        let panel = &scope["supervisor"];
        assert_eq!(descriptor(scope), identities[n]);
        assert_eq!(panel["availableProfileIds"], json!([]));
        assert_eq!(panel["enabled"], false);
        assert_eq!(panel["profileAvailable"], false);
        for key in ["ceiling", "grants", "observations", "history"] {
            assert_eq!(panel[key], json!([]));
        }
    }
}

#[path = "loopback/events.rs"]
mod events;

#[path = "loopback/preflight.rs"]
mod preflight;

#[path = "loopback/mission_status.rs"]
mod mission_status;

#[path = "loopback/cockpit.rs"]
mod cockpit;

#[path = "loopback/revalidate.rs"]
mod revalidate;

#[tokio::test]
async fn local_planning_marker_survives_restart_without_a_false_stop_obligation() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let start = start(&ws["projectId"]);
    let (status, _, started) = post(&app, &cookie, start.clone()).await;
    assert_eq!(status, 200);
    let mission = &started["missions"][0];
    assert_eq!(mission["status"], "planning");
    drop(app);

    // Inspect the actual persisted intent after the service releases ownership.
    let data = dir.path().join("data");
    let project = dir.path().join("project");
    let project_id = ws["projectId"].as_str().unwrap();
    let mut db = dreaming_store::Store::open(&data, project_id, "local-owner").unwrap();
    let snapshot = db.read::<Value>().unwrap();
    let stored = &snapshot.state["missions"][0];
    assert_eq!(stored["id"], mission["id"]);
    let intent = stored["pending"][""].as_str().unwrap();
    let mut callbacks = 0;
    let claim = db.dispatch(intent, |_| callbacks += 1);
    let refused = matches!(claim, Err(dreaming_store::Error::Conflict));
    let outstanding = db.outstanding(mission["id"].as_str().unwrap()).unwrap();
    assert_eq!(db.read::<Value>().unwrap().revision, snapshot.revision);
    drop(db);

    let open = || Service::open(&data, &project).unwrap();
    let (app, token) = application(open(), dir.path(), 39123).unwrap();
    let cookie = pair(&app, &token).await;
    assert_eq!(post(&app, &cookie, start).await.2, started);
    let stop = json!({"action":"stop","requestId":"r2","projectId":project_id,
        "missionId":mission["id"],"expectedRevision":mission["revision"],
        "generation":mission["generation"],"payload":{}});
    let (status, _, stopped) = post(&app, &cookie, stop.clone()).await;
    assert_eq!(status, 200);
    assert_eq!(
        (
            callbacks,
            refused,
            outstanding.len(),
            stopped["missions"][0]["status"].as_str()
        ),
        (0, true, 0, Some("stopped"))
    );
    assert_eq!(stopped["missions"][0]["generation"], 2);
    assert_eq!(post(&app, &cookie, stop).await.2, stopped);
    drop(app);
    assert_eq!(
        serde_json::to_value(open().view().unwrap()).unwrap(),
        stopped
    );
}

#[path = "loopback/options.rs"]
mod options;

#[path = "loopback/chat_prefix.rs"]
mod chat_prefix;
