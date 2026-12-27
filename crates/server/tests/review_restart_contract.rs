#![cfg(target_os = "linux")]

use axum::{body::{to_bytes, Body}, http::{header, Request}, Router};
use dreaming_server::{application, service::Service};
use dreaming_ui_contract::Command;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet, fs, os::unix::fs::PermissionsExt, path::{Path,PathBuf}, process::Command as Process,
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tower::ServiceExt;

use dreaming_slp::{LaunchReceipt, Role};
use dreaming_store::Store;


// Protocol and gate driver adapted from this repository's h7_slp_frontier;
// the workerless owner approval boundary comes from h7_child_setup_fence.
// Local Git + in-process Router + synthetic isolated stdio actor only.
// No active-claim crash injection, ledger writes, or permission-mint inference.
const PORT: u16 = 39123;
const ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, pathlib, sys, uuid
session = "fixture-session-" + uuid.uuid4().hex
def emit(frame):
    print(json.dumps(frame), flush=True)
# Record negotiation independently of turn/start; an initialized session
# that exits before sending any turn must still be visible to the test.
def journal_start(name, **fields):
    with pathlib.Path(__file__).resolve().with_name(name).open("a", encoding="utf8") as out:
        print(json.dumps({"session":session,"cwd":str(pathlib.Path.cwd()),**fields}),file=out)
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    p = request.get("params", {})
    if method == "initialized":
        continue
    if method == "initialize":
        journal_start("initialize.jsonl")
        body = {"userAgent":"codex_cli_rs/0.177.4"}
    elif method == "account/read":
        body = {"requiresOpenaiAuth":False}
    elif method == "mcpServerStatus/list":
        body = {"data":[],"nextCursor":None}
    elif method == "thread/start":
        journal_start("thread-start.jsonl", requestedCwd=p["cwd"])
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
            else:
                assert rows["seed"]["status"]=="accepted"
                assert question["readyToAssign"]==["left","right"]
                label="assign"
                answer={"type":"assign","tasks":["left","right"]}
        elif operation == "engineer":
            task=question["task"]
            assert task == "seed"
            answer={"type":"submit","edits":{task+".txt":"fixture update: "+task+"\n"}}
            label="engineer:"+task
        elif operation=="review":
            assert question["task"]=="seed" and question["allChecksPassed"]
            assert question["files"]["seed.txt"] == "fixture update: seed\n"
            assert question["baseFiles"]["seed.txt"] == "untouched\n"
            assert p["threadId"] == session
            with pathlib.Path(__file__).with_name("review-turns.jsonl").open("a", encoding="utf8") as out:
                print(json.dumps({"session":session,"task":question["task"],"commit":question["commit"]}),file=out)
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


async fn paired(service: Service, root: &Path) -> (Router, String) {
    let (app, token) = application(service, root, PORT).unwrap();
    let (code, _, cookie) = request(&app, "/api/v1/pair", Some(json!({"token":token})), "").await;
    assert_eq!(code, 200);
    (app, cookie.unwrap())
}

// Only read APIs on the normally opened owner Store, between lifetimes.
async fn stored(data: &Path, pid: &str, mid: &str) -> (Value, Option<(String, String)>) {
    // A completed worker can briefly retain the owner Arc after Router drop.
    // On the pinned existing Store::open path only lease acquisition maps to
    // Conflict. Never retry commands/reads, force an unlock or infer quiescence
    // from a delay. Verify durable queue/claim witnesses after landing the lease.
    let store = timeout(Duration::from_secs(5), async {
        loop {
            match Store::open(data, pid, "local-owner") {
                Ok(store) => break store,
                Err(dreaming_store::Error::Conflict) => sleep(Duration::from_millis(5)).await,
                Err(e) => panic!("open disposable fixture Store: {e}"),
            }
        }
    }).await.expect("previous fixture owner did not release the Store lease");
    assert!(store.outstanding(mid).unwrap().is_empty(), "not the unclaimed/settled seam");
    let head = store.next_queued("native.slp.step.v1").unwrap();
    let snap = store.read::<Value>().unwrap();
    let m = snap.state["missions"].as_array().unwrap().iter().find(|m| m["id"] == mid).unwrap();
    let plan = &snap.state["executions"][mid]["plan"];
    assert!(plan.is_object());
    (json!({"mission":m,"plan":plan,"workspaceRevision":snap.revision,
            "lastStepReceipt":snap.state["executions"][mid]["receipt"]}), head)
}

