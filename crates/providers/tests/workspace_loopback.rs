//! Controlled transport only. This binary stands in for app-server; it is not
//! a Codex model, a native sandbox, a credential check or Windows acceptance.
use dreaming_providers::{process::*, Provider};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    time::Duration,
};
use tokio::sync::mpsc;

const THREAD: &str = "thread%3Aone";
const TURN: &str = "work%3Aturn";

fn next() -> Value {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    serde_json::from_str(&s).unwrap()
}
fn send(frame: Value) {
    let mut writer = io::stdout().lock();
    writeln!(writer, "{frame}").unwrap();
    writer.flush().unwrap();
}
fn rpc(method: &str, result: Value) -> Value {
    let req = next();
    assert_eq!(req["method"], method);
    send(json!({"id":req["id"], "result":result}));
    req["params"].clone()
}

// A failed check identifies a requirement, not a leaked setting or a
// claim that an omitted field means a feature is actually enabled.
fn prerequisite(scenario: &str) -> Option<&'static str> {
    Some(match scenario {
        "overlay" | "login" | "missing-shell" => "shell",
        "plugins" => "plugins",
        "hooks" | "notify" => "hooks",
        "proxy" => "endpoint",
        "config-root" | "shared-temp" => "write access",
        "config-network" => "network",
        "apps" => "apps",
        "configured-mcp" => "MCP",
        "no-config" => "project settings",
        _ => return None,
    })
}

