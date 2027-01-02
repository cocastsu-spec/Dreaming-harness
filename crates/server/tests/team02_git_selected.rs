//! A fresh ordinary vs explicitly selected owner-note Direct turn on a disposable real Git repo.
//! The child is a synthetic Codex app-server. No Git sharing menu or HTTP egress is asserted.
#![cfg(all(feature = "desktop", target_os = "linux"))]
use axum::http::{header, Request};
use dreaming_server::{
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use dreaming_server::embedded::owner_rules::OwnerDirectDraft;
use dreaming_providers::Provider;
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command, time::Duration};

const MESSAGE: &str = "Synthetic status-independent question";
const BRANCH: &str = "lane-private-ref-q87";
const FILE: &str = "lane-private-path-b13.txt";
const REPO: &str = "lane-private-checkout-f23";
const BASE: &str = "fixture-private-base-m14";
const INDEX: &str = "fixture-private-index-m32";
const BEFORE_SELECTED: &str = "fixture-private-prefix-m47";
const AFTER_SELECTED: &str = "fixture-private-suffix-m51";
const STAGED_FILE: &str = "lane-private-staged-l14.txt";
const STAGED_BASE: &str = "fixture-staged-base-n21";
const STAGED_ONLY: &str = "fixture-staged-only-n68";
const UNSTAGED_FILE: &str = "lane-private-unstaged-l62.txt";
const UNSTAGED_BASE: &str = "fixture-unstaged-base-p20";
const UNSTAGED_ONLY: &str = "fixture-unstaged-only-p75";
const SELECTED: &str = "publish-demo-label-qa17";
const ACTOR: &str = r#"#!/usr/bin/python3 -I
# Synthetic app-server: never opens the Git repo or any socket.
import json, sys
from pathlib import Path
dest = Path(__file__).with_name("turns")
frames = []
def reply(x):
    print(json.dumps(x), flush=True)
for raw in sys.stdin:
    r = json.loads(raw)
    frames.append(r)
    method = r["method"]
    p = r.get("params", {})
    if method == "initialize":
        val = {"userAgent":"codex_cli_rs/0.177.4"}
    elif method == "initialized":
        continue
    elif method == "account/read":
        val = {"requiresOpenaiAuth":False}
    elif method == "mcpServerStatus/list":
        val = {"data":[],"nextCursor":None}
    elif method == "thread/start":
        assert Path.cwd() == Path(p["cwd"])
        sid = "fixture-selected" if dest.exists() else "fixture-ordinary"
        val = {"thread":{"id":sid},"cwd":p["cwd"],"approvalPolicy":p["approvalPolicy"],
               "approvalsReviewer":"user","model":p["model"],
               "sandbox":{"type":"readOnly","networkAccess":False}}
    elif method == "turn/start":
        with dest.open("a") as f:
            f.write(json.dumps([sys.argv[1:],frames])+"\n")
        turn = {"id":"fixture-turn","items":[]}
        reply({"id":r["id"],"result":{"turn":dict(turn,status="inProgress")}})
        reply({"method":"item/completed","params":{"threadId":sid,"turnId":turn["id"],
               "item":{"id":"fixture-answer","type":"agentMessage","text":"synthetic reply"}}})
        reply({"method":"turn/completed","params":{"threadId":sid,"turn":dict(turn,status="completed")}})
        continue
    else:
        raise ValueError("unexpected RPC")
    reply({"id":r["id"],"result":val})
