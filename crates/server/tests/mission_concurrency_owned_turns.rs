#![cfg(target_os = "linux")]

use axum::{body::{to_bytes, Body}, http::{header, Request}, Router};
use dreaming_server::{application, service::Service};
use dreaming_slp::{LaunchReceipt, Role};
use dreaming_store::Store;
use dreaming_ui_contract::Command;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io::ErrorKind, os::unix::fs::PermissionsExt, path::{Path, PathBuf},
    process::Command as Process, time::Duration,
};
use tokio::time::{sleep, timeout};
use tower::ServiceExt;

// Actual public paired owner commands drive the existing two-step scheduler.
// Each child is an inert, tools-disabled local Python protocol fixture. It
// journals program entry, negotiations and the actual turn/start independently.
// No private scheduler hook or database seed, no real provider or RAM claim.
const PORT: u16 = 39124;
const TASKS: [&str; 6] = ["a-left", "a-right", "b-left", "b-right", "c-left", "c-right"];
const ACTOR: &str = r#"#!/usr/bin/python3 -I
import json, os, pathlib, sys, time, uuid
root = pathlib.Path(__file__).resolve().parent
session = "fixture-session-" + uuid.uuid4().hex
pid = os.getpid()
stat = pathlib.Path("/proc/self/stat").read_text().rsplit(")", 1)[1].split()
ticks = int(stat[19])
assert int(stat[1]) == os.getppid()
cwd = str(pathlib.Path.cwd())
def record(kind, **fields):
    row = json.dumps({"kind":kind,"session":session,"pid":pid,"ppid":os.getppid(),
                      "ticks":ticks,"cwd":cwd,**fields}, separators=(",",":")) + "\n"
    data = row.encode("utf8")
    assert len(data) < 4096
    fd = os.open(root/"protocol.jsonl", os.O_WRONLY|os.O_APPEND|os.O_CREAT, 0o600)
    try:
        assert os.write(fd, data) == len(data)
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
        record("thread", requested_cwd=p["cwd"])
        body = {"thread":{"id":session},"cwd":p["cwd"],
                "approvalPolicy":"never","approvalsReviewer":"user",
                "sandbox":{"type":"readOnly","networkAccess":False},"model":p["model"]}
    elif method == "turn/start":
        assert p["threadId"] == session and p["environments"] == []
        assert p["approvalPolicy"] == "never"
        msg = "\n".join(item["text"] for item in p["input"] if item["type"] == "text")
        q = json.loads(msg.rsplit("\n", 1)[-1])
        op = q["operation"]
        task = None
        if op == "plan":
            assert q["objective"] in ("lane-a","lane-b","lane-c")
            lane = q["objective"][-1]
            def spec(name):
                filename = name + ".txt"
                assert q["files"][filename] == "untouched\n"
                return {"id":name,"objective":name,"dependencies":[],
                        "criteria":[{"id":"updated","oracle":"tracked:"+filename,
                                     "expected":"fixture update: "+name}]}
            names = [lane+"-left",lane+"-right"]
            tasks = [spec(name) for name in names]
            answer = {"type":"plan","tasks":tasks,"integration":tasks[0]["criteria"],
                      "assign":names}
        elif op == "engineer":
            task = q["task"]
            assert task in ("a-left","a-right","b-left","b-right")
            assert q["objective"] == task and q["inputs"] == {}
            lane = task[0]
            filename = task+".txt"
            assert q["files"][filename] == ["untouched\n",True]
            answer = {"type":"submit","edits":{filename:"fixture update: "+task+"\n"}}
        else:
            raise AssertionError("unexpected role turn")
        turn = "fixture-turn-" + uuid.uuid4().hex
        fields = {"op":op,"lane":lane,"task":task,"turn":turn}
        record("turn", **fields)
        emit({"id":request["id"],"result":{"turn":{"id":turn,"items":[],"status":"inProgress"}}})
        if task is not None:
            record("held", **fields)
            deadline = time.monotonic() + 45
            release = root / ("release-"+task)
            while not release.exists():
                if (root/"abort").exists() or time.monotonic() >= deadline:
                    raise AssertionError("fixture barrier not released")
                time.sleep(.005)
            assert release.read_text() == session
        record("finish", **fields)
        emit({"method":"item/completed","params":{"threadId":session,"turnId":turn,
              "item":{"type":"agentMessage","id":"answer-"+turn,"text":json.dumps(answer)}}})
        emit({"method":"turn/completed","params":{"threadId":session,
              "turn":{"id":turn,"items":[],"status":"completed"}}})
        continue
    else:
        raise AssertionError("unexpected fixture RPC")
    emit({"id":request["id"],"result":body})
