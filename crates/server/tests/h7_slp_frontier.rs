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

use dreaming_slp::{LaunchReceipt, Role};
use dreaming_store::Store;
use std::collections::BTreeSet;

// Based on the repository's own h7_slp_lifecycle.rs protocol scaffolding.
// Fixed-budget arms differ only in the Lead's semantically eligible second task.
const PORT: u16 = 39123;
const ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, pathlib, sys, uuid
session = "fixture-session-" + uuid.uuid4().hex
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
        body = {"thread":{"id":session},"cwd":p["cwd"],
                "approvalPolicy":"never","approvalsReviewer":"user",
                "sandbox":{"type":"readOnly","networkAccess":False},"model":p["model"]}
    elif method == "turn/start":
        with pathlib.Path(__file__).resolve().with_name("all-turns").open("a", encoding="utf8") as out:
            out.write("turn\n")
        assert p["environments"] == [] and p["approvalPolicy"] == "never"
        msg = "\n".join(item["text"] for item in p["input"] if item["type"] == "text")
        question = json.loads(msg.rsplit("\n", 1)[-1])
        operation = question["operation"]
        if operation == "plan":
            def task(id, dependencies):
                filename=("left" if id=="blocked" else id)+".txt"
                return {"id":id,"objective":id,"dependencies":dependencies,
                        "criteria":[{"id":"updated","oracle":"tracked:"+filename,
                                     "expected":"fixture update"}]}
            answer={"type":"plan","tasks":[task("seed",[]),task("left",["seed"]),
                     task("right",["seed"]),task("blocked",["left"])],
                    "integration":task("seed",[])["criteria"],"assign":["seed"]}
            label="plan"
        elif operation == "decide":
            rows={r["id"]:r for r in question["tasks"]}
            if rows["seed"]["status"]=="handback":
                answer={"type":"request_review","task":"seed"}
                label="request_review:seed"
            elif rows["seed"]["status"]=="reviewed":
                answer={"type":"accept","task":"seed","commit":rows["seed"]["commit"]}
                label="accept:seed"
            elif rows["left"]["status"]=="handback":
                assert rows["right"]["status"]=="handback"
                answer={"type":"request_review","task":"left"}
                label="request_review:left"
            else:
                assert rows["seed"]["status"]=="accepted"
                assert question["readyToAssign"]==["left","right"]
                assert rows["left"]["blockedBy"]==rows["right"]["blockedBy"]==[]
                assert rows["blocked"]["blockedBy"]==["left"]
                label="assign"
                mode=pathlib.Path(__file__).with_name("assignment-mode").read_text()
                assert mode in ("ready","blocked")
                answer={"type":"assign","tasks":["left","right" if mode=="ready" else "blocked"]}
        elif operation == "engineer":
            task=question["task"]
            assert task in ("seed","left","right")
            if task!="seed":
                assert question["files"]["seed.txt"][0]=="fixture update: seed\n"
                assert list(question["inputs"])==["seed"]
                expected = json.loads(pathlib.Path(__file__).resolve()
                                      .with_name("accepted-seed-artifact.json").read_text(encoding="utf8"))
                assert question["inputs"] == {"seed":expected}
            answer={"type":"submit","edits":{task+".txt":"fixture update: "+task+"\n"}}
            label="engineer:"+task
        elif operation=="review":
            assert question["task"]=="seed" and question["allChecksPassed"]
            answer={"type":"pass","commit":question["commit"]}
            label="review:seed"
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



fn task<'a>(ws: &'a Value, key: &str) -> &'a Value {
    ws["missions"][0]["tasks"].as_array().unwrap().iter().find(|t|t["id"]==key).unwrap()
}

async fn gate_after(app: &Router, cookie: &str, last: &str) -> Value {
    timeout(Duration::from_secs(14), async {
        loop {
            let (code, ws, _) = request(app, "/api/v1/workspace", None, cookie).await;
            assert_eq!(code, 200);
            let ex = &ws["missions"][0]["execution"];
            if ex["phase"] == "blocked" || ex["approval"]["id"].as_str().is_some_and(|id| id!=last) {
                break ws;
            }
            sleep(Duration::from_millis(8)).await;
        }
    }).await.expect("expected fixture approval or terminal error")
}

fn approval(ws: &Value, kind: &str, tasks: &[&str]) -> String {
    let m = &ws["missions"][0];
    assert_eq!(m["execution"]["phase"], "awaiting_approval", "{}", m["execution"]["error"]);
    let g = &m["execution"]["approval"];
    let summary = g["summary"].as_str().unwrap();
    assert!(summary.starts_with(kind), "{summary}");
    for task in tasks {
        assert!(summary.contains(&format!("for {task:?}")), "{summary}");
    }
    assert!(!summary.contains("for \"blocked\""));
    g["id"].as_str().unwrap().to_owned()
}

