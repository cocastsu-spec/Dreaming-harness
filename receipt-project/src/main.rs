//! Offline functional check of saved chat receipt scope on the private embedded bridge.
//! The sole initial child is an inert start counter, not a provider or model.
use axum::http::{header, Request, Response};
use dreaming_server::{embedded::{Embedded, ORIGIN, WINDOW}, service::Service};
use dreaming_store::Store;
use dreaming_web::{chat::Chat, Session};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{env, fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};

const CHAT: &str = "/api/v1/chat";
const WORKSPACE: &str = "/api/v1/workspace";
const SEND: &str = "/api/v1/chat/send";

fn open(state: &Path, project: &Path) -> Embedded {
    // Embedded needs five static assets at initialization; none are requested or served.
    Embedded::new(Service::open(state, project).unwrap(), [b"not served"; 5]).unwrap()
}

async fn call(host: &Embedded, path: &str, prior: Option<&str>, data: Option<&Value>) -> Response<Vec<u8>> {
    let mut r = Request::builder().uri(format!("dreaming://localhost{path}"))
        .header("x-dreaming-view", "workspace").header(header::ORIGIN, ORIGIN);
    if let Some(digest) = prior { r = r.header("x-dreaming-chat-prefix", digest); }
    let body = if let Some(data) = data {
        r = r.method("POST").header(header::CONTENT_TYPE, "application/json");
        serde_json::to_vec(data).unwrap()
    } else { Vec::new() };
    let reply = host.handle(WINDOW, r.body(body).unwrap()).await;
    assert!(reply.headers().get(header::SET_COOKIE).is_none());
    assert!(reply.headers().get(header::CACHE_CONTROL).unwrap() == "no-store");
    reply
}

fn ok(r: Response<Vec<u8>>) -> Value {
    assert_eq!(r.status(), 200);
    serde_json::from_slice(r.body()).unwrap()
}

fn excludes(r: &Response<Vec<u8>>, marks: &[&str]) {
    for s in marks {
        assert!(!s.is_empty());
        let clean = |b: &[u8]| !b.windows(s.len()).any(|w| w == s.as_bytes());
        assert!(clean(r.body()) && r.headers().iter().all(|(k,v)| clean(k.as_str().as_bytes()) && clean(v.as_bytes())),
            "foreign marker present");
    }
}

fn history(state: &Path) -> Vec<u8> {
    let db = Connection::open_with_flags(state.join("dreaming.sqlite3"), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.query_row("SELECT state FROM chat WHERE singleton=1", [], |r| r.get(0)).unwrap()
}

fn starts(counter: &Path) -> usize {
    let bytes = match fs::read(counter) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => panic!("unreadable witness"),
    };
    assert!(bytes.iter().all(|b| *b == b'x'));
    bytes.len()
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().filter(|s| !s.is_empty()).unwrap() }

