use super::*;

const CHAT: &str = "/api/v1/chat";

async fn read(app: &Router, key: &str, cookie: &str, origin: &str, expected: u16) -> Value {
    let req = Request::get(CHAT)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, cookie)
        .header("x-dreaming-chat-prefix", key)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status().as_u16(), expected);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!response.headers().contains_key(header::ETAG));
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if expected != 200 {
        assert!(value.get("messagePrefix").is_none());
        assert!(value.get("threads").is_none());
    }
    value
}

#[tokio::test]
async fn only_an_authenticated_matching_instance_can_compact_chat_history() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    drop(app);
    let data = dir.path().join("data");
    let project = dir.path().join("project");
    let mut db =
        dreaming_store::Store::open(&data, ws["projectId"].as_str().unwrap(), "local-owner")
            .unwrap();
    db.chat_write(&json!({"receipts":{},"threads":[{
        "id":"a","provider":"codex","turnId":"turn","title":"example","status":"completed",
        "messages":[{"role":"user","text":"hello"},{"role":"assistant","text":"answer 字"}],
        "stopping":false
    }]}))
    .unwrap();
    drop(db);
    let open = || application(Service::open(&data, &project).unwrap(), dir.path(), 39123).unwrap();
    let (app, token) = open();
    let cookie = pair(&app, &token).await;
    let legacy = request(&app, CHAT, None, &cookie, HOST, ORIGIN).await.2;
    assert_eq!(legacy["threads"][0]["messages"][1]["text"], "answer 字");
    assert!(legacy.get("messagePrefix").is_none());
    assert_eq!(read(&app, "bad", &cookie, ORIGIN, 200).await, legacy);
    let mut full = read(&app, "v1", &cookie, ORIGIN, 200).await;
    let key = full["messagePrefix"]["id"].as_str().unwrap().to_owned();
    assert_eq!(full["messagePrefix"]["reused"], false);
    full.as_object_mut().unwrap().remove("messagePrefix");
    assert_eq!(full, legacy);
    let mut delta = read(&app, &key, &cookie, ORIGIN, 200).await;
    assert_eq!(
        delta["messagePrefix"],
        json!({"id":key,"counts":[2],"reused":true})
    );
    assert_eq!(delta["threads"][0]["messages"], json!([]));
    delta.as_object_mut().unwrap().remove("messagePrefix");
    delta["threads"][0]["messages"] = legacy["threads"][0]["messages"].clone();
    assert_eq!(delta, legacy);
    let tail = format!("v2:0:{key}");
    read(&app, &tail, "", ORIGIN, 401).await;
    read(&app, &tail, &cookie, "https://other.invalid", 403).await;
    assert_eq!(post(&app, &cookie, start(&ws["projectId"])).await.0, 200);
    let after_hint = read(&app, &tail, &cookie, ORIGIN, 200).await;
    assert_eq!(after_hint["messagePrefix"]["reused"], false);
    assert_eq!(after_hint["threads"], legacy["threads"]);
    let revised = read(&app, &key, &cookie, ORIGIN, 200).await;
    assert_eq!(revised["messagePrefix"]["reused"], false);
    assert_eq!(revised["threads"], legacy["threads"]);
    let revised_key = revised["messagePrefix"]["id"].as_str().unwrap();
    assert_eq!(
        read(&app, revised_key, &cookie, ORIGIN, 200).await["messagePrefix"]["reused"],
        true
    );
    read(&app, &key, "", ORIGIN, 401).await;
    read(&app, &key, &cookie, "https://other.invalid", 403).await;
    drop(app);
    let (app, token) = open();
    read(&app, &key, &cookie, ORIGIN, 401).await;
    let new = pair(&app, &token).await;
    read(&app, &tail, &cookie, ORIGIN, 401).await;
    let replacement = read(&app, &tail, &new, ORIGIN, 200).await;
    assert_eq!(replacement["messagePrefix"]["reused"], false);
    let after = read(&app, &key, &new, ORIGIN, 200).await;
    assert_ne!(after["messagePrefix"]["id"], key);
    assert_eq!(after["messagePrefix"]["reused"], false);
    assert_eq!(after["threads"], legacy["threads"]);
}