fn one(v: &Value) -> &Value {
    let a = v.as_array().unwrap();
    assert_eq!(a.len(), 1);
    &a[0]
}

fn id(v: &Value) -> &str {
    v.as_str().filter(|s| !s.is_empty()).unwrap()
}

fn approvals(s: &Value, gate: &str) -> usize {
    s["plan"]["approvals"]["decisions"].as_array().unwrap().iter()
        .filter(|v| *v == &json!([gate,true])).count()
}

fn queued(s: &Value, row: &Value, mid: &str, generation: u64) {
    let m = &s["mission"];
    assert_eq!(m["id"], mid);
    assert_eq!(m["generation"], generation);
    let t = &m["tasks"]["seed"];
    let r = one(&t["reviews"]);
    let b = &r["reviewer"];
    let job = one(&s["plan"]["jobs"]);
    let intent = &job["intent"];
    let p = &intent["payload"];
    assert_eq!(intent["kind"], "review.start");
    assert_eq!(intent["generation"], generation);
    assert_eq!(p["mission_id"], mid);
    assert_eq!(p["generation"], generation);
    assert_eq!(p["task_id"], "seed");
    assert_eq!(p["assignment_id"], id(&t["assignment_id"]));
    assert_eq!(p["attempt_id"], id(&row["attemptId"]));
    assert_eq!(t["attempt_id"], p["attempt_id"]);
    assert_eq!(r["attempt_id"], p["attempt_id"]);
    assert_eq!(t["status"], "reviewing");
    assert_eq!(m["pending"].as_object().unwrap().len(), 1);
    assert_eq!(m["pending"]["seed"], id(&intent["id"]));
    assert_eq!(p["candidate"], json!({"commit":id(&row["commit"]),"digest":id(&row["digest"])}));
    assert_eq!(t["artifact"], p["candidate"]);
    assert_eq!(r["artifact"], p["candidate"]);
    assert!(r["decision"].is_null());
    assert_eq!(p["reviewer"], *b);
    assert_eq!(job["actor"], id(&row["reviewer"]));
    assert_eq!(b["actor"], job["actor"]);
    assert_eq!(job["manifest"]["pin"], b["manifest"]);
    assert_eq!(job["manifest"]["snapshot"]["worktree"], id(&b["worktree"]));
    let seed = &s["plan"]["team"]["reviewer"];
    assert_eq!(seed["pin"]["profile_id"], "reviewer");
    assert_eq!(seed["pin"]["profile_version"], 1);
    assert_eq!(job["manifest"]["pin"]["profile_id"], seed["pin"]["profile_id"]);
    assert_eq!(job["manifest"]["pin"]["profile_version"], seed["pin"]["profile_version"]);
}

