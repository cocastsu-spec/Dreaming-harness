#![cfg(target_os = "linux")]

use axum::{body::{to_bytes, Body}, http::{header, Request}, Router};
use dreaming_server::{application, service::Service};
use dreaming_store::Store;
use dreaming_ui_contract::Command;
use serde_json::{json, Value};
use std::{
    fs, os::unix::fs::PermissionsExt, path::Path, process::Command as Process,
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tower::ServiceExt;

const PORT: u16 = 39123;
const OWNER: &str = "local-owner";
const KIND: &str = "native.slp.step.v1";
const HEAD: &str = "Expired FIFO sentinel";
const NEXT: &str = "Admitted FIFO sentinel";
const EXPIRED: &str = "Mission elapsed-time budget exhausted before dispatch.";
const INVALID: &str = "Native reply does not match the requested role or result schema.";

// This child only speaks the local fixture protocol. It never runs a tool.
// After logging receipt of the actual turn frame, return a terminal response
// whose JSON shape cannot advance the Mission into a second role turn.
const ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, pathlib, sys
def emit(frame):
    print(json.dumps(frame), flush=True)
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    p = request.get("params", {})
    if method == "initialized":
        continue
    if method == "initialize":
        body = {"userAgent":"codex_cli_rs/0.177.4"}
    elif method == "account/read":
        body = {"requiresOpenaiAuth":False}
    elif method == "mcpServerStatus/list":
        body = {"data":[],"nextCursor":None}
    elif method == "thread/start":
        assert p["environments"] == [] and p["sandbox"] == "read-only"
        body = {"thread":{"id":"h7-fixture-session"},"cwd":p["cwd"],
                "approvalPolicy":"never","approvalsReviewer":"user",
                "sandbox":{"type":"readOnly","networkAccess":False},"model":p["model"]}
    elif method == "turn/start":
        assert p["environments"] == [] and p["approvalPolicy"] == "never"
        msg = "\n".join(item["text"] for item in p["input"] if item["type"] == "text")
        label = ("expired" if "Expired FIFO sentinel" in msg
                 else "successor" if "Admitted FIFO sentinel" in msg else "unexpected")
        journal = pathlib.Path(__file__).resolve().with_name("received-turns")
        with journal.open("a", encoding="utf8") as out:
            out.write(label + "\n")
        turn = {"id":"h7-fixture-turn","items":[]}
        emit({"id":request["id"],"result":{"turn":dict(turn,status="inProgress")}})
        emit({"method":"item/completed","params":{"threadId":p["threadId"],
              "turnId":turn["id"],"item":{"type":"agentMessage","id":"h7-fixture-answer",
              "text":"{\"type\":\"fixture_stop\"}"}}})
        emit({"method":"turn/completed","params":{"threadId":p["threadId"],
              "turn":dict(turn,status="completed")}})
        continue
    else:
        raise AssertionError(method)
    emit({"id":request["id"],"result":body})
"#;

fn git(root: &Path, project: &Path, args: &[&str]) -> String {
    let done = Process::new("/usr/bin/git")
        .args(args).current_dir(project).env_clear()
        .env("HOME", root).env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null").env("PATH", "/usr/bin:/bin")
        .output().unwrap();
    assert!(done.status.success(), "temporary Git operation failed");
    String::from_utf8(done.stdout).unwrap()
}

async fn request(app: &Router, path: &str, body: Option<Value>, cookie: &str)
    -> (Value, Option<String>)
{
    let response = app.clone().oneshot(
        Request::builder().method(if body.is_some() { "POST" } else { "GET" })
            .uri(path).header(header::HOST, "127.0.0.1:39123")
            .header(header::ORIGIN, "http://127.0.0.1:39123")
            .header(header::COOKIE, cookie).header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.map(|v| v.to_string()).unwrap_or_default())).unwrap()
    ).await.unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let cookie = response.headers().get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (serde_json::from_slice(&bytes).unwrap(), cookie)
}