"#;

// Only a disposable fixture file is written on failure; no PID signalling.
// The existing owned-child/finally cleanup remains the product's responsibility.
struct Abort(PathBuf);
impl Drop for Abort {
    fn drop(&mut self) {
        let _ = fs::write(&self.0, b"abort");
    }
}

#[derive(Clone,Debug,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Event {
    kind: String,
    session: String,
    pid: u32,
    ppid: u32,
    ticks: u64,
    cwd: String,
    #[serde(default)]
    requested_cwd: Option<String>,
    #[serde(default)]
    op: Option<String>,
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    turn: Option<String>,
}

fn journal(root: &Path) -> Option<Vec<Event>> {
    let raw = match fs::read(root.join("protocol.jsonl")) {
        Ok(b) => b,
        Err(e) if e.kind()==ErrorKind::NotFound => return Some(vec![]),
        Err(e) => panic!("fixture journal: {e}"),
    };
    assert!(raw.len() <= 64*1024);
    // At a concurrent read boundary the last append may still be in flight.
    // Never credit a partial line; retry only the read, not any command.
    if !raw.is_empty() && !raw.ends_with(b"\n") { return None; }
    if raw.is_empty() { return Some(vec![]); }
    Some(raw[..raw.len()-1].split(|b| *b==b'\n')
        .map(|line|{assert!(!line.is_empty());serde_json::from_slice(line).unwrap()}).collect())
}

fn snapshot(root: &Path) -> Vec<Event> {
    journal(root).expect("stable fixture journal has no partial line")
}

fn same_identity(a: &Event, b: &Event) {
    assert_eq!((&a.session,a.pid,a.ppid,a.ticks,&a.cwd),
               (&b.session,b.pid,b.ppid,b.ticks,&b.cwd));
}

