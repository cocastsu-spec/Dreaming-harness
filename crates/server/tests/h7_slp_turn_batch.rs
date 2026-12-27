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

// A separate causal mixed-outcome fixture. The earlier admission-only arms
// above retain their original script, budget limits and exact expectations.
const MIXED_ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, os, pathlib, sys, time, uuid
root = pathlib.Path(__file__).resolve().parent
session = "mixed-session-" + uuid.uuid4().hex
pid = os.getpid()
stat = pathlib.Path("/proc/self/stat").read_text().rsplit(")", 1)[1].split()
ticks = int(stat[19])
assert int(stat[1]) == os.getppid()
cwd = str(pathlib.Path.cwd())
def record(kind, **fields):
    data = (json.dumps({"kind":kind,"session":session,"pid":pid,
                       "ppid":os.getppid(),"ticks":ticks,"cwd":cwd,**fields},
                       separators=(",",":")) + "\n").encode()
    assert len(data) < 4096
    fd = os.open(root/"mixed-journal.jsonl", os.O_WRONLY|os.O_APPEND|os.O_CREAT, 0o600)
    try:
        assert os.write(fd,data) == len(data)
        os.fsync(fd)
    finally:
        os.close(fd)
def emit(frame):
    print(json.dumps(frame), flush=True)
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
        assert p["approvalPolicy"] == "never" and p["cwd"] == cwd
        record("thread")
        body = {"thread":{"id":session},"cwd":cwd,"approvalPolicy":"never",
                "approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":False},
                "model":p["model"]}
    elif method == "turn/start":
        assert p["threadId"] == session and p["environments"] == []
        assert p["approvalPolicy"] == "never"
        msg = "\n".join(item["text"] for item in p["input"] if item["type"] == "text")
        q = json.loads(msg.rsplit("\n", 1)[-1])
        op = q["operation"]
        if op == "plan":
            assert q["objective"] == "Two independent mixed reply tasks"
            assert q["files"] == {"sample.txt":"fixture\n"}
            criterion = {"id":"seed","oracle":"tracked:sample.txt","expected":"changed"}
            tasks = [{"id":name,"objective":"Update sample "+name,
                      "dependencies":[],"criteria":[criterion]} for name in ("a","b")]
            answer = {"type":"plan","tasks":tasks,"integration":[criterion],"assign":["a","b"]}
            label = "plan"
        elif op == "engineer":
            label = q["task"]
            assert label in ("a","b") and q["objective"] == "Update sample "+label
            assert q["files"] == {"sample.txt":["fixture\n",True]} and q["inputs"] == {}
            assert q["commit"] == (root/"seed-pin").read_text(encoding="utf8")
            answer = ({"type":"submit","edits":{"sample.txt":"changed\n"}}
                      if label == "a" else {"type":"pass","commit":q["commit"]})
        else:
            raise AssertionError("unexpected fixture role turn")
        turn = "mixed-turn-" + uuid.uuid4().hex
        ident = {"label":label,"turn":turn}
        record("turn", **ident)
        emit({"id":request["id"],"result":{"turn":{"id":turn,"items":[],"status":"inProgress"}}})
        if label != "plan":
            record("held", **ident)
            release = root/("release-"+label)
            until = time.monotonic()+45.0
            while not release.exists():
                if (root/"abort").exists() or time.monotonic() >= until:
                    raise AssertionError("fixture latch not released")
                time.sleep(.005)
            assert json.loads(release.read_text(encoding="utf8")) == {"session":session,"turn":turn}
            record("released", **ident)
        emit({"method":"item/completed","params":{"threadId":session,"turnId":turn,
              "item":{"type":"agentMessage","id":"answer-"+turn,"text":json.dumps(answer)}}})
        # A raw emission-intent witness, not host acknowledgment. A's later
        # actual reaped process and host decision observation are both required.
        record("pre-terminal",reply=answer,**ident)
        emit({"method":"turn/completed","params":{"threadId":session,
              "turn":{"id":turn,"items":[],"status":"completed"}}})
        continue
    else:
        raise AssertionError("unexpected fixture RPC")
    emit({"id":request["id"],"result":body})
"#;

const MIXED_INVALID: &str = "Native reply does not match the requested role or result schema.";