fn admit(service: &mut Service, id: &str, action: &str, payload: Value) {
    let ws = service.view().unwrap();
    service.command(Command {
        request_id: id.into(), action: action.into(), project_id: ws.project_id,
        mission_id: None, expected_revision: Some(ws.revision), generation: None, payload,
    }).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_head_never_reaches_controlled_actor_and_successor_is_admitted_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let project = root.join("project");
    let data = root.join("data");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("sample.txt"), "fixture\n").unwrap();
    git(&root, &project, &["init", "--quiet", "--template="]);
    git(&root, &project, &["add", "sample.txt"]);
    git(&root, &project, &["-c","user.name=Test","-c","user.email=test@example.invalid",
          "commit","-qm","fixture"]);
    let head = git(&root, &project, &["rev-parse", "HEAD"]);
    let actor = root.join("fixture-codex");
    let witness = root.join("received-turns");
    fs::write(&actor, ACTOR).unwrap();
    fs::set_permissions(&actor, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(root.join("isolated")).unwrap();
    // This standalone integration-test process has one test and no real CLI.
    std::env::set_var("DREAMING_CODEX_BIN", &actor);
    for name in ["HOME", "CODEX_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
        std::env::set_var(name, root.join("isolated"));
    }
    for name in ["DREAMING_CLAUDE_BIN","DREAMING_COCKPIT_GRANT","DREAMING_PEER_BIN",
                 "DREAMING_TERMINAL_BIN"] { std::env::remove_var(name); }

    let mut service = Service::open(&data, &project).unwrap();
    for role in ["lead", "engineer", "reviewer"] {
        let mut grants = vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
        if role == "engineer" {
            grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));
        }
        admit(&mut service, &format!("profile-{role}"), "profile.create",
              json!({"id":role,"name":role,"profileVersion":0,"profile":{"role":role,
                     "runtime":"codex","provider_instance":"codex","model":"fixture",
                     "reasoning":null,"mode":"ask","system_prompt":"fixture","skills":[],
                     "grants":grants,"worktree":"mission","environment":"project",
                     "supervisor_default":false}}));
    }
    for (id, objective) in [("start-expired", HEAD), ("start-successor", NEXT)] {
        admit(&mut service, id, "start", json!({
              "objective":objective,"profileId":"lead","profileVersion":1,
              "budget":{"version":1,"maxElapsedMs":60000,"maxTurns":12,"maxDepth":3}}));
    }
    let initial = serde_json::to_value(service.view().unwrap()).unwrap();
    let find = |text: &str| -> String {
        initial["missions"].as_array().unwrap().iter()
            .find(|m| m["objective"] == text).unwrap()["id"].as_str().unwrap().into()
    };
    let expired = find(HEAD);
    let successor = find(NEXT);
    drop(service);

    // Deterministically age only the deposited head while there is no pump.
    let mut store = Store::open(&data, initial["projectId"].as_str().unwrap(), OWNER).unwrap();
    assert_eq!(store.next_queued(KIND).unwrap().unwrap().1, expired);
    store.mutate::<Value>(OWNER, "h7-fixture-clock", &expired, |snap, _| {
        snap.state["executions"][&expired]["budget"]["started_ms"] = json!(1);
        Ok(())
    }).unwrap();
    drop(store);

    // Asset placeholders are needed by application(); this test exercises
    // the real authenticated Workspace API and process boundary, not UI.
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file), b"non-UI fixture").unwrap();
    }
    let (app, pairing) = application(Service::open(&data, &project).unwrap(), &root, PORT).unwrap();
    let (_, cookie) = request(&app, "/api/v1/pair", Some(json!({"token":pairing})), "").await;
    let cookie = cookie.unwrap();
    let read = || request(&app, "/api/v1/workspace", None, &cookie);
    let _ = tokio::join!(read(), read(), read(), read());
    let finished = timeout(Duration::from_secs(10), async {
        loop {
            let (current, _) = read().await;
            let missions = current["missions"].as_array().unwrap();
            let a = missions.iter().find(|m| m["id"] == expired).unwrap();
            let b = missions.iter().find(|m| m["id"] == successor).unwrap();
            if a["execution"]["error"] == EXPIRED && b["execution"]["error"] == INVALID {
                assert!(a["execution"]["receipt"].is_null());
                break current;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("expected terminal fixture projections were not reached");
    for (readback, _) in [read().await, read().await] {
        assert_eq!(readback["missions"], finished["missions"]);
    }
    assert_eq!(fs::read_to_string(&witness).unwrap(), "successor\n");
    assert_eq!(git(&root, &project, &["rev-parse", "HEAD"]), head);
    assert!(git(&root, &project, &["status", "--porcelain", "--untracked-files=all"]).is_empty());
}
