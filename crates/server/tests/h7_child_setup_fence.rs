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

// Linux-only deterministic actor protocol and disposable Git/router scaffold
// adapted from h7_slp_lifecycle.rs in this repository. This exercises the
// *dependent child's setup*, not a drifted worktree holding a patch proposal.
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
        if operation == "plan":
            criterion = {"id":"verify","oracle":"tracked:sample.txt","expected":"parent content"}
            answer={"type":"plan","tasks":[
                {"id":"parent","objective":"Parent","dependencies":[],"criteria":[criterion]},
                {"id":"child","objective":"Child","dependencies":["parent"],"criteria":[criterion]}],
                "integration":[criterion],"assign":["parent"]}
            label="plan"
        elif operation == "decide":
            t=next(v for v in question["tasks"] if v["id"]=="parent")
            if t["status"]=="handback":
                answer={"type":"request_review","task":"parent"}
            elif t["status"]=="reviewed":
                answer={"type":"accept","task":"parent","commit":t["commit"]}
            elif t["status"]=="accepted" and question["readyToAssign"]==["child"]:
                answer={"type":"assign","tasks":["child"]}
            else:
                raise AssertionError("unexpected Lead state")
            label=answer["type"]
        elif operation == "engineer":
            task=question["task"]
            assert task in ("parent","child")
            content="parent content" if task=="parent" else "parent content and child"
            if task=="child":
                assert question["files"]["sample.txt"][0]=="parent content\n"
                assert list(question["inputs"])==["parent"]
            answer={"type":"submit","edits":{"sample.txt":content+"\n"}}
            label="engineer:"+task
        elif operation=="review":
            assert question["task"]=="parent" and question["allChecksPassed"]
            answer={"type":"pass","commit":question["commit"]}
            label="review:parent"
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