struct MixedAbort(std::path::PathBuf);
impl Drop for MixedAbort {
    fn drop(&mut self) {
        // Inert fixture-local file only; never signal a PID.
        let _ = fs::write(&self.0, b"abort");
    }
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct MixedEvent {
    kind: String,
    session: String,
    pid: u32,
    ppid: u32,
    ticks: u64,
    cwd: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    turn: Option<String>,
    #[serde(default)]
    reply: Option<Value>,
}

fn mixed_journal(root: &Path) -> Option<Vec<MixedEvent>> {
    let raw=match fs::read(root.join("mixed-journal.jsonl")) {
        Ok(b)=>b,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Some(vec![]),
        Err(e)=>panic!("mixed fixture journal: {e}"),
    };
    assert!(raw.len()<=64*1024);
    if raw.is_empty() {return Some(vec![]);}
    // Never count a partial append as a terminal or starting witness.
    if !raw.ends_with(b"\n") {return None;}
    Some(raw[..raw.len()-1].split(|b| *b==b'\n')
        .map(|row|serde_json::from_slice(row).unwrap()).collect())
}

fn mixed_snapshot(root: &Path) -> Vec<MixedEvent> {
    mixed_journal(root).expect("stable mixed fixture journal")
}

async fn mixed_wait(root: &Path, kind: &str, label: &str) {
    timeout(Duration::from_secs(12),async {
        loop {
            if mixed_journal(root).is_some_and(|rows|rows.iter().any(|e|
                e.kind==kind && e.label.as_deref()==Some(label))) {return;}
            sleep(Duration::from_millis(5)).await;
        }
    }).await.expect("expected actual mixed fixture protocol witness");
}

fn mixed_sessions(root: &Path, rows: &[MixedEvent], finished: &[&str], held: &[&str])
    -> std::collections::BTreeMap<String,MixedEvent>
{
    use std::collections::{BTreeMap,BTreeSet};
    let mut by_session: BTreeMap<&str,Vec<&MixedEvent>>=BTreeMap::new();
    for e in rows {by_session.entry(&e.session).or_default().push(e);}
    let mut pids=BTreeSet::new();
    let mut dirs=BTreeSet::new();
    let mut turns=BTreeSet::new();
    let mut sessions=BTreeMap::new();
    for (session, events) in by_session {
        let entry=events[0];
        assert_eq!(entry.kind,"entry");
        assert!(entry.pid>0 && entry.ticks>0 && session.starts_with("mixed-session-"));
        assert_eq!(entry.ppid,std::process::id());
        assert!(pids.insert((entry.pid,entry.ticks)));
        let cwd=Path::new(&entry.cwd);
        assert_eq!(cwd.parent(),Some(root));
        let nonce=cwd.file_name().unwrap().to_str().unwrap().strip_prefix("dreaming-turn-").unwrap();
        assert_eq!(nonce.len(),32);
        assert!(nonce.bytes().all(|b|b.is_ascii_hexdigit()));
        assert!(dirs.insert(cwd));
        for e in &events {
            assert_eq!((&e.session,e.pid,e.ppid,e.ticks,&e.cwd),
                       (&entry.session,entry.pid,entry.ppid,entry.ticks,&entry.cwd));
        }
        let turn=*events.iter().find(|e|e.kind=="turn").unwrap();
        let label=turn.label.as_deref().unwrap();
        assert!(matches!(label,"plan"|"a"|"b"));
        let id=turn.turn.as_deref().unwrap();
        assert!(id.starts_with("mixed-turn-") && turns.insert(id));
        let expected=if finished.contains(&label) {
            if label=="plan" {vec!["entry","initialize","thread","turn","pre-terminal"]}
            else {vec!["entry","initialize","thread","turn","held","released","pre-terminal"]}
        } else {
            assert!(held.contains(&label) && label!="plan");
            vec!["entry","initialize","thread","turn","held"]
        };
        assert_eq!(events.iter().map(|e|e.kind.as_str()).collect::<Vec<_>>(),expected);
        for e in &events {
            if matches!(e.kind.as_str(),"turn"|"held"|"released"|"pre-terminal") {
                assert_eq!((&e.label,&e.turn),(&turn.label,&turn.turn));
            } else {
                assert!(e.label.is_none() && e.turn.is_none());
            }
            assert_eq!(e.reply.is_some(),e.kind=="pre-terminal");
        }
        assert!(sessions.insert(label.to_owned(),(*turn).clone()).is_none());
    }
    assert_eq!(sessions.keys().map(String::as_str).collect::<BTreeSet<_>>(),
               finished.iter().chain(held).copied().collect::<BTreeSet<_>>());
    assert_eq!(sessions.len(),finished.len()+held.len());
    sessions
}

// Read only the stat of a process from our controlled journal. A reused PID
// is not this actor. Verify the exact parent/start ticks before interpreting
// its cwd/exe/cmdline; never signal another process.
fn mixed_stat(e: &MixedEvent) -> Option<(String,u32,u64)> {
    let s=match fs::read_to_string(format!("/proc/{}/stat",e.pid)) {
        Ok(s)=>s,
        Err(err) if err.kind()==std::io::ErrorKind::NotFound=>return None,
        Err(err)=>panic!("fixture process stat: {err}"),
    };
    let (_,tail)=s.rsplit_once(')').unwrap();
    let fields:Vec<_>=tail.split_whitespace().collect();
    Some((fields[0].into(),fields[1].parse().unwrap(),fields[19].parse().unwrap()))
}

fn mixed_live(root: &Path, e: &MixedEvent) {
    use std::os::unix::ffi::OsStrExt;
    let (status,parent,ticks)=mixed_stat(e).expect("held fixture child disappeared");
    assert!(!matches!(status.as_str(),"Z"|"X"));
    assert_eq!((parent,ticks),(std::process::id(),e.ticks));
    let p=std::path::PathBuf::from(format!("/proc/{}",e.pid));
    assert_eq!(fs::read_link(p.join("cwd")).unwrap(),Path::new(&e.cwd));
    assert_eq!(fs::read_link(p.join("exe")).unwrap(),Path::new("/usr/bin/python3").canonicalize().unwrap());
    let cmdline=fs::read(p.join("cmdline")).unwrap();
    assert!(cmdline.split(|b|*b==0).any(|s|s==root.join("fixture-codex").as_os_str().as_bytes()));
    let (_,parent,ticks)=mixed_stat(e).expect("held fixture child changed during identity read");
    assert_eq!((parent,ticks),(std::process::id(),e.ticks));
}

async fn mixed_reaped(e: &MixedEvent) {
    timeout(Duration::from_secs(10),async {
        while mixed_stat(e).is_some_and(|(_,_,ticks)|ticks==e.ticks) {
            sleep(Duration::from_millis(5)).await;
        }
    }).await.expect("owned fixture child must actually be gone");
}

fn mixed_release(root: &Path, label: &str, e: &MixedEvent) {
    assert_eq!(e.label.as_deref(),Some(label));
    mixed_live(root,e);
    let staged=root.join(format!(".release-{label}.tmp"));
    let release=root.join(format!("release-{label}"));
    assert!(!staged.exists() && !release.exists());
    let f=fs::OpenOptions::new().write(true).create_new(true).open(&staged).unwrap();
    serde_json::to_writer(f,&json!({"session":e.session,"turn":e.turn.as_deref().unwrap()})).unwrap();
    fs::rename(staged,release).unwrap();
}

fn mixed_task<'a>(m: &'a Value, label: &str) -> &'a Value {
    let matches:Vec<_>=m["tasks"].as_array().unwrap().iter().filter(|t|t["id"]==label).collect();
    assert_eq!(matches.len(),1);
    matches[0]
}

