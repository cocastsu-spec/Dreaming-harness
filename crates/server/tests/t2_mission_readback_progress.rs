#![cfg(target_os = "linux")]
//! Actual paired in-process Router, local disposable Git and exclusive
//! synthetic Lead protocol fixtures. No Engineer/Reviewer approval or launch.
//! No claim that a phase is a queue witness, that a held marker proves a
//! kernel/host-active process, or that completing a transport settles a Mission.
use axum::{body::{to_bytes, Body}, http::{header, Request}, Router};
use dreaming_server::{application, service::Service};
use dreaming_slp::{sha256, LaunchReceipt, Role};
use dreaming_store::{Error, Store};
use dreaming_ui_contract::Command;
use serde_json::{json, Value};
use std::{
    fs, io::Write, os::unix::fs::PermissionsExt, path::{Path, PathBuf},
    process::Command as Process, time::Duration,
};
use tokio::time::{sleep, timeout};
use tower::ServiceExt;

const PORT: u16 = 39123;
const OWNER: &str = "local-owner";
const KIND: &str = "native.slp.step.v1";
const A: &str = "T2 completed sentinel A";
const B: &str = "T2 held sentinel B";
const C: &str = "T2 successor sentinel C";
const INVALID: &str = "Native reply does not match the requested role or result schema.";

// Protocol scaffold follows existing H7 synthetic stdio fixture, but only
// accepts plan for A/B/C. No edit answer, tool, network, or Git command.
const ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, os, pathlib, sys, time, uuid
root = pathlib.Path(__file__).resolve().parent
session = "t2-session-" + uuid.uuid4().hex
turn_id = "t2-turn-" + uuid.uuid4().hex
cwd = str(pathlib.Path.cwd())