fn provider() {
    let cwd = env::current_dir().unwrap();
    let scenario = cwd.file_name().unwrap().to_str().unwrap();
    let args = env::args().collect::<Vec<_>>();
    for expected in [
        "sandbox_workspace_write.exclude_slash_tmp=true",
        "sandbox_workspace_write.exclude_tmpdir_env_var=true",
        "sandbox_workspace_write.network_access=false",
        "sandbox_workspace_write.writable_roots=[]",
        "model_provider=\"openai\"",
        "features.hooks=false",
        "allow_login_shell=false",
        r#"shell_environment_policy.inherit="core""#,
        "shell_environment_policy.ignore_default_excludes=false",
        "shell_environment_policy.experimental_use_profile=false",
    ] {
        assert!(args.windows(2).any(|pair| pair == ["-c", expected]));
    }
    let home = if scenario == "wrong-home" {
        cwd.clone()
    } else {
        std::path::PathBuf::from(env::var_os("CODEX_HOME").unwrap())
    };
    rpc(
        "initialize",
        json!({"userAgent":"dreaming/0.177.4","codexHome":home}),
    );
    if scenario == "wrong-home" {
        return;
    }
    assert_eq!(next()["method"], "initialized");
    if scenario == "signed-out" {
        rpc(
            "account/read",
            json!({"requiresOpenaiAuth":true,"account":null}),
        );
        return;
    }
    rpc(
        "account/read",
        json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}),
    );
    let mut config = json!({
        "model_provider":"openai","web_search":"disabled","mcp_servers":{},
        "features":{"hooks":false,"multi_agent":false,"apps":false},"allow_login_shell":false,
        "shell_environment_policy":{"inherit":"core","ignore_default_excludes":false,
            "experimental_use_profile":false,"set":null},
        "sandbox_workspace_write":{"exclude_slash_tmp":true,"exclude_tmpdir_env_var":true,
             "network_access":false,"writable_roots":[]}
    });
    match scenario {
        "overlay" => {
            config["shell_environment_policy"]["set"] = json!({"PRIVATE-FIXTURE":"unrequested"})
        }
        "login" => config["allow_login_shell"] = json!(true),
        "missing-shell" => config["shell_environment_policy"] = Value::Null,
        "apps" => config["features"]["apps"] = json!(true),
        "notify" => config["notify"] = json!(["PRIVATE-FIXTURE"]),
        "configured-mcp" => config["mcp_servers"] = json!({"PRIVATE-FIXTURE":{}}),
        "config-network" => config["sandbox_workspace_write"]["network_access"] = json!(true),
        "shared-temp" => config["sandbox_workspace_write"]["exclude_slash_tmp"] = json!(false),
        "no-config" => config = Value::Null,
        "plugins" => config["plugins"] = json!({"PRIVATE-FIXTURE":{"enabled":true}}),
        "hooks" => config["features"]["hooks"] = json!(true),
        "proxy" => config["openai_base_url"] = json!("http://127.0.0.1:9/PRIVATE-FIXTURE"),
        "config-root" => {
            config["sandbox_workspace_write"]["writable_roots"] = json!([cwd.parent()])
        }
        _ => {}
    }
    let params = rpc("config/read", json!({"config":config}));
    assert_eq!(params["cwd"], json!(cwd));
    if prerequisite(scenario).is_some() {
        return;
    }
    if scenario == "mcp" {
        rpc(
            "mcpServerStatus/list",
            json!({"data":[{"name":"unexpected"}]}),
        );
        return;
    }
    rpc("mcpServerStatus/list", json!({"data":[]}));
    let mut result = json!({
        "thread":{"id":THREAD,"turns":[{"status":"completed"}]},
        "cwd":cwd,"runtimeWorkspaceRoots":[cwd],"model":"fixture","modelProvider":"openai",
        "approvalPolicy":"never","approvalsReviewer":"user","sandbox":{
           "type":"workspaceWrite","networkAccess":false,"writableRoots":[],
           "excludeSlashTmp":true,"excludeTmpdirEnvVar":true}
    });
    match scenario {
        "model-drift" => result["model"] = json!("different"),
        "bad-root" => result["sandbox"]["writableRoots"] = json!([cwd.parent()]),
        "runtime-root" => result["runtimeWorkspaceRoots"] = json!([cwd, cwd.parent()]),
        "tmp" => result["sandbox"]["excludeSlashTmp"] = json!(false),
        "network" => result["sandbox"]["networkAccess"] = json!(true),
        "approval" => result["approvalPolicy"] = json!("on-request"),
        "wrong-model-provider" => result["modelProvider"] = json!("other"),
        _ => {}
    }
    if matches!(scenario, "host-sandbox" | "mixed-reply") {
        let request = next();
        assert_eq!(request["method"], "thread/start");
        let mut reply = json!({"id":request["id"], "error":{"code":-32603,
            "message":"error creating thread: failed to load AGENTS.md instructions for environment local: fs sandbox helper failed with status exit status: 1: error building bubblewrap command: app-server socket directory must be a user-owned directory with mode 0700",
            "data":"PRIVATE-FIXTURE"}});
        if scenario == "mixed-reply" {
            reply["result"] = result;
        }
        send(reply);
        return;
    }
    let params = rpc(
        if scenario == "resume" {
            "thread/resume"
        } else {
            "thread/start"
        },
        result,
    );
    assert_eq!(params["sandbox"], "workspace-write");
    assert_eq!(params["approvalPolicy"], "never");
    assert_eq!(params["modelProvider"], "openai");
    assert_eq!(params["runtimeWorkspaceRoots"], json!([cwd]));
    if scenario == "resume" {
        assert_eq!(params["threadId"], THREAD);
    }
    if scenario == "dense" {
        rpc("turn/start", json!({"turn":{"id":TURN}}));
        send(
            json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,
            "item":{"type":"commandExecution","id":"c","command":"fixture"}}}),
        );
        for i in 0..256 {
            if i == 128 {
                send(
                    json!({"method":"item/commandExecution/requestApproval","id":71,
                    "params":{"threadId":THREAD,"turnId":TURN,"itemId":"c","command":"sample"}}),
                );
                assert_eq!(next(), json!({"id":71,"result":{"decision":"decline"}}))
            }
            send(
                json!({"method":"item/commandExecution/outputDelta","params":{"threadId":THREAD,
                "turnId":TURN,"itemId":"c","delta":format!("{i}: 字\n")}}),
            );
        }
        send(
            json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,
            "item":{"type":"commandExecution","id":"c","status":"completed"}}}),
        );
        send(
            json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}}),
        );
        return;
    }
    if scenario == "interleaved" {
        let _ = rpc("turn/start", json!({"turn":{"id":TURN}}));
        let item = |method: &str, item: Value| {
            send(json!({"method":method,"params":{"threadId":THREAD,"turnId":TURN,"item":item}}));
        };
        let output = |turn: &str, id: &str, delta: &str| {
            send(
                json!({"method":"item/commandExecution/outputDelta","params":{"threadId":THREAD,"turnId":turn,
                "itemId":id,"delta":delta}}),
            );
        };
        for (n, dir) in [(1, cwd.join("module β")), (2, cwd.clone())] {
            item(
                "item/started",
                json!({"type":"commandExecution","id":format!("PRIVATE-{n}"),
                "cwd":dir,"command":format!("test {n}"),"status":"inProgress","commandActions":[],
                "environment":{"DO_NOT_SHARE":"PRIVATE-OVERLAY"}}),
            );
        }
        output("different", "PRIVATE-2", "WRONG TURN");
        output(TURN, "PRIVATE-2", "two");
        output(TURN, "PRIVATE-1", "one");
        for (n, dir, duration) in [
            (2, cwd.clone(), json!(0)),
            (1, cwd.join("module β"), json!(27)),
            (3, cwd.parent().unwrap().join("PRIVATE-outside"), json!(-1)),
            (4, cwd.join("..").join("PRIVATE-outside"), json!("15")),
            (5, cwd.join("PRIVATE-alias"), json!(null)),
        ] {
            item(
                "item/completed",
                json!({"type":"commandExecution","id":format!("PRIVATE-{n}"),
                "cwd":dir,"command":format!("test {n}"),"status":"completed","commandActions":[],
                "durationMs":duration, "exitCode":0,"aggregatedOutput":format!("end {n}")}),
            );
        }
        send(
            json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}}),
        );
        return;
    }
    if scenario.starts_with("failure-") {
        let start = rpc("turn/start", json!({"turn":{"id":TURN}}));
        assert_eq!(start["threadId"], THREAD);
        let (status, info) = match scenario {
            "failure-login" => ("failed", json!("unauthorized")),
            "failure-model" => ("failed", json!("modelNotFound")),
            "failure-budget" => ("failed", json!("usageLimitExceeded")),
            "failure-stream" => (
                "failed",
                json!({"responseStreamDisconnected":{"httpStatusCode":null}}),
            ),
            "failure-inconsistent" => ("completed", json!("unauthorized")),
            _ => ("failed", json!("PRIVATE-FIXTURE")),
        };
        send(
            json!({"method":"turn/completed","params":{"threadId":THREAD,
            "turn":{"id":TURN,"status":status,"items":[],"error":{"message":"PRIVATE-FIXTURE: do not display",
            "additionalDetails":"PRIVATE-FIXTURE", "codexErrorInfo":info}}}}),
        );
        return;
    }
    if !matches!(
        scenario,
        "positive" | "resume" | "oversize" | "stop" | "hook" | "foreign-tool" | "unknown-tool"
    ) {
        return;
    }
    let start = rpc("turn/start", json!({"turn":{"id":TURN}}));
    assert_eq!(start["threadId"], THREAD);
    assert_eq!(start["approvalPolicy"], "never");
    assert_eq!(
        start["sandboxPolicy"],
        json!({"type":"workspaceWrite","networkAccess":false,
        "excludeSlashTmp":true,"excludeTmpdirEnvVar":true,"writableRoots":[cwd]})
    );
    assert_eq!(start["input"][0]["text"], "Check the project");
    let unsupported = match scenario {
        "hook" => Some("hookPrompt"),
        "foreign-tool" => Some("mcpToolCall"),
        "unknown-tool" => Some("unknownToolCall"),
        _ => None,
    };
    if let Some(kind) = unsupported {
        send(
            json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,"item":{"id":"unexpected","type":kind,"fragments":[]}}}),
        );
        send(
            json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}}),
        );
        return;
    }
    if scenario == "stop" {
        let interrupt = next();
        assert_eq!(interrupt["method"], "turn/interrupt");
        assert_eq!(
            interrupt["params"],
            json!({"threadId":THREAD,"turnId":TURN})
        );
        send(
            json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"interrupted"}}}),
        );
        return;
    }
    for method in [
        "item/commandExecution/requestApproval",
        "item/fileChange/requestApproval",
    ] {
        send(
            json!({"method":method,"id":method,"params":{"threadId":THREAD,"turnId":TURN,
            "itemId":"c","command":"example","cwd":cwd,"availableDecisions":["accept"]}}),
        );
        assert_eq!(next(), json!({"id":method,"result":{"decision":"decline"}}));
    }
    let emit = |method: &str, item: Value| {
        send(json!({"method":method,"params":{
        "threadId":THREAD,"turnId":TURN,"item":item}}))
    };
    emit(
        "item/started",
        json!({"id":"c","type":"commandExecution","command":"validate sample"}),
    );
    send(
        json!({"method":"item/commandExecution/outputDelta","params":{"threadId":THREAD,"turnId":TURN,"itemId":"c","delta":"checking…"}}),
    );
    emit(
        "item/completed",
        json!({"id":"c","type":"commandExecution","command":"validate sample",
         "aggregatedOutput":"value missing","status":"failed","exitCode":1}),
    );
    emit(
        "item/completed",
        json!({"id":"f","type":"fileChange","status":"completed",
        "changes":[{"path":"sample.toml","kind":{"type":"update"},"diff":"+value = 2"}]}),
    );
    // The child reports display labels only; no files are read or changed.
    emit(
        "item/started",
        json!({"id":"PRIVATE-change","type":"fileChange","status":"inProgress",
        "changes":[
            {"path":cwd.join("old β.txt"),"kind":{"type":"update","move_path":cwd.join("new β.txt")}},
            {"path":cwd.parent().unwrap().join("PRIVATE-neighbor"),"kind":{"type":"delete"}},
            {"path":"../PRIVATE-up","kind":{"type":"add"}},
            {"path":"safe-name","kind":{"type":"update","move_path":"../PRIVATE-move"}},
            {"path":"PRIVATE\nsecond","kind":{"type":"update"}},
            {"path":"safe.toml","kind":{"type":"add"}}
        ]}),
    );
    for (turn, diff) in [
        (TURN, "obsolete"),
        ("other", "foreign"),
        (TURN, "+value = 2"),
    ] {
        send(
            json!({"method":"turn/diff/updated","params":{"threadId":THREAD,"turnId":turn,"diff":diff}}),
        );
    }
    if scenario == "oversize" {
        send(
            json!({"method":"turn/diff/updated","params":{"threadId":THREAD,"turnId":TURN,"diff":"λ".repeat(40_000)}}),
        );
    }
    emit(
        "item/completed",
        json!({"id":"c2","type":"commandExecution",
        "command":"validate sample","aggregatedOutput":"ok","status":"completed","exitCode":0}),
    );
    send(
        json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}}),
    );
}