fn stable_sessions(root: &Path, rows: &[Event], finished: &[&str], held: &[&str])
    -> BTreeMap<String,Event>
{
    // Keys are fixed test roles: plan-a/b/c or a-left/right, b-left/right.
    // Independent Missions can interleave, so never impose a global order.
    let mut by_session: BTreeMap<&str,Vec<&Event>> = BTreeMap::new();
    for row in rows { by_session.entry(&row.session).or_default().push(row); }
    let mut identities = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    let mut turns = BTreeSet::new();
    let mut result = BTreeMap::new();
    for (session,events) in by_session {
        let entry=events[0];
        assert_eq!(entry.kind,"entry");
        assert_eq!(entry.ppid,std::process::id());
        assert!(entry.pid>0 && entry.ticks>0 && session.starts_with("fixture-session-"));
        assert!(identities.insert((entry.pid,entry.ticks)));
        let cwd=Path::new(&entry.cwd);
        assert_eq!(cwd.parent(),Some(root));
        let nonce=cwd.file_name().unwrap().to_str().unwrap().strip_prefix("dreaming-turn-").unwrap();
        assert_eq!(nonce.len(),32);
        assert!(nonce.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(dirs.insert(cwd));
        for e in &events { same_identity(entry,e); }
        let turn=*events.iter().find(|e| e.kind=="turn").unwrap();
        let lane=turn.lane.as_deref().unwrap();
        assert!(matches!(lane,"a"|"b"|"c"));
        let key=match turn.op.as_deref().unwrap() {
            "plan" => {assert!(turn.task.is_none());format!("plan-{lane}")},
            "engineer" => {
                let task=turn.task.as_deref().unwrap();
                assert!(TASKS[..4].contains(&task) && task.starts_with(lane));
                task.to_owned()
            },
            _ => panic!("unexpected turn role"),
        };
        let id=turn.turn.as_deref().unwrap();
        assert!(id.starts_with("fixture-turn-") && turns.insert(id));
        let start=*events.iter().find(|e|e.kind=="thread").unwrap();
        assert_eq!(start.requested_cwd.as_deref(),Some(entry.cwd.as_str()));
        let actual: Vec<_>=events.iter().map(|e|e.kind.as_str()).collect();
        let expected=if finished.contains(&key.as_str()) {
            if turn.task.is_some() {vec!["entry","initialize","thread","turn","held","finish"]}
            else {vec!["entry","initialize","thread","turn","finish"]}
        } else {
            assert!(held.contains(&key.as_str()) && turn.task.is_some());
            vec!["entry","initialize","thread","turn","held"]
        };
        assert_eq!(actual,expected);
        for e in events.iter().filter(|e| matches!(e.kind.as_str(),"held"|"finish")) {
            assert_eq!((&e.op,&e.lane,&e.task,&e.turn),(&turn.op,&turn.lane,&turn.task,&turn.turn));
        }
        assert!(result.insert(key,(*turn).clone()).is_none());
    }
    assert_eq!(result.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        finished.iter().chain(held).copied().collect::<BTreeSet<_>>());
    assert_eq!(result.len(),finished.len()+held.len());
    result
}

// Read only a PID recorded by our exact disposable actor. Match Linux
// start-time and parent before interpreting identity; never signal it.
fn proc_stat(pid: u32) -> Option<(String,u32,u64)> {
    let raw=match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s)=>s,
        Err(e) if e.kind()==ErrorKind::NotFound=>return None,
        Err(e)=>panic!("recorded fixture process stat: {e}"),
    };
    let (_,tail)=raw.rsplit_once(')').unwrap();
    let fields:Vec<_>=tail.split_whitespace().collect();
    Some((fields[0].to_owned(),fields[1].parse().unwrap(),fields[19].parse().unwrap()))
}
fn assert_live(root: &Path, row: &Event) {
    let (state,parent,ticks)=proc_stat(row.pid).expect("held child disappeared");
    assert_ne!(state,"Z");
    assert_ne!(state,"X");
    assert_eq!((parent,ticks),(std::process::id(),row.ticks));
    let proc=PathBuf::from(format!("/proc/{}",row.pid));
    assert_eq!(fs::read_link(proc.join("cwd")).unwrap(),PathBuf::from(&row.cwd));
    assert_eq!(fs::read_link(proc.join("exe")).unwrap(),
               Path::new("/usr/bin/python3").canonicalize().unwrap());
    let cmdline=fs::read(proc.join("cmdline")).unwrap();
    let actor=root.join("fixture-codex");
    assert!(cmdline.split(|b|*b==0).any(|arg|arg==actor.as_os_str().as_encoded_bytes()));
    let (now,parent,ticks)=proc_stat(row.pid).expect("held child vanished across observation");
    assert!(!matches!(now.as_str(),"Z"|"X"));
    assert_eq!((parent,ticks),(std::process::id(),row.ticks));
}
fn no_original_process(row: &Event) -> bool {
    // A reused PID is not the recorded child. Do not inspect other data.
    proc_stat(row.pid).is_none_or(|(_,_,ticks)|ticks!=row.ticks)
}
async fn reaped(rows: &[Event]) {
    timeout(Duration::from_secs(10),async {
        while !rows.iter().all(no_original_process) {sleep(Duration::from_millis(5)).await;}
    }).await.expect("recorded owned children not gone");
}