def record(event, **fields):
    # Single atomic append to local disposable journal, then fsync. No
    # truncate or buffered multi-write JSON rows, including held/pre-terminal.
    raw = (json.dumps({"event":event,"session":session,"cwd":cwd,**fields},
                      separators=(",",":")) + "\n").encode()
    assert len(raw) < 4096
    fd = os.open(root / "witness.jsonl", os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    try:
        assert os.write(fd,raw) == len(raw)
        os.fsync(fd)
    finally:
        os.close(fd)

def emit(frame):
    print(json.dumps(frame,separators=(",",":")), flush=True)

record("entry")
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    p = request.get("params", {})
    if method == "initialized":
        continue
    if method == "initialize":
        record("initialize")
        body = {"userAgent":"codex_cli_rs/0.177.4"}
    elif method == "account/read":
        body = {"requiresOpenaiAuth":False}
    elif method == "mcpServerStatus/list":
        body = {"data":[],"nextCursor":None}
    elif method == "thread/start":
        assert p["environments"] == [] and p["sandbox"] == "read-only"
        assert p["cwd"] == cwd
        record("thread/start",requestedCwd=p["cwd"])
        body = {"thread":{"id":session},"cwd":p["cwd"],
                "approvalPolicy":"never","approvalsReviewer":"user",
                "sandbox":{"type":"readOnly","networkAccess":False},"model":p["model"]}
    elif method == "turn/start":
        assert p["threadId"] == session
        assert p["environments"] == [] and p["approvalPolicy"] == "never"
        msg = "\n".join(item["text"] for item in p["input"] if item["type"] == "text")
        question = json.loads(msg.rsplit("\n", 1)[-1])
        label = {"T2 completed sentinel A":"A","T2 held sentinel B":"B",
                 "T2 successor sentinel C":"C"}.get(question.get("objective"),"unexpected")
        record("turn/start",label=label,turn=turn_id,operation=question.get("operation"),
               thread=p["threadId"],rpcId=request["id"])
        assert question["operation"] == "plan" and label in ("A","B","C")
        assert question["files"] == {"sample.txt":"fixture\n"}
        turn = {"id":turn_id,"items":[],"threadId":session}
        # The actual matching JSON-RPC inProgress response is flushed BEFORE
        # the held marker. This is a synthetic send witness, not host receipt.
        emit({"id":request["id"],"result":{"threadId":session,
              "turn":dict(turn,status="inProgress")}})
        record("ack-flushed",label=label,turn=turn_id,thread=session,status="inProgress",rpcId=request["id"])
        if label == "B":
            record("held",label=label,turn=turn_id,thread=session)
            until = time.monotonic() + 45.0
            while True:
                if (root / "abort-b").exists():
                    record("abort",label=label,turn=turn_id)
                    raise SystemExit(2)
                if (root / "release-b").exists():
                    release = json.loads((root / "release-b").read_text())
                    assert release == {"session":session,"turn":turn_id}
                    break
                if time.monotonic() >= until:
                    record("latch-expired",label=label,turn=turn_id)
                    raise SystemExit(3)
                time.sleep(0.01)
            answer = {"type":"fixture_invalid_lead_schema"}
        else:
            criterion = {"id":"seed","oracle":"tracked:sample.txt","expected":"changed"}
            answer = {"type":"plan","tasks":[{"id":"edit","objective":"Edit "+label,
                       "dependencies":[],"criteria":[criterion]}],
                      "integration":[criterion],"assign":["edit"]}
        emit({"method":"item/completed","params":{"threadId":session,"turnId":turn_id,
              "item":{"type":"agentMessage","id":"answer-"+turn_id,"text":json.dumps(answer)}}})
        # The invalid/valid item was actually flushed. Fsync the separate
        # terminal emission INTENT before Completed. This is not host acceptance.
        record("pre-terminal",label=label,turn=turn_id,thread=session,
               released=(label=="B"),answerType=answer["type"])
        emit({"method":"turn/completed","params":{"threadId":session,
              "turn":dict(turn,status="completed")}})
        # Best effort only: runtime can end the child after terminal receipt.
        # The fixture does not require this marker or infer commit from it.
        try:
            record("post-terminal",label=label,turn=turn_id,thread=session)
        except OSError:
            pass
        continue
    else:
        raise AssertionError(method)
    emit({"id":request["id"],"result":body})
"#;

fn git(root: &Path, project: &Path, args: &[&str]) -> String {
    let done = Process::new("/usr/bin/git").args(args).current_dir(project).env_clear()
        .env("HOME",root).env("GIT_CONFIG_NOSYSTEM","1")
        .env("GIT_CONFIG_GLOBAL","/dev/null").env("GIT_OPTIONAL_LOCKS","0")
        .env("PATH","/usr/bin:/bin").output().unwrap();
    assert!(done.status.success(),"disposable fixture Git operation failed");
    String::from_utf8(done.stdout).unwrap()
}

#[derive(Debug,Eq,PartialEq)]
struct GitWitness {
    head: String,
    refs: String,
    worktrees: String,
    index_stage: String,
    index_bytes: Vec<u8>,
    status: String,
    sample: Vec<u8>,
}

fn git_witness(root: &Path, project: &Path) -> GitWitness {
    GitWitness {
        head:git(root,project,&["rev-parse","HEAD"]),
        refs:git(root,project,&["for-each-ref","--format=%(refname) %(objectname)"]),
        worktrees:git(root,project,&["worktree","list","--porcelain"]),
        index_stage:git(root,project,&["ls-files","--stage"]),
        index_bytes:fs::read(project.join(".git/index")).unwrap(),
        status:git(root,project,&["status","--porcelain"]),
        sample:fs::read(project.join("sample.txt")).unwrap(),
    }
}

async fn request(app: &Router, path: &str, body: Option<Value>, cookie: &str, accepted: usize)
    -> (Value,Option<String>)
{
    timeout(Duration::from_secs(5),async {
        let response = app.clone().oneshot(
            Request::builder().method(if body.is_some() { "POST" } else { "GET" })
                .uri(path).header(header::HOST,"127.0.0.1:39123")
                .header(header::ORIGIN,"http://127.0.0.1:39123")
                .header(header::COOKIE,cookie).header(header::CONTENT_TYPE,"application/json")
                .body(Body::from(body.map(|v|v.to_string()).unwrap_or_default())).unwrap()
        ).await.unwrap();
        let code = response.status().as_u16();
        assert_eq!(code,200,"fixture request; last confirmed accepted={accepted}");
        let cookie = response.headers().get(header::SET_COOKIE)
            .map(|v|v.to_str().unwrap().split(';').next().unwrap().to_owned());
        let bytes = to_bytes(response.into_body(),1_000_000).await.unwrap();
        (serde_json::from_slice(&bytes).unwrap(),cookie)
    }).await.unwrap_or_else(|_|panic!("BLOCKED paired request {path}; last confirmed accepted={accepted}; in-flight outcome unknown"))
}

fn admit(service: &mut Service, id: &str, payload: Value) {
    let ws = service.view().unwrap();
    service.command(Command {
        request_id:id.into(),action:"profile.create".into(),project_id:ws.project_id,
        expected_revision:Some(ws.revision),mission_id:None,generation:None,payload,
    }).unwrap();
}

fn row<'a>(ws: &'a Value, objective: &str) -> &'a Value {
    let mut matches = ws["missions"].as_array().unwrap().iter().filter(|m|m["objective"]==objective);
    let found = matches.next().unwrap();
    assert!(matches.next().is_none());
    found
}
fn id(v: &Value) -> &str { v.as_str().filter(|s|!s.is_empty()).unwrap() }

