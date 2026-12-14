use super::*;
use axum::{http::HeaderMap, response::Response};

const BOOT: &str = "/boot.js";
const BRIDGE: &str = "/dreaming_web.js";
const WASM: &str = "/dreaming_web_bg.wasm";

async fn probe(
    app: &Router,
    method: &str,
    path: &str,
    fields: &[(&str, &str)],
    data: Option<Value>,
) -> Response {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/json");
    for &(key, value) in fields {
        req = req.header(key, value);
    }
    let res = app
        .clone()
        .oneshot(
            req.body(Body::from(data.map(|d| d.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .unwrap();
    let h = res.headers();
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert_eq!(h["cross-origin-resource-policy"], "same-origin");
    assert!(h["content-security-policy"]
        .to_str()
        .unwrap()
        .contains("frame-ancestors 'none'"));
    res
}

fn uncached(h: &HeaderMap) {
    assert_eq!(h[header::CACHE_CONTROL], "no-store");
    assert!(!h.contains_key(header::ETAG));
}

#[tokio::test]
async fn only_generated_scripts_and_wasm_revalidate_and_head_never_returns_bytes() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let tag = format!("\"{}\"", dreaming_slp::sha256(b"fixture"));
    for path in [BOOT, BRIDGE, WASM] {
        for method in ["GET", "HEAD"] {
            for cookie in ["", cookie.as_str()] {
                for conditional in [false, true] {
                    let mut headers = vec![("cookie", cookie)];
                    if conditional {
                        headers.push(("if-none-match", &tag));
                    }
                    let res = probe(&app, method, path, &headers, None).await;
                    assert_eq!(res.status(), if conditional { 304 } else { 200 });
                    let h = res.headers();
                    assert_eq!(h[header::CACHE_CONTROL], "private, no-cache");
                    assert_eq!(h[header::ETAG], tag);
                    assert!(!h.contains_key(header::SET_COOKIE));
                    if let Some(len) = h.get(header::CONTENT_LENGTH) {
                        assert_eq!(len, "7");
                    }
                    let body = to_bytes(res.into_body(), 16).await.unwrap();
                    if conditional || method == "HEAD" {
                        assert!(body.is_empty());
                    } else {
                        assert_eq!(&body[..], b"fixture");
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn revalidation_respects_etag_lists_weak_and_strong_comparisons() {
    let (_dir, app, _token) = fixture();
    let tag = format!("\"{}\"", dreaming_slp::sha256(b"fixture"));
    let weak = format!("W/{tag}");
    for field in [
        "*".to_string(),
        weak.clone(),
        format!("\"other,tag\",\t {weak} , \"end\""),
        format!(" , {tag},,"),
    ] {
        let r = probe(&app, "GET", BOOT, &[("if-none-match", &field)], None).await;
        assert_eq!(r.status(), 304);
    }
    assert_eq!(
        probe(
            &app,
            "HEAD",
            BOOT,
            &[("if-none-match", "\"other\""), ("if-none-match", &tag)],
            None
        )
        .await
        .status(),
        304
    );
    for miss in [
        "\"wrong\"".to_string(),
        format!("{tag},junk"),
        format!("*,{tag}"),
        format!("w/{tag}"),
        format!("{tag}suffix"),
        format!("bad,{tag}"),
        format!("{tag},\"unfinished"),
    ] {
        let r = probe(&app, "GET", BOOT, &[("if-none-match", &miss)], None).await;
        assert_eq!(r.status(), 200);
        assert_eq!(&to_bytes(r.into_body(), 16).await.unwrap()[..], b"fixture");
    }
    let r = probe(
        &app,
        "GET",
        BOOT,
        &[("if-match", &weak), ("if-none-match", &tag)],
        None,
    )
    .await;
    assert_eq!(r.status(), 412);
    uncached(r.headers());
    assert_eq!(
        probe(
            &app,
            "GET",
            BOOT,
            &[("if-match", &tag), ("if-none-match", "*")],
            None
        )
        .await
        .status(),
        304
    );
}

#[tokio::test]
async fn same_port_reload_rehashes_changed_bytes_not_an_old_cookie_or_mtime() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let old = probe(&app, "GET", WASM, &[], None).await.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    std::fs::write(dir.path().join("dreaming_web_bg.wasm"), b"changed").unwrap();
    let conditional = [("if-none-match", old.as_str()), ("cookie", &cookie[..])];
    assert_eq!(
        probe(&app, "GET", WASM, &conditional, None).await.status(),
        304
    );
    drop(app);
    let (restarted, _) = application(
        Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap(),
        dir.path(),
        39123,
    )
    .unwrap();
    let r = probe(&restarted, "GET", WASM, &conditional, None).await;
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.headers()[header::ETAG],
        format!("\"{}\"", dreaming_slp::sha256(b"changed"))
    );
    assert_eq!(&to_bytes(r.into_body(), 16).await.unwrap()[..], b"changed");
    assert_eq!(
        probe(&restarted, "GET", BRIDGE, &conditional, None)
            .await
            .status(),
        304
    );
    let rejected = probe(&restarted, "GET", WS, &conditional, None).await;
    assert_eq!(rejected.status(), 401);
    uncached(rejected.headers());
}

#[tokio::test]
async fn conditions_never_shortcut_guards_errors_pairing_or_owner_endpoints() {
    let (_dir, app, token) = fixture();
    let conditional = [("if-none-match", "*"), ("origin", ORIGIN)];
    for (method, path, status) in [
        ("GET", "/", 200),
        ("HEAD", "/index.html", 200),
        ("GET", "/brand.png", 200),
        ("GET", "/app.css", 200),
        ("GET", "/missing.js", 404),
        ("GET", "/boot.js/", 404),
        ("GET", "/%62oot.js", 404),
        ("POST", BOOT, 405),
        ("GET", "/boot.js?x", 403),
        ("GET", WS, 401),
        ("GET", "/api/v1/events", 401),
        ("POST", CMD, 401),
    ] {
        let r = probe(&app, method, path, &conditional, None).await;
        assert_eq!(r.status(), status, "{method} {path}");
        uncached(r.headers());
    }
    for key in ["origin", "host"] {
        let r = probe(
            &app,
            "GET",
            BOOT,
            &[("if-none-match", "*"), (key, "invalid")],
            None,
        )
        .await;
        assert_eq!(r.status(), 403);
        uncached(r.headers());
    }
    let paired = probe(
        &app,
        "POST",
        PAIR,
        &conditional,
        Some(json!({"token":token})),
    )
    .await;
    assert_eq!(paired.status(), 200);
    uncached(paired.headers());
    let cookie = paired.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let headers = [conditional[0], conditional[1], ("cookie", cookie)];
    let get = probe(&app, "GET", WS, &headers, None).await;
    assert_eq!(get.status(), 200);
    uncached(get.headers());
    let view: Value =
        serde_json::from_slice(&to_bytes(get.into_body(), 1_000_000).await.unwrap()).unwrap();
    let action = probe(&app, "POST", CMD, &headers, Some(start(&view["projectId"]))).await;
    assert_eq!(action.status(), 200);
    uncached(action.headers());
    let event = probe(&app, "GET", "/api/v1/events", &headers, None).await;
    assert_eq!(event.status(), 200);
    uncached(event.headers());
    let detail=probe(&app,"POST","/api/v1/profile-detail",&headers,Some(json!({"id":"local-planning","projectId":view["projectId"],"expectedRevision":1,"profileVersion":1}))).await;
    assert_eq!(detail.status(), 200);
    uncached(detail.headers());
}