fn mixed_checkout(root: &Path, project: &Path, task: &Value, head: &str)
    -> std::path::PathBuf
{
    let work=task["worktree"].as_str().unwrap();
    let short=work.strip_prefix("slp-").unwrap().get(..32).unwrap();
    let target=root.join(format!("dreaming-slp-{short}"));
    let branch=format!("branch refs/heads/dreaming/slp-{short}");
    let inventory=git(root,project,&["worktree","list","--porcelain"]);
    let records:Vec<_>=inventory.split("\n\n")
        .filter(|row|row.lines().any(|l|l==branch)).collect();
    assert_eq!(records.len(),1);
    assert!(records[0].lines().any(|l|l==format!("HEAD {head}")));
    assert_eq!(records[0].lines().next().unwrap().strip_prefix("worktree "),target.to_str());
    assert_eq!(target.canonicalize().unwrap(),target);
    assert_eq!(git(root,&target,&["rev-parse","HEAD"]).trim(),head);
    assert_eq!(git(root,&target,&["status","--porcelain"]),"");
    assert_eq!(git(root,&target,&["ls-files","--stage"]),git(root,project,&["ls-files","--stage"]));
    assert_eq!(fs::read(target.join("sample.txt")).unwrap(),b"fixture\n");
    target
}

async fn mixed_read(app: &Router, cookie: &str, path: &str) -> Value {
    let (code,v,_)=request(app,path,None,cookie).await;
    assert_eq!(code,200);
    v
}

