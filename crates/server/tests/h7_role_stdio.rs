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

const PORT: u16 = 39123;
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



fn thread<'a>(chat: &'a Value, id: &Value) -> &'a Value {
    chat["threads"].as_array().unwrap().iter().find(|t| &t["id"] == id).unwrap()
}

async fn until(mut probe: impl AsyncFnMut() -> Option<Value>, label: &str) -> Value {
    timeout(Duration::from_secs(12), async {
        loop {
            if let Some(value) = probe().await { break value; }
            sleep(Duration::from_millis(15)).await;
        }
    }).await.unwrap_or_else(|_| panic!("first unmet fixture checkpoint: {label}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_engineer_reply_reaches_supervisor_without_releasing_patch() {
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
    let post = async |path: &str, body: Value| {
        let (status, value, _) = request(&app, path, Some(body), &cookie).await;
        assert_eq!(status, 200, "POST {path} returned {status}");
        value
    };
    let read = async |path: &str| {
        let (status, value, _) = request(&app, path, None, &cookie).await;
        assert_eq!(status, 200, "GET {path} returned {status}");
        value
    };
    let ws = read("/api/v1/workspace").await;
    let project_id = &ws["projectId"];
    assert_eq!(ws["missions"], json!([]));
    let direct = post("/api/v1/chat/send", json!({"projectId":project_id,"requestId":"direct",
        "provider":"codex","model":"fixture","prompt":"One ordinary Direct request"})).await;
    let direct_id = &direct["selectedThreadId"];
    let state = until(async || {
        let chat = read("/api/v1/chat").await;
        let t = thread(&chat, direct_id);
        assert_ne!(t["status"], "failed", "Direct fixture failed");
        (t["status"] == "completed").then_some(chat)
    }, "ordinary Direct completion").await;
    assert!(thread(&state,direct_id)["messages"].as_array().unwrap().iter()
        .any(|m| m["role"] == "assistant" && m["text"] == "Ordinary Direct reply."));
    assert_eq!(state["inbox"], json!([]));
    let ws = read("/api/v1/workspace").await;
    assert_eq!(ws["missions"], json!([]));
    println!("PASS Direct: one expected reply, zero Missions and relay receipts");

    // Arrange the sole synthetic Mission and its checkout gate. The question
    // cannot create tasks, change grants, or authorize application of a patch.
    post("/api/v1/commands", json!({"action":"start","requestId":"start-fixture","projectId":project_id,
        "expectedRevision":ws["revision"],"payload":{"objective":"Check synthetic sample",
        "profileId":"lead","profileVersion":1,"budget":{"version":1,"maxElapsedMs":60000,
        "maxTurns":12,"maxDepth":3}}})).await;
    let state = until(async || {
        let state = read("/api/v1/workspace").await;
        state["missions"][0]["execution"]["approval"]["id"].is_string().then_some(state)
    }, "supervised checkout approval").await;
    let m = &state["missions"][0];
    let gate = &m["execution"]["approval"];
    assert!(gate["summary"].as_str().unwrap().contains("Create private Git checkout"));
    fs::write(root.join("hold-engineer"), b"").unwrap();
    post("/api/v1/commands", json!({"action":"mission.approval","requestId":"arrange-checkout",
        "projectId":project_id,"missionId":m["id"],"expectedRevision":m["revision"],
        "generation":m["generation"],"payload":{"id":gate["id"],"allow":true}})).await;
    let held = until(async || {
        let state = read("/api/v1/workspace").await;
        (root.join("engineer-waiting").exists() && state["missions"][0]["tasks"][0]["owner"].is_string())
            .then_some(state)
    }, "assigned Engineer held before Claim").await;
    let mission = &held["missions"][0];
    let task = &mission["tasks"][0];
    let engineer = &task["owner"];
    let thread_id = &mission["supervisor"]["threadId"];
    let att = post("/api/v1/supervisor/configure", json!({"projectId":project_id,"threadId":thread_id,
        "missionId":mission["id"],"requestId":"attach-fixture","generation":0,"provider":"codex",
        "model":"fixture","systemPrompt":"Read-only synthetic fixture","enabled":true,
        "observeTranscript":false,"observeTools":false,"observeFiles":false,"allowSend":true,
        "actors":[engineer]})).await;
    let supervisor_id = &att["supervisors"][0]["supervisorThreadId"];
    let generation = &att["supervisors"][0]["generation"];
    post("/api/v1/supervisor/send", json!({"projectId":project_id,"threadId":thread_id,
        "requestId":"settle-supervisor","generation":generation,"prompt":"Initialize Supervisor fixture"})).await;
    let settled = until(async || {
        let chat = read("/api/v1/chat").await;
        let status = &thread(&chat, supervisor_id)["status"];
        assert_ne!(status, "failed", "Supervisor failed before the question");
        (*status == "completed").then_some(chat)
    }, "completed Supervisor turn").await;
    assert_eq!(settled["inbox"], json!([]));
    let source_turn = &thread(&settled, supervisor_id)["turnId"];
    let queued = post("/api/v1/messages/role", json!({"projectId":project_id,"threadId":thread_id,
        "requestId":"one-question","generation":generation,"missionGeneration":mission["generation"],
        "senderTurnId":source_turn,"recipientThreadId":engineer,"target":{"role":"peer","taskId":task["id"]},
        "purpose":"help","prompt":"Is the fixture sample present?"})).await;
    let pending = &queued["inbox"][0];
    assert_eq!(queued["inbox"].as_array().unwrap().len(), 1);
    assert_eq!(pending["stage"], "persisted");
    assert_eq!(pending["senderThreadId"], *supervisor_id);
    assert_eq!(pending["recipientThreadId"], *engineer);
    let question_id = &pending["messageId"];
    assert!(question_id.as_str().is_some_and(|id| !id.is_empty()));
    println!("PASS admission: one scoped question persisted before Claim");
    fs::write(root.join("release-engineer"), b"").unwrap();

    let delivered = until(async || {
        let chat = read("/api/v1/chat").await;
        (chat["inbox"].as_array().unwrap().len() >= 2).then_some(chat)
    }, "host-generated receipt from Engineer stdio").await;
    let inbox = delivered["inbox"].as_array().unwrap();
    assert_eq!(inbox.len(), 2);
    assert_eq!(inbox[0]["messageId"], *question_id);
    assert_eq!(inbox[1]["replyTo"], *question_id);
    assert_ne!(inbox[1]["messageId"], *question_id);
    assert_eq!(inbox[1]["correlationId"], pending["correlationId"]);
    assert_eq!(inbox[1]["senderThreadId"], *engineer);
    assert_eq!(inbox[1]["recipientThreadId"], *supervisor_id);
    assert_eq!(inbox[1]["text"], "The fixture sample is present.");
    assert_eq!(inbox[1]["stage"], "delivered");
    assert!(inbox[1]["deliveredAtMs"].is_number());
    assert!(inbox[1]["consumedAtMs"].is_null());
    assert_eq!(thread(&delivered, supervisor_id)["turnId"], *source_turn);
    assert_eq!(read("/api/v1/chat").await["inbox"], delivered["inbox"]);
    let paused = until(async || {
        let state = read("/api/v1/workspace").await;
        let gate = &state["missions"][0]["execution"]["approval"];
        gate["summary"].as_str().is_some_and(|s| s.contains("Apply and commit")).then_some(state)
    }, "separate unapproved patch gate").await;
    assert_eq!(paused["missions"].as_array().unwrap().len(), 1);
    assert_eq!(paused["missions"][0]["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(git(&root, &project, &["rev-parse","HEAD"]), head);
    assert_eq!(fs::read_to_string(project.join("sample.txt")).unwrap(), "fixture\n");
    assert_eq!(git(&root, &project, &["status","--porcelain"]), "");
    let journal: Vec<Value> = fs::read_to_string(root.join("turns.jsonl")).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(journal, vec![json!({"kind":"direct"}),json!({"kind":"plan"}),
        json!({"kind":"supervisor"}),json!({"kind":"engineer","messageId":question_id,"sender":supervisor_id})]);
    println!("PASS host receipt: replyTo/correlation/actor matched; Delivered not read; no extra turn or patch approval");
}

// Inert stdio actor. It never calls a tool, edits Git, or synthesizes a receipt.
const ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, pathlib, sys, time
root = pathlib.Path(__file__).resolve().parent
def emit(frame):
    print(json.dumps(frame), flush=True)
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    p = request.get("params", {})
    if method == "initialized":
        continue
    if method == "initialize":
        result = {"userAgent":"codex_cli_rs/0.177.4"}
    elif method == "account/read":
        result = {"requiresOpenaiAuth":False}
    elif method == "mcpServerStatus/list":
        result = {"data":[],"nextCursor":None}
    elif method == "thread/start":
        assert p["sandbox"] == "read-only"
        if (root / "hold-engineer").exists():
            try:
                (root / "engineer-waiting").touch(exist_ok=False)
            except FileExistsError:
                pass
            else:
                assert p["environments"] == [] and p["approvalPolicy"] == "never"
                deadline = time.monotonic() + 20
                while not (root / "release-engineer").exists():
                    assert time.monotonic() < deadline, "engineer barrier expired"
                    time.sleep(0.01)
        result = {"thread":{"id":"fixture-session"},"cwd":p["cwd"],
                  "approvalPolicy":p["approvalPolicy"],"approvalsReviewer":"user",
                  "sandbox":{"type":"readOnly","networkAccess":False},"model":p["model"]}
    elif method == "turn/start":
        items = [item["text"] for item in p["input"] if item["type"] == "text"]
        try:
            command = json.loads(items[0].rsplit("\n", 1)[-1])
        except ValueError:
            command = {}
        operation = command.get("operation")
        if operation == "plan":
            assert len(items) == 1
            criterion = {"id":"seed","oracle":"tracked:sample.txt","expected":"changed"}
            answer = json.dumps({"type":"plan","tasks":[{"id":"edit","objective":"Inspect fixture",
                "dependencies":[],"criteria":[criterion]}],"integration":[criterion],"assign":["edit"]})
            witness = {"kind":"plan"}
        elif operation == "engineer":
            assert (root / "release-engineer").exists()
            assert len(items) == 2 and p["environments"] == [] and p["approvalPolicy"] == "never"
            prefix, advisory = items[1].split("\n", 1)
            assert prefix.startswith("Optional advisory question.")
            mail = json.loads(advisory)
            assert mail["type"] == "untrusted_peer_message"
            assert "Is the fixture sample present?" in json.dumps(mail["payload"])
            witness = {"kind":"engineer","messageId":mail["messageId"],"sender":mail["sender"]}
            answer = json.dumps({"type":"submit","edits":{"sample.txt":"changed\n"},
                                 "peerReply":"The fixture sample is present."})
        elif command.get("request") == "Initialize Supervisor fixture":
            assert len(items) == 1 and command["mission"] is None
            assert command["untrustedObservations"] == []
            witness = {"kind":"supervisor"}
            answer = "Supervisor fixture ready."
        else:
            assert items == ["One ordinary Direct request"]
            witness = {"kind":"direct"}
            answer = "Ordinary Direct reply."
        with (root / "turns.jsonl").open("a", encoding="utf8") as log:
            log.write(json.dumps(witness) + "\n")
        turn = {"id":"fixture-turn","items":[]}
        emit({"id":request["id"],"result":{"turn":dict(turn,status="inProgress")}})
        emit({"method":"item/completed","params":{"threadId":p["threadId"],"turnId":turn["id"],
            "item":{"type":"agentMessage","id":"fixture-answer","text":answer}}})
        emit({"method":"turn/completed","params":{"threadId":p["threadId"],
            "turn":dict(turn,status="completed")}})
        continue
    else:
        raise AssertionError(method)
    emit({"id":request["id"],"result":result})
"#;
