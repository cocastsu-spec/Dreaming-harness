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

// Protocol scaffold adapted from the Team07 FIFO test at fad4d4e (same project).
const PORT: u16 = 39123;
const A: &str = "Lifecycle sentinel A";
const B: &str = "Lifecycle sentinel B";

// Local protocol actor only: it recognizes two fixed plan inputs and
// one fixed edit proposal. It never runs a tool or writes into Git.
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
        with pathlib.Path(__file__).resolve().with_name("all-turns").open("a", encoding="utf8") as out:
            out.write("turn\n")
        assert p["environments"] == [] and p["approvalPolicy"] == "never"
        msg = "\n".join(item["text"] for item in p["input"] if item["type"] == "text")
        question = json.loads(msg.rsplit("\n", 1)[-1])
        operation = question["operation"]
        objective = question["objective"]
        if operation == "plan":
            suffix = {"Lifecycle sentinel A": "A", "Lifecycle sentinel B": "B"}[objective]
            criterion = {"id": "seed", "oracle": "tracked:sample.txt", "expected": "changed"}
            answer = {"type": "plan",
                      "tasks": [{"id":"edit","objective":"Edit " + suffix,
                                 "dependencies":[],"criteria":[criterion]}],
                      "integration":[criterion], "assign":["edit"]}
            label = "plan-" + suffix
        elif operation == "engineer":
            suffix = {"Edit A": "A", "Edit B": "B"}[objective]
            label = "engineer-" + suffix
            answer = {"type":"submit", "edits":{"sample.txt":"changed\n"}}
        else:
            raise AssertionError(operation)
        journal = pathlib.Path(__file__).resolve().with_name("received-turns")
        with journal.open("a", encoding="utf8") as out:
            out.write(label + "\n")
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


fn row<'a>(workspace: &'a Value, objective: &str) -> &'a Value {
    workspace["missions"].as_array().unwrap().iter()
        .find(|m| m["objective"] == objective).unwrap()
}

fn gate(mission: &Value) -> &str {
    mission["execution"]["approval"]["id"].as_str().unwrap()
}