fn mixed_observe_a(chat: &Value, mission: &Value, actor_a: &str, supervisor: &str)
    -> bool
{
    assert_eq!(chat["inbox"],json!([]));
    let configs=chat["supervisors"].as_array().unwrap();
    assert_eq!(configs.len(),1);
    let cfg=&configs[0];
    assert_eq!(cfg["missionId"],mission["id"]);
    assert_eq!(cfg["threadId"],mission["supervisor"]["threadId"]);
    assert_eq!(cfg["supervisorThreadId"],supervisor);
    assert_eq!(cfg["actors"],json!([actor_a]));
    for key in ["enabled","observeTranscript"] {assert_eq!(cfg[key],true);}
    for key in ["observeTools","observeFiles","allowSend"] {assert_eq!(cfg[key],false);}
    let threads=chat["threads"].as_array().unwrap();
    assert_eq!(threads.len(),1);
    let thread=&threads[0];
    assert_eq!(thread["id"],supervisor);
    assert_eq!(thread["mode"],"read-only");
    assert_eq!(thread["status"],"idle");
    assert_eq!(thread["turnId"],"");
    assert_eq!(thread["messages"],json!([]));
    let observations=cfg["observations"].as_array().unwrap();
    assert!(observations.len()<=2);
    let prefix=format!("{}/{actor_a}/",mission["id"].as_str().unwrap());
    for obs in observations {
        assert_eq!(obs["observedActorIdV1"],actor_a);
        assert!(obs["sourceId"].as_str().unwrap().starts_with(&prefix));
        assert!(matches!(obs["kind"].as_str(),Some("active"|"decision")));
    }
    // This is the actual Host callback only after runtime Completed and
    // owned-process reap, not the script's own pre-terminal emission marker.
    if observations.len()==2 {
        assert_eq!(observations[0]["kind"],"active");
        assert_eq!(observations[1]["kind"],"decision");
        assert_eq!(observations[1]["text"],format!("{actor_a} · {{\"type\":\"submit\"}}"));
        true
    } else {
        assert!(observations.is_empty() || observations[0]["kind"]=="active");
        false
    }
}

async fn mixed_store(data: &Path, project_id: &str) -> dreaming_store::Store {
    use dreaming_store::{Error,Store};
    timeout(Duration::from_secs(5),async {
        loop {
            match Store::open(data,project_id,"local-owner") {
                Ok(store)=>break store,
                Err(Error::Conflict)=>sleep(Duration::from_millis(5)).await,
                Err(e)=>panic!("mixed fixture exclusive owner reopen: {e}"),
            }
        }
    }).await.expect("mixed fixture owner lease released")
}

