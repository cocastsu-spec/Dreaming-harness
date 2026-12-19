//! Disposable, observation-only client. Calls the pinned Axum router with
//! Tower oneshot. No listening socket, HTTP server process, or provider turn.
use axum::{
    body::{to_bytes, Body},
    http::{header, HeaderMap, Request},
    Router,
};
use dreaming_server::{application, service::Service};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{env, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use tower::ServiceExt;

struct Reply {
    status: u16,
    headers: HeaderMap,
    raw: Vec<u8>,
}

async fn call(app: &Router, path: &str, body: Option<Value>, cookie: Option<&str>) -> Reply {
    const HOST: &str = "127.0.0.1:39337";
    let mut req = Request::builder().uri(path).header(header::HOST, HOST);
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    let body = match body {
        None => Body::empty(),
        Some(v) => {
            req = req.method("POST")
                .header(header::ORIGIN, "http://127.0.0.1:39337")
                .header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let (parts, body) = res.into_parts();
    Reply {
        status: parts.status.as_u16(),
        headers: parts.headers,
        raw: to_bytes(body, 1024 * 1024).await.unwrap().to_vec(),
    }
}

fn contains(buf: &[u8], needle: &[u8]) -> bool {
    assert!(!needle.is_empty());
    buf.windows(needle.len()).any(|w| w == needle)
}

fn scrub_checked(r: &Reply, needles: &[&str]) {
    assert!(r.headers.get(header::SET_COOKIE).is_none(), "unexpected cookie issuance");
    for marker in needles {
        let m = marker.as_bytes();
        assert!(!contains(&r.raw, m), "marker in raw response body");
        for (k, v) in r.headers.iter() {
            assert!(!contains(k.as_str().as_bytes(), m), "marker in header name");
            assert!(!contains(v.as_bytes(), m), "marker in header value");
        }
    }
}

// Reopen only the test TempDir database, read-only. There is no admitted chat
// initially; no singleton row means no stored thread, receipt, or selection.
fn no_persisted_chat(database: &Path) {
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let n: u32 = db.query_row("SELECT COUNT(*) FROM chat", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "denial populated the private test chat table");
}

fn parse(r: Reply) -> Value {
    assert_eq!(r.status, 200);
    serde_json::from_slice(&r.raw).unwrap()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    for name in ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"] {
        fs::write(root.path().join(name), b"offline test asset").unwrap();
    }
    let bin = root.path().join("sentinel");
    let witness = root.path().join("sentinel.count");
    fs::write(&bin, b"#!/bin/sh\nprintf '1\\n' >> \"$0.count\"\nexit 0\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    // Calibrate directly before the router exists; no request data is passed.
    assert!(Command::new(&bin).env_clear().status().unwrap().success());
    env::set_var("DREAMING_CODEX_BIN", &bin);
    let state = root.path().join("state");
    let svc = Service::open(&state, &project).unwrap();
    let (app, code) = application(svc, root.path(), 39337).unwrap();
    let paired = call(&app, "/api/v1/pair", Some(json!({"token":code})), None).await;
    assert_eq!(paired.status, 200);
    let cookie = paired.headers[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap();
    let cookie_value = cookie.strip_prefix("dreaming_session=").unwrap();
    assert!(cookie_value.len() >= 16);
    let chat = "/api/v1/chat";
    let send = "/api/v1/chat/send";
    let baseline = parse(call(&app, chat, None, Some(cookie)).await);
    assert!(baseline["threads"].as_array().is_some_and(Vec::is_empty));
    assert_eq!(baseline["workspaceWriteAvailable"], false);
    assert!(baseline["providers"].as_array().unwrap().iter().any(|p|
        p["provider"] == "codex" && p["available"] == true));
    let db = state.join("dreaming.sqlite3");
    no_persisted_chat(&db);
    let prompt = env::var("QA_PROMPT_MARKER").unwrap();
    let req_id = env::var("QA_ID_MARKER").unwrap();
    let project_marker = env::var("QA_PROJECT_MARKER").unwrap();
    let needles = [prompt.as_str(), req_id.as_str(), project_marker.as_str(), cookie_value, code.as_str()];
    let mut count = 0;
    for phase in ["first", "replay"] {
        for (id, expected, kind) in [("project_foreign",409,0), ("project_absent",422,1), ("write_denied",422,2)] {
            // Replay each rejected request identically, including its own ID.
            let mut payload = json!({"projectId":baseline["projectId"],"provider":"codex",
                "requestId":format!("{req_id}-{kind}"),"prompt":prompt});
            match kind {
                0 => payload["projectId"] = json!(project_marker),
                1 => { payload.as_object_mut().unwrap().remove("projectId"); },
                _ => payload["mode"] = json!("workspace-write"),
            };
            let r = call(&app, send, Some(payload), Some(cookie)).await;
            assert_eq!(r.status, expected);
            if kind == 1 {
                assert!(contains(&r.raw, b"missing field"), "did not reach missing-field path");
            }
            if kind == 2 {
                assert!(contains(&r.raw, b"desktop workspace authorization"), "wrong 422 reason");
            }
            scrub_checked(&r, &needles);
            let view = parse(call(&app, chat, None, Some(cookie)).await);
            assert!(view == baseline, "full public chat readback changed");
            no_persisted_chat(&db);
            assert!(fs::read(&witness).unwrap() == b"1\n", "extra provider child start");
            count += 1;
            // Positive output allowlist: only compile-time case IDs and status.
            println!("id={id}_{phase} status={expected}");
        }
    }
    assert_eq!(count, 6);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(parse(call(&app, chat, None, Some(cookie)).await) == baseline);
    no_persisted_chat(&db);
    assert!(fs::read(&witness).unwrap() == b"1\n");
}