async fn wait_event(root: &Path, kind: &str, key: &str) {
    timeout(Duration::from_secs(15),async {
        loop {
            if journal(root).is_some_and(|rows|rows.iter().any(|e|e.kind==kind
                && (e.task.as_deref()==Some(key) ||
                    e.task.is_none() && e.lane.as_ref().is_some_and(|l|format!("plan-{l}")==key)))) {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
    }).await.expect("expected actual fixture protocol event");
}
fn release(root: &Path, key: &str, e: &Event) {
    assert_eq!(e.task.as_deref(),Some(key));
    assert_live(root,e);
    let path=root.join(format!("release-{key}"));
    let staged=root.join(format!(".release-{key}.tmp"));
    assert!(!path.exists() && !staged.exists());
    // Publish the complete exact session atomically; the actor must never
    // observe the existence of a not-yet-written release file.
    fs::write(&staged,e.session.as_bytes()).unwrap();
    fs::rename(staged,path).unwrap();
}

fn git(root: &Path, project: &Path, args: &[&str]) -> String {
    let output=Process::new("/usr/bin/git").args(args).current_dir(project).env_clear()
        .env("HOME",root).env("GIT_CONFIG_NOSYSTEM","1")
        .env("GIT_CONFIG_GLOBAL","/dev/null").env("PATH","/usr/bin:/bin")
        .output().unwrap();
    assert!(output.status.success(),"disposable Git fixture failed");
    String::from_utf8(output.stdout).unwrap()
}
async fn request(app: &Router, path: &str, body: Option<Value>, cookie: &str)
    -> (u16,Value,Option<String>)
{
    let res=app.clone().oneshot(Request::builder()
        .method(if body.is_some() {"POST"} else {"GET"}).uri(path)
        .header(header::HOST,"127.0.0.1:39124").header(header::ORIGIN,"http://127.0.0.1:39124")
        .header(header::COOKIE,cookie).header(header::CONTENT_TYPE,"application/json")
        .body(Body::from(body.map(|v|v.to_string()).unwrap_or_default())).unwrap())
        .await.unwrap();
    let status=res.status().as_u16();
    let cookie=res.headers().get(header::SET_COOKIE)
        .map(|v|v.to_str().unwrap().split(';').next().unwrap().to_owned());
    let bytes=to_bytes(res.into_body(),1_000_000).await.unwrap();
    (status,serde_json::from_slice(&bytes).unwrap(),cookie)
}
async fn read(app: &Router,cookie: &str) -> Value {
    let (code,ws,_)=request(app,"/api/v1/workspace",None,cookie).await;
    assert_eq!(code,200);ws
}
fn mission<'a>(ws: &'a Value,lane: &str) -> &'a Value {
    let objective=format!("lane-{lane}");
    let matches:Vec<_>=ws["missions"].as_array().unwrap().iter()
        .filter(|m|m["objective"]==objective).collect();
    assert_eq!(matches.len(),1);
    matches[0]
}
fn task<'a>(m: &'a Value,key: &str) -> &'a Value {
    m["tasks"].as_array().unwrap().iter().find(|t|t["id"]==key).unwrap()
}
fn id(v: &Value) -> &str {v.as_str().filter(|s|!s.is_empty()).unwrap()}
fn start_payload(lane: &str) -> Value {
    json!({"objective":format!("lane-{lane}"),"profileId":"lead","profileVersion":1,
           "budget":{"version":1,"maxElapsedMs":120000,"maxTurns":12,"maxDepth":2,
                     "parallelMissions":true}})
}
fn admit(s:&mut Service,key:&str,action:&str,payload:Value) {
    let ws=s.view().unwrap();
    s.command(Command {request_id:key.into(),action:action.into(),project_id:ws.project_id,
        mission_id:None,expected_revision:Some(ws.revision),generation:None,payload}).unwrap();
}
async fn gate(app:&Router,cookie:&str,lane:&str,kind:&str) -> Value {
    timeout(Duration::from_secs(15),async {
        loop {
            let ws=read(app,cookie).await;
            let m=mission(&ws,lane);
            assert!(m["execution"]["error"].is_null(),"fixture Mission did not reach a gate");
            if m["execution"]["phase"]=="awaiting_approval" {
                let summary=id(&m["execution"]["approval"]["summary"]);
                assert!(summary.starts_with(kind));
                for side in ["left","right"] {
                    let key=format!("{lane}-{side}");
                    assert!(summary.contains(&format!("for {key:?}")));
                    assert_eq!(task(m,&key)["status"],"running");
                    id(&task(m,&key)["owner"]);id(&task(m,&key)["worktree"]);
                }
                return ws;
            }
            sleep(Duration::from_millis(5)).await;
        }
    }).await.expect("expected actual owner approval gate")
}
async fn decide(app:&Router,cookie:&str,ws:&Value,lane:&str,key:&str,action:&str,payload:Value) {
    let m=mission(ws,lane);
    let (code,_,_)=request(app,"/api/v1/commands",Some(json!({
        "requestId":key,"action":action,"projectId":ws["projectId"],"missionId":m["id"],
        "expectedRevision":m["revision"],"generation":m["generation"],"payload":payload
    })),cookie).await;
    assert_eq!(code,200);
}
async fn approve_setup(app:&Router,cookie:&str,ws:&Value,lane:&str) {
    let m=mission(ws,lane);
    decide(app,cookie,ws,lane,&format!("setup-{lane}"),"mission.approval",
           json!({"id":m["execution"]["approval"]["id"],"allow":true})).await;
}
fn pending_c(ws:&Value) {
    let c=mission(ws,"c");
    assert_eq!(c["status"],"planning");
    assert_eq!(c["execution"]["phase"],"lead.plan");
    assert!(c["execution"]["receipt"].is_null() && c["execution"]["approval"].is_null());
    assert!(c["execution"]["error"].is_null() && c["tasks"].as_array().unwrap().is_empty());
}
fn checkout_clean(root:&Path,project:&Path,m:&Value,key:&str,head:&str) -> PathBuf {
    let work=id(&task(m,key)["worktree"]);
    let short=work.strip_prefix("slp-").unwrap().get(..32).unwrap();
    let target=root.join(format!("dreaming-slp-{short}"));
    let branch=format!("branch refs/heads/dreaming/slp-{short}");
    let inventory=git(root,project,&["worktree","list","--porcelain"]);
    let rows:Vec<_>=inventory.split("\n\n").filter(|row|row.lines().any(|l|l==branch)).collect();
    assert_eq!(rows.len(),1);
    assert!(rows[0].lines().any(|l|l==format!("HEAD {head}")));
    assert_eq!(rows[0].lines().next().unwrap().strip_prefix("worktree ").unwrap(),target.to_str().unwrap());
    assert_eq!(target.canonicalize().unwrap(),target);
    assert_eq!(git(root,&target,&["rev-parse","HEAD"]).trim(),head);
    assert_eq!(git(root,&target,&["status","--porcelain"]),"");
    for t in TASKS {assert_eq!(fs::read_to_string(target.join(format!("{t}.txt"))).unwrap(),"untouched\n");}
    target
}
fn role_receipt(r:&LaunchReceipt,m:&Value,role:Role,actor:&str,event:&Event) {
    assert_eq!(r.scope.role,role);
    assert_eq!(r.scope.actor,actor);
    assert_eq!(r.scope.mission_id.as_deref(),Some(id(&m["id"])));
    assert_eq!(r.scope.generation,m["generation"].as_u64().unwrap());
    assert_eq!(r.scope.session_id,event.session);
    assert_eq!(r.scope.thread_id,event.session);
}

