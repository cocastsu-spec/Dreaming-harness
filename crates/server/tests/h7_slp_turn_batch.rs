#![cfg(target_os = "linux")]

use axum::{body::{to_bytes, Body}, http::{header, Request}, Router};
use dreaming_server::{application, service::Service};
use dreaming_ui_contract::Command;
use serde_json::{json, Value};
use std::{
    fs, os::unix::fs::PermissionsExt, path::Path, process::Command as Process,
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tower::ServiceExt;

// L5-072: exercise the owner-facing Start API and real scheduler. Local-only
// transport / Git scaffold derived from the in-repo h7_slp_lifecycle test.
const PORT: u16 = 39123;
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
        journal = pathlib.Path(__file__).resolve().with_name("received-turns")
        with journal.open("a", encoding="utf8") as out:
            out.write("thread/start\n")
        body = {"thread":{"id":"h7-fixture-session"},"cwd":p["cwd"],
                "approvalPolicy":"never","approvalsReviewer":"user",
                "sandbox":{"type":"readOnly","networkAccess":False},"model":p["model"]}
    elif method == "turn/start":
        journal = pathlib.Path(__file__).resolve().with_name("received-turns")
        with journal.open("a", encoding="utf8") as out:
            out.write("turn/start\n")
        assert p["environments"] == [] and p["approvalPolicy"] == "never"
        question = json.loads(p["input"][0]["text"].splitlines()[-1])
        operation = question["operation"]
        if operation == "plan":
            assert question["objective"] == "Two independent budget tasks"
            criterion = {"id":"seed","oracle":"tracked:sample.txt","expected":"changed"}
            tasks = [{"id":name,"objective":"Update sample " + name,
                      "dependencies":[],"criteria":[criterion]} for name in ("a","b")]
            answer = {"type":"plan","tasks":tasks,"integration":[criterion],"assign":["a","b"]}
            frame = "plan"
        elif operation == "engineer":
            task = question["task"]
            assert task in ("a","b") and question["objective"] == "Update sample " + task
            assert question["files"]["sample.txt"] == ["fixture\n",True]
            answer = {"type":"submit","edits":{"sample.txt":"changed\n"}}
            frame = "engineer-" + task
        else:
            raise AssertionError(operation)
        with journal.open("a", encoding="utf8") as out:
            out.write(frame + "\n")
        turn = {"id":"h7-fixture-turn","items":[]}
        emit({"id":request["id"],"result":{"turn":dict(turn,status="inProgress")}})
        emit({"method":"item/completed","params":{"threadId":p["threadId"],
              "turnId":turn["id"],"item":{"type":"agentMessage","id":"h7-fixture-answer",
              "text":json.dumps(answer)}}})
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
    -> (u16, Value, Option<String>)
{
    let response = app.clone().oneshot(
        Request::builder().method(if body.is_some() { "POST" } else { "GET" })
            .uri(path).header(header::HOST, "127.0.0.1:39123")
            .header(header::ORIGIN, "http://127.0.0.1:39123")
            .header(header::COOKIE, cookie).header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.map(|v| v.to_string()).unwrap_or_default())).unwrap()
    ).await.unwrap();
    let status = response.status().as_u16();
    let cookie = response.headers().get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap(), cookie)
}

fn admit(service: &mut Service, id: &str, action: &str, payload: Value) {
    let ws = service.view().unwrap();
    service.command(Command {
        request_id: id.into(), action: action.into(), project_id: ws.project_id,
        mission_id: None, expected_revision: Some(ws.revision), generation: None, payload,
    }).unwrap();
}


fn command(ws: &Value, mission: &Value, id: &str, action: &str, payload: Value) -> Value {
    json!({"action":action,"requestId":id,"projectId":ws["projectId"],
        "missionId":mission["id"],"expectedRevision":mission["revision"],
        "generation":mission["generation"],"payload":payload})
}


