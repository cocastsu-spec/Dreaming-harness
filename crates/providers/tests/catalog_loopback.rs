//! Scripted local stdio metadata only: no account, user prompt or provider traffic.
use dreaming_providers::process::NativeRuntime;
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

fn next() -> Value {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    serde_json::from_str(&s).unwrap()
}
fn reply(id: &Value, result: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{}", json!({"id":id,"result":result})).unwrap();
    out.flush().unwrap();
}
fn item(slug: &str) -> Value {
    json!({"model":slug,"id":"opaque-id","hidden":false,"displayName":"Example model",
        "description":"PRIVATE-FIXTURE","isDefault":true,
        "supportedReasoningEfforts":[{"reasoningEffort":"high"},{"reasoningEffort":"medium"},
            {"reasoningEffort":"high"},{"reasoningEffort":"unrecognized"}],"defaultReasoningEffort":"medium"})
}
#[path = "catalog_cases/empty_pages.rs"]
mod empty_pages;

fn fixture() {
    let cwd = env::current_dir().unwrap();
    assert!(cwd
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with(".catalog-"));
    let home = PathBuf::from(env::var_os("CODEX_HOME").unwrap());
    let case = home.file_name().unwrap().to_str().unwrap();
    let args = env::args().collect::<Vec<_>>();
    for arg in [
        r#"sandbox_mode="read-only""#,
        r#"approval_policy="never""#,
        "features.shell_tool=false",
        "features.unified_exec=false",
    ] {
        assert!(args.windows(2).any(|w| w == ["-c", arg]));
    }
    let init = next();
    assert_eq!(init["method"], "initialize");
    reply(
        &init["id"],
        json!({"userAgent":"dreaming/0.177.4","codexHome":home}),
    );
    assert_eq!(next()["method"], "initialized");
    let account = next();
    assert_eq!(account["method"], "account/read");
    assert_eq!(account["params"], json!({"refreshToken":false}));
    if case == "signed-out" {
        reply(
            &account["id"],
            json!({"account":null,"requiresOpenaiAuth":true}),
        );
        return;
    }
    reply(
        &account["id"],
        json!({"account":{"type":"chatgpt","email":"PRIVATE-FIXTURE"},"requiresOpenaiAuth":true}),
    );
    let cfg = next();
    assert_eq!(cfg["method"], "config/read");
    assert_eq!(cfg["params"]["cwd"], json!(cwd));
    let mut config = json!({"model_provider":"openai","allow_login_shell":false,
        "shell_environment_policy":{"inherit":"core","ignore_default_excludes":false,"experimental_use_profile":false},
        "web_search":"disabled","mcp_servers":{},"features":{"hooks":false,"apps":false,"multi_agent":false},
        "sandbox_workspace_write":{"exclude_slash_tmp":true,"exclude_tmpdir_env_var":true,"network_access":false,"writable_roots":[]}});
    if case == "custom-provider" {
        config["model_provider"] = json!("other");
    }
    reply(&cfg["id"], json!({"config":config}));
    if case == "custom-provider" {
        return;
    }
    let req = next();
    assert_eq!(req["method"], "model/list");
    assert_eq!(
        req["params"],
        json!({"cursor":null,"limit":32,"includeHidden":false,"modelProvider":"openai"})
    );
    let mut hidden = item("PRIVATE-FIXTURE");
    hidden["hidden"] = json!(true);
    // Hidden records are skipped, not considered on a visible catalog.
    hidden["defaultReasoningEffort"] = json!(false);
    if case == "empty" {
        reply(&req["id"], json!({"data":[hidden],"nextCursor":null}));
        return;
    }
    if empty_pages::serve(case, &req, &hidden, &home) {
        return;
    }
    if case == "malformed" {
        reply(
            &req["id"],
            json!({"data":[item("sample"),item("-not-a-model")]}),
        );
        return;
    }
    reply(
        &req["id"],
        json!({"data":[hidden,item("alpha")],"nextCursor":"opaque%3Acursor"}),
    );
    let follow = next();
    assert_eq!(follow["method"], "model/list");
    assert_eq!(follow["params"]["cursor"], "opaque%3Acursor");
    assert_ne!(req["id"], follow["id"]);
    let mut second = item("beta");
    match case {
        "ok" => second["supportedReasoningEfforts"] = json!([]),
        "future-default" => second["defaultReasoningEffort"] = json!("future"),
        "missing-default" => {
            second
                .as_object_mut()
                .unwrap()
                .remove("defaultReasoningEffort");
        }
        "null-default" => second["defaultReasoningEffort"] = Value::Null,
        "bad-default-type" => second["defaultReasoningEffort"] = json!({"effort":"medium"}),
        "bad-default-label" => second["defaultReasoningEffort"] = json!(" medium "),
        _ => {}
    }
    match case {
        "duplicate" => reply(&follow["id"], json!({"data":[item("alpha")]})),
        "repeated-cursor" => reply(
            &follow["id"],
            json!({"data":[second],"nextCursor":"opaque%3Acursor"}),
        ),
        "wrong-id" => reply(&req["id"], json!({"data":[second]})),
        "broken" => {}
        "ok" | "future-default" | "missing-default" | "null-default" | "bad-default-type"
        | "bad-default-label" => reply(&follow["id"], json!({"data":[second],"nextCursor":null})),
        _ => panic!("unexpected case"),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("app-server") {
        return fixture();
    }
    let root = env::temp_dir().join(format!("Dream catalog 字 {}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let project = root.join("project");
    let data = root.join("data");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&data).unwrap();
    env::set_var("DREAMING_CODEX_BIN", env::current_exe().unwrap());
    let runtime = NativeRuntime::from_env();
    assert!(runtime.same_codex_binding(&runtime.clone()));
    assert!(!runtime.same_codex_binding(&NativeRuntime::from_env()));
    for (case, status) in [
        ("ok", "available"),
        ("empty", "empty"),
        ("signed-out", "signed_out"),
        ("duplicate", "unavailable"),
        ("wrong-id", "unavailable"),
        ("repeated-cursor", "unavailable"),
        ("malformed", "unavailable"),
        ("broken", "unavailable"),
        ("custom-provider", "unavailable"),
        ("future-default", "available"),
        ("missing-default", "available"),
        ("null-default", "available"),
        ("bad-default-type", "unavailable"),
        ("bad-default-label", "unavailable"),
    ] {
        let home = root.join(case);
        fs::create_dir(&home).unwrap();
        env::set_var("CODEX_HOME", &home);
        let v = serde_json::to_value(runtime.local_codex_models(&project, &data).await).unwrap();
        assert_eq!(v["status"], status, "{case}");
        assert_eq!(v["source"], "codex-app-server");
        assert!(v["observedAtMs"].as_u64().unwrap() > 0);
        assert!(!v.to_string().contains("PRIVATE-FIXTURE"));
        assert!(!v.to_string().contains("opaque"));
        if status == "available" {
            let reasoning = if case == "ok" {
                json!([])
            } else {
                json!(["medium", "high"])
            };
            assert_eq!(
                v["models"],
                json!([
                    {"id":"alpha","displayName":"Example model","reasoning":["medium","high"],"defaultReasoning":"medium"},
                    {"id":"beta","displayName":"Example model","reasoning":reasoning,"defaultReasoning":null}
                ])
            );
        } else {
            assert_eq!(v["models"], json!([]));
        }
        assert!(fs::read_dir(&data).unwrap().next().is_none());
        assert!(fs::read_dir(&project).unwrap().next().is_none());
        fs::remove_dir(home).unwrap();
        println!("PASS catalog_loopback/{case}");
    }
    empty_pages::check(&runtime, &root, &project, &data).await;
    fs::remove_dir(data).unwrap();
    fs::remove_dir(project).unwrap();
    fs::remove_dir(root).unwrap();
}
