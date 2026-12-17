//! Real private bridge, persisted profile, process transport and restart.
//! This test executable stands in for app-server. It is not a model, OS
//! sandbox or WebView2 run, and it never modifies a user's working tree.
use axum::http::{header, Request};
use dreaming_server::{
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    time::Duration,
};

// Fixed application-server output, not a filesystem observation. Include
// literal markup in a source line to catch accidental HTML interpolation.
const PATCH: &str = "diff --git a/src/lib.rs b/src/lib.rs
index e1663af..7d53d68 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 pub fn total(count: usize) -> usize {
-    count - 1
+    count.saturating_sub(1)
 }
diff --git a/tests/empty input.rs b/tests/empty input.rs
new file mode 100644
index 0000000..ac3fa77
--- /dev/null
+++ b/tests/empty input.rs
@@ -0,0 +1,4 @@
+#[test]
+fn empty_input() {
+    assert_eq!(total(0), 0, \"<mark>empty β</mark>\");
+}
diff --git a/docs/legacy.md b/docs/legacy.md
deleted file mode 100644
index c05eda1..0000000
--- a/docs/legacy.md
+++ /dev/null
@@ -1 +0,0 @@
-Subtract one even for an empty input.
";
const PROMPT: &str = "Audit the fixture";
const SKILL: &str = "Give a verifiable answer";
const LONG: &str = "Review the synthetic tool output first";
const WIDE: &str = "Review the wide synthetic tool output first";
const INTERLEAVED: &str = "Review interleaved command history first";
const MULTIPLE: &str = "Review several failed checks first";
const SESSION: &str = "opaque-fixture-session";

// Same 43-section, 24,829-byte payload as the C4 reader pilot. Nothing
// in the generated diff is a path to resolve or a project to modify.
fn patch(wide: bool) -> String {
    let mut body = String::from(PATCH);
    if wide {
        for file in 0..40 {
            let path = format!("src/unit{file:02}.rs");
            body.push_str(&format!(
                "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,18 +1,18 @@\n"
            ));
            for line in 0..18 {
                body.push_str(&format!("-let a{line:02} = 0;\n+let a{line:02} = 1;\n"));
            }
        }
        assert_eq!((body.len(), body.lines().count()), (24_829, 1_626));
    }
    body
}

fn read() -> Value {
    let mut buf = String::new();
    io::stdin().read_line(&mut buf).unwrap();
    serde_json::from_str(&buf).unwrap()
}
fn send(frame: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{frame}").unwrap();
    out.flush().unwrap();
}
fn answer(method: &str, result: Value) -> Value {
    let req = read();
    assert_eq!(req["method"], method);
    send(json!({"id":req["id"],"result":result}));
    req["params"].clone()
}
fn fixture() {
    let cwd = env::current_dir().unwrap().canonicalize().unwrap();
    answer(
        "initialize",
        json!({"userAgent":"controlled/0.172.0","codexHome":cwd.parent().unwrap().join("fixture-home")}),
    );
    assert_eq!(read()["method"], "initialized");
    answer(
        "account/read",
        json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}),
    );
    answer(
        "config/read",
        json!({"config":{"model_provider":"openai","web_search":"disabled",
        "allow_login_shell":false,"shell_environment_policy":{"inherit":"core",
        "ignore_default_excludes":false,"experimental_use_profile":false},
        "mcp_servers":{},"features":{"hooks":false,"apps":false,"multi_agent":false},
        "sandbox_workspace_write":{"exclude_slash_tmp":true,"exclude_tmpdir_env_var":true,
        "network_access":false,"writable_roots":[]}}}),
    );
    answer("mcpServerStatus/list", json!({"data":[]}));
    let req = read();
    let resume = req["method"] == "thread/resume";
    if resume {
        assert_eq!(req["params"]["threadId"], SESSION);
    } else {
        assert_eq!(req["method"], "thread/start");
    }
    assert_eq!(req["params"]["sandbox"], "workspace-write");
    send(
        json!({"id":req["id"],"result":{"thread":{"id":SESSION,"status":{"type":"idle"},"turns":[{"id":"work","status":"completed","items":[]}]},
        "model":"fixture","modelProvider":"openai","cwd":cwd,"runtimeWorkspaceRoots":[cwd],
        "approvalPolicy":"never","approvalsReviewer":"user","sandbox":{"type":"workspaceWrite",
        "writableRoots":[],"networkAccess":false,"excludeSlashTmp":true,"excludeTmpdirEnvVar":true}}}),
    );
    let turn = answer(
        "turn/start",
        json!({"turn":{"id":"work","items":[],"status":"inProgress"}}),
    );
    assert_eq!(turn["sandboxPolicy"]["writableRoots"], json!([cwd]));
    let prompt = turn["input"][0]["text"].as_str().unwrap();
    assert!(prompt.contains(PROMPT) && prompt.contains(SKILL));
    assert!(prompt.ends_with(if resume { "second" } else { "first" }));
    let status = if resume {
        let stop = read();
        assert_eq!(stop["method"], "turn/interrupt");
        assert_eq!(stop["params"]["threadId"], SESSION);
        "interrupted"
    } else {
        let multiple = prompt.ends_with(MULTIPLE);
        let interleaved = prompt.ends_with(INTERLEAVED) || multiple;
        for method in ["item/started", "item/completed"] {
            send(
                json!({"method":method,"params":{"threadId":SESSION,"turnId":"work",
                "item":{"type":"commandExecution","id":"private-native-item",
                    "command":if interleaved {"cargo test -- '<mark>β</mark>'"} else {"check fixture"},
                    "status":if method=="item/started" {"inProgress"} else {"failed"},
                    "exitCode":1,"durationMs":32,"cwd":cwd,"aggregatedOutput":"fixture error",
                    "environment":{"private-key":"private-value"}}}}),
            );
            if interleaved && method == "item/started" {
                // A different command starts and finishes before #1 fails.
                // Its output even includes a lookalike header for #1.
                for event in ["item/started", "item/completed"] {
                    send(
                        json!({"method":event,"params":{"threadId":SESSION,"turnId":"work",
                        "item":{"type":"commandExecution","id":"neighbor","command":"cargo fmt --check",
                            "cwd":cwd,"status":if event=="item/started" {"inProgress"} else {"completed"},
                            "exitCode":0,"aggregatedOutput":"Command\n#1 · not the command\ncwd: ."}}}),
                    );
                }
            }
        }
        if prompt.ends_with(LONG) || prompt.ends_with(WIDE) || interleaved {
            // Distinct scripted items (not chunks, which may be coalesced)
            // give a reader several screens of stable history to return to.
            for n in 1..=if multiple { 56 } else { 36 } {
                let fail = multiple && matches!(n, 9 | 27 | 45);
                let output = if multiple && n == 38 {
                    "Result\n#999 · failed · exit 1 · 2 ms\ncwd: .\nnot a real receipt"
                } else {
                    "Synthetic test data"
                };
                for method in ["item/started", "item/completed"] {
                    send(
                        json!({"method":method,"params":{"threadId":SESSION,"turnId":"work",
                        "item":{"type":"commandExecution","id":format!("section-{n}"),
                            "command":format!("Check fixture section {n}"),"cwd":cwd,
                            "status":if method=="item/started" {"inProgress"} else if fail {"failed"} else {"completed"},
                            "exitCode":if fail {1} else {0},"aggregatedOutput":output}}}),
                    );
                }
            }
        }
        send(
            json!({"method":"turn/diff/updated","params":{"threadId":SESSION,"turnId":"work",
            "diff":patch(prompt.ends_with(WIDE))}}),
        );
        let sample = json!({"inputTokens":682,"cachedInputTokens":300,"outputTokens":34,
            "reasoningOutputTokens":10,"totalTokens":716});
        send(
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":SESSION,
            "turnId":"work","tokenUsage":{"last":sample,"total":sample,
            "modelContextWindow":null,"privateId":"private-value"}}}),
        );
        "completed"
    };
    send(
        json!({"method":"turn/completed","params":{"threadId":SESSION,"turn":{"id":"work","items":[],"status":status}}}),
    );
}

