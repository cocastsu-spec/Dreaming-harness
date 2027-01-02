//! L5-001: a distinct plain Send to the same busy Direct thread is not admitted.
//! Real Embedded HTTP dispatch and native process adapter; the child is a local
//! protocol fixture, not Claude inference. No browser, listener, edits or Stop.
#![cfg(all(target_os = "linux", feature = "desktop"))]

use axum::http::{header, Request};
use dreaming_server::{
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use serde_json::{json, Value};
use std::{env, fs, os::unix::fs::PermissionsExt, time::Duration};

// Only the protocol peer is synthetic. Record every launch before input
// validation, so a competing request can't hide by failing inside this child.
const ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, os, pathlib, sys, time

home = pathlib.Path(os.environ["CLAUDE_CONFIG_DIR"])
with (home / "starts").open("a", encoding="ascii") as stream:
    stream.write("start\n")
frame = json.loads(sys.stdin.readline())
assert frame["type"] == "user" and frame["message"]["content"] == "first only"
sid = "463a9e54-12d3-45a3-b5e6-aaaa00000001"
def emit(**fields):
    print(json.dumps(dict(fields, session_id=sid)), flush=True)
emit(type="system", subtype="init", uuid="fixture-turn", tools=[], model="fixture")
emit(type="assistant", message={"content":[{"type":"text","text":"fixture is holding"}]})
deadline = time.monotonic() + 20
while not (home / "release").exists():
    if time.monotonic() >= deadline:
        sys.exit(1)
    time.sleep(0.01)
emit(type="result", subtype="success", is_error=False, result="fixture is holding")
"#;

// Follows the private request harness in tests/embedded_chat.rs. No network
// socket is bound and no external provider is selected.
async fn call(app: &Embedded, path: &str, body: Option<Value>, code: u16) -> Value {
    let uri = format!("dreaming://localhost/api/v1/{path}");
    let req = match body {
        Some(v) => Request::post(uri)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-dreaming-view", "workspace")
            .body(serde_json::to_vec(&v).unwrap()),
        None => Request::get(uri)
            .header("x-dreaming-view", "workspace")
            .body(Vec::new()),
    }
    .unwrap();
    let response = app.handle(WINDOW, req).await;
    assert_eq!(response.status(), code, "{path}");
    serde_json::from_slice(response.body()).unwrap()
}

async fn wait(app: &Embedded, id: &Value, status: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let state = call(app, "chat", None, 200).await;
            let threads = state["threads"].as_array().unwrap();
            assert_eq!(threads.len(), 1);
            let t = &threads[0];
            assert_eq!(&t["id"], id);
            assert_ne!(t["status"], "failed", "fixture turn failed: {t}");
            if t["status"] == status && t["messages"].as_array().unwrap().iter().any(|m|
                m["role"] == "assistant" && m["text"] == "fixture is holding")
            {
                return t.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("original thread never reached the expected state")
}

#[tokio::test(flavor = "current_thread")]
async fn distinct_plain_send_is_refused_while_the_original_turn_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("fixture-home");
    let project = root.join("empty-project");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&project).unwrap();
    let actor = root.join("fixture-claude");
    fs::write(&actor, ACTOR).unwrap();
    fs::set_permissions(&actor, fs::Permissions::from_mode(0o700)).unwrap();

    // A standalone integration target with one case. Grant no other runtime.
    for k in ["DREAMING_CODEX_BIN", "DREAMING_PEER_BIN", "DREAMING_COCKPIT_GRANT",
              "DREAMING_TERMINAL_BIN"] {
        env::remove_var(k);
    }
    for k in ["HOME", "CLAUDE_CONFIG_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
        env::set_var(k, &home);
    }
    env::set_var("DREAMING_CLAUDE_BIN", &actor);
    let service = Service::open(&root.join("data"), &project).unwrap();
    let app = Embedded::new(service, [b"unused"; 5]).unwrap();
    let project = call(&app, "chat", None, 200).await["projectId"].clone();
    let sent = call(&app, "chat/send", Some(json!({
        "projectId":project, "requestId":"send-one", "provider":"claude",
        "model":"fixture", "prompt":"first only"
    })), 200).await;
    let thread = &sent["selectedThreadId"];
    assert!(thread.is_string());
    let held = wait(&app, thread, "running").await;
    assert!(held["turnId"].is_string());
    assert_eq!(fs::read_to_string(home.join("starts")).unwrap(), "start\n");

    // All fields match the chosen provider/model; only the second request
    // ID and input are fresh. Do not conflate a replay with contention.
    call(&app, "chat/send", Some(json!({
        "projectId":project, "threadId":thread, "requestId":"send-competing",
        "provider":"claude", "model":"fixture", "prompt":"different plain input"
    })), 409).await;
    let still_held = wait(&app, thread, "running").await;
    assert_eq!(held["turnId"], still_held["turnId"]);
    assert_eq!(held["messages"], still_held["messages"]);

    fs::write(home.join("release"), b"ok").unwrap();
    let done = wait(&app, thread, "completed").await;
    assert_eq!(done["turnId"], held["turnId"]);
    let users: Vec<_> = done["messages"].as_array().unwrap().iter()
        .filter(|m| m["role"] == "user").map(|m| m["text"].as_str().unwrap()).collect();
    assert_eq!(users, ["first only"]);
    assert_eq!(fs::read_to_string(home.join("starts")).unwrap(), "start\n");
}
