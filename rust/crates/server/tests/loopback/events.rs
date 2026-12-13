use super::*;
use axum::{body::BodyDataStream, response::Response};
use futures_util::StreamExt;
use tokio::time::{timeout, Duration};

const EVENTS: &str = "/api/v1/events";
async fn open(app: &Router, cookie: &str, path: &str, headers: &[(&str, &str)]) -> Response {
    let mut req = Request::builder()
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::COOKIE, cookie)
        .header(header::ACCEPT, "text/event-stream");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    app.clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn follow(app: &Router, cookie: &str) -> BodyDataStream {
    // A client cursor is not authority, even if it claims a future revision.
    let response = open(
        app,
        cookie,
        EVENTS,
        &[
            ("sec-fetch-site", "same-origin"),
            ("last-event-id", "999999"),
        ],
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    response.into_body().into_data_stream()
}

async fn expect_revision(body: &mut BodyDataStream, expected: u64) {
    let bytes = timeout(Duration::from_secs(2), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        &bytes[..],
        format!("id: {expected}\ndata: {expected}\n\n").as_bytes()
    );
}
async fn quiet(body: &mut BodyDataStream) {
    assert!(timeout(Duration::from_millis(35), body.next())
        .await
        .is_err());
}

#[tokio::test]
async fn scoped_feed_requires_a_live_cookie_and_positive_same_origin_evidence() {
    let (_temp, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let (_other, other, other_token) = fixture();
    let foreign_cookie = pair(&other, &other_token).await;
    let good = &[("origin", ORIGIN)];
    for denied in ["", foreign_cookie.as_str(), &format!("{cookie}; {cookie}")] {
        assert_eq!(open(&app, denied, EVENTS, good).await.status(), 401);
    }
    for extra in [
        &[][..],
        &[("origin", "http://127.0.0.1:1111")],
        &[("origin", ORIGIN), ("sec-fetch-site", "same-site")],
        &[("origin", ORIGIN), ("origin", ORIGIN)],
        &[
            ("sec-fetch-site", "same-origin"),
            ("sec-fetch-site", "same-origin"),
        ],
    ] {
        assert_eq!(open(&app, &cookie, EVENTS, extra).await.status(), 403);
    }
    assert_eq!(
        open(&app, &cookie, "/api/v1/events?token=no", good)
            .await
            .status(),
        403
    );
    assert_eq!(open(&app, &cookie, EVENTS, good).await.status(), 200);
    let mut other_feed = follow(&other, &foreign_cookie).await;
    expect_revision(&mut other_feed, 0).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    assert_eq!(post(&app, &cookie, start(&ws["projectId"])).await.0, 200);
    quiet(&mut other_feed).await;
}

#[tokio::test]
async fn hints_follow_durable_commits_not_retries_or_conflicts_and_survive_reconnect() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let mut feed = follow(&app, &cookie).await;
    expect_revision(&mut feed, 0).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let id = &ws["projectId"];
    let cmd = start(id);
    let first = post(&app, &cookie, cmd.clone()).await;
    assert_eq!(first.0, 200);
    expect_revision(&mut feed, 1).await;
    assert_eq!(post(&app, &cookie, cmd.clone()).await.0, 200);
    let mut stale = cmd.clone();
    stale["requestId"] = json!("stale");
    assert_eq!(post(&app, &cookie, stale).await.0, 409);
    let mut invalid = cmd;
    invalid["expectedRevision"] = json!(1);
    invalid["requestId"] = json!("unknown");
    invalid["action"] = json!("not.an.owner.action");
    assert_eq!(post(&app, &cookie, invalid).await.0, 422);
    quiet(&mut feed).await;
    drop(feed);
    drop(app);
    let restored = Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap();
    let (fresh, token) = application(restored, dir.path(), 39123).unwrap();
    assert_eq!(
        open(&fresh, &cookie, EVENTS, &[("origin", ORIGIN)])
            .await
            .status(),
        401
    );
    let renewed = pair(&fresh, &token).await;
    let mut follow = follow(&fresh, &renewed).await;
    expect_revision(&mut follow, 1).await;
}

#[tokio::test]
async fn stalled_clients_coalesce_without_holding_the_store_or_preventing_stop() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let mut slow = follow(&app, &cookie).await;
    expect_revision(&mut slow, 0).await;
    let mut quick = follow(&app, &cookie).await;
    expect_revision(&mut quick, 0).await;
    let waiting = follow(&app, &cookie).await;
    let _other = follow(&app, &cookie).await;
    assert_eq!(
        open(&app, &cookie, EVENTS, &[("origin", ORIGIN)])
            .await
            .status(),
        429
    );
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let id = &ws["projectId"];
    let first = post(&app, &cookie, start(id)).await;
    assert_eq!(first.0, 200);
    expect_revision(&mut quick, 1).await;
    let mission = &first.2["missions"][0];
    let stop = json!({"action":"stop","requestId":"stop","projectId":id,"missionId":mission["id"],"expectedRevision":mission["revision"],"generation":mission["generation"],"payload":{}});
    assert_eq!(post(&app, &cookie, stop).await.0, 200);
    expect_revision(&mut quick, 2).await;
    expect_revision(&mut slow, 2).await;
    quiet(&mut slow).await;
    drop(waiting);
    let mut reconnected = follow(&app, &cookie).await;
    expect_revision(&mut reconnected, 2).await;
}