#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn two_parallel_mission_steps_hold_four_owned_engineer_turns_then_admit_next() {
    let dir=tempfile::tempdir().unwrap();
    let root=dir.path().canonicalize().unwrap();
    let _abort=Abort(root.join("abort"));
    let project=root.join("project");
    let data=root.join("data");
    fs::create_dir(&project).unwrap();
    for task in TASKS {fs::write(project.join(format!("{task}.txt")),"untouched\n").unwrap();}
    git(&root,&project,&["init","--quiet","--template="]);
    git(&root,&project,&["add","--","."]);
    git(&root,&project,&["-c","user.name=Fixture","-c","user.email=fixture@example.invalid","commit","-qm","fixture"]);
    let head=git(&root,&project,&["rev-parse","HEAD"]).trim().to_owned();
    let actor=root.join("fixture-codex");
    fs::write(&actor,ACTOR).unwrap();
    fs::set_permissions(&actor,fs::Permissions::from_mode(0o700)).unwrap();
    let home=root.join("isolated");
    fs::create_dir(&home).unwrap();
    // This standalone integration-test executable has one test, no live CLI.
    std::env::set_var("PATH","/usr/bin:/bin");
    std::env::set_var("DREAMING_CODEX_BIN",&actor);
    for key in ["HOME","CODEX_HOME","XDG_CONFIG_HOME","XDG_DATA_HOME","XDG_CACHE_HOME"] {
        std::env::set_var(key,&home);
    }
    for key in ["DREAMING_CLAUDE_BIN","DREAMING_COCKPIT_GRANT","DREAMING_PEER_BIN","DREAMING_TERMINAL_BIN"] {
        std::env::remove_var(key);
    }
    let mut service=Service::open(&data,&project).unwrap();
    for role in ["lead","engineer","reviewer"] {
        let mut grants=vec![];
        for task in TASKS {
            let resource=format!("tracked:{task}.txt");
            grants.push(json!({"capability":"read","resource":resource}));
            if role=="engineer" {grants.push(json!({"capability":"write","resource":resource}));}
        }
        admit(&mut service,&format!("profile-{role}"),"profile.create",json!({
            "id":role,"name":role,"profileVersion":0,"profile":{"role":role,
            "runtime":"codex","provider_instance":"codex","model":"fixture","reasoning":null,
            "mode":"supervised","system_prompt":"fixture","skills":[],"grants":grants,
            "worktree":"mission","environment":"project","supervisor_default":false}}));
    }
    admit(&mut service,"start-a","start",start_payload("a"));
    admit(&mut service,"start-b","start",start_payload("b"));
    assert!(snapshot(&root).is_empty());
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file),b"non-UI fixture").unwrap();
    }
    let (app,token)=application(service,&root,PORT).unwrap();
    let (code,_,cookie)=request(&app,"/api/v1/pair",Some(json!({"token":token})),"").await;
    assert_eq!(code,200);
    let cookie=cookie.unwrap();
    assert!(snapshot(&root).is_empty());
    let sa=gate(&app,&cookie,"a","Create private Git checkout").await;
    let sb=gate(&app,&cookie,"b","Create private Git checkout").await;
    let initial=stable_sessions(&root,&snapshot(&root),&["plan-a","plan-b"],&[]);
    reaped(&initial.values().cloned().collect::<Vec<_>>()).await;
    assert_eq!(mission(&sa,"a"),mission(&sb,"a"));
    approve_setup(&app,&cookie,&sb,"a").await;
    wait_event(&root,"held","a-left").await;
    wait_event(&root,"held","a-right").await;
    let a_held=stable_sessions(&root,&snapshot(&root),&["plan-a","plan-b"],&["a-left","a-right"]);
    for key in ["a-left","a-right"] {assert_live(&root,&a_held[key]);}
    let current=read(&app,&cookie).await;
    assert_eq!(mission(&current,"b"),mission(&sb,"b"));
    approve_setup(&app,&cookie,&current,"b").await;
    for key in ["b-left","b-right"] {wait_event(&root,"held",key).await;}

    let all_held=vec!["a-left","a-right","b-left","b-right"];
    let held_rows=snapshot(&root);
    let held=stable_sessions(&root,&held_rows,&["plan-a","plan-b"],&all_held);
    for key in &all_held {assert_live(&root,&held[*key]);}
    let before=read(&app,&cookie).await;
    assert_eq!(before["missions"].as_array().unwrap().len(),2);
    for lane in ["a","b"] {
        let m=mission(&before,lane);
        assert_eq!(m["execution"]["phase"],"approved");
        assert!(m["execution"]["approval"].is_null());
        assert_eq!(m["tasks"].as_array().unwrap().len(),2);
    }
    let mut trees=BTreeSet::new();
    let mut actors=BTreeSet::new();
    for key in &all_held {
        let m=mission(&before,&key[..1]);
        assert!(actors.insert(id(&task(m,key)["owner"])));
        let tree=checkout_clean(&root,&project,m,key,&head);
        assert_ne!(tree,PathBuf::from(&held[*key].cwd));
        assert!(trees.insert(tree));
    }
    // C is admitted through the ordinary paired public interface while
    // all four actual fixture turns are held. The live owner holds the
    // Store lease; do not claim a direct raw-queue scan here.
    let (code,started,_)=request(&app,"/api/v1/commands",Some(json!({
        "requestId":"start-c","action":"start","projectId":before["projectId"],
        "expectedRevision":before["revision"],"payload":start_payload("c")
    })),&cookie).await;
    assert_eq!(code,200);
    pending_c(&started);
    let queued=read(&app,&cookie).await;
    pending_c(&queued);
    assert_eq!(mission(&queued,"c"),mission(&started,"c"));
    assert_eq!(snapshot(&root),held_rows);
    for key in &all_held {assert_live(&root,&held[*key]);}

    // Releasing only one member does not settle the whole Mission step.
    release(&root,"a-left",&held["a-left"]);
    wait_event(&root,"finish","a-left").await;
    reaped(&[held["a-left"].clone()]).await;
    let one_done_rows=snapshot(&root);
    assert!(one_done_rows.starts_with(&held_rows));
    let one_done=stable_sessions(&root,&one_done_rows,&["plan-a","plan-b","a-left"],
                                 &["a-right","b-left","b-right"]);
    let waiting=read(&app,&cookie).await;
    pending_c(&waiting);
    assert_eq!(mission(&waiting,"c"),mission(&queued,"c"));
    assert_eq!(mission(&waiting,"a")["execution"]["phase"],"approved");
    for key in ["a-right","b-left","b-right"] {assert_live(&root,&one_done[key]);}
    assert_eq!(snapshot(&root),one_done_rows);
    // Keep the second A child held for a bounded observation, not just a
    // single sample. The later append-order witness closes the remaining
    // sample-to-release interval; neither check asserts private commit time.
    timeout(Duration::from_secs(3), async {
        let until=tokio::time::Instant::now()+Duration::from_millis(150);
        loop {
            assert_eq!(snapshot(&root),one_done_rows);
            let observed=read(&app,&cookie).await;
            pending_c(&observed);
            assert_eq!(mission(&observed,"c"),mission(&queued,"c"));
            assert_eq!(mission(&observed,"a")["execution"]["phase"],"approved");
            for key in ["a-right","b-left","b-right"] {
                assert_live(&root,&one_done[key]);
            }
            assert_eq!(snapshot(&root),one_done_rows);
            if tokio::time::Instant::now()>=until {break;}
            sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("bounded held observation");

    // Now release the other A member. The public normal patch gate proves
    // A's entire native step settled; while both B children are still held,
    // the previously accepted C enters its first real native Lead turn.
    release(&root,"a-right",&held["a-right"]);
    wait_event(&root,"finish","a-right").await;
    let pa=gate(&app,&cookie,"a","Apply and commit").await;
    let pc=gate(&app,&cookie,"c","Create private Git checkout").await;
    let c_rows=snapshot(&root);
    assert!(c_rows.starts_with(&one_done_rows));
    let c_started=stable_sessions(&root,&c_rows,&["plan-a","plan-b","a-left","a-right","plan-c"],
                                  &["b-left","b-right"]);
    // Every fixture record was one O_APPEND write, so the observed order in
    // this one journal is decisive for the two A finishes and C program
    // entry. A C process that entered before A-right finished must fail even
    // if it was missed by all earlier samples and plans correctly later.
    // This is not kernel spawn timing or a private scheduler commit witness.
    let entry_indices:Vec<_>=c_rows.iter().enumerate()
        .filter(|(_,e)|e.kind=="entry" && e.session==c_started["plan-c"].session)
        .map(|(i,_)|i).collect();
    assert_eq!(entry_indices.len(),1);
    for key in ["a-left","a-right"] {
        let finishes:Vec<_>=c_rows.iter().enumerate()
            .filter(|(_,e)|e.kind=="finish" && e.task.as_deref()==Some(key)
                && e.session==held[key].session)
            .map(|(i,_)|i).collect();
        assert_eq!(finishes.len(),1);
        assert!(entry_indices[0]>finishes[0],"C entry preceded an A member finish");
    }
    reaped(&[held["a-left"].clone(),held["a-right"].clone(),c_started["plan-c"].clone()]).await;
    for key in ["b-left","b-right"] {assert_live(&root,&c_started[key]);}
    assert_eq!(mission(&pc,"a"),mission(&pa,"a"));
    assert_eq!(mission(&pc,"b")["execution"]["phase"],"approved");
    assert_eq!(mission(&pc,"c")["id"],mission(&queued,"c")["id"]);
    assert_ne!(mission(&pc,"c")["revision"],mission(&queued,"c")["revision"]);

    // Let B reach the same real patch gate. Neither proposed write is
    // authorized; Stop each settled Mission instead of approving edits.
    for key in ["b-left","b-right"] {release(&root,key,&held[key]);}
    for key in ["b-left","b-right"] {wait_event(&root,"finish",key).await;}
    let pb=gate(&app,&cookie,"b","Apply and commit").await;
    let final_rows=snapshot(&root);
    assert!(final_rows.starts_with(&c_rows));
    let final_events=stable_sessions(&root,&final_rows,
        &["plan-a","plan-b","plan-c","a-left","a-right","b-left","b-right"],&[]);
    reaped(&final_events.values().cloned().collect::<Vec<_>>()).await;
    assert_eq!(snapshot(&root),final_rows);
    assert_eq!(mission(&pb,"a"),mission(&pa,"a"));
    assert_eq!(mission(&pb,"c"),mission(&pc,"c"));
    let registry=git(&root,&project,&["worktree","list","--porcelain"]);
    assert_eq!(registry.lines().filter(|l|l.starts_with("worktree ")).count(),5);
    for key in &all_held {
        assert!(trees.contains(&checkout_clean(&root,&project,mission(&pb,&key[..1]),key,&head)));
    }
    let settled=pb;
    for lane in ["a","b","c"] {
        let ws=read(&app,&cookie).await;
        assert_eq!(mission(&ws,lane),mission(&settled,lane));
        decide(&app,&cookie,&ws,lane,&format!("stop-{lane}"),"stop",json!({})).await;
        let stopped=read(&app,&cookie).await;
        let m=mission(&stopped,lane);
        assert_eq!(m["status"],"stopped");
        assert_eq!(m["execution"]["phase"],"stopped");
        assert!(m["execution"]["approval"].is_null() && m["execution"]["error"].is_null());
        assert_eq!(m["generation"].as_u64().unwrap(),mission(&settled,lane)["generation"].as_u64().unwrap()+1);
    }
    let stopped=read(&app,&cookie).await;
    assert_eq!(snapshot(&root),final_rows);
    drop(app);

    // Reacquire the ordinary exclusive owner lease only after Router drop.
    let pid=id(&stopped["projectId"]);
    let store=timeout(Duration::from_secs(5),async {
        loop {
            match Store::open(&data,pid,"local-owner") {
                Ok(s)=>break s,
                Err(dreaming_store::Error::Conflict)=>sleep(Duration::from_millis(5)).await,
                Err(e)=>panic!("open disposable owner Store: {e}"),
            }
        }
    }).await.expect("owner lease was not released");
    let snap=store.read::<Value>().unwrap();
    assert_eq!(snap.revision,stopped["revision"].as_u64().unwrap());
    assert!(store.next_queued("native.slp.step.v1").unwrap().is_none());
    for lane in ["a","b","c"] {
        let m=mission(&settled,lane);
        let s=mission(&stopped,lane);
        let mid=id(&m["id"]);
        assert!(store.outstanding(mid).unwrap().is_empty());
        assert!(store.quiet_at_revision(mid,s["generation"].as_u64().unwrap(),snap.revision).unwrap());
        let row=snap.state["missions"].as_array().unwrap().iter().find(|r|r["id"]==mid).unwrap();
        assert_eq!(row["status"],"stopped");
        assert_eq!(row["generation"],s["generation"]);
        assert_eq!(row["revision"],s["revision"]);
        assert!(row["pending"].as_object().unwrap().is_empty());
        let plan=&snap.state["executions"][mid]["plan"];
        let receipts:Vec<(String,LaunchReceipt)>=serde_json::from_value(plan["receipts"].clone()).unwrap();
        assert_eq!(receipts.len(),1); // Lead receipt only; unapproved proposals are NOT committed edits.
        let lead=&final_events[&format!("plan-{lane}")];
        role_receipt(&receipts[0].1,m,Role::Lead,id(&m["lead"]),lead);
        assert_eq!(receipts[0].0,*lead.turn.as_ref().unwrap());
        let proposals=plan["approvals"]["proposals"].as_object().unwrap();
        let jobs=plan["jobs"].as_array().unwrap();
        assert_eq!(jobs.len(),2);
        if lane=="c" {
            assert!(proposals.is_empty());
        } else {
            assert_eq!(proposals.len(),2);
            for side in ["left","right"] {
                let key=format!("{lane}-{side}");
                let job=jobs.iter().find(|j|j["intent"]["payload"]["task_id"]==key).unwrap();
                let original=task(m,&key);
                assert_eq!(job["actor"],id(&original["owner"]));
                let proposal=&proposals[id(&job["intent"]["id"])];
                let delivery:LaunchReceipt=serde_json::from_value(proposal["delivery"].clone()).unwrap();
                let e=&final_events[&key];
                role_receipt(&delivery,m,Role::Engineer,id(&original["owner"]),e);
                assert_eq!(serde_json::to_value(&delivery.pin).unwrap(),job["manifest"]["pin"]);
                assert_eq!(job["manifest"]["snapshot"]["worktree"],original["worktree"]);
                assert_eq!(proposal["turn"],*e.turn.as_ref().unwrap());
                assert_eq!(proposal["head"],head);
                assert_eq!(proposal["edits"],json!({(format!("{key}.txt")):format!("fixture update: {key}\n")}));
                assert!(trees.contains(&checkout_clean(&root,&project,m,&key,&head)));
            }
        }
    }
    assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]),registry);
    assert_eq!(git(&root,&project,&["rev-parse","HEAD"]).trim(),head);
    assert_eq!(git(&root,&project,&["status","--porcelain"]),"");
    assert_eq!(snapshot(&root),final_rows);
    reaped(&final_events.values().cloned().collect::<Vec<_>>()).await;
}