fn json_lines(text: &str) -> Vec<Value> {
    text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

// Count real synthetic init and thread/start protocol requests, including
// sessions with no eventual turn. Confirm unique session and scratch cwd at
// each witnessed seam. The CLI cwd is isolated, NOT a Git review worktree.
fn start_witness(root: &Path, count: usize) -> (String,String) {
    let initialize = fs::read_to_string(root.join("initialize.jsonl")).unwrap();
    let threads = fs::read_to_string(root.join("thread-start.jsonl")).unwrap();
    let inits = json_lines(&initialize);
    let starts = json_lines(&threads);
    assert_eq!(inits.len(),count);
    assert_eq!(starts.len(),count);
    let mut sessions = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    for (init,start) in inits.iter().zip(&starts) {
        let session = id(&start["session"]);
        assert_eq!(init["session"],session);
        assert!(sessions.insert(session), "duplicate fixture session");
        let cwd = id(&start["cwd"]);
        assert_eq!(init["cwd"],cwd);
        assert_eq!(start["requestedCwd"],cwd);
        let cwd = Path::new(cwd);
        assert_eq!(cwd.parent(),Some(root));
        let nonce = cwd.file_name().unwrap().to_str().unwrap().strip_prefix("dreaming-turn-").unwrap();
        assert_eq!(nonce.len(),32);
        assert!(nonce.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(dirs.insert(cwd), "duplicate fixture scratch cwd");
    }
    (initialize,threads)
}

fn git_checkout(root: &Path, project: &Path, worktree: &str, commit: &str) -> PathBuf {
    let short = worktree.strip_prefix("slp-").unwrap().get(..32).unwrap();
    let registry = git(root, project, &["worktree","list","--porcelain"]);
    let branch = format!("branch refs/heads/dreaming/slp-{short}");
    let matches: Vec<_> = registry.split("\n\n").filter(|record|
        record.lines().any(|line| line == branch)
    ).collect();
    assert_eq!(matches.len(),1);
    assert!(matches[0].lines().any(|line| line == format!("HEAD {commit}")));
    let path = Path::new(matches[0].lines().next().unwrap().strip_prefix("worktree ").unwrap());
    assert_eq!(path,root.join(format!("dreaming-slp-{short}")).as_path());
    assert_eq!(path.canonicalize().unwrap().as_path(),path);
    assert_eq!(git(root, path, &["rev-parse","HEAD"]).trim(), commit);
    assert_eq!(git(root, path, &["status","--porcelain"]), "");
    assert_eq!(fs::read_to_string(path.join("seed.txt")).unwrap(), "fixture update: seed\n");
    path.to_path_buf()
}

async fn arm(reopen: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let project = root.join("project");
    let data = root.join("data");
    fs::create_dir(&project).unwrap();
    for task in ["seed", "left", "right"] {
        fs::write(project.join(format!("{task}.txt")), "untouched\n").unwrap();
    }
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
        "objective":"Review the exact seed candidate","profileId":"lead","profileVersion":1,
        "budget":{"version":1,"maxElapsedMs":120000,"maxTurns":24,"maxDepth":4,
                  "cost":{"maxUnits":120,"lead":1,"engineer":1,"reviewer":1}}
    }));
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file), b"non-UI fixture").unwrap();
    }
    let (app, cookie) = paired(service, &root).await;
    let mut last = String::new();
    for (key, kind) in [("engineer-setup","Create private Git checkout"),
                        ("engineer-patch","Apply and commit")] {
        let ws = gate_after(&app, &cookie, &last).await;
        last = approval(&ws, kind, &["seed"]);
        allow(&app, &cookie, &ws, key, &last).await;
    }
    let pending = gate_after(&app, &cookie, &last).await;
    let gate = approval(&pending, "Create private Git checkout", &["seed"]);
    let m = &pending["missions"][0];
    let pid = id(&pending["projectId"]);
    let mid = id(&m["id"]);
    let generation = m["generation"].as_u64().unwrap();
    let revision = m["revision"].as_u64().unwrap();
    let seed = task(&pending, "seed");
    assert_eq!(seed["status"], "reviewing");
    let row = one(&seed["reviews"]);
    assert_eq!(row["round"], 1);
    assert_eq!(row["decision"], "unresolved");
    assert_eq!(row["accepted"], false);
    assert_ne!(id(&row["reviewer"]), id(&seed["owner"]));
    let commit = id(&row["commit"]);
    assert_eq!(seed["candidate"], commit);
    let digest = id(&row["digest"]).strip_prefix("sha256:").unwrap();
    assert_eq!(digest.len(), 64);
    assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(git(&root, &project, &["show",&format!("{commit}:seed.txt")]), "fixture update: seed\n");
    let prefix = "plan\nengineer:seed\nrequest_review:seed\n";
    assert_eq!(fs::read_to_string(&witness).unwrap(), prefix);
    let before_starts = start_witness(&root,3);
    let before_trees = git(&root, &project, &["worktree","list","--porcelain"]);
    assert_eq!(before_trees.lines().filter(|l| l.starts_with("worktree ")).count(), 2);
    let decision = json!({"requestId":"seed-review-once","action":"mission.approval",
        "projectId":pid,"missionId":mid,"expectedRevision":revision,"generation":generation,
        "payload":{"id":gate,"allow":true}});

    // Negative controls on existing public command path. No permission or synthetic gate is minted.
    for wrong_mission in [false, true] {
        let mut wrong = decision.clone();
        if wrong_mission {
            wrong["requestId"] = json!("negative-wrong-mission");
            wrong["missionId"] = json!("nonexistent-synthetic-mission");
        } else {
            wrong["requestId"] = json!("negative-old-gate");
            wrong["payload"]["id"] = json!(last);
        }
        assert_eq!(request(&app,"/api/v1/commands",Some(wrong),&cookie).await.0,409);
        let (code, same, _) = request(&app,"/api/v1/workspace",None,&cookie).await;
        assert_eq!(code,200);
        assert_eq!(same["revision"], pending["revision"]);
        assert_eq!(same["missions"], pending["missions"]);
        assert_eq!(start_witness(&root,3),before_starts);
    }

    // A runs straight through; B releases the original app at its pending gate,
    // commits ONE trusted owner approval on a workerless Service, then DROPS that
    // Service before opening the consuming application. No provider dispatch by the test.
    let (app, cookie, approved_record) = if reopen {
        drop(app);
        let (before, no_queue) = stored(&data,pid,mid).await;
        assert!(no_queue.is_none());
        queued(&before,row,mid,generation);
        assert_eq!(before["plan"]["phase"], "awaiting_approval");
        assert_eq!(approvals(&before,&gate),0);
        assert_eq!(start_witness(&root,3),before_starts);
        let mut paused = Service::open(&data,&project).unwrap();
        drop(paused.command(serde_json::from_value::<Command>(decision.clone()).unwrap()).unwrap());
        drop(paused);
        let (after, queued_head) = stored(&data,pid,mid).await;
        queued(&after,row,mid,generation);
        assert_eq!(after["plan"]["phase"],"approved");
        assert_eq!(after["mission"]["revision"],revision + 1);
        assert_eq!(queued_head, Some((format!("slp:{mid}:{generation}:{}",revision+1),mid.to_owned())));
        assert_eq!(approvals(&after,&gate),1);
        assert_eq!(after["plan"]["jobs"],before["plan"]["jobs"]);
        assert_eq!(after["plan"]["team"],before["plan"]["team"]);
        assert_eq!(after["plan"]["receipts"],before["plan"]["receipts"]);
        assert_eq!(after["mission"]["pending"], before["mission"]["pending"]);
        assert_eq!(after["mission"]["tasks"], before["mission"]["tasks"]);
        assert_eq!(fs::read_to_string(&witness).unwrap(),prefix);
        assert_eq!(fs::read_to_string(root.join("all-turns")).unwrap(),"turn\n".repeat(3));
        assert_eq!(start_witness(&root,3),before_starts);
        assert!(!root.join("review-turns.jsonl").exists());
        assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]), before_trees);
        let mut detached = Service::open(&data,&project).unwrap();
        let reopened_ws = serde_json::to_value(detached.view().unwrap()).unwrap();
        assert_eq!(reopened_ws["missions"][0]["execution"]["phase"],"approved");
        assert_eq!(reopened_ws["missions"][0]["revision"],revision+1);
        assert_eq!(one(&task(&reopened_ws,"seed")["reviews"]),row);
        // Original approval reply discarded above. Retry identical bytes/old revision
        // after reopen but still before any application is attached. This must be
        // a duplicate result, not a second decision or a new dispatch identity.
        let retry = detached.command(serde_json::from_value::<Command>(decision.clone()).unwrap()).unwrap();
        let reply = serde_json::to_value(retry).unwrap();
        assert_eq!(reply["revision"],reopened_ws["revision"]);
        assert_eq!(reply["missions"],reopened_ws["missions"]);
        drop(detached);
        let (retried, retry_head) = stored(&data,pid,mid).await; // also no outstanding claim
        assert_eq!(retried,after);
        assert_eq!(retry_head,queued_head);
        assert_eq!(approvals(&retried,&gate),1);
        assert_eq!(fs::read_to_string(&witness).unwrap(),prefix);
        assert_eq!(fs::read_to_string(root.join("all-turns")).unwrap(),"turn\n".repeat(3));
        assert_eq!(start_witness(&root,3),before_starts);
        assert!(!root.join("review-turns.jsonl").exists());
        assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]),before_trees);
        // Neither application() nor pairing attaches a scheduler. Reconfirm the
        // synthetic journal is still untouched; gate_after's first authorized
        // workspace GET is the operation that may start consuming this queue.
        let (app,cookie) = paired(Service::open(&data,&project).unwrap(),&root).await;
        assert_eq!(fs::read_to_string(&witness).unwrap(),prefix);
        assert_eq!(start_witness(&root,3),before_starts);
        assert!(!root.join("review-turns.jsonl").exists());
        (app,cookie,Some(after))
    } else {
        assert_eq!(request(&app,"/api/v1/commands",Some(decision.clone()),&cookie).await.0,200);
        (app,cookie,None)
    };
    let settled = gate_after(&app,&cookie,&gate).await;
    let next_gate = approval(&settled,"Create private Git checkout",&["left","right"]);
    assert_ne!(next_gate,gate);
    let accepted = task(&settled,"seed");
    assert_eq!(accepted["status"],"accepted");
    assert_eq!(accepted["candidate"],commit);
    let seen = one(&accepted["reviews"]);
    for key in ["round","reviewer","attemptId","commit","digest"] { assert_eq!(seen[key],row[key]); }
    assert_eq!(seen["decision"],"pass");
    assert_eq!(seen["accepted"],true); // Only after the separate Lead decision.
    assert!(!seen["receiptDigests"].as_array().unwrap().is_empty());
    let labels = format!("{prefix}review:seed\naccept:seed\nassign\n");
    let frames = "turn\n".repeat(6);
    assert_eq!(fs::read_to_string(&witness).unwrap(),labels);
    assert_eq!(fs::read_to_string(root.join("all-turns")).unwrap(),frames);
    let settled_starts = start_witness(&root,6);
    assert!(settled_starts.0.starts_with(before_starts.0.as_str()));
    assert!(settled_starts.1.starts_with(before_starts.1.as_str()));
    let journal = fs::read_to_string(root.join("review-turns.jsonl")).unwrap();
    assert_eq!(journal.lines().count(),1);
    let sent: Value = serde_json::from_str(journal.trim_end()).unwrap();
    assert_eq!(sent["commit"],commit);
    assert_eq!(sent["task"],"seed");

    drop(app);
    let (durable, queue) = stored(&data,pid,mid).await;
    assert!(queue.is_none());
    assert_eq!(durable["workspaceRevision"],settled["revision"]);
    let last_receipt = &settled["missions"][0]["execution"]["receipt"];
    assert!(id(last_receipt).starts_with("sha256:"));
    assert_eq!(durable["lastStepReceipt"],*last_receipt); // latest step, NOT Reviewer identity
    assert_eq!(durable["mission"]["generation"],generation);
    let t = &durable["mission"]["tasks"]["seed"];
    let review = one(&t["reviews"]);
    assert_eq!(review["artifact"],json!({"commit":commit,"digest":row["digest"]}));
    assert_eq!(review["attempt_id"],row["attemptId"]);
    assert_eq!(review["reviewer"]["actor"],row["reviewer"]);
    assert_eq!(review["decision"]["verdict"],"pass");
    let proof = one(&review["decision"]["evidence"]); // seed has exactly one criterion
    assert_eq!(proof["artifact"],review["artifact"]);
    assert_eq!(proof["criterion"],"updated");
    assert_eq!(one(&seen["receiptDigests"]),&proof["receipt"]);
    assert!(id(&proof["receipt"]).starts_with("sha256:"));
    assert!(durable["mission"]["pending"].get("seed").is_none());
    assert_eq!(approvals(&durable,&gate),1);
    if let Some(approved) = approved_record {
        let original = one(&approved["mission"]["tasks"]["seed"]["reviews"]);
        assert_eq!(review["reviewer"],original["reviewer"]); // exact actor, worktree and manifest
        assert_eq!(t["assignment_id"],approved["mission"]["tasks"]["seed"]["assignment_id"]);
        assert_eq!(durable["plan"]["team"]["reviewer"],approved["plan"]["team"]["reviewer"]);
    }
    let receipts: Vec<(String,LaunchReceipt)> =
        serde_json::from_value(durable["plan"]["receipts"].clone()).unwrap();
    assert_eq!(receipts.iter().map(|(_,r)| r.scope.role).collect::<Vec<_>>(),
               vec![Role::Lead,Role::Engineer,Role::Lead,Role::Reviewer,Role::Lead,Role::Lead]);
    let starts = json_lines(&settled_starts.1);
    for ((_,receipt),start) in receipts.iter().zip(&starts) {
        assert_eq!(receipt.scope.session_id,id(&start["session"]));
        assert_eq!(receipt.scope.thread_id,id(&start["session"]));
    }
    let reviewers: Vec<_> = receipts.iter().map(|(_,r)|r).filter(|r|r.scope.role == Role::Reviewer).collect();
    assert_eq!(reviewers.len(),1);
    let r = reviewers[0];
    assert_eq!(r.scope.actor, id(&row["reviewer"]));
    assert_eq!(r.scope.mission_id.as_deref(),Some(mid));
    assert_eq!(r.scope.generation,generation);
    assert_eq!(r.scope.session_id,id(&sent["session"]));
    assert_eq!(serde_json::to_value(&r.pin).unwrap(),review["reviewer"]["manifest"]);
    let tree = id(&review["reviewer"]["worktree"]);
    assert_ne!(tree,id(&accepted["worktree"]));
    // The fourth (index 3) negotiated session is the one persisted Reviewer;
    // actual provider cwd is scratch, verified separately from both Git trees.
    let review_start = &starts[3];
    assert_eq!(review_start["session"],sent["session"]);
    let reviewer_path = git_checkout(&root,&project,tree,commit);
    let engineer_path = git_checkout(&root,&project,id(&accepted["worktree"]),commit);
    assert_ne!(reviewer_path,engineer_path);
    let reviewer_cwd = Path::new(id(&review_start["cwd"]));
    assert_ne!(reviewer_cwd,reviewer_path.as_path());
    assert_ne!(reviewer_cwd,engineer_path.as_path());
    let trees = git(&root,&project,&["worktree","list","--porcelain"]);
    assert_eq!(trees.lines().filter(|l| l.starts_with("worktree ")).count(),3);

    // D: a genuine duplicate of the settled approval (same old expected revision,
    // request ID, identity and payload), on a freshly paired reopened app.
    let (app,cookie) = paired(Service::open(&data,&project).unwrap(),&root).await;
    assert_eq!(start_witness(&root,6),settled_starts);
    let (code,current,_) = request(&app,"/api/v1/commands",Some(decision.clone()),&cookie).await;
    assert_eq!(code,200);
    assert_eq!(current["revision"],settled["revision"]);
    assert_eq!(current["missions"],settled["missions"]);
    assert_eq!(start_witness(&root,6),settled_starts);
    // Same request ID but DIFFERENT envelope is not idempotent success;
    // a fresh key cannot use the consumed gate even at the current revision.
    let mut changed = decision.clone();
    changed["payload"]["allow"] = json!(false);
    assert_eq!(request(&app,"/api/v1/commands",Some(changed),&cookie).await.0,409);
    assert_eq!(start_witness(&root,6),settled_starts);
    let mut stale = decision;
    stale["requestId"] = json!("fresh-key-consumed-review-gate");
    stale["expectedRevision"] = settled["missions"][0]["revision"].clone();
    assert_eq!(request(&app,"/api/v1/commands",Some(stale),&cookie).await.0,409);
    assert_eq!(start_witness(&root,6),settled_starts);
    let (code,readback,_) = request(&app,"/api/v1/workspace",None,&cookie).await;
    assert_eq!(code,200);
    assert_eq!(readback["missions"],settled["missions"]);
    assert_eq!(start_witness(&root,6),settled_starts);
    drop(app);
    let (after,queue) = stored(&data,pid,mid).await;
    assert_eq!(after,durable);
    assert!(queue.is_none());
    assert_eq!(fs::read_to_string(&witness).unwrap(),labels);
    assert_eq!(fs::read_to_string(root.join("all-turns")).unwrap(),frames);
    assert_eq!(fs::read_to_string(root.join("review-turns.jsonl")).unwrap(),journal);
    assert_eq!(start_witness(&root,6),settled_starts);
    // A registry/HEAD snapshot alone cannot detect dirty private checkouts.
    // Re-run the exact branch/path/HEAD/clean/seed checks after D for BOTH.
    assert_eq!(git_checkout(&root,&project,tree,commit),reviewer_path);
    assert_eq!(git_checkout(&root,&project,id(&accepted["worktree"]),commit),engineer_path);
    assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]),trees);
    assert_eq!(git(&root,&project,&["rev-parse","HEAD"]),head);
    assert_eq!(git(&root,&project,&["status","--porcelain"]),"");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approved_review_restart_and_settled_duplicate_keep_original_assignment() {
    arm(false).await; // A + D, uninterrupted control
    arm(true).await;  // B + D, approved before restart, unclaimed before reopen
}