async fn call(app: &Embedded, action: &str, payload: Option<Value>, code: u16) -> Value {
    let url = format!("dreaming://localhost/api/v1/{action}");
    let request = if let Some(body) = payload {
        Request::post(url)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-dreaming-view", "workspace")
            .body(serde_json::to_vec(&body).unwrap())
            .unwrap()
    } else {
        Request::get(url)
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap()
    };
    let response = app.handle(WINDOW, request).await;
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    let view: Value = serde_json::from_slice(response.body()).unwrap();
    assert_eq!(response.status(), code, "{action}: {view}");
    view
}

async fn wait(app: &Embedded, status: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let state = call(app, "chat", None, 200).await;
            let thread = &state["threads"][0];
            assert_ne!(thread["status"], "failed", "{thread}");
            if thread["status"] == status && thread["profile"]["sent"] == true {
                return thread.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("app-server") {
        return fixture();
    }
    env::set_var("DREAMING_CODEX_BIN", env::current_exe().unwrap());
    env::remove_var("DREAMING_CLAUDE_BIN");
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let project = tmp.path().join("Dreaming demo β");
    fs::create_dir(&project).unwrap();
    fs::create_dir(tmp.path().join("fixture-home")).unwrap();
    env::set_var("CODEX_HOME", tmp.path().join("fixture-home"));
    let service = Service::open(&data, &project).unwrap();
    // A late env override must not remove the executable approved at project
    // open, or add a provider the service never approved.
    env::remove_var("DREAMING_CODEX_BIN");
    env::set_var("DREAMING_CLAUDE_BIN", env::current_exe().unwrap());
    let app = Embedded::new(service, [b"asset"; 5]).unwrap();
    env::set_var("DREAMING_CODEX_BIN", env::current_exe().unwrap());
    env::remove_var("DREAMING_CLAUDE_BIN");
    let chat = call(&app, "chat", None, 200).await;
    for (provider, expected) in [("codex", true), ("claude", false)] {
        let row = chat["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["provider"] == provider)
            .unwrap();
        assert_eq!(
            row["available"], expected,
            "{provider} changed after service open"
        );
    }
    println!("PASS embedded_chat/service-provider-pins");
    let digest = dreaming_slp::sha256(SKILL.as_bytes());
    fs::create_dir(data.join("skills")).unwrap();
    let skill = data.join("skills").join(format!("{}.md", &digest[7..]));
    fs::write(&skill, SKILL).unwrap();
    let view = call(&app, "workspace", None, 200).await;
    let id = &view["projectId"];
    let created=call(&app,"commands",Some(json!({"action":"profile.create","requestId":"create",
        "projectId":id,"expectedRevision":0,"payload":{"id":"build","name":"Builder","profileVersion":0,
        "profile":{"role":"engineer","runtime":"codex","provider_instance":"codex","model":"fixture",
        "reasoning":null,"system_prompt":PROMPT,"mode":"ask","environment":"project","worktree":"project",
        "supervisor_default":false,"skills":[{"id":"audit","version":"1","required":true,"digest":digest}],
        "grants":[{"capability":"read","resource":"host-readable"},{"capability":"write","resource":"project"},
        {"capability":"shell","resource":"sandbox"}]}}})),200).await;
    assert_eq!(created["missions"], json!([]));
    let review = env::args().nth(1);
    let initial = match review.as_deref() {
        Some("--review-long-diff") => LONG,
        Some("--review-wide-diff") => WIDE,
        Some("--review-interleaved") => INTERLEAVED,
        Some("--review-many-failures") => MULTIPLE,
        _ => "first",
    };
    let mut req = json!({"requestId":"one","projectId":id,"provider":"codex","mode":"workspace-write",
        "prompt":initial,"profile":{"id":"build","version":1}});
    call(&app, "chat/send", Some(req.clone()), 422).await;
    assert!(app.set_project_edits(true));
    let send = call(&app, "chat/send", Some(req.clone()), 200).await;
    let thread = wait(&app, "completed").await;
    assert_eq!(send["selectedThreadId"], thread["id"]);
    assert_eq!(thread["mode"], "workspace-write");
    assert_eq!(thread["profile"]["loadedSkills"], 1);
    assert_eq!(thread["messages"][0]["text"], initial);
    assert!(thread["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["text"] == format!("Diff\n{}", patch(initial == WIDE))));
    for expected in [
        if matches!(initial, INTERLEAVED | MULTIPLE) {
            "Command\n#1 · cargo test -- '<mark>β</mark>'\ncwd: ."
        } else {
            "Command\n#1 · check fixture\ncwd: ."
        },
        "Result\n#1 · failed · exit 1 · 32 ms\ncwd: .\nfixture error",
    ] {
        assert!(thread["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "tool" && m["text"] == expected));
    }
    for hidden in [
        SESSION,
        PROMPT,
        SKILL,
        "private-native-item",
        "private-value",
        "private-key",
    ] {
        assert!(!thread.to_string().contains(hidden));
    }
    assert_eq!(thread["model"], "fixture");
    assert_eq!(thread["startModel"], "fixture");
    assert_eq!(thread["usage"]["last"]["totalTokens"], 716);
    assert_eq!(thread["usage"]["last"]["cachedInputTokens"], 300);
    assert!(thread["usage"]["modelContextWindow"].is_null());
    let repeated = call(&app, "chat/send", Some(req.clone()), 200).await;
    assert_eq!(repeated["threads"], json!([thread]));
    drop(app);
    let app = Embedded::new(Service::open(&data, &project).unwrap(), [b"asset"; 5]).unwrap();
    assert_eq!(
        call(&app, "chat", None, 200).await["workspaceWriteAvailable"],
        false
    );
    let reopened = call(&app, "chat", None, 200).await;
    assert_eq!(reopened["threads"][0]["messages"], thread["messages"]);
    assert_eq!(reopened["recentDirectTurn"], thread["turnId"]);
    assert!(!reopened.to_string().contains(SESSION));
    assert_eq!(reopened["threads"][0]["startModel"], thread["startModel"]);
    assert_eq!(reopened["threads"][0]["usage"], thread["usage"]);
    println!("PASS embedded_chat/command-receipt-reopen");
    if review.is_none() {
        let rename = json!({"projectId":id,"threadId":thread["id"],"turnId":thread["turnId"],
            "titleRevision":0,"title":"  Kiểm tra tên 💡  "});
        let named = call(&app, "chat/title", Some(rename.clone()), 200).await;
        assert_eq!(named["title"], "Kiểm tra tên 💡");
        assert_eq!(named["titleRevision"], 1);
        call(&app, "chat/title", Some(rename), 409).await;
        let view = call(&app, "chat", None, 200).await;
        assert_eq!(view["workspaceWriteAvailable"], false);
        assert_eq!(view["threads"][0]["title"], "Kiểm tra tên 💡");
        assert_eq!(view["threads"][0]["messages"], thread["messages"]);
        assert_eq!(view["recentDirectTurn"], thread["turnId"]);
        println!("PASS embedded_chat/owner-chat-name-is-independent-of-edit-grant");
        let pin = json!({"projectId":id,"threadId":thread["id"],"turnId":thread["turnId"],
            "pinRevision":0,"pinned":true});
        let pinned = call(&app, "chat/pin", Some(pin.clone()), 200).await;
        assert_eq!(pinned["pinned"], true);
        assert_eq!(pinned["pinRevision"], 1);
        call(&app, "chat/pin", Some(pin), 409).await;
        let view = call(&app, "chat", None, 200).await;
        assert_eq!(view["workspaceWriteAvailable"], false);
        assert_eq!(view["threads"][0]["pinned"], true);
        assert_eq!(view["recentDirectTurn"], thread["turnId"]);
        assert_eq!(view["threads"][0]["messages"], thread["messages"]);
        println!("PASS embedded_chat/owner-pin-keeps-provider-state-and-edit-grant");
        let archive = json!({"projectId":id,"threadId":thread["id"],"turnId":thread["turnId"],
            "titleRevision":1,"pinRevision":1,"archiveRevision":0,"archived":true});
        let receipt = call(&app, "chat/archive", Some(archive.clone()), 200).await;
        assert_eq!(receipt["archiveRevision"], 1);
        assert_eq!(receipt["archived"], true);
        call(&app, "chat/archive", Some(archive.clone()), 409).await;
        let archived = call(&app, "chat", None, 200).await;
        assert!(archived.get("recentDirectTurn").is_none());
        assert_eq!(archived["workspaceWriteAvailable"], false);
        assert_eq!(archived["threads"][0]["messages"], thread["messages"]);
        assert_eq!(archived["threads"][0]["pinned"], true);
        let mut restore = archive;
        restore["archiveRevision"] = json!(1);
        restore["archived"] = json!(false);
        let receipt = call(&app, "chat/archive", Some(restore), 200).await;
        assert_eq!(receipt["archiveRevision"], 2);
        assert_eq!(receipt["archived"], false);
        assert_eq!(
            call(&app, "chat", None, 200).await["recentDirectTurn"],
            thread["turnId"]
        );
        req["expectedArchiveRevision"] = json!(2);
        println!("PASS embedded_chat/owner-archive-is-private-and-does-not-restart-provider");
    }
    // Optional test-only handoff to ui/tests/reported_diff.py. The caller
    // owns TMPDIR and removes the isolated store after browser playback.
    // No path, patch, credentials or CLI arguments are accepted as input.
    if matches!(
        review.as_deref(),
        Some(
            "--review-diff"
                | "--review-long-diff"
                | "--review-wide-diff"
                | "--review-interleaved"
                | "--review-many-failures"
        )
    ) {
        drop(app);
        println!("{}", json!({"review":tmp.keep()}));
        return;
    }
    req["threadId"] = thread["id"].clone();
    req["requestId"] = json!("two");
    req["prompt"] = json!("second");
    call(&app, "chat/send", Some(req.clone()), 422).await;
    assert!(app.set_project_edits(true));
    for key in ["profile", "mode"] {
        let mut wrong = req.clone();
        wrong.as_object_mut().unwrap().remove(key);
        call(&app, "chat/send", Some(wrong), 409).await;
    }
    fs::write(&skill, "Changed").unwrap();
    call(&app, "chat/send", Some(req.clone()), 422).await;
    fs::write(&skill, SKILL).unwrap();
    call(&app, "chat/send", Some(req.clone()), 200).await;
    let pending = wait(&app, "running").await;
    assert!(pending["startModel"].is_null());
    assert!(pending["usage"].is_null());
    assert!(!app.chat_idle());
    assert!(!app.set_project_edits(false));
    let busy_title = json!({"projectId":id,"threadId":thread["id"],"turnId":pending["turnId"],
        "titleRevision":1,"title":"Should not rename a running thread"});
    call(&app, "chat/title", Some(busy_title), 409).await;
    let busy_pin = json!({"projectId":id,"threadId":thread["id"],"turnId":pending["turnId"],
        "pinRevision":1,"pinned":false});
    call(&app, "chat/pin", Some(busy_pin), 409).await;
    let busy_archive = json!({"projectId":id,"threadId":thread["id"],"turnId":pending["turnId"],
        "titleRevision":if review.is_none() {1} else {0},
        "pinRevision":if review.is_none() {1} else {0},
        "archiveRevision":if review.is_none() {2} else {0},"archived":true});
    call(&app, "chat/archive", Some(busy_archive), 409).await;

    req["requestId"] = json!("three");
    req["threadId"] = Value::Null;
    req.as_object_mut()
        .unwrap()
        .remove("expectedArchiveRevision");
    call(&app, "chat/send", Some(req), 422).await;
    let stop = json!({"projectId":id,"threadId":thread["id"],"turnId":pending["turnId"]});
    call(&app, "chat/interrupt", Some(stop), 200).await;
    let stopped = wait(&app, "interrupted").await;
    assert!(stopped["usage"].is_null());
    if review.is_none() {
        assert_eq!(stopped["title"], "Kiểm tra tên 💡");
        assert_eq!(stopped["titleRevision"], 1);
        assert_eq!(stopped["pinned"], true);
        assert_eq!(stopped["pinRevision"], 1);
    }
    assert!(call(&app, "chat", None, 200)
        .await
        .get("recentDirectTurn")
        .is_none());
    println!("PASS embedded_chat/recent-direct-turn-invalidated");
    println!("PASS embedded_chat/provider-usage-persist-and-clear");
    assert!(app.set_project_edits(false));
    println!("PASS embedded_chat: private write grant, profile/skill, receipt, restart, resume, single writer and stop (controlled subprocess only)");
}