async fn arm(drift: bool) {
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

    admit(&mut service, "start", "start", json!({
        "objective":"Parent followed by child","profileId":"lead","profileVersion":1,
        "budget":{"version":1,"maxElapsedMs":120000,"maxTurns":18,"maxDepth":3}
    }));
    for file in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
        fs::write(root.join(file), b"non-UI fixture").unwrap();
    }
    async fn pair(app: &Router, token: String) -> String {
        let (code, _, cookie) = request(app, "/api/v1/pair", Some(json!({"token":token})), "").await;
        assert_eq!(code, 200);
        cookie.unwrap()
    }
    async fn next(app: &Router, cookie: &str, last: &str) -> Value {
        timeout(Duration::from_secs(12), async {
            loop {
                let (code, ws, _) = request(app, "/api/v1/workspace", None, cookie).await;
                assert_eq!(code, 200);
                let ex=&ws["missions"][0]["execution"];
                if ex["phase"] == "blocked" || ex["approval"]["id"].as_str().is_some_and(|id|id!=last) {
                    break ws
                }
                sleep(Duration::from_millis(8)).await;
            }
        }).await.expect("expected approval or blocked phase")
    }
    fn decision(ws:&Value, id:&str) -> Value {
        let m=&ws["missions"][0];
        json!({"requestId":id,"action":"mission.approval","projectId":ws["projectId"],"missionId":m["id"],
            "expectedRevision":m["revision"],"generation":m["generation"],
            "payload":{"id":m["execution"]["approval"]["id"],"allow":true}})
    }
    let (app, token) = application(service, &root, PORT).unwrap();
    let cookie=pair(&app, token).await;
    let mut last=String::new();
    let mut gates=0;
    let ws=loop {
        let ws=next(&app,&cookie,&last).await;
        let m=&ws["missions"][0];
        assert_eq!(m["execution"]["phase"],"awaiting_approval","unexpected fixture state: {}",m["execution"]["error"]);
        let g=&m["execution"]["approval"];
        let summary=g["summary"].as_str().unwrap();
        if summary.starts_with("Create private Git checkout") && summary.contains("for \"child\"") {break ws;}
        assert!(summary.contains("for \"parent\""),"do not approve unrecognized work: {summary}");
        gates+=1;
        assert!(gates<=3);
        last=g["id"].as_str().unwrap().to_owned();
        let cmd=decision(&ws,&format!("parent-{gates}"));
        assert_eq!(request(&app,"/api/v1/commands",Some(cmd),&cookie).await.0,200);
    };
    assert_eq!(gates,3); // parent setup, parent patch, parent review setup
    let m=&ws["missions"][0];
    let parent=m["tasks"].as_array().unwrap().iter().find(|t|t["id"]=="parent").unwrap();
    assert_eq!(parent["status"],"accepted");
    let pin=parent["candidate"].as_str().unwrap();
    assert_eq!(pin.len(),40);
    let summary=m["execution"]["approval"]["summary"].as_str().unwrap();
    assert!(summary.contains(pin) && summary.contains("dependencies"));
    let prior_journal=fs::read_to_string(&witness).unwrap();
    assert_eq!(prior_journal.lines().filter(|s|*s=="engineer:parent").count(),1);
    assert!(!prior_journal.contains("engineer:child"));
    let all=root.join("all-turns");
    let before_frames=fs::read_to_string(&all).unwrap();
    let worktrees=git(&root,&project,&["worktree","list","--porcelain"]);
    let matches: Vec<_>=worktrees.split("\n\n").filter_map(|record| {
        let path=record.lines().next()?.strip_prefix("worktree ")?;
        let branch=record.lines().find_map(|s|s.strip_prefix("branch refs/heads/"))?;
        // Use the broker's candidate commit, current HEAD, and Engineer's own
        // worktree identity rather than guessing the first private checkout.
        let label=parent["worktree"].as_str()?.strip_prefix("slp-")?.get(..32)?;
        (record.lines().any(|l|l==format!("HEAD {pin}")) && branch==format!("dreaming/slp-{label}")).then_some(Path::new(path))
    }).collect();
    assert_eq!(matches.len(),1,"must identify exact accepted parent branch; row={} records={worktrees}",parent["worktree"]);
    let work=matches[0];
    assert!(work.starts_with(&root) && work != project);
    let base_tree=git(&root,work,&["rev-parse","HEAD^{tree}"]);
    let approval=decision(&ws,"child-setup");
    drop(app);

    // At the trusted owner Service boundary (not a second HTTP POST), the
    // exact approval is admitted and queued. No worker is attached until
    // application() is called again. No DB mutation or synthetic receipt.
    let mut paused=Service::open(&data,&project).unwrap();
    let projected=paused.command(serde_json::from_value(approval).unwrap()).unwrap();
    assert_eq!(projected.missions[0].execution.as_ref().unwrap().phase,"approved");
    assert_eq!(fs::read_to_string(&all).unwrap(),before_frames);
    if drift {
        git(&root,work,&["-c","user.name=Test","-c","user.email=test@example.invalid",
            "-c","core.hooksPath=/dev/null","commit","--allow-empty","-qm","same-tree parent drift"]);
        assert_ne!(git(&root,work,&["rev-parse","HEAD"]).trim(),pin);
        assert_eq!(git(&root,work,&["rev-parse","HEAD^"]).trim(),pin);
    } else {
        assert_eq!(git(&root,work,&["rev-parse","HEAD"]).trim(),pin);
    }
    assert_eq!(git(&root,work,&["rev-parse","HEAD^{tree}"]),base_tree);
    assert_eq!(fs::read_to_string(work.join("sample.txt")).unwrap(),"parent content\n");
    let before_dispatch=git(&root,&project,&["worktree","list","--porcelain"]);
    let (app,token)=application(paused,&root,PORT).unwrap();
    let cookie=pair(&app,token).await;
    let out=next(&app,&cookie,m["execution"]["approval"]["id"].as_str().unwrap()).await;
    let ex=&out["missions"][0]["execution"];
    let after=fs::read_to_string(&all).unwrap();
    if drift {
        assert_eq!(ex["phase"],"blocked");
        assert_eq!(ex["error"],"Git could not verify the exact clean SLP checkout and its inputs. Inspect the retained branch.");
        assert_eq!(after,before_frames);
        assert_eq!(fs::read_to_string(&witness).unwrap(),prior_journal);
        assert_eq!(git(&root,&project,&["worktree","list","--porcelain"]),before_dispatch);
    } else {
        assert_eq!(ex["phase"],"awaiting_approval");
        assert!(ex["approval"]["summary"].as_str().unwrap().starts_with("Apply and commit"));
        assert!(ex["approval"]["summary"].as_str().unwrap().contains("for \"child\""));
        assert_eq!(fs::read_to_string(&witness).unwrap(),format!("{prior_journal}engineer:child\n"));
        assert_eq!(after,format!("{before_frames}turn\n"));
    }
    assert_eq!(git(&root,&project,&["rev-parse","HEAD"]),head);
    assert_eq!(fs::read_to_string(project.join("sample.txt")).unwrap(),"fixture\n");
    println!("accepted parent {}; child setup admitted before dispatch; same tree; child turn/start={}; phase={}",
        if drift {"HEAD drifted"} else {"exactly pinned"},if drift {0} else {1},ex["phase"]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepted_parent_commit_is_rechecked_after_child_setup_approval() {
    arm(false).await;
    arm(true).await;
}