fn start(ws: &Value, key: &str, objective: &str) -> Value {
    json!({"action":"start","requestId":key,"projectId":ws["projectId"],"expectedRevision":ws["revision"],
        "payload":{"objective":objective,"profileId":"lead","profileVersion":1,
                   "budget":{"version":1,"maxElapsedMs":120000,"maxTurns":12,"maxDepth":3,
                             "parallelMissions":false}}})
}

fn stop(ws: &Value, key: &str, mission: &Value) -> Value {
    json!({"action":"stop","requestId":key,"projectId":ws["projectId"],"missionId":mission["id"],
           "expectedRevision":mission["revision"],"generation":mission["generation"],"payload":{}})
}

// Assert observed owner readback only. lead.plan/planning is NOT a
// scheduler/queue/liveness witness: those are deliberately not inferred.
// The optional approval field may be absent in this public projection;
// error and receipt are explicit nulls. This B/C oracle only compares
// these scoped execution fields, not unrelated Supervisor readback.
// A's full row is still exact.
fn pending_plan(m: &Value, accepted_start: &Value) {
    assert_eq!(id(&m["id"]),id(&accepted_start["id"]));
    assert_eq!(m["objective"],accepted_start["objective"]);
    assert_eq!(accepted_start["generation"],1);
    assert_eq!(accepted_start["revision"],1);
    assert_eq!(m["generation"],accepted_start["generation"]);
    assert_eq!(m["revision"],accepted_start["revision"]);
    assert_eq!(m["status"],"planning");
    let execution = m["execution"].as_object().expect("native plan readback");
    assert_eq!(execution.get("phase").and_then(Value::as_str),Some("lead.plan"));
    assert!(execution.get("approval").is_none_or(Value::is_null));
    assert_eq!(execution.get("error"),Some(&Value::Null));
    assert_eq!(execution.get("receipt"),Some(&Value::Null));
    assert!(m["tasks"].as_array().unwrap().is_empty());
}