async fn mixed_arm() {
    use dreaming_slp::{Capability,Grant,LaunchReceipt,Manifest,Mode,Role,sha256};
    use std::collections::BTreeSet;
    let dir=tempfile::tempdir().unwrap();
    let root=dir.path().canonicalize().unwrap();
    let _abort=MixedAbort(root.join("abort"));
    let project=root.join("project");
    let data=root.join("data");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("sample.txt"),"fixture\n").unwrap();
    git(&root,&project,&["init","--quiet","--template="]);
    git(&root,&project,&["add","sample.txt"]);
    git(&root,&project,&["-c","user.name=Test","-c","user.email=test@example.invalid","commit","-qm","fixture"]);
    let head=git(&root,&project,&["rev-parse","HEAD"]).trim().to_owned();
    fs::write(root.join("seed-pin"),&head).unwrap();
    let actor=root.join("fixture-codex");
    fs::write(&actor,MIXED_ACTOR).unwrap();
    fs::set_permissions(&actor,fs::Permissions::from_mode(0o700)).unwrap();
    let home=root.join("isolated");
    fs::create_dir(&home).unwrap();
    std::env::set_var("PATH","/usr/bin:/bin");
    std::env::set_var("DREAMING_CODEX_BIN",&actor);
    for key in ["HOME","CODEX_HOME","XDG_CONFIG_HOME","XDG_DATA_HOME","XDG_CACHE_HOME","CLAUDE_CONFIG_DIR"] {
        std::env::set_var(key,&home);
    }
    for key in ["DREAMING_CLAUDE_BIN","DREAMING_COCKPIT_GRANT","DREAMING_PEER_BIN","DREAMING_TERMINAL_BIN"] {
        std::env::remove_var(key);
    }
    // The same roles, mode and tracked-file grants as the earlier arms.
    let mut service=Service::open(&data,&project).unwrap();
    for role in ["lead","engineer","reviewer"] {
        let mut grants=vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
        if role=="engineer" {grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));}
        admit(&mut service,&format!("profile-{role}"),"profile.create",
            json!({"id":role,"name":role,"profileVersion":0,"profile":{"role":role,
                "runtime":"codex","provider_instance":"codex","model":"fixture",
                "reasoning":null,"mode":"supervised","system_prompt":"fixture","skills":[],
                "grants":grants,"worktree":"mission","environment":"project","supervisor_default":false}}));
    }
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file),b"non-UI fixture").unwrap();
    }
    let (app,token)=application(service,&root,PORT).unwrap();
    let (code,_,cookie)=request(&app,"/api/v1/pair",Some(json!({"token":token})),"").await;
    assert_eq!(code,200);
    let cookie=cookie.unwrap();
    let before=mixed_read(&app,&cookie,"/api/v1/workspace").await;
    assert_eq!(before["missions"],json!([]));
    let (code,started,_)=request(&app,"/api/v1/commands",Some(json!({
        "action":"start","requestId":"mixed-start","projectId":before["projectId"],
        "expectedRevision":before["revision"],"payload":{"objective":"Two independent mixed reply tasks",
        "profileId":"lead","profileVersion":1,"budget":{"version":1,"maxElapsedMs":120000,"maxTurns":12,"maxDepth":1}}
    })),&cookie).await;
    assert_eq!(code,200);
    let mid=started["missions"][0]["id"].as_str().unwrap();
    let ready=timeout(Duration::from_secs(12),async {
        loop {
            let w=mixed_read(&app,&cookie,"/api/v1/workspace").await;
            let m=&w["missions"][0];
            assert!(m["execution"]["error"].is_null());
            if m["execution"]["phase"]=="awaiting_approval" {break w;}
            sleep(Duration::from_millis(5)).await;
        }
    }).await.expect("actual mixed setup gate");
    let m=&ready["missions"][0];
    assert_eq!(m["id"],mid);
    assert_eq!(m["status"],"running");
    assert_eq!(m["tasks"].as_array().unwrap().len(),2);
    assert_eq!(m["leadProfile"]["permissionMode"],"supervised");
    let a=mixed_task(m,"a");
    let b=mixed_task(m,"b");
    for task in [a,b] {
        assert_eq!(task["status"],"running");
        assert!(task["candidate"].is_null() && task["worktree"].is_string());
    }
    let actor_a=a["owner"].as_str().unwrap();
    assert_ne!(a["owner"],b["owner"]);
    assert_ne!(a["worktree"],b["worktree"]);
    let setup=&m["execution"]["approval"];
    let summary=setup["summary"].as_str().unwrap();
    assert_eq!(summary.matches("Create private Git checkout").count(),2);
    assert!(summary.contains("for \"a\".") && summary.contains("for \"b\"."));
    let setup_id=setup["id"].as_str().unwrap();
    let lead_receipt=m["execution"]["receipt"].as_str().unwrap();
    let initial=mixed_snapshot(&root);
    let lead=mixed_sessions(&root,&initial,&["plan"],&[])["plan"].clone();
    mixed_reaped(&lead).await;
    assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]).lines()
        .filter(|l|l.starts_with("worktree ")).count(),1);

    // Existing authenticated owner route, fixture-only observation of A.
    // It configures an idle read-only Supervisor record. There is no
    // Supervisor/send, peer question, new role profile or provider turn.
    let (code,configured,_)=request(&app,"/api/v1/supervisor/configure",Some(json!({
        "projectId":ready["projectId"],"threadId":m["supervisor"]["threadId"],"missionId":mid,
        "requestId":"mixed-observe-a","generation":0,"provider":"codex","model":"fixture",
        "systemPrompt":"Read-only fixture observation","enabled":true,"observeTranscript":true,
        "observeTools":false,"observeFiles":false,"allowSend":false,"actors":[actor_a]
    })),&cookie).await;
    assert_eq!(code,200);
    let supervisor=configured["supervisors"][0]["supervisorThreadId"].as_str().unwrap();
    assert!(!mixed_observe_a(&configured,m,actor_a,supervisor));
    assert_eq!(mixed_snapshot(&root),initial);
    let confirm=mixed_read(&app,&cookie,"/api/v1/workspace").await;
    assert_eq!(&confirm["missions"][0],m);
    assert_eq!(confirm["profiles"],ready["profiles"]);
    let (code,approved,_)=request(&app,"/api/v1/commands",Some(command(&confirm,m,
        "mixed-allow-setup","mission.approval",json!({"id":setup_id,"allow":true}))),&cookie).await;
    assert_eq!(code,200);
    let pinned=&approved["missions"][0];
    assert_eq!(pinned["execution"]["phase"],"approved");
    assert_eq!(pinned["execution"]["receipt"],lead_receipt);
    assert!(pinned["execution"]["approval"].is_null() && pinned["execution"]["error"].is_null());

    mixed_wait(&root,"held","a").await;
    mixed_wait(&root,"held","b").await;
    let held_rows=mixed_snapshot(&root);
    let held=mixed_sessions(&root,&held_rows,&["plan"],&["a","b"]);
    assert!(held_rows.starts_with(&initial));
    for label in ["a","b"] {mixed_live(&root,&held[label]);}
    let trees=["a","b"].map(|label|mixed_checkout(&root,&project,mixed_task(pinned,label),&head));
    assert_ne!(trees[0],trees[1]);
    for label in ["a","b"] {assert!(!trees.iter().any(|tree|tree==Path::new(&held[label].cwd)));}
    let registry=git(&root,&project,&["worktree","list","--porcelain"]);
    let refs=git(&root,&project,&["for-each-ref","--format=%(refname) %(objectname)"]);
    assert_eq!(registry.lines().filter(|l|l.starts_with("worktree ")).count(),3);
    let held_view=mixed_read(&app,&cookie,"/api/v1/workspace").await;
    assert_eq!(&held_view["missions"][0],pinned);
    assert!(!mixed_observe_a(&mixed_read(&app,&cookie,"/api/v1/chat").await,m,actor_a,supervisor));

    mixed_release(&root,"a",&held["a"]);
    mixed_wait(&root,"pre-terminal","a").await;
    mixed_reaped(&held["a"]).await;
    let decision=timeout(Duration::from_secs(10),async {
        loop {
            let chat=mixed_read(&app,&cookie,"/api/v1/chat").await;
            if mixed_observe_a(&chat,m,actor_a,supervisor) {break chat;}
            sleep(Duration::from_millis(5)).await;
        }
    }).await.expect("host must observe A's completed decision before releasing B");
    let one_done=mixed_snapshot(&root);
    assert!(one_done.starts_with(&held_rows));
    mixed_sessions(&root,&one_done,&["plan","a"],&["b"]);
    let terminal_a=one_done.iter().find(|e|e.kind=="pre-terminal" && e.label.as_deref()==Some("a")).unwrap();
    assert_eq!(terminal_a.reply.as_ref().unwrap(),&json!({"type":"submit","edits":{"sample.txt":"changed\n"}}));
    // A reached the actual host decision callback following reap. Hold B
    // until that witness, and check that the joined batch has not settled.
    let until=tokio::time::Instant::now()+Duration::from_millis(150);
    timeout(Duration::from_secs(3),async {
        loop {
            assert!(!root.join("release-b").exists());
            assert_eq!(mixed_snapshot(&root),one_done);
            mixed_live(&root,&held["b"]);
            let w=mixed_read(&app,&cookie,"/api/v1/workspace").await;
            assert_eq!(&w["missions"][0],pinned);
            let chat=mixed_read(&app,&cookie,"/api/v1/chat").await;
            assert!(mixed_observe_a(&chat,m,actor_a,supervisor));
            assert_eq!(chat["supervisors"],decision["supervisors"]);
            if tokio::time::Instant::now()>=until {break;}
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("bounded real B-held observation");
    for label in ["a","b"] {mixed_checkout(&root,&project,mixed_task(pinned,label),&head);}
    assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]),registry);
    assert_eq!(git(&root,&project,&["for-each-ref","--format=%(refname) %(objectname)"]),refs);

    mixed_release(&root,"b",&held["b"]);
    mixed_wait(&root,"pre-terminal","b").await;
    mixed_reaped(&held["b"]).await;
    let settled=timeout(Duration::from_secs(12),async {
        loop {
            let w=mixed_read(&app,&cookie,"/api/v1/workspace").await;
            let e=&w["missions"][0]["execution"];
            assert!(e["approval"].is_null(),"mixed batch must not expose an apply gate");
            if e["error"].is_string() {break w;}
            assert_eq!(&w["missions"][0],pinned);
            sleep(Duration::from_millis(5)).await;
        }
    }).await.expect("ordinary mixed reply settlement");
    let final_m=&settled["missions"][0];
    let execution=&final_m["execution"];
    assert_eq!(execution["phase"],"blocked");
    assert_eq!(execution["error"],MIXED_INVALID);
    assert_eq!(execution["receipt"],lead_receipt); // no new successful batch receipt
    assert!(execution["approval"].is_null());
    for key in ["id","status","revision","generation","lead","leadProfile","tasks","reviews"] {
        assert_eq!(final_m[key],pinned[key],"mixed failure must retain the prior domain {key}");
    }
    assert_eq!(settled["profiles"],ready["profiles"]);
    let final_rows=mixed_snapshot(&root);
    assert!(final_rows.starts_with(&one_done));
    mixed_sessions(&root,&final_rows,&["plan","a","b"],&[]);
    let terminal_b=final_rows.iter().find(|e|e.kind=="pre-terminal" && e.label.as_deref()==Some("b")).unwrap();
    assert_eq!(terminal_b.reply.as_ref().unwrap(),&json!({"type":"pass","commit":head}));
    assert_eq!(final_rows.iter().filter(|e|e.kind=="entry" || e.kind=="turn").count(),6);
    for label in ["a","b"] {mixed_checkout(&root,&project,mixed_task(final_m,label),&head);}
    assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]),registry);
    assert_eq!(git(&root,&project,&["for-each-ref","--format=%(refname) %(objectname)"]),refs);
    assert_eq!(git(&root,&project,&["rev-parse","HEAD"]).trim(),head);
    assert_eq!(git(&root,&project,&["status","--porcelain"]),"");
    assert_eq!(fs::read(project.join("sample.txt")).unwrap(),b"fixture\n");
    for _ in 0..2 {
        let again=mixed_read(&app,&cookie,"/api/v1/workspace").await;
        assert_eq!(again["missions"],settled["missions"]);
        assert_eq!(mixed_snapshot(&root),final_rows);
    }
    assert!(mixed_observe_a(&mixed_read(&app,&cookie,"/api/v1/chat").await,m,actor_a,supervisor));
    drop(app);

    // Only after Router release reacquire the ordinary durable owner lease.
    // No direct database edit or fake completion/receipt selection.
    let project_id=settled["projectId"].as_str().unwrap();
    let store=mixed_store(&data,project_id).await;
    let snap=store.read::<Value>().unwrap();
    assert_eq!(snap.revision,settled["revision"].as_u64().unwrap());
    assert!(store.outstanding(mid).unwrap().is_empty());
    assert!(store.next_queued("native.slp.step.v1").unwrap().is_none());
    assert!(store.quiet_at_revision(mid,final_m["generation"].as_u64().unwrap(),snap.revision).unwrap());
    let domain=snap.state["missions"].as_array().unwrap().iter().find(|x|x["id"]==mid).unwrap();
    assert_eq!(domain["status"],"running");
    assert_eq!(domain["generation"],final_m["generation"]);
    assert_eq!(domain["revision"],final_m["revision"]);
    let exec=&snap.state["executions"][mid];
    assert_eq!(exec["error"],MIXED_INVALID);
    assert_eq!(exec["receipt"],lead_receipt);
    let plan=&exec["plan"];
    assert_eq!(plan["phase"],"approved"); // ordinary error did not swap the saved plan
    assert_eq!(plan["base"],head);
    assert!(plan["stage"].is_null());
    assert_eq!(plan["approvals"]["proposals"],json!({}));
    assert_eq!(plan["approvals"]["decisions"],json!([[setup_id,true]]));
    let receipts:Vec<(String,LaunchReceipt)>=serde_json::from_value(plan["receipts"].clone()).unwrap();
    assert_eq!(receipts.len(),1);
    let (turn,receipt)=&receipts[0];
    assert_eq!(turn,lead.turn.as_ref().unwrap());
    assert_eq!(receipt.scope.role,Role::Lead);
    assert_eq!(receipt.scope.actor,m["lead"].as_str().unwrap());
    assert_eq!(receipt.scope.mission_id.as_deref(),Some(mid));
    assert_eq!(receipt.scope.generation,final_m["generation"].as_u64().unwrap());
    assert_eq!(receipt.scope.session_id,lead.session);
    assert_eq!(receipt.scope.thread_id,lead.session);
    assert_eq!(receipt.scope.context_epoch,started["missions"][0]["revision"].as_u64().unwrap());
    assert_eq!(serde_json::to_value(&receipt.pin).unwrap(),plan["team"]["lead"]["pin"]);
    assert_eq!(exec["receipt"],sha256(&serde_json::to_vec(&(&receipts[..],Some(setup_id))).unwrap()));
    let jobs=plan["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(),2);
    let pending=domain["pending"].as_object().unwrap();
    assert_eq!(pending.len(),2);
    let expected:BTreeSet<_>=[Capability::Read,Capability::Write].into_iter()
        .map(|capability|Grant{capability,resource:"tracked:sample.txt".into()}).collect();
    for label in ["a","b"] {
        let job=jobs.iter().find(|j|j["intent"]["payload"]["task_id"]==label).unwrap();
        assert_eq!(job["actor"],mixed_task(final_m,label)["owner"]);
        assert_eq!(job["intent"]["kind"],"engineer.start");
        assert_eq!(job["intent"]["id"],pending[label]);
        assert_eq!(job["intent"]["generation"],final_m["generation"]);
        let manifest:Manifest=serde_json::from_value(job["manifest"].clone()).unwrap();
        assert_eq!(manifest.pin().profile_id,"engineer");
        assert_eq!(manifest.pin().profile_version,1);
        assert_eq!(manifest.snapshot().role,Role::Engineer);
        assert_eq!(manifest.snapshot().mode,Mode::Supervised);
        assert_eq!(manifest.snapshot().worktree,mixed_task(final_m,label)["worktree"].as_str().unwrap());
        assert_eq!(manifest.snapshot().requested,expected);
        assert_eq!(manifest.snapshot().effective,expected);
    }
    let before_reopen=(domain.clone(),exec.clone());
    drop(store);

    // Reopen through the same real owner entry and obtain a fresh pairing,
    // without issuing a Start/Resume/Approval. No queued work should retry.
    let (app,token)=application(Service::open(&data,&project).unwrap(),&root,PORT).unwrap();
    let (code,_,cookie)=request(&app,"/api/v1/pair",Some(json!({"token":token})),"").await;
    assert_eq!(code,200);
    let cookie=cookie.unwrap();
    let until=tokio::time::Instant::now()+Duration::from_millis(150);
    let reopened=timeout(Duration::from_secs(3),async {
        loop {
            let w=mixed_read(&app,&cookie,"/api/v1/workspace").await;
            let observed=&w["missions"][0];
            for field in ["id","status","generation","revision","lead","leadProfile","tasks","reviews","execution"] {
                assert_eq!(observed[field],final_m[field]);
            }
            assert_eq!(mixed_snapshot(&root),final_rows);
            if tokio::time::Instant::now()>=until {break w;}
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("bounded ordinary-error reopen without retry");
    assert!(mixed_observe_a(&mixed_read(&app,&cookie,"/api/v1/chat").await,m,actor_a,supervisor));
    drop(app);
    let store=mixed_store(&data,project_id).await;
    let snap=store.read::<Value>().unwrap();
    assert_eq!(snap.revision,reopened["revision"].as_u64().unwrap());
    assert!(store.outstanding(mid).unwrap().is_empty());
    assert!(store.next_queued("native.slp.step.v1").unwrap().is_none());
    assert!(store.quiet_at_revision(mid,final_m["generation"].as_u64().unwrap(),snap.revision).unwrap());
    let domain=snap.state["missions"].as_array().unwrap().iter().find(|x|x["id"]==mid).unwrap();
    assert_eq!((domain,&snap.state["executions"][mid]),(&before_reopen.0,&before_reopen.1));
    for label in ["a","b"] {mixed_checkout(&root,&project,mixed_task(final_m,label),&head);}
    assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]),registry);
    assert_eq!(git(&root,&project,&["for-each-ref","--format=%(refname) %(objectname)"]),refs);
    assert_eq!(git(&root,&project,&["rev-parse","HEAD"]).trim(),head);
    assert_eq!(git(&root,&project,&["status","--porcelain"]),"");
    assert_eq!(fs::read(project.join("sample.txt")).unwrap(),b"fixture\n");
    assert_eq!(mixed_snapshot(&root),final_rows);
    println!("Mixed Supervised reply: A completed/reaped/host decision before B release; B completed wrong-role reply; blocked ordinary error; no added role receipt, patch, Git edit, or retry after reopen.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_turn_budget_admits_both_ready_jobs_or_dispatches_neither() {
    // A single Engineer could fit at 2, so accepting just the first job
    // would be distinguishable from denying the full two-job reservation.
    arm(2, false).await;
    arm(3, true).await;
    mixed_arm().await;
}