async fn scenario(runtime: &NativeRuntime, root: &Path, name: &str) {
    let cwd = root.join(name);
    fs::create_dir(&cwd).unwrap();
    let cwd = cwd.canonicalize().unwrap();
    if name == "interleaved" {
        fs::create_dir(cwd.join("module β")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(cwd.join("module β"), cwd.join("PRIVATE-alias")).unwrap();
    }
    let home = if name == "profile-root" {
        cwd.clone()
    } else {
        root.join("login-home")
    };
    env::set_var("CODEX_HOME", home);
    let turn = NativeTurn {
        cwd,
        provider: Provider::Codex,
        model: Some("fixture".into()),
        effort: None,
        prompt: "Check the project".into(),
        writable: true,
        no_tools: false,
        resume: (name == "resume").then(|| THREAD.into()),
    };
    let (tx, rx) = mpsc::channel(4);
    let mut events = vec![];
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        runtime.run(turn, rx, |e| {
            if name == "stop" && matches!(e, NativeEvent::Started(_)) {
                tx.try_send(NativeControl::Interrupt).unwrap();
            }
            assert!(
                !matches!(e, NativeEvent::Approval { .. }),
                "workspace requests never approve escalation"
            );
            events.push(e);
            Ok(())
        }),
    )
    .await
    .unwrap();
    if name == "dense" {
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(events.last(), Some(&NativeEvent::Completed));
        let mut received = String::new();
        for event in &events {
            if let NativeEvent::Tool(text) = event {
                if let Some(chunk) = text.strip_prefix("Output\n#1 · ") {
                    if received.is_empty() {
                        assert_eq!(chunk, "0: 字\n");
                    }
                    received.push_str(chunk);
                } else if text.starts_with("Policy\nDenied") {
                    received.push_str("[denied]");
                }
            }
        }
        let mut expected = String::new();
        for i in 0..256 {
            if i == 128 {
                expected.push_str("[denied]");
            }
            expected.push_str(&format!("{i}: 字\n"));
        }
        assert_eq!(received, expected);
        return;
    }
    if name == "interleaved" {
        #[cfg(unix)]
        fs::remove_file(root.join(name).join("PRIVATE-alias")).unwrap();
        fs::remove_dir(root.join(name).join("module β")).unwrap();
        assert!(result.is_ok(), "{result:?}");
        let tools: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                NativeEvent::Tool(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(events.last(), Some(&NativeEvent::Completed));
        assert!(tools.iter().all(|t| !t.contains("PRIVATE-")
            && !t.contains("WRONG TURN")
            && !t.contains(root.to_str().unwrap())));
        assert_eq!(
            &tools[1..],
            [
                "Command\n#1 · test 1\ncwd: module β",
                "Command\n#2 · test 2\ncwd: .",
                "Output\n#2 · two",
                "Output\n#1 · one",
                "Result\n#2 · completed · exit 0 · 0 ms\ncwd: .\nend 2",
                "Result\n#1 · completed · exit 0 · 27 ms\ncwd: module β\nend 1",
                "Result\n#3 · completed · exit 0 · duration unknown\ncwd: unknown\nend 3",
                "Result\n#4 · completed · exit 0 · duration unknown\ncwd: unknown\nend 4",
                "Result\n#5 · completed · exit 0 · duration unknown\ncwd: unknown\nend 5",
            ]
        );
        return;
    }
    if let Some(check) = prerequisite(name) {
        let error = result.unwrap_err();
        assert!(
            events.is_empty(),
            "must reject {name} before session or send"
        );
        assert!(
            error.contains("No turn was sent")
                && error.contains(check)
                && !error.contains("PRIVATE-FIXTURE")
                && !error.contains("unrequested")
                && !error.contains("127.0.0.1")
                && !error.contains("Dreaming codex"),
            "{name}: {error}"
        );
        return;
    }
    if matches!(name, "host-sandbox" | "mixed-reply") {
        let error = result.unwrap_err();
        assert!(events.is_empty(), "never send when thread setup fails");
        assert!(!error.contains("PRIVATE-FIXTURE") && !error.contains("AGENTS.md"));
        if name == "host-sandbox" {
            assert!(
                error.contains("local sandbox")
                    && error.contains("No turn")
                    && !error.contains("login"),
                "{error}"
            );
        }
        return;
    }
    if name.starts_with("failure-") {
        let error = result.unwrap_err();
        assert!(!error.contains("PRIVATE-FIXTURE"));
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, NativeEvent::Sent))
                .count(),
            1
        );
        assert!(!events.contains(&NativeEvent::Completed));
        let expected = match name {
            "failure-login" => "authentication",
            "failure-model" => "model",
            "failure-budget" => "usage limit",
            "failure-stream" => "connection",
            "failure-inconsistent" => "inconsistent",
            _ => "failed",
        };
        assert!(error.contains(expected), "{name}: {error}");
        return;
    }
    if matches!(name, "hook" | "foreign-tool" | "unknown-tool") {
        assert!(result.unwrap_err().contains("Unexpected"));
        assert!(events.contains(&NativeEvent::Sent) && !events.contains(&NativeEvent::Completed));
        return;
    }
    if !matches!(name, "positive" | "resume" | "oversize" | "stop") {
        let error = result.unwrap_err();
        assert!(
            error.contains("Codex") && !error.contains("disconnected"),
            "{name}: {error}"
        );
        assert!(
            events.is_empty(),
            "must reject {name} before session or send"
        );
        return;
    }
    assert!(result.is_ok(), "{name}: {result:?} {events:?}");
    if name == "stop" {
        assert_eq!(events.last(), Some(&NativeEvent::Interrupted));
        return;
    }
    assert_eq!(events.last(), Some(&NativeEvent::Completed));
    let lines = events
        .iter()
        .filter_map(|e| {
            if let NativeEvent::Tool(s) = e {
                Some(s.as_str())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert!(
        !lines.iter().any(|text| text.contains("PRIVATE-")),
        "unsafe Files metadata entered transcript"
    );
    for text in [
        "Files\ninProgress\nold β.txt → new β.txt\n[unknown file]\n[unknown file]\n[unknown file]\n[unknown file]\nsafe.toml",
        "Command\n#1 · validate sample\ncwd: unknown",
        "Output\n#1 · checking…",
        "Result\n#1 · failed · exit 1 · duration unknown\ncwd: unknown\nvalue missing",
        "Files\ncompleted\nsample.toml",
        "Result\n#2 · completed · exit 0 · duration unknown\ncwd: unknown\nok",
    ] {
        assert!(lines.contains(&text), "missing {text}");
    }
    assert!(lines.iter().any(|s| s.starts_with("Policy\n")));
    let diffs = lines
        .iter()
        .filter(|s| s.starts_with("Diff\n"))
        .collect::<Vec<_>>();
    assert_eq!(diffs.len(), 1);
    if name == "oversize" {
        assert!(diffs[0].ends_with("[truncated]") && diffs[0].len() < 33_000);
    } else {
        assert_eq!(*diffs[0], "Diff\n+value = 2");
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("app-server") {
        return provider();
    }
    let root = env::temp_dir().join(format!("Dreaming codex 字 {}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("login-home")).unwrap();
    env::set_var("DREAMING_CODEX_BIN", env::current_exe().unwrap());
    let runtime = NativeRuntime::from_env();
    for name in [
        "interleaved",
        "dense",
        "positive",
        "resume",
        "oversize",
        "stop",
        "hooks",
        "overlay",
        "login",
        "wrong-home",
        "profile-root",
        "model-drift",
        "foreign-tool",
        "unknown-tool",
        "hook",
        "plugins",
        "signed-out",
        "proxy",
        "config-root",
        "shared-temp",
        "config-network",
        "configured-mcp",
        "apps",
        "notify",
        "missing-shell",
        "no-config",
        "mcp",
        "bad-root",
        "runtime-root",
        "tmp",
        "network",
        "approval",
        "wrong-model-provider",
        "host-sandbox",
        "mixed-reply",
        "failure-login",
        "failure-model",
        "failure-budget",
        "failure-stream",
        "failure-inconsistent",
        "failure-redaction",
    ] {
        scenario(&runtime, &root, name).await;
        fs::remove_dir(root.join(name)).unwrap();
        println!("PASS workspace_loopback/{name}");
    }
    #[cfg(unix)]
    {
        let link = root.join("replaced");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let (_tx, rx) = mpsc::channel(4);
        let error = runtime
            .run(
                NativeTurn {
                    cwd: link.clone(),
                    provider: Provider::Codex,
                    model: Some("fixture".into()),
                    effort: None,
                    prompt: "Check the project".into(),
                    writable: true,
                    no_tools: false,
                    resume: None,
                },
                rx,
                |_| panic!("changed project must be rejected before spawn"),
            )
            .await
            .unwrap_err();
        assert!(error.contains("project path changed"));
        fs::remove_file(link).unwrap();
        println!("PASS workspace_loopback/replaced-project");
    }
    fs::remove_dir(root.join("login-home")).unwrap();
    fs::remove_dir(root).unwrap();
}
