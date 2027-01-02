//! Exercises only the one-use launcher code on a disposable in-process router.
//! No socket, browser, named-device grant, or external credentials are involved.

use axum::{
    body::{Body, Bytes},
    http::{header, HeaderValue, Request, StatusCode},
    Router,
};
use dreaming_server::{application, service::Service};
use futures_util::stream;
use serde_json::json;
use std::{convert::Infallible, fs, sync::Arc, time::Duration};
use tempfile::TempDir;
use tokio::{sync::Barrier, task::JoinSet, time::timeout};
use tower::ServiceExt;

const PORT: u16 = 39123;
const HOST: &str = "127.0.0.1:39123";
const ORIGIN: &str = "http://127.0.0.1:39123";

fn fixture() -> (TempDir, Router, String) {
    let dir = tempfile::tempdir().expect("create disposable fixture");
    let path = dir.path();
    let project = path.join("project");
    fs::create_dir(&project).expect("create fixture project");
    for asset in [
        "index.html",
        "app.css",
        "boot.js",
        "dreaming_web.js",
        "dreaming_web_bg.wasm",
    ] {
        fs::write(path.join(asset), b"fixture").expect("write fixture asset");
    }
    let service = Service::open(&path.join("data"), &project).expect("open fixture service");
    let (app, code) = application(service, path, PORT).expect("create fixture router");
    (dir, app, code)
}

fn pair(body: Body) -> Request<Body> {
    Request::post("/api/v1/pair")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("build fixture pairing request")
}

async fn workspace(app: &Router, cookie: Option<HeaderValue>) -> StatusCode {
    let mut req = Request::get("/api/v1/workspace").header(header::HOST, HOST);
    if let Some(cookie) = cookie {
        req = req.header(header::COOKIE, cookie);
    }
    app.clone()
        .oneshot(
            req.body(Body::empty())
                .expect("build fixture workspace request"),
        )
        .await
        .expect("dispatch fixture workspace request")
        .status()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_launcher_code_redemption_establishes_exactly_one_session() {
    let (_dir, app, code) = fixture();
    let payload = Bytes::from(json!({ "token": code }).to_string());

    timeout(Duration::from_secs(5), async {
        assert_eq!(workspace(&app, None).await, StatusCode::UNAUTHORIZED);

        // A participant reaches the barrier only when Axum polls its body.
        // Neither request can deserialize its code until both are in flight.
        let bodies_ready = Arc::new(Barrier::new(3));
        let mut contenders = JoinSet::new();
        for _ in 0..2 {
            let app = app.clone();
            let bodies_ready = Arc::clone(&bodies_ready);
            let payload = payload.clone();
            contenders.spawn(async move {
                let body = Body::from_stream(stream::once(async move {
                    bodies_ready.wait().await;
                    Ok::<_, Infallible>(payload)
                }));
                app.oneshot(pair(body))
                    .await
                    .expect("dispatch pairing request")
            });
        }
        bodies_ready.wait().await;

        let mut cookie = None;
        let mut denials = 0;
        while let Some(reply) = contenders.join_next().await {
            let reply = reply.expect("fixture contender task failed");
            let headers = reply.headers();
            assert!(
                headers
                    .get(header::CACHE_CONTROL)
                    .is_some_and(|value| value == "no-store"),
                "fixture pairing response must be no-store"
            );
            match reply.status() {
                StatusCode::OK => {
                    assert!(cookie.is_none(), "both fixture contenders succeeded");
                    assert_eq!(headers.get_all(header::SET_COOKIE).iter().count(), 1);
                    let value = headers[header::SET_COOKIE]
                        .to_str()
                        .expect("invalid fixture cookie format");
                    let mut parts = value.split(';').map(str::trim);
                    let session = parts.next().expect("missing fixture cookie");
                    assert!(session.starts_with("dreaming_session="));
                    let attributes: Vec<_> = parts.collect();
                    assert!(attributes.contains(&"Path=/api/v1"));
                    assert!(attributes.contains(&"HttpOnly"));
                    assert!(attributes.contains(&"SameSite=Strict"));
                    cookie = Some(HeaderValue::from_str(session).expect("invalid session header"));
                }
                StatusCode::FORBIDDEN => {
                    assert!(!headers.contains_key(header::SET_COOKIE));
                    denials += 1;
                }
                status => panic!("unexpected fixture response status: {status}"),
            }
        }
        assert_eq!(denials, 1);
        let cookie = cookie.expect("no fixture contender obtained a session");

        let replay = app
            .clone()
            .oneshot(pair(Body::from(payload)))
            .await
            .expect("dispatch fixture replay");
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);
        assert!(!replay.headers().contains_key(header::SET_COOKIE));
        assert_eq!(workspace(&app, None).await, StatusCode::UNAUTHORIZED);
        assert_eq!(workspace(&app, Some(cookie)).await, StatusCode::OK);
    })
    .await
    .expect("fixture requests did not finish before the deadline");
}
