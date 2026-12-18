//! Offline controlled provider boundary. This executable is the child CLI.
//! No real provider, Tauri window or Windows gesture is exercised here.
use axum::http::{header, Request};
use dreaming_providers::Provider;
use dreaming_server::{
    embedded::{owner_rules::OwnerDirectDraft, Embedded, ORIGIN, WINDOW},
    service::Service,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    time::Duration,
};

fn child() {
    let args: Vec<_> = env::args().skip(1).collect();
    assert!(args.windows(2).any(|s| s == ["--tools", ""]));
    assert!(args.windows(2).any(|s| s == ["--model", "controlled"]));
    assert!(!args
        .iter()
        .any(|s| s == "--resume" || s == "--system-prompt-file"));
    let mut frame = String::new();
    io::stdin().read_line(&mut frame).unwrap();
    let v: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(v["type"], "user");
    assert_eq!(v["message"]["role"], "user");
    assert_eq!(v["session_id"], "");
    let cwd = env::current_dir().unwrap();
    let root = cwd.parent().unwrap();
    assert_eq!(
        fs::read(root.join("owner-direct-test-marker")).unwrap(),
        b"synthetic fixture"
    );
    let path = root.join("fixture-witness");
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(f, "{}", v["message"]["content"]).unwrap();
    let sid = "0f67f352-d487-493e-aaa1-30f385de913a";
    println!(
        "{}",
        json!({"type":"system","subtype":"init","uuid":"fixture-start","session_id":sid,"model":"controlled","tools":[]})
    );
    println!(
        "{}",
        json!({"type":"result","subtype":"success","session_id":sid,"is_error":false,"result":"controlled reply"})
    );
}

fn open(root: &Path) -> Embedded {
    Embedded::new(
        Service::open(&root.join("state"), &root.join("project")).unwrap(),
        [b"static"; 5],
    )
    .unwrap()
}
async fn chat(app: &Embedded) -> Value {
    let r = app
        .handle(
            WINDOW,
            Request::get("dreaming://localhost/api/v1/chat")
                .header("x-dreaming-view", "workspace")
                .body(vec![])
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), 200);
    serde_json::from_slice(r.body()).unwrap()
}
async fn plain(app: &Embedded, d: &OwnerDirectDraft, status: u16) {
    let id = chat(app).await["projectId"].clone();
    let body = json!({"projectId":id,"requestId":d.request_id,"provider":d.provider,"model":d.model,"effort":d.effort,"prompt":d.prompt});
    let r = app
        .handle(
            WINDOW,
            Request::post("dreaming://localhost/api/v1/chat/send")
                .header(header::ORIGIN, ORIGIN)
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-dreaming-view", "workspace")
                .body(serde_json::to_vec(&body).unwrap())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), status);
}
async fn settle(app: &Embedded) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let v = chat(app).await;
            let t = &v["threads"][0];
            assert_ne!(t["status"], "failed", "{t}");
            if app.chat_idle() && t["status"] == "completed" {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await
    .unwrap()
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("--print") {
        return child();
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("owner-direct-test-marker"), b"synthetic fixture").unwrap();
    fs::create_dir(root.join("project")).unwrap();
    env::remove_var("DREAMING_CODEX_BIN");
    env::set_var("DREAMING_CLAUDE_BIN", env::current_exe().unwrap());
    let app = open(root);
    let d = OwnerDirectDraft {
        request_id: "owner-one".into(),
        prompt: "  draft nguyên vẹn\n".into(),
        provider: Provider::Claude,
        model: "controlled".into(),
        effort: None,
    };
    let prefix = "Nội dung riêng.\nDòng hai:\t";
    let body = format!("{}{}", prefix, "x".repeat(2048 - prefix.len()));
    assert!(app
        .save_owner_rule(&app.owner_rule().unwrap(), &(body.clone() + "x"))
        .is_err());
    assert!(app
        .save_owner_rule(&app.owner_rule().unwrap(), "CR\rLF")
        .is_err());
    app.save_owner_rule(&app.owner_rule().unwrap(), &body)
        .unwrap();
    let snap = app.owner_rule().unwrap();
    assert_eq!(snap.text.as_deref(), Some(body.as_str()));
    let p = app.prepare_owner_direct(&snap, d.clone()).unwrap();
    assert_eq!(p.rule_text(), body);
    let input = p.provider_input().to_owned();
    assert_eq!(input.matches(&body).count(), 1);
    assert!(app
        .owner_direct_receipt(&d, p.operation_id())
        .unwrap()
        .is_none());
    let (a, b) = tokio::join!(app.confirm_owner_direct(&p), app.confirm_owner_direct(&p));
    let admitted = a.unwrap();
    assert_eq!(b.unwrap(), admitted);
    let view = settle(&app).await;
    assert!(!view.to_string().contains(prefix.lines().next().unwrap()));
    assert!(view["threads"][0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["role"] == "user" && m["text"] == d.prompt));
    plain(&app, &d, 409).await;
    let mut plain_d = d.clone();
    plain_d.request_id = "ordinary".into();
    let stale = app.prepare_owner_direct(&snap, plain_d.clone()).unwrap();
    app.enable_owner_rule(&snap, false).unwrap();
    assert!(app.confirm_owner_direct(&stale).await.is_err());
    assert!(app
        .owner_direct_receipt(&plain_d, stale.operation_id())
        .unwrap()
        .is_none());
    app.forget_owner_rule(&app.owner_rule().unwrap()).unwrap();
    assert_eq!(app.confirm_owner_direct(&p).await.unwrap(), admitted);
    plain(&app, &plain_d, 200).await;
    settle(&app).await;
    let records: Vec<String> = fs::read_to_string(root.join("fixture-witness"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(records, vec![input, d.prompt.clone()]);
    drop(app);
    let restored = open(root);
    assert_eq!(
        restored.owner_direct_receipt(&d, p.operation_id()).unwrap(),
        Some(admitted)
    );
    assert!(restored.confirm_owner_direct(&p).await.is_err());
    let mut changed = d.clone();
    changed.model = "other".into();
    assert!(restored
        .owner_direct_receipt(&changed, p.operation_id())
        .is_err());
    println!("PASS: exact 2048-byte Vietnamese preview → chosen user input, concurrent admission, ordinary isolation, revoke/forget, same-store reopen, receipt/ineligible replay");
}