fn validate_a(doc: &Value, id: &str, thread: &str, turn: &str, prompt: &str) {
    assert_eq!(doc["receipts"].as_object().unwrap().len(), 1);
    assert_eq!(doc["selections"].as_object().unwrap().len(), 1);
    let d = text(&doc["receipts"], id).strip_prefix("sha256:").unwrap();
    assert!(d.len() == 64 && d.bytes().all(|v| v.is_ascii_hexdigit()));
    assert!(doc["selections"][id] == thread);
    assert_eq!(doc["threads"].as_array().unwrap().len(), 1);
    let t = &doc["threads"][0];
    assert!(t["id"] == thread && t["turnId"] == turn && t["mode"] == "read-only");
    let u: Vec<_> = t["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "user").collect();
    assert!(u.len() == 1 && u[0]["text"] == prompt);
}

#[tokio::main(flavor="current_thread")]
async fn main() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ap = root.join("a-project");
    let bp = root.join("b-project");
    let ast = root.join("a-store");
    let bst = root.join("b-store");
    fs::create_dir(&ap).unwrap(); fs::create_dir(&bp).unwrap();
    let child = root.join("inert");
    let counter = root.join("inert.count");
    fs::write(&child, b"#!/bin/sh\nprintf x >> \"$0.count\"\nexit 0\n").unwrap();
    fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
    env::set_var("DREAMING_CODEX_BIN", &child);
    let id = env::var("QA_ID").unwrap();
    let prompt = env::var("QA_A").unwrap();
    let bpmsg = env::var("QA_B").unwrap();

    // Prepare a different nonempty transcript by the owner Store API in a new B database.
    // It is not a second admission and cannot serve as evidence of a completed provider turn.
    let bproj = Service::open(&bst, &bp).unwrap().view().unwrap().project_id;
    let b_thread = "b-fixture-thread";
    let b_turn = "b-fixture-turn";
    Store::open(&bst, &bproj, "local-owner").unwrap().chat_write(&json!({
        "receipts":{}, "selections":{}, "threads":[{
          "id":b_thread,"turnId":b_turn,"title":"B fixture","provider":"codex",
          "status":"completed","stopping":false,"messages":[{"role":"user","text":bpmsg}]
        }]
    })).unwrap();
    let b_before = history(&bst);

    let a = open(&ast, &ap);
    let aw = ok(call(&a, WORKSPACE, None, None).await);
    let a0 = ok(call(&a, CHAT, None, None).await);
    let a_proj = text(&a0, "projectId");
    assert!(a_proj != bproj && aw["projectId"] == a_proj && a0["workspaceWriteAvailable"] == false);
    assert!(a0["threads"].as_array().unwrap().is_empty());
    assert_eq!(starts(&counter), 0);
    let input = json!({"projectId":a_proj,"provider":"codex","mode":"read-only","requestId":id,"prompt":prompt});
    let accepted = ok(call(&a, SEND, None, Some(&input)).await);
    let thread = text(&accepted,"selectedThreadId");
    let turn = text(&accepted["threads"][0],"turnId");
    let a_before = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let bytes = history(&ast);
            let data: Value = serde_json::from_slice(&bytes).unwrap();
            validate_a(&data,&id,thread,turn,&prompt);
            if data["threads"][0]["status"] == "failed" && a.chat_idle() { break bytes; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("inert fixture did not settle");
    assert_eq!(starts(&counter), 1);
    let digest = serde_json::from_slice::<Value>(&a_before).unwrap()["receipts"][&id].as_str().unwrap().to_owned();
    let a_full = ok(call(&a, CHAT, Some("v1"), None).await);
    let a_hint = text(&a_full["messagePrefix"], "id");
    let a_short = ok(call(&a, CHAT, Some(a_hint), None).await);
    assert!(a_full["messagePrefix"]["reused"] == false && a_short["messagePrefix"]["reused"] == true);
    assert!(a_short["threads"][0]["messages"].as_array().unwrap().is_empty());
    assert!(a.can_rebind());
    drop(a);
    println!("id=a_saved admission=200 receipts=1 selections=1 user_turns=1 inert_starts=1 provider_result=none");

    let b = open(&bst, &bp);
    let marks = [a_proj, id.as_str(), thread, turn, prompt.as_str(), a_hint, &digest];
    let bwire = call(&b, WORKSPACE, None, None).await;
    excludes(&bwire, &marks);
    let bw = ok(bwire);
    let baseline = ok(call(&b, CHAT, None, None).await);
    assert!(baseline["projectId"] == bproj && bw["projectId"] == bproj && baseline["workspaceWriteAvailable"] == false);
    assert!(baseline.get("selectedThreadId").is_none());
    let r = call(&b, CHAT, Some(a_hint), None).await;
    excludes(&r,&marks);
    let bf = ok(r);
    let mut unprefixed = bf.clone();
    let hint = unprefixed.as_object_mut().unwrap().remove("messagePrefix").unwrap();
    assert!(hint["reused"] == false && hint["id"] != a_hint && unprefixed == baseline);
    assert_eq!(bf["threads"].as_array().unwrap().len(),1);
    assert!(bf["threads"][0]["id"] == b_thread && bf["threads"][0]["turnId"] == b_turn);
    assert!(bf["threads"][0]["messages"][0]["text"] == bpmsg);
    println!("id=b_readback status=200 reused_a_prefix=no full_b_transcript=yes foreign_markers=0");

    // Real Rust renderer-model methods in the linked dreaming-web crate, not a DOM or native window.
    let mut ui = Session::default();
    assert!(ui.receive(serde_json::from_value(bw).unwrap()));
    assert!(!ui.receive(serde_json::from_value(aw).unwrap()) && ui.start_stale);
    assert!(ui.data.as_ref().unwrap().project_id == bproj);
    let mut chat = Chat::default();
    chat.selected = Some(thread.to_owned());
    chat.snapshot = Some(serde_json::from_value(accepted.clone()).unwrap());
    assert!(chat.thread().is_some_and(|t| t.turn_id == turn));
    chat.snapshot = Some(serde_json::from_value(bf).unwrap());
    assert!(chat.thread().is_none());
    chat.selected = Some(b_thread.to_owned());
    assert!(chat.thread().is_some_and(|t| t.turn_id == b_turn));
    println!("id=b_view_model stale_a_workspace=refused stale_a_selection=unresolved b_selection=resolved");

    // Original A body under B must fail before receipt replay or new admission.
    let r = call(&b, SEND, None, Some(&input)).await;
    assert_eq!(r.status(),409); excludes(&r,&marks);
    // Distinct stale selected thread under a current B project, no new permission.
    let continuation = json!({"projectId":bproj,"threadId":thread,"provider":"codex","mode":"read-only",
                              "requestId":"b-old-selection-check","prompt":prompt});
    let r = call(&b, SEND, None, Some(&continuation)).await;
    assert_eq!(r.status(),409); excludes(&r,&marks);
    assert!(history(&ast) == a_before && history(&bst) == b_before && b.chat_idle());
    assert_eq!(starts(&counter),1);
    let b_after = ok(call(&b, CHAT, None, None).await);
    assert!(b_after == baseline);
    drop(b);
    println!("id=b_denials old_project=409 old_selection=409 a_chat_delta=0 b_chat_delta=0 inert_start_delta=0");

    let a2 = open(&ast, &ap);
    let replay = ok(call(&a2, SEND, None, Some(&input)).await);
    assert!(replay["projectId"] == a_proj && replay["selectedThreadId"] == thread);
    assert!(replay["threads"][0]["turnId"] == turn && replay["threads"][0]["status"] == "failed");
    tokio::time::sleep(Duration::from_millis(180)).await;
    assert!(history(&ast) == a_before && history(&bst) == b_before && a2.chat_idle());
    assert_eq!(starts(&counter),1);
    println!("id=return_a replay=200 same_receipt=yes same_selection=yes same_turn=yes a_chat_delta=0 b_chat_delta=0 inert_start_delta=0");
}