fn setup(m: &Value) {
    assert_eq!(m["status"],"running");
    assert_eq!(m["execution"]["phase"],"awaiting_approval");
    assert!(m["execution"]["error"].is_null());
    let gate = &m["execution"]["approval"];
    assert!(!id(&gate["id"]).is_empty());
    let summary = id(&gate["summary"]);
    assert!(summary.starts_with("Create private Git checkout") && summary.contains("for \"edit\""));
    assert!(id(&m["execution"]["receipt"]).starts_with("sha256:"));
    let tasks = m["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(),1);
    assert_eq!(tasks[0]["id"],"edit");
    assert_eq!(tasks[0]["status"],"running"); // logical assignment, NOT launched
    assert!(tasks[0]["candidate"].is_null());
}

fn journal(root: &Path) -> Vec<Value> {
    let path = root.join("witness.jsonl");
    if !path.exists() { return vec![]; }
    let bytes = fs::read(path).unwrap();
    assert!(bytes.len() <= 32*1024,"BLOCKED fixture journal bound");
    assert!(bytes.last().is_some_and(|b|*b==b'\n'),"partial fixture journal row");
    std::str::from_utf8(&bytes).unwrap().lines()
        .map(|line|serde_json::from_str(line).unwrap()).collect()
}

fn core(rows: &[Value]) -> Vec<Value> {
    rows.iter().filter(|e|e["event"]!="post-terminal").cloned().collect()
}

fn held_core(root: &Path, accepted: usize) -> Vec<Value> {
    let rows = core(&journal(root));
    if rows.iter().any(|e|e["event"]=="abort" || e["event"]=="latch-expired") {
        panic!("BLOCKED synthetic B latch aborted or expired; last confirmed accepted={accepted}");
    }
    rows
}

#[derive(Debug,Eq,PartialEq)]
struct Session {
    session: String,
    turn: String,
    cwd: String,
}

// Exact core sequence, including executable entry even prior to initialize.
// For B held prefix, pre-terminal must not be present until explicit release.
fn session(rows: &[Value], label: &str, terminal: bool, root: &Path) -> Session {
    let mut sequence = vec!["entry","initialize","thread/start","turn/start","ack-flushed"];
    if label == "B" { sequence.push("held"); }
    if terminal { sequence.push("pre-terminal"); }
    assert_eq!(rows.len(),sequence.len());
    let sid = id(&rows[0]["session"]);
    let cwd = id(&rows[0]["cwd"]);
    assert!(sid.starts_with("t2-session-"));
    let scratch = Path::new(cwd);
    assert_eq!(scratch.parent(),Some(root));
    assert!(scratch.file_name().unwrap().to_str().unwrap().starts_with("dreaming-turn-"));
    for (r,event) in rows.iter().zip(sequence) {
        assert_eq!(r["event"],event);
        assert_eq!(r["session"],sid);
        assert_eq!(r["cwd"],cwd);
    }
    assert_eq!(rows[2]["requestedCwd"],cwd);
    let tid = id(&rows[3]["turn"]);
    assert!(tid.starts_with("t2-turn-"));
    assert_eq!(rows[3]["operation"],"plan");
    for r in &rows[3..] {
        assert_eq!(r["label"],label);
        assert_eq!(r["turn"],tid);
        assert_eq!(r["thread"],sid);
    }
    assert_eq!(rows[4]["status"],"inProgress");
    assert_eq!(rows[3]["rpcId"],"turn");
    assert_eq!(rows[4]["rpcId"],rows[3]["rpcId"]);
    if terminal {
        let last = rows.last().unwrap();
        assert_eq!(last["released"],label=="B");
        assert_eq!(last["answerType"],if label=="B" {"fixture_invalid_lead_schema"} else {"plan"});
    }
    Session{session:sid.into(),turn:tid.into(),cwd:cwd.into()}
}

struct AbortB {
    root: PathBuf,
    released: bool,
}
impl AbortB {
    fn release(&mut self, held: &Session) {
        let temp = self.root.join("release-b.tmp");
        let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temp).unwrap();
        serde_json::to_writer(&mut file,&json!({"session":held.session,"turn":held.turn})).unwrap();
        file.sync_all().unwrap();
        drop(file);
        // Actor cannot read a partially-written release token.
        fs::rename(temp,self.root.join("release-b")).unwrap();
        self.released = true;
    }
}
impl Drop for AbortB {
    fn drop(&mut self) {
        if !self.released {
            if let Ok(mut f) = fs::OpenOptions::new().create_new(true).write(true)
                .open(self.root.join("abort-b")) {
                let _ = f.write_all(b"abort fixture latch");
                let _ = f.sync_all();
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exclusive_held_lead_readback_and_successor_progress() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let project = root.join("project");
    let data = root.join("data");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("sample.txt"),"fixture\n").unwrap();
    git(&root,&project,&["init","--quiet","--template="]);
    git(&root,&project,&["add","--","sample.txt"]);
    git(&root,&project,&["-c","user.name=Fixture","-c","user.email=fixture@example.invalid",
                          "-c","core.hooksPath=/dev/null","commit","-qm","fixture"]);
    let original_git = git_witness(&root,&project);
    assert!(original_git.status.is_empty());
    assert_eq!(original_git.worktrees.lines().filter(|s|s.starts_with("worktree ")).count(),1);
    let actor = root.join("fixture-codex");
    fs::write(&actor,ACTOR).unwrap();
    fs::set_permissions(&actor,fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(root.join("isolated")).unwrap();
    // Single-test binary uses a synthetic executable, never a real provider.
    std::env::set_var("DREAMING_CODEX_BIN",&actor);
    for name in ["HOME","CODEX_HOME","XDG_CONFIG_HOME","XDG_DATA_HOME","XDG_CACHE_HOME"] {
        std::env::set_var(name,root.join("isolated"));
    }
    for name in ["DREAMING_CLAUDE_BIN","DREAMING_COCKPIT_GRANT","DREAMING_PEER_BIN","DREAMING_TERMINAL_BIN"] {
        std::env::remove_var(name);
    }
    let mut service = Service::open(&data,&project).unwrap();
    for role in ["lead","engineer","reviewer"] {
        let mut grants=vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
        if role=="engineer" {
            grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));
        }
        admit(&mut service,&format!("profile-{role}"),json!({
            "id":role,"name":role,"profileVersion":0,"profile":{"role":role,
              "runtime":"codex","provider_instance":"codex","model":"fixture","reasoning":null,
              "mode":"supervised","system_prompt":"fixture","skills":[],"grants":grants,
              "worktree":"mission","environment":"project","supervisor_default":false}}));
    }
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file),b"non-UI fixture").unwrap();
    }
    let (app,token) = application(service,&root,PORT).unwrap();
    let (_,cookie) = request(&app,"/api/v1/pair",Some(json!({"token":token})),"",0).await;
    let cookie = cookie.unwrap();
    let (empty,_) = request(&app,"/api/v1/workspace",None,&cookie,0).await;
    assert!(empty["missions"].as_array().unwrap().is_empty());
    let pid = id(&empty["projectId"]).to_owned();

    let (a_start,_) = request(&app,"/api/v1/commands",Some(start(&empty,"start-a",A)),&cookie,0).await;
    assert_eq!(a_start["projectId"],pid);
    assert_eq!(a_start["revision"],empty["revision"].as_u64().unwrap()+1);
    assert_eq!(a_start["missions"].as_array().unwrap().len(),1);
    let a_id = id(&row(&a_start,A)["id"]).to_owned();
    assert_eq!(row(&a_start,A)["generation"],1);
    eprintln!("PROGRESS accepted=1 A Start readback");
    let a_ws = timeout(Duration::from_secs(15),async {
        loop {
            let (ws,_) = request(&app,"/api/v1/workspace",None,&cookie,1).await;
            let phase = &row(&ws,A)["execution"]["phase"];
            if phase=="awaiting_approval" || phase=="blocked" { break ws; }
            sleep(Duration::from_millis(8)).await;
        }
    }).await.expect("BLOCKED A setup gate; last confirmed accepted=1");
    let a = row(&a_ws,A).clone();
    setup(&a);
    assert_eq!(a["id"],a_id);
    let a_core = core(&journal(&root));
    let sa = session(&a_core,"A",true,&root);
    assert_eq!(git_witness(&root,&project),original_git);
    eprintln!("PROGRESS accepted=1 A actual Lead setup/receipt witnessed");

    let mut latch=AbortB{root:root.clone(),released:false};
    let (b_start,_) = request(&app,"/api/v1/commands",Some(start(&a_ws,"start-b",B)),&cookie,1).await;
    assert_eq!(b_start["projectId"],pid);
    assert_eq!(b_start["revision"],a_ws["revision"].as_u64().unwrap()+1);
    assert_eq!(b_start["missions"].as_array().unwrap().len(),2);
    assert_eq!(row(&b_start,A),&a);
    let b_initial = row(&b_start,B).clone();
    pending_plan(&b_initial,&b_initial); // accepted Start identity and original revision
    assert_ne!(b_initial["id"],a["id"]);
    eprintln!("PROGRESS accepted=2 B Start readback");
    // Cap the entire post-B-POST held window, including acquisition of the
    // marker, C admission and all GETs. The prior B POST is itself <=5s;
    // nominal async test budget < actor's 45s latch. Scheduler stalls are
    // still possible: observed abort/expiry is explicitly BLOCKED.
    let mut held_accepted=2;
    let (held_rows,sb,c_initial) = timeout(Duration::from_secs(30),async {
      let held_rows = timeout(Duration::from_secs(15),async {
        loop {
            let rows=held_core(&root,held_accepted);
            if rows.iter().any(|e|e["event"]=="held") { break rows; }
            sleep(Duration::from_millis(8)).await;
        }
    }).await.expect("BLOCKED B matching ACK/held journal; last confirmed accepted=2");
    assert_eq!(&held_rows[..a_core.len()],a_core.as_slice());
    let sb = session(&held_rows[a_core.len()..],"B",false,&root);
    assert_ne!(sa.session,sb.session);
    assert_ne!(sa.turn,sb.turn);
    assert_ne!(sa.cwd,sb.cwd);
    assert!(!root.join("release-b").exists());
    let (held_view,_) = request(&app,"/api/v1/workspace",None,&cookie,2).await;
    assert_eq!(held_view["projectId"],pid);
    assert_eq!(held_view["missions"].as_array().unwrap().len(),2);
    assert_eq!(row(&held_view,A),&a);
    // After the real ACK/held marker, verify the public pending fields exactly
    // against the B accepted Start, not merely the unchanged A projection.
    pending_plan(row(&held_view,B),&b_initial);
    assert_eq!(held_core(&root,held_accepted),held_rows);
    eprintln!("PROGRESS accepted=2 B actual ACK flushed + held marker, no C admission yet");

    let (c_start,_) = request(&app,"/api/v1/commands",Some(start(&held_view,"start-c",C)),&cookie,2).await;
    assert_eq!(c_start["projectId"],pid);
    assert_eq!(c_start["revision"],held_view["revision"].as_u64().unwrap()+1);
    assert_eq!(c_start["missions"].as_array().unwrap().len(),3);
    assert_eq!(row(&c_start,A),&a);
    pending_plan(row(&c_start,B),&b_initial);
    let c_initial = row(&c_start,C).clone();
    pending_plan(&c_initial,&c_initial);
    assert_ne!(c_initial["id"],b_initial["id"]);
    assert_ne!(c_initial["id"],a["id"]);
    held_accepted=3;
    // Real C owner admission only; not an inference from C's phase.
    assert_eq!(held_core(&root,held_accepted),held_rows);
    eprintln!("PROGRESS accepted=3 C Start readback; B still held, no C CLI entry");
    for _ in 0..8 {
        let (ws,_) = request(&app,"/api/v1/workspace",None,&cookie,3).await;
        assert_eq!(ws["projectId"],pid);
        assert_eq!(ws["missions"].as_array().unwrap().len(),3);
        assert_eq!(row(&ws,A),&a);
        pending_plan(row(&ws,B),&b_initial);
        pending_plan(row(&ws,C),&c_initial);
        assert!(!root.join("release-b").exists());
        assert_eq!(held_core(&root,held_accepted),held_rows);
    }
    eprintln!("PROGRESS accepted=3 eight paired GET200 with B latch still unreleased; A receipt unchanged, exact B/C public pending fields checked");
    latch.release(&sb);
      (held_rows,sb,c_initial)
    }).await.unwrap_or_else(|_|panic!("BLOCKED complete held window; last confirmed accepted={held_accepted}; in-flight outcome unknown"));

    let settled = timeout(Duration::from_secs(15),async {
        loop {
            let (ws,_) = request(&app,"/api/v1/workspace",None,&cookie,3).await;
            let _ = held_core(&root,3); // classify an expired/aborted synthetic latch first
            assert_eq!(ws["projectId"],pid);
            assert_eq!(row(&ws,A),&a);
            let bp = &row(&ws,B)["execution"]["phase"];
            let cp = &row(&ws,C)["execution"]["phase"];
            if cp=="blocked" || bp=="blocked" && cp=="awaiting_approval" { break ws; }
            sleep(Duration::from_millis(8)).await;
        }
    }).await.expect("BLOCKED B invalid / C successor outcome; last confirmed accepted=3");
    let b = row(&settled,B);
    assert_eq!(b["id"],b_initial["id"]);
    assert_eq!(b["generation"],1);
    assert_eq!(b["revision"],b_initial["revision"]);
    assert_eq!(b["execution"]["phase"],"blocked");
    assert_eq!(b["execution"]["error"],INVALID);
    assert!(b["execution"]["approval"].is_null() && b["execution"]["receipt"].is_null());
    assert_eq!(b["status"],"planning"); // blocked execution, NOT terminal Mission
    assert!(b["tasks"].as_array().unwrap().is_empty());
    let c = row(&settled,C).clone();
    setup(&c);
    assert_eq!(c["id"],c_initial["id"]);
    assert_eq!(row(&settled,A),&a);
    let finished_rows = journal(&root);
    let finished_core = core(&finished_rows);
    if finished_core.iter().any(|e|e["event"]=="abort" || e["event"]=="latch-expired") {
        panic!("BLOCKED synthetic B latch aborted or expired; last confirmed accepted=3");
    }
    assert_eq!(&finished_core[..held_rows.len()],held_rows.as_slice());
    let b_end=a_core.len()+7;
    let b_full=session(&finished_core[a_core.len()..b_end],"B",true,&root);
    assert_eq!(b_full,sb);
    let sc=session(&finished_core[b_end..],"C",true,&root);
    assert_ne!(sc.session,sa.session);
    assert_ne!(sc.session,sb.session);
    assert_ne!(sc.turn,sa.turn);
    assert_ne!(sc.turn,sb.turn);
    assert_ne!(sc.cwd,sa.cwd);
    assert_ne!(sc.cwd,sb.cwd);
    assert_eq!(git_witness(&root,&project),original_git);
    eprintln!("PROGRESS accepted=3 B exact blocked INVALID, C actual Lead setup; no Engineer/Reviewer entry");

    // Normal owner cleanup, only AFTER all target outcomes were observed.
    let mut stopped=settled;
    for (key,label) in [("stop-a",A),("stop-b",B),("stop-c",C)] {
        let cmd=stop(&stopped,key,row(&stopped,label));
        let (next,_) = request(&app,"/api/v1/commands",Some(cmd),&cookie,3).await;
        stopped=next;
    }
    let stopped = timeout(Duration::from_secs(15),async {
        loop {
            let (ws,_) = request(&app,"/api/v1/workspace",None,&cookie,3).await;
            if [A,B,C].iter().all(|label|row(&ws,label)["status"]=="stopped") { break ws; }
            sleep(Duration::from_millis(8)).await;
        }
    }).await.expect("BLOCKED normal Stop cleanup; last confirmed accepted=3");
    assert_eq!(stopped["projectId"],pid);
    for label in [A,B,C] {
        let m=row(&stopped,label);
        assert_eq!(m["status"],"stopped");
        assert_eq!(m["generation"],2);
        assert_eq!(m["execution"]["phase"],"stopped");
    }
    assert_eq!(row(&stopped,A)["execution"]["receipt"],a["execution"]["receipt"]);
    assert_eq!(row(&stopped,C)["execution"]["receipt"],c["execution"]["receipt"]);
    assert!(row(&stopped,B)["execution"]["receipt"].is_null());
    drop(app);

    // Normal reopened exclusive owner lease; never open a second live Store.
    // A just-finished pump may retain its Arc briefly. Retry ONLY public
    // Store::open's owner-lock Conflict, bounded, no forced release or retry of commands.
    let store=timeout(Duration::from_secs(5),async {
        loop {
            match Store::open(&data,&pid,OWNER) {
                Ok(db)=>break db,
                Err(Error::Conflict)=>sleep(Duration::from_millis(5)).await,
                Err(error)=>panic!("BLOCKED Store reopen; last confirmed accepted=3: {error}"),
            }
        }
    }).await.expect("BLOCKED owner lease not released; last confirmed accepted=3");
    let snap=store.read::<Value>().unwrap();
    assert_eq!(snap.revision,stopped["revision"].as_u64().unwrap());
    assert!(store.next_queued(KIND).unwrap().is_none());
    let missions=snap.state["missions"].as_array().unwrap();
    assert_eq!(missions.len(),3);
    for (label,witness,pre,initial) in [
        (A,Some(&sa),&a,row(&a_start,A)),(B,None,&b_initial,&b_initial),(C,Some(&sc),&c,&c_initial),
    ] {
        let visible=row(&stopped,label);
        let mid=id(&visible["id"]);
        let m=missions.iter().find(|m|m["id"]==mid).unwrap();
        assert_eq!(m["generation"],2);
        assert_eq!(m["status"],"stopped");
        assert!(m["pending"].as_object().unwrap().is_empty());
        assert!(store.outstanding(mid).unwrap().is_empty());
        let exec=&snap.state["executions"][mid];
        let plan=&exec["plan"];
        assert_eq!(plan["approvals"]["proposals"],json!({}));
        assert_eq!(plan["approvals"]["decisions"],json!([])); // no child setup approval
        assert_eq!(exec["budget"]["limits"]["parallelMissions"],false);
        let receipts:Vec<(String,LaunchReceipt)>=serde_json::from_value(plan["receipts"].clone()).unwrap();
        if let Some(w)=witness {
            assert_eq!(receipts.len(),1);
            let (turn,r)=&receipts[0];
            assert_eq!(turn,&w.turn);
            assert_eq!(r.scope.role,Role::Lead);
            assert_eq!(r.scope.actor,id(&pre["lead"]));
            assert_eq!(r.scope.mission_id.as_deref(),Some(mid));
            assert_eq!(r.scope.generation,1);
            assert_eq!(r.scope.context_epoch,initial["revision"].as_u64().unwrap());
            assert_eq!(r.scope.context_epoch,1); // exact original Start revision
            assert_eq!(r.scope.provider,"codex");
            assert_eq!(r.scope.instance_id,"codex");
            assert_eq!(r.scope.model,"fixture");
            assert_eq!(r.scope.session_id,w.session);
            assert_eq!(r.scope.thread_id,w.session);
            assert_eq!(serde_json::to_value(&r.pin).unwrap(),plan["team"]["lead"]["pin"]);
            assert_eq!(r.pin.profile_id,"lead");
            assert_eq!(r.pin.profile_version,1);
            assert_eq!(r.pin.manifest_digest,id(&pre["leadProfile"]["manifestDigest"]));
            assert_eq!(exec["receipt"],pre["execution"]["receipt"]);
            // Historical workflow hashes typed receipts added this step and
            // the actual pending gate ID. A/C had zero earlier role receipts.
            let original_gate = id(&pre["execution"]["approval"]["id"]);
            let expected_receipt = sha256(&serde_json::to_vec(&(&receipts[..],Some(original_gate))).unwrap());
            assert_eq!(exec["receipt"],expected_receipt);
        } else {
            assert!(receipts.is_empty());
            assert!(exec["receipt"].is_null());
            assert_eq!(exec["error"],INVALID);
        }
    }
    // Not a quiet_at_revision claim: this historical public Store has no such
    // read API. Domain stopped/pending-empty plus observed no offered native
    // head and empty outstanding list are asserted, no private row counts.
    drop(store);
    let final_rows=journal(&root);
    assert_eq!(core(&final_rows),finished_core);
    for (label,w) in [("A",&sa),("B",&sb),("C",&sc)] {
        let extra:Vec<_>=final_rows.iter().filter(|e|e["event"]=="post-terminal" && e["session"]==w.session).collect();
        assert!(extra.len()<=1); // optional, not completion/settlement evidence
        for post in extra {
            assert_eq!(post["label"],label);
            assert_eq!(post["turn"],w.turn);
            assert_eq!(post["thread"],w.session);
            assert_eq!(post["cwd"],w.cwd);
            let at=final_rows.iter().position(|e|e==post).unwrap();
            assert!(final_rows[..at].iter().any(|e|e["event"]=="pre-terminal" && e["session"]==w.session));
        }
    }
    assert!(final_rows.iter().filter(|e|e["event"]=="post-terminal").all(|e|
        [&sa,&sb,&sc].iter().any(|w|e["session"]==w.session)));
    assert_eq!(git_witness(&root,&project),original_git);
    println!("T2 actual paired readbacks=8 held-window; accepted=3 unique Lead entry/init/thread/start/turn/start=3; A,C exact typed receipts=1 each; B accepted role receipts=0; zero child approval/launch; normal Stop domain stopped/gen2; quiet_at_revision NOT_ASSERTED; no latency or kernel/reap claim");
}