fn command(ws: &Value, mission: &Value, id: &str, action: &str, payload: Value) -> Value {
    json!({"action":action,"requestId":id,"projectId":ws["projectId"],
        "missionId":mission["id"],"expectedRevision":mission["revision"],
        "generation":mission["generation"],"payload":payload})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typed_approval_isolates_two_missions_and_never_reopens_stopped_sibling() {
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

    for (request_id, objective) in [("start-a", A), ("start-b", B)] {
        admit(&mut service, request_id, "start", json!({
            "objective":objective,"profileId":"lead","profileVersion":1,
            "budget":{"version":1,"maxElapsedMs":60000,"maxTurns":12,"maxDepth":3}
        }));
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
    let both = timeout(Duration::from_secs(10), async {
        loop {
            let (status, current, _) = read().await;
            assert_eq!(status, 200);
            if [A, B].iter().all(|objective| {
                row(&current, objective)["execution"]["approval"]["id"].is_string()
            }) {
                break current;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("both actual setup gates must appear");
    let (a, b) = (row(&both, A), row(&both, B));
    let (a_gate, b_gate) = (gate(a), gate(b));
    assert_ne!(a["id"], b["id"]);
    assert_ne!(a_gate, b_gate);
    for m in [a, b] {
        assert_eq!(m["execution"]["phase"], "awaiting_approval");
        assert!(m["execution"]["approval"]["summary"].as_str().unwrap().contains("Create private Git checkout"));
    }
    let before_worktrees = git(&root, &project, &["worktree", "list", "--porcelain"]);
    let initial_receipts = fs::read_to_string(&witness).unwrap();
    let mut labels: Vec<_> = initial_receipts.lines().collect();
    labels.sort_unstable();
    assert_eq!(labels, ["plan-A", "plan-B"]);
    let wrong = command(&both, a, "wrong-context", "mission.approval",
        json!({"id":b_gate,"allow":true}));
    assert_eq!(post(wrong).await.0, 409);
    let (status, same, _) = read().await;
    assert_eq!(status, 200);
    assert_eq!(same["missions"], both["missions"]);
    assert_eq!(fs::read_to_string(&witness).unwrap(), initial_receipts);
    assert_eq!(git(&root, &project, &["worktree", "list", "--porcelain"]), before_worktrees);

    let exact = command(&same, a, "approve-a", "mission.approval",
        json!({"id":a_gate,"allow":true}));
    assert_eq!(post(exact.clone()).await.0, 200);
    assert_eq!(post(exact.clone()).await.0, 200);
    let after = timeout(Duration::from_secs(10), async {
        loop {
            let (status, current, _) = read().await;
            assert_eq!(status, 200);
            let a_now = row(&current, A);
            if let Some(next) = a_now["execution"]["approval"]["id"].as_str() {
                if next != a_gate {
                    assert!(a_now["execution"]["approval"]["summary"].as_str().unwrap().contains("Apply and commit"));
                    break current;
                }
            }
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("only A should progress into its separately typed patch gate");
    assert_eq!(row(&after, B), b);
    let after_worktrees = git(&root, &project, &["worktree", "list", "--porcelain"]);
    assert_eq!(after_worktrees.lines().filter(|l| l.starts_with("worktree ")).count(),
               before_worktrees.lines().filter(|l| l.starts_with("worktree ")).count() + 1);
    assert_eq!(fs::read_to_string(&witness).unwrap(), format!("{initial_receipts}engineer-A\n"));

    let old_a = command(&after, row(&after, A), "old-setup-current-fence", "mission.approval",
        json!({"id":a_gate,"allow":true}));
    assert_eq!(post(old_a).await.0, 409);
    let stop = command(&after, b, "stop-b", "stop", json!({}));
    assert_eq!(post(stop).await.0, 200);
    let old_b = command(&after, b, "approve-stopped-b", "mission.approval",
        json!({"id":b_gate,"allow":true}));
    assert_eq!(post(old_b.clone()).await.0, 409);
    let (status, stopped, _) = read().await;
    assert_eq!(status, 200);
    assert_eq!(row(&stopped, B)["status"], "stopped");
    assert!(row(&stopped, B)["execution"]["approval"].is_null());
    assert!(row(&stopped, B)["generation"].as_u64().unwrap() >
        b["generation"].as_u64().unwrap());
    assert_eq!(row(&stopped, A), row(&after, A));
    drop(app);

    let (reopened, pairing) = application(Service::open(&data, &project).unwrap(), &root, PORT).unwrap();
    let (status, _, cookie) = request(&reopened, "/api/v1/pair", Some(json!({"token":pairing})), "").await;
    assert_eq!(status, 200);
    let cookie = cookie.unwrap();
    assert_eq!(request(&reopened, "/api/v1/commands", Some(old_b), &cookie).await.0, 409);
    assert_eq!(request(&reopened, "/api/v1/commands", Some(exact), &cookie).await.0, 200);
    let (status, persisted, _) = request(&reopened, "/api/v1/workspace", None, &cookie).await;
    assert_eq!(status, 200);
    assert_eq!(row(&persisted, B)["status"], "stopped");
    assert!(row(&persisted, B)["execution"]["approval"].is_null());
    assert_eq!(gate(row(&persisted, A)), gate(row(&after, A)));
    assert_eq!(fs::read_to_string(&witness).unwrap(), format!("{initial_receipts}engineer-A\n"));
    assert_eq!(git(&root, &project, &["worktree", "list", "--porcelain"]), after_worktrees);
    assert_eq!(git(&root, &project, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read_to_string(project.join("sample.txt")).unwrap(), "fixture\n");
    assert!(git(&root, &project, &["status", "--porcelain", "--untracked-files=all"]).is_empty());
    for checkout in after_worktrees.lines().filter_map(|l| l.strip_prefix("worktree ")) {
        assert_eq!(fs::read_to_string(Path::new(checkout).join("sample.txt")).unwrap(), "fixture\n");
    }
    println!("cross-context=409; setup A accepted + exact replays; actor plan=2 engineer A=1 B=0");
    println!("old setup against new patch gate=409; stopped B=409 before and after reopen");
    println!("one additional worktree; primary HEAD and all fixture file bytes unchanged");

    // Identical tree bytes must not make a saved proposal valid on a new commit.
    // Move only the fixture's private worktree; the primary project is untouched.
    let mut private = after_worktrees.lines().filter_map(|line| {
        let path = Path::new(line.strip_prefix("worktree ")?);
        (path != project.as_path()).then_some(path)
    });
    let work = private.next().unwrap();
    assert!(private.next().is_none());
    let approved_head = git(&root, work, &["rev-parse", "HEAD"]);
    let original_tree = git(&root, work, &["rev-parse", "HEAD^{tree}"]);
    let waiting_a = row(&persisted, A);
    assert!(waiting_a["execution"]["approval"]["summary"]
        .as_str()
        .unwrap()
        .contains(approved_head.trim()));
    git(&root, work, &[
        "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
        "-c", "core.hooksPath=/dev/null", "commit", "--allow-empty", "-qm", "same-tree fixture",
    ]);
    let moved = git(&root, work, &["rev-parse", "HEAD"]);
    assert_ne!(moved, approved_head);
    assert_eq!(git(&root, work, &["rev-parse", "HEAD^"]), approved_head);
    assert_eq!(git(&root, work, &["rev-parse", "HEAD^{tree}"]), original_tree);
    let after_move = git(&root, &project, &["worktree", "list", "--porcelain"]);
    let all_turns = root.join("all-turns");
    assert_eq!(fs::read_to_string(&all_turns).unwrap(), "turn\nturn\nturn\n");

    let decision = command(
        &persisted, waiting_a, "allow-a-proposal-after-private-drift", "mission.approval",
        json!({"id":gate(waiting_a),"allow":true}),
    );
    assert_eq!(request(&reopened, "/api/v1/commands", Some(decision.clone()), &cookie).await.0, 200);
    let blocked = timeout(Duration::from_secs(10), async {
        loop {
            let (status, ws, _) = request(&reopened, "/api/v1/workspace", None, &cookie).await;
            assert_eq!(status, 200);
            if row(&ws, A)["execution"]["phase"] == "blocked" {
                break ws;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("pinned private proposal must block on Git drift");
    let rejected = row(&blocked, A);
    assert_eq!(rejected["execution"]["error"],
        "Git could not verify the exact clean SLP checkout and its inputs. Inspect the retained branch.");
    assert!(rejected["execution"]["approval"].is_null());
    assert_eq!(rejected["execution"]["receipt"], waiting_a["execution"]["receipt"]);
    assert_eq!(row(&blocked, B), row(&persisted, B));
    let (status, replay, _) = request(&reopened, "/api/v1/commands", Some(decision), &cookie).await;
    assert_eq!(status, 200);
    assert_eq!(replay["missions"], blocked["missions"]);

    assert_eq!(git(&root, work, &["rev-parse", "HEAD"]), moved);
    assert_eq!(git(&root, work, &["rev-parse", "HEAD^{tree}"]), original_tree);
    assert!(git(&root, work, &["status", "--porcelain"]).is_empty());
    assert_eq!(fs::read_to_string(work.join("sample.txt")).unwrap(), "fixture\n");
    assert_eq!(git(&root, &project, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&root, &project, &["worktree", "list", "--porcelain"]), after_move);
    assert_eq!(fs::read_to_string(&all_turns).unwrap(), "turn\nturn\nturn\n");
    assert_eq!(fs::read_to_string(&witness).unwrap(), format!("{initial_receipts}engineer-A\n"));
    println!("proposal decision=200; same-tree new private HEAD blocked before edit or provider turn");
}