"#;
fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let r = Command::new("/usr/bin/git")
        .env_clear()
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "")
        .current_dir(dir)
        .args([
            "--no-optional-locks",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(r.status.success());
    r.stdout
}
async fn call(app: &Embedded, action: &str, body: Option<Value>) -> Value {
    let uri = format!("dreaming://localhost/api/v1/chat{action}");
    let req = if let Some(body) = body {
        Request::post(uri)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-dreaming-view", "workspace")
            .body(serde_json::to_vec(&body).unwrap())
            .unwrap()
    } else {
        Request::get(uri)
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap()
    };
    let r = app.handle(WINDOW, req).await;
    assert_eq!(r.status(), 200, "unexpected status on {action}");
    serde_json::from_slice(r.body()).unwrap()
}

#[tokio::test]
async fn git_status_is_not_shared_and_selected_note_is_exact_on_codex_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join(REPO);
    fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "--quiet", "--template=", "-b", BRANCH]);
    fs::write(dir.join(FILE), BASE).unwrap();
    fs::write(dir.join(STAGED_FILE), STAGED_BASE).unwrap();
    fs::write(dir.join(UNSTAGED_FILE), UNSTAGED_BASE).unwrap();
    git(&dir, &["add", "--", FILE, STAGED_FILE, UNSTAGED_FILE]);
    git(&dir, &["commit", "-q", "-m", "synthetic"]);
    fs::write(dir.join(FILE), INDEX).unwrap();
    fs::write(dir.join(STAGED_FILE), STAGED_ONLY).unwrap();
    git(&dir, &["add", "--", FILE, STAGED_FILE]);
    fs::write(dir.join(FILE), format!("{BEFORE_SELECTED}\n{SELECTED}\n{AFTER_SELECTED}\n")).unwrap();
    fs::write(dir.join(UNSTAGED_FILE), UNSTAGED_ONLY).unwrap();
    let status = String::from_utf8(git(&dir, &["status", "--porcelain=v1"])).unwrap();
    for (layer, path) in [("MM", FILE), ("M ", STAGED_FILE), (" M", UNSTAGED_FILE)] {
        assert!(status.lines().any(|row| row == format!("{layer} {path}")));
    }
    assert_eq!(status.lines().count(), 3);
    for (path, expected_index) in [
        (FILE, INDEX),
        (STAGED_FILE, STAGED_ONLY),
        (UNSTAGED_FILE, UNSTAGED_BASE),
    ] {
        assert_eq!(git(&dir, &["show", &format!(":{path}")]).as_slice(), expected_index.as_bytes());
    }
    let state = || {
        (
            git(&dir, &["show-ref", "--head"]),
            fs::read(dir.join(".git/index")).unwrap(),
            [FILE, STAGED_FILE, UNSTAGED_FILE].map(|path| fs::read(dir.join(path)).unwrap()),
        )
    };
    let before = state();
    let oid = String::from_utf8(git(&dir, &["rev-parse", "HEAD"])).unwrap();
    let actor = root.join("actor");
    fs::write(&actor, ACTOR).unwrap();
    fs::set_permissions(&actor, fs::Permissions::from_mode(0o700)).unwrap();
    std::env::remove_var("DREAMING_CLAUDE_BIN");
    std::env::set_var("DREAMING_CODEX_BIN", &actor);
    let app = Embedded::new(
        Service::open(&root.join("state"), &dir).unwrap(),
        [b"test"; 5],
    )
    .unwrap()
    .with_local_status();
    assert!(app.set_status_access(true));
    let chat = call(&app, "", None).await;
    let local=call(&app,"/changes",Some(json!({"projectId":chat["projectId"],"expectedRevision":0,"expectedStatusScope":chat["workspaceStatusScope"]}))).await;
    assert_eq!(local["changes"]["repository"]["branch"], BRANCH);
    let files = local["changes"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    for (path, index, worktree) in [
        (FILE, "modified", "modified"),
        (STAGED_FILE, "modified", "unchanged"),
        (UNSTAGED_FILE, "unchanged", "modified"),
    ] {
        assert!(files.contains(&json!({"path":path,"index":index,"worktree":worktree})));
    }
    assert_eq!(chat["workspaceWriteAvailable"], false);
    // Owner manually selects a single fixture line for a native owner note.
    // Saving the note alone cannot change ordinary Send.
    let contents = fs::read_to_string(dir.join(FILE)).unwrap();
    let lines: Vec<_> = contents.lines().collect();
    assert_eq!(lines, [BEFORE_SELECTED, SELECTED, AFTER_SELECTED]);
    let line = lines[1];
    app.save_owner_rule(&app.owner_rule().unwrap(), line).unwrap();
    let snapshot = app.owner_rule().unwrap();
    call(&app, "/send", Some(json!({"projectId":chat["projectId"],"requestId":"ordinary",
            "provider":"codex","model":"controlled","prompt":MESSAGE}))).await;
    settle(&app).await;
    let prepared = app.prepare_owner_direct(&snapshot, OwnerDirectDraft {
        provider: Provider::Codex, model:"controlled".into(), effort:None,
        prompt: MESSAGE.into(), request_id:"selected".into(),
    }).unwrap();
    let expected = format!("Owner-selected project note (user context, {} UTF-8 bytes):\n{}\n\nUser request ({} UTF-8 bytes):\n{}",
           SELECTED.len(), SELECTED, MESSAGE.len(), MESSAGE);
    assert_eq!(prepared.provider_input(), expected);
    app.confirm_owner_direct(&prepared).await.unwrap();
    settle(&app).await;

    let records = fs::read_to_string(root.join("turns")).unwrap();
    let turns: Vec<(Vec<String>, Vec<Value>)> =
        records.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(turns.len(), 2);
    for ((argv, frames), permitted) in turns.into_iter().zip([MESSAGE, expected.as_str()]) {
        assert!(argv.windows(2).any(|p| p == ["--listen","stdio://"]));
        let mut cleaned = frames.clone();
        let threads: Vec<_> = cleaned.iter_mut().filter(|r| r["method"]=="thread/start").collect();
        assert_eq!(threads.len(),1);
        let thread = threads.into_iter().next().unwrap();
        // Explicit local cwd is required by the app-server control protocol. Do
        // not misreport it as absent from all IPC or as outbound model traffic.
        let cwd = thread["params"].as_object_mut().unwrap().remove("cwd").unwrap();
        assert_eq!(cwd.as_str(), dir.to_str());
        assert_eq!(thread["params"]["sandbox"], "read-only");
        let turn: Vec<_> = cleaned.iter_mut().filter(|r| r["method"]=="turn/start").collect();
        assert_eq!(turn.len(),1);
        let params = turn.into_iter().next().unwrap()["params"].as_object_mut().unwrap();
        assert_eq!(params["sandboxPolicy"],json!({"type":"readOnly","networkAccess":false}));
        let input = params.remove("input").unwrap();
        assert_eq!(input, json!([{"type":"text","text":permitted}]));
        let text = input[0]["text"].as_str().unwrap();
        assert_eq!(text.matches(SELECTED).count(), (permitted != MESSAGE) as usize);
        let envelope = serde_json::to_string(&(argv, cleaned)).unwrap();
        assert!(!envelope.contains(SELECTED), "selected snippet repeated outside turn input");
        // The removed cwd is the sole allowed path field. Every private marker
        // is denied explicitly in both turn input and the remaining local frames.
        for marker in [
            BRANCH, FILE, REPO, BASE, INDEX, BEFORE_SELECTED, AFTER_SELECTED,
            STAGED_FILE, STAGED_BASE, STAGED_ONLY, UNSTAGED_FILE, UNSTAGED_BASE,
            UNSTAGED_ONLY, oid.trim(), dir.to_str().unwrap(),
        ] {
            assert!(!text.contains(marker), "unexpected Git canary in turn input");
            assert!(!envelope.contains(marker), "unexpected Git canary outside admitted fields");
        }
    }
    assert_eq!(state(), before);
    println!("PASS ordinary: one exact draft; selected note not attached");
    println!("PASS selected: one exact middle line plus draft; no prefix/suffix or staged/unstaged sibling canary");
    println!("PASS local IPC: only thread/start.cwd carries checkout path; refs/index/all fixture files unchanged");
}
async fn settle(app: &Embedded) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let view = call(app, "", None).await;
            let ts = view["threads"].as_array().unwrap();
            assert!(!ts.iter().any(|t| t["status"]=="failed"), "fixture turn failed");
            if app.chat_idle() && !ts.is_empty() && ts.iter().all(|t| t["status"]=="completed") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
}