async fn arm(limit: u32, accepted: bool) {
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
                     "reasoning":null,"mode":"supervised","system_prompt":"fixture","skills":[],
                     "grants":grants,"worktree":"mission","environment":"project",
                     "supervisor_default":false}}));
    }

    drop(service);
    // Asset placeholders are needed by application(); this test exercises
    // the real authenticated Workspace API and process boundary, not UI.
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file), b"non-UI fixture").unwrap();
    }
    let (app, pairing) = application(Service::open(&data, &project).unwrap(), &root, PORT).unwrap();

    let (code, _, cookie) = request(&app, "/api/v1/pair", Some(json!({"token":pairing})), "").await;
    assert_eq!(code, 200);
    let cookie = cookie.unwrap();
    let read = || request(&app, "/api/v1/workspace", None, &cookie);
    let post = |cmd| request(&app, "/api/v1/commands", Some(cmd), &cookie);

    let (code, ws, _) = read().await;
    assert_eq!(code, 200);
    assert_eq!(ws["missions"], json!([]));
    let (code, started, _) = post(json!({"action":"start","requestId":"start","projectId":ws["projectId"],
        "expectedRevision":ws["revision"],"payload":{"objective":"Two independent budget tasks","profileId":"lead","profileVersion":1,
        "budget":{"version":1,"maxElapsedMs":60000,"maxTurns":limit,"maxDepth":1}}})).await;
    assert_eq!(code, 200);
    let mission_id = started["missions"][0]["id"].as_str().unwrap();
    let ready = timeout(Duration::from_secs(10), async {
        loop {
            let (code, current, _) = read().await;
            assert_eq!(code, 200);
            let e = &current["missions"][0]["execution"];
            if e["error"].is_string() || e["approval"]["id"].is_string() {
                break current;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("post-plan whole-batch budget decision");
    let m = &ready["missions"][0];
    assert_eq!(m["id"], mission_id);
    let mut ids: Vec<_> = m["tasks"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    ids.sort();
    assert_eq!(ids, ["a", "b"]);
    let tasks = m["tasks"].as_array().unwrap();
    assert!(tasks.iter().all(|task| task["owner"].is_string() && task["status"] == "running"));
    assert_ne!(tasks[0]["owner"], tasks[1]["owner"]);
    assert_eq!(fs::read_to_string(&witness).unwrap(), "thread/start\nturn/start\nplan\n");
    if accepted {
        let setup = &m["execution"]["approval"];
        assert!(m["execution"]["error"].is_null());
        let summary = setup["summary"].as_str().unwrap();
        assert_eq!(summary.matches("Create private Git checkout").count(), 2);
        assert!(summary.contains("for \"a\".") && summary.contains("for \"b\"."));
        let (code, _, _) = post(command(&ready, m, "allow-checkout", "mission.approval",
            json!({"id":setup["id"],"allow":true}))).await;
        assert_eq!(code, 200);
        timeout(Duration::from_secs(10), async {
            loop {
                let (code, state, _) = read().await;
                assert_eq!(code, 200);
                let e = &state["missions"][0]["execution"];
                assert!(e["error"].is_null());
                if let Some(s) = e["approval"]["summary"].as_str().filter(|s| s.contains("Apply and commit")) {
                    assert_eq!(s.matches("Apply and commit").count(), 2);
                    assert!(s.contains("for \"a\" at") && s.contains("for \"b\" at"));
                    assert_ne!(e["approval"]["id"], setup["id"]);
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("both admitted Engineers must reach the separate batch patch gate");
        let journal = fs::read_to_string(&witness).unwrap();
        let mut lines = journal.strip_prefix("thread/start\nturn/start\nplan\n").unwrap()
            .lines().collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(lines, ["engineer-a", "engineer-b", "thread/start", "thread/start",
                           "turn/start", "turn/start"]);
        println!("maxTurns={limit}: lead=1 engineer-a=1 engineer-b=1; batch patch approval pending");
    } else {
        assert_eq!(m["execution"]["phase"], "blocked");
        assert_eq!(m["execution"]["error"], "Insufficient mission turn budget for the next complete batch.");
        assert!(m["execution"]["approval"].is_null());
        let before = &ready["missions"];
        for _ in 0..2 {
            let (code, observed, _) = read().await;
            assert_eq!(code, 200);
            assert_eq!(&observed["missions"], before);
        }
        assert_eq!(fs::read_to_string(&witness).unwrap(), "thread/start\nturn/start\nplan\n");
        assert_eq!(git(&root, &project, &["worktree","list","--porcelain"])
            .lines().filter(|line| line.starts_with("worktree ")).count(), 1);
        println!("maxTurns={limit}: whole batch refused; lead=1 engineer thread/start=0 turn/start=0 private checkout=0");
    }
    assert_eq!(git(&root, &project, &["rev-parse","HEAD"]), head);
    assert!(git(&root, &project, &["status","--porcelain"]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_turn_budget_admits_both_ready_jobs_or_dispatches_neither() {
    // A single Engineer could fit at 2, so accepting just the first job
    // would be distinguishable from denying the full two-job reservation.
    arm(2, false).await;
    arm(3, true).await;
}