async fn allow(app: &Router, cookie: &str, ws: &Value, key: &str, gate: &str) {
    let m = &ws["missions"][0];
    assert_eq!(request(app, "/api/v1/commands", Some(json!({
        "requestId":key,"action":"mission.approval","projectId":ws["projectId"],"missionId":m["id"],
        "expectedRevision":m["revision"],"generation":m["generation"],"payload":{"id":gate,"allow":true}
    })), cookie).await.0, 200);
}

async fn arm(valid: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let project = root.join("project");
    let data = root.join("data");
    fs::create_dir(&project).unwrap();
    for task in ["seed", "left", "right"] {
        fs::write(project.join(format!("{task}.txt")), "untouched\n").unwrap();
    }
    fs::write(root.join("assignment-mode"), if valid { "ready" } else { "blocked" }).unwrap();
    git(&root, &project, &["init", "--quiet", "--template="]);
    git(&root, &project, &["add", "--", "seed.txt", "left.txt", "right.txt"]);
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
        let mut grants = Vec::new();
        for task in ["seed", "left", "right"] {
            let resource = format!("tracked:{task}.txt");
            grants.push(json!({"capability":"read","resource":resource}));
            if role == "engineer" {
                grants.push(json!({"capability":"write","resource":resource}));
            }
        }
        admit(&mut service, &format!("profile-{role}"), "profile.create",
              json!({"id":role,"name":role,"profileVersion":0,"profile":{"role":role,
                     "runtime":"codex","provider_instance":"codex","model":"fixture",
                     "reasoning":null,"mode":"supervised","system_prompt":"fixture","skills":[],
                     "grants":grants,"worktree":"mission","environment":"project",
                     "supervisor_default":false}}));
    }

    admit(&mut service, "start", "start", json!({
        "objective":"Check the exact ready frontier","profileId":"lead","profileVersion":1,
        "budget":{"version":1,"maxElapsedMs":120000,"maxTurns":24,"maxDepth":4,
                  "cost":{"maxUnits":120,"lead":1,"engineer":1,"reviewer":1}}
    }));
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file), b"non-UI fixture").unwrap();
    }
    let (app, token) = application(service, &root, PORT).unwrap();
    let (status, _, cookie) = request(&app, "/api/v1/pair", Some(json!({"token":token})), "").await;
    assert_eq!(status, 200);
    let cookie = cookie.unwrap();
    let mut last = String::new();
    for (key, kind) in [("seed-setup","Create private Git checkout"),
                        ("seed-patch","Apply and commit"),("seed-review","Create private Git checkout")] {
        let ws = gate_after(&app, &cookie, &last).await;
        last = approval(&ws, kind, &["seed"]);
        allow(&app, &cookie, &ws, key, &last).await;
    }
    let decided = gate_after(&app, &cookie, &last).await;
    let seed = task(&decided, "seed");
    assert_eq!(seed["status"], "accepted");
    let seed_pin = seed["candidate"].as_str().unwrap();
    assert_eq!(git(&root, &project, &["show", &format!("{seed_pin}:seed.txt")]), "fixture update: seed\n");
    // The accepted task's actual owner-projected Pass row binds both parts of
    // its Artifact. The separate criterion receiptDigests are not input pins.
    let reviews = seed["reviews"].as_array().unwrap();
    assert_eq!(reviews.len(), 1);
    let review = &reviews[0];
    assert_eq!(review["decision"], "pass");
    assert_eq!(review["accepted"], true);
    assert_eq!(review["commit"], seed_pin);
    let seed_digest = review["digest"].as_str().unwrap();
    let raw_digest = seed_digest.strip_prefix("sha256:").unwrap();
    assert_eq!(raw_digest.len(), 64);
    assert!(raw_digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    let queued_trees = git(&root, &project, &["worktree", "list", "--porcelain"]);
    // One original checkout and only the seed Engineer and Reviewer setup trees.
    assert_eq!(queued_trees.lines().filter(|s|s.starts_with("worktree ")).count(), 3);
    let decided_frames = fs::read_to_string(&witness).unwrap();
    assert_eq!(decided_frames, "plan\nengineer:seed\nrequest_review:seed\nreview:seed\naccept:seed\nassign\n");

    let final_ws = if valid {
        let setup = approval(&decided, "Create private Git checkout", &["left", "right"]);
        assert_eq!(task(&decided,"left")["status"], "running");
        assert_eq!(task(&decided,"right")["status"], "running");
        assert_eq!(task(&decided,"blocked")["status"], "pending");
        // Fixture-only witness, outside the project/worktrees. Create exactly
        // once before either Engineer is released; both read the same pin.
        let pin_witness = fs::OpenOptions::new().write(true).create_new(true)
            .open(root.join("accepted-seed-artifact.json")).unwrap();
        serde_json::to_writer(pin_witness, &json!({"commit":seed_pin, "digest":seed_digest})).unwrap();
        allow(&app, &cookie, &decided, "pair-setup", &setup).await;
        let pending = gate_after(&app, &cookie, &setup).await;
        let patch = approval(&pending, "Apply and commit", &["left", "right"]);
        // The worktree setup and actual role responses alone cannot apply edits.
        let ready_jobs = ["left", "right"].map(|name| {
            let id = task(&pending,name)["worktree"].as_str().unwrap().strip_prefix("slp-").unwrap();
            (name, root.join(format!("dreaming-slp-{}", &id[..32])))
        });
        assert_ne!(ready_jobs[0].1,ready_jobs[1].1);
        for (name, work) in &ready_jobs {
            assert_eq!(fs::read_to_string(work.join(format!("{name}.txt"))).unwrap(), "untouched\n");
            assert_eq!(git(&root, work, &["status","--porcelain"]), "");
        }
        allow(&app, &cookie, &pending, "pair-patch", &patch).await;
        let reviewed = gate_after(&app, &cookie, &patch).await;
        approval(&reviewed, "Create private Git checkout", &["left"]); // no reviewer turned yet
        assert_eq!(task(&reviewed,"blocked")["status"], "pending");
        assert!(task(&reviewed,"blocked")["owner"].is_null());
        for (name, work) in ready_jobs {
            let pin = task(&reviewed, name)["candidate"].as_str().unwrap();
            assert_eq!(git(&root, &work, &["rev-parse","HEAD"]).trim(), pin);
            assert_eq!(git(&root, &work, &["show", "--pretty=", "--name-only", "HEAD"]).trim(), format!("{name}.txt"));
            assert_eq!(fs::read_to_string(work.join(format!("{name}.txt"))).unwrap(), format!("fixture update: {name}\n"));
            assert_eq!(git(&root, &work, &["status","--porcelain"]), "");
        }
        assert_eq!(git(&root, &project, &["worktree", "list", "--porcelain"]).lines().filter(|s|s.starts_with("worktree ")).count(), 5);
        let turns = fs::read_to_string(&witness).unwrap();
        let mut suffix: Vec<_> = turns.strip_prefix(&decided_frames).unwrap().lines().collect();
        suffix.sort_unstable();
        assert_eq!(suffix, ["engineer:left","engineer:right","request_review:left"]);
        reviewed
    } else {
        let ex=&decided["missions"][0]["execution"];
        assert_eq!(ex["phase"], "blocked");
        assert_eq!(ex["error"], "Native reply does not match the requested role or result schema.");
        assert!(ex["approval"].is_null());
        for id in ["left", "right", "blocked"] {
            let t = task(&decided,id);
            assert_eq!(t["status"],"pending");
            assert!(t["owner"].is_null() && t["worktree"].is_null() && t["candidate"].is_null());
        }
        assert_eq!(git(&root, &project, &["worktree", "list", "--porcelain"]), queued_trees);
        decided
    };
    let (status, again, _) = request(&app, "/api/v1/workspace", None, &cookie).await;
    assert_eq!(status, 200);
    assert_eq!(again["missions"], final_ws["missions"]);
    assert_eq!(git(&root, &project, &["rev-parse","HEAD"]), head);
    assert_eq!(git(&root, &project, &["status","--porcelain"]), "");
    assert_eq!(fs::read_to_string(root.join("all-turns")).unwrap().lines().count(),if valid {9} else {6});

    let project_id = final_ws["projectId"].as_str().unwrap();
    let mission = &final_ws["missions"][0];
    let mission_id = mission["id"].as_str().unwrap();
    drop(app);
    // Read persisted role receipts after the owner lease ends; no fixture writes
    // receipt or queue records. The blocked Lead gets no committed role receipt.
    let store = Store::open(&data, project_id, "local-owner").unwrap();
    assert!(store.outstanding(mission_id).unwrap().is_empty());
    assert!(store.next_queued("native.slp.step.v1").unwrap().is_none());
    let snap = store.read::<Value>().unwrap();
    let receipts = snap.state["executions"][mission_id]["plan"]["receipts"].clone();
    let rows: Vec<(String, LaunchReceipt)> = serde_json::from_value(receipts).unwrap();
    assert_eq!(rows.len(), if valid {9} else {5});
    let engineer_actors: BTreeSet<_> = rows.iter().filter(|(_,r)|r.scope.role==Role::Engineer)
        .map(|(_,r)|r.scope.actor.as_str()).collect();
    let allowed: &[&str] = if valid { &["seed","left","right"] } else { &["seed"] };
    let expected: BTreeSet<_> = allowed.iter().map(|name|task(&final_ws,name)["owner"].as_str().unwrap()).collect();
    assert_eq!(engineer_actors,expected);
    assert_eq!(rows.iter().filter(|(_,r)|r.scope.role==Role::Engineer).count(), expected.len());
    assert_eq!(rows.iter().map(|(_,r)|r.scope.session_id.as_str()).collect::<BTreeSet<_>>().len(),rows.len());
    println!("{} second choice: child turn/start={}; exact child edits={}; additional Engineer receipts={}; persisted role receipts total={}",
        if valid {"ready"} else {"dependency-blocked"}, if valid {2} else {0},
        if valid {2} else {0}, if valid {2} else {0}, rows.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lead_preflights_complete_ready_batch_even_with_ample_budget() {
    arm(false).await;
    arm(true).await;
}
