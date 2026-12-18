//! Black-box test of the exact private Embedded request path. No socket,
//! Git, provider execution, WebView2 or project file scan is required.
#![cfg(feature = "desktop")]

use axum::{
    body::{to_bytes, Body},
    http::{header, Request, Response, StatusCode},
};
use dreaming_server::{
    application,
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use dreaming_ui_contract::Workspace;
use serde_json::{json, Value};
use std::{fs, path::Path};
use tempfile::tempdir;
use tower::ServiceExt;

const KNOWLEDGE: &str = "/api/v1/project-knowledge";
const MARKER: &str = "x-dreaming-view";
const HOST: &str = "127.0.0.1:39123";
const BROWSER_ORIGIN: &str = "http://127.0.0.1:39123";
const ALPHA: &str = "Review corpus-needle in alpha-objective.";
const BETA: &str = "Review corpus-needle in beta-objective.";
const FILE_ONLY: &str = "corpus-needle file-only-decoy";
// Inventory is explicitly single-flight per process. Test independent cases
// sequentially so a legitimate 429 does not race the contract assertions.
static SINGLE_FLIGHT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn seeded(dir: &Path, objective: Option<&str>) -> (Service, Workspace) {
    let root = dir.join("selected project");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("README.md"), FILE_ONLY).unwrap();
    let mut service = Service::open(&dir.join("private"), &root).unwrap();
    let mut view = service.view().unwrap();
    if let Some(objective) = objective {
        view = service
            .command(
                serde_json::from_value(json!({
                    "action": "start",
                    "requestId": "fixture-planning",
                    "projectId": view.project_id,
                    "expectedRevision": view.revision,
                    "payload": {
                        "objective": objective,
                        "profileId": "local-planning",
                        "profileVersion": 1
                    }
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(view.missions.len(), 1);
    }
    (service, view)
}

fn embedded(service: Service) -> Embedded {
    Embedded::new(service, [b"synthetic UI"; 5]).unwrap()
}

fn selector(view: &Workspace, query: Option<&str>) -> Value {
    let mut payload = json!({"projectId": view.project_id, "expectedRevision": view.revision});
    if let Some(query) = query {
        payload["query"] = json!(query);
    }
    payload
}

fn post(path: &str, body: impl Into<Vec<u8>>) -> Request<Vec<u8>> {
    Request::post(format!("dreaming://localhost{path}"))
        .header(MARKER, "workspace")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.into())
        .unwrap()
}

fn native_get(path: &str) -> Request<Vec<u8>> {
    Request::get(format!("dreaming://localhost{path}"))
        .header(MARKER, "workspace")
        .body(Vec::new())
        .unwrap()
}

fn denied(response: Response<Vec<u8>>, code: StatusCode) {
    assert_eq!(response.status(), code);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let text = std::str::from_utf8(response.body()).unwrap();
    for forbidden in [ALPHA, BETA, FILE_ONLY, "sourceId", "missionId"] {
        assert!(
            !text.contains(forbidden),
            "refusal disclosed source content"
        );
    }
}

fn accepted(response: Response<Vec<u8>>) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    let text = std::str::from_utf8(response.body()).unwrap();
    assert!(!text.contains(FILE_ONLY));
    serde_json::from_slice(response.body()).unwrap()
}

async fn query(host: &Embedded, view: &Workspace, term: Option<&str>) -> Value {
    let reply = host
        .handle(WINDOW, post(KNOWLEDGE, selector(view, term).to_string()))
        .await;
    let text = std::str::from_utf8(reply.body()).unwrap();
    assert!(!text.contains("projectPath") && !text.contains("providerSession"));
    accepted(reply)
}

#[tokio::test]
async fn scoped_inventory_literal_results_and_empty_project_are_read_only() {
    let _guard = SINGLE_FLIGHT.lock().await;
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let empty = tempdir().unwrap();
    let (sa, va) = seeded(a.path(), Some(ALPHA));
    let (sb, vb) = seeded(b.path(), Some(BETA));
    let (se, ve) = seeded(empty.path(), None);
    assert_ne!(va.project_id, vb.project_id);
    assert_eq!(va.revision, vb.revision);
    let (ha, hb, he) = (embedded(sa), embedded(sb), embedded(se));

    for (host, view, own) in [(&ha, &va, ALPHA), (&hb, &vb, BETA)] {
        let inventory = query(host, view, None).await;
        assert_eq!(inventory["projectId"], view.project_id);
        assert_eq!(inventory["revision"], view.revision);
        assert_eq!(inventory["mode"], "inventory");
        assert_eq!(inventory["result"]["total"], 1);
        let rows = inventory["result"]["items"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["kind"], "missionObjective");
        assert_eq!(row["missionId"], view.missions[0].id);
        assert!(row["taskId"].is_null());
        assert_eq!(row["displayLine"], own);
        assert_eq!(row["lineCount"], 1);

        let search = query(host, view, Some("corpus-needle")).await;
        assert_eq!(search["mode"], "search");
        assert_eq!(search["projectId"], view.project_id);
        assert_eq!(search["revision"], view.revision);
        let results = search["result"]["matches"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        let result = &results[0];
        assert_eq!(result["sourceId"], row["sourceId"]);
        assert_eq!(result["kind"], row["kind"]);
        assert_eq!(result["missionId"], row["missionId"]);
        assert_eq!(result["line"], 1);
        assert_eq!(result["excerpt"], own);
        assert_eq!(search["result"]["hasMore"], false);

        let miss = query(host, view, Some("file-only-decoy")).await;
        assert_eq!(miss["result"]["matches"], json!([]));
        let workspace = accepted(host.handle(WINDOW, native_get("/api/v1/workspace")).await);
        assert_eq!(workspace["revision"], view.revision);
        let chat = accepted(host.handle(WINDOW, native_get("/api/v1/chat")).await);
        assert_eq!(chat["workspaceWriteAvailable"], false);
        assert!(chat.get("workspaceStatusScope").is_none());
        assert_eq!(chat["threads"], json!([]));
    }
    let empty_result = query(&he, &ve, None).await;
    assert_eq!(empty_result["revision"], 0);
    assert_eq!(empty_result["result"]["total"], 0);
    assert_eq!(empty_result["result"]["items"], json!([]));
    let empty_search = query(&he, &ve, Some("corpus-needle")).await;
    assert_eq!(empty_search["result"]["matches"], json!([]));

    denied(
        hb.handle(WINDOW, post(KNOWLEDGE, selector(&va, None).to_string()))
            .await,
        StatusCode::CONFLICT,
    );
    let mut stale = selector(&vb, None);
    stale["expectedRevision"] = json!(vb.revision - 1);
    denied(
        hb.handle(WINDOW, post(KNOWLEDGE, stale.to_string())).await,
        StatusCode::CONFLICT,
    );
    assert_eq!(query(&hb, &vb, None).await["result"]["total"], 1);
}

#[tokio::test]
async fn private_protocol_checks_apply_before_inventory_body_handling() {
    let _guard = SINGLE_FLIGHT.lock().await;
    let dir = tempdir().unwrap();
    let (service, view) = seeded(dir.path(), Some(ALPHA));
    let host = embedded(service);
    let body = selector(&view, None).to_string();
    let request = || post(KNOWLEDGE, body.clone());

    denied(
        host.handle("wrong-window", request()).await,
        StatusCode::FORBIDDEN,
    );
    denied(
        host.handle(WINDOW, native_get(KNOWLEDGE)).await,
        StatusCode::FORBIDDEN,
    );
    for (key, value) in [
        (header::ORIGIN, "https://foreign.invalid"),
        (header::COOKIE, "dreaming_session=not-the-host"),
        (header::AUTHORIZATION, "Bearer supplied-by-client"),
        (header::CONTENT_TYPE, "text/plain"),
        (
            header::HeaderName::from_static("sec-fetch-site"),
            "cross-site",
        ),
    ] {
        let mut req = request();
        req.headers_mut().insert(key, value.parse().unwrap());
        denied(host.handle(WINDOW, req).await, StatusCode::FORBIDDEN);
    }
    let mut no_marker = request();
    no_marker.headers_mut().remove(MARKER);
    denied(host.handle(WINDOW, no_marker).await, StatusCode::FORBIDDEN);
    let url_query = post(&format!("{KNOWLEDGE}?project=elsewhere"), body);
    denied(host.handle(WINDOW, url_query).await, StatusCode::FORBIDDEN);

    let mut with_path = selector(&view, None);
    with_path["path"] = json!("README.md");
    let mut with_null = selector(&view, None);
    with_null["query"] = Value::Null;
    let duplicate = format!(
        r#"{{"projectId":{id},"projectId":{id},"expectedRevision":{revision}}}"#,
        id = json!(view.project_id),
        revision = view.revision
    );
    for invalid in [
        with_path.to_string(),
        with_null.to_string(),
        json!([view.project_id, view.revision, "corpus-needle"]).to_string(),
        duplicate,
    ] {
        denied(
            host.handle(WINDOW, post(KNOWLEDGE, invalid)).await,
            StatusCode::BAD_REQUEST,
        );
    }
    assert_eq!(query(&host, &view, None).await["result"]["total"], 1);
}

#[cfg(unix)]
#[tokio::test]
async fn active_native_host_refuses_same_path_directory_replacement_and_symlink() {
    let _guard = SINGLE_FLIGHT.lock().await;
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let (service, view) = seeded(dir.path(), Some(ALPHA));
    let project = Path::new(&view.project_path);
    let backup = dir.path().join("previous-selection");
    let outside = dir.path().join("different-directory");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("README.md"), FILE_ONLY).unwrap();
    let host = embedded(service);
    let request = || post(KNOWLEDGE, selector(&view, None).to_string());
    assert_eq!(query(&host, &view, None).await["result"]["total"], 1);

    fs::rename(project, &backup).unwrap();
    fs::create_dir(project).unwrap();
    denied(host.handle(WINDOW, request()).await, StatusCode::CONFLICT);
    fs::remove_dir(project).unwrap();
    symlink(&outside, project).unwrap();
    denied(host.handle(WINDOW, request()).await, StatusCode::CONFLICT);
    assert_eq!(
        fs::read_to_string(outside.join("README.md")).unwrap(),
        FILE_ONLY
    );
}

#[tokio::test]
async fn authenticated_browser_router_does_not_serve_native_inventory() {
    let dir = tempdir().unwrap();
    let (service, view) = seeded(dir.path(), Some(ALPHA));
    let assets = dir.path().join("assets");
    fs::create_dir(&assets).unwrap();
    for name in [
        "index.html",
        "boot.js",
        "app.css",
        "dreaming_web.js",
        "dreaming_web_bg.wasm",
    ] {
        fs::write(assets.join(name), "local fixture").unwrap();
    }
    let (router, code) = application(service, &assets, 39123).unwrap();
    let paired = router
        .clone()
        .oneshot(
            Request::post("/api/v1/pair")
                .header(header::HOST, HOST)
                .header(header::ORIGIN, BROWSER_ORIGIN)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"token": code}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(paired.status(), StatusCode::OK);
    let cookie = paired.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let normal = selector(&view, None);
    let page = page_selector(&view, 32);
    for payload in [normal, page] {
        let response = router
            .clone()
            .oneshot(
                Request::post(KNOWLEDGE)
                    .header(header::HOST, HOST)
                    .header(header::ORIGIN, BROWSER_ORIGIN)
                    .header(header::COOKIE, cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        ));
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        assert!(!std::str::from_utf8(&body).unwrap().contains(ALPHA));
    }
}

#[tokio::test]
async fn oversized_saved_inventory_refuses_without_retiring_workspace() {
    use dreaming_slp::{sha256, Mission};
    use dreaming_store::{Snapshot, Store};

    let _guard = SINGLE_FLIGHT.lock().await;
    let dir = tempdir().unwrap();
    let (service, initial) = seeded(dir.path(), Some(ALPHA));
    drop(service);
    let data = dir.path().join("private");
    let root = Path::new(&initial.project_path);

    // Seed ordinary domain rows at one time through this trusted fixture.
    // Production reads still use Embedded's exact request path. No writable
    // inventory endpoint or general fixture API is installed by this test.
    let mut store = Store::open(&data, &initial.project_id, "local-owner").unwrap();
    store
        .mutate(
            "local-owner",
            "fixture-over-row-cap",
            &json!({}),
            |snapshot: &mut Snapshot<Value>, _| {
                let missions = snapshot.state["missions"].as_array_mut().unwrap();
                assert_eq!(missions.len(), 1);
                for n in 0..128 {
                    let id = sha256(format!("bounded-inventory-fixture-{n}").as_bytes());
                    let mission = Mission::new(
                        id,
                        "Review overflow-row-provenance.".into(),
                        "fixture-lead".into(),
                        1,
                    )
                    .unwrap();
                    missions.push(serde_json::to_value(mission).unwrap());
                }
                Ok(())
            },
        )
        .unwrap();
    drop(store);

    let service = Service::open(&data, root).unwrap();
    let current = service.view().unwrap();
    assert_eq!(current.missions.len(), 129);
    let host = embedded(service);
    for term in [None, Some("overflow-row-provenance")] {
        let req = post(KNOWLEDGE, selector(&current, term).to_string());
        let response = host.handle(WINDOW, req).await;
        assert!(!std::str::from_utf8(response.body())
            .unwrap()
            .contains("overflow-row-provenance"));
        denied(response, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let workspace = accepted(host.handle(WINDOW, native_get("/api/v1/workspace")).await);
    assert_eq!(workspace["revision"], current.revision);
    assert_eq!(workspace["missions"].as_array().unwrap().len(), 129);
}

fn paged_fixture(dir: &Path, tail: &str) -> (Service, Workspace) {
    use dreaming_slp::Mission;
    use dreaming_store::{Snapshot, Store};

    let (service, initial) = seeded(dir, Some(ALPHA));
    drop(service);
    let data = dir.join("private");
    let mut store = Store::open(&data, &initial.project_id, "local-owner").unwrap();
    store
        .mutate(
            "local-owner",
            "fixture-33-objectives",
            &json!({}),
            |snapshot: &mut Snapshot<Value>, _| {
                let mission = |n| {
                    let objective = if n == 33 {
                        tail.to_owned()
                    } else {
                        format!("Review ordinary project objective {n:02}.")
                    };
                    // The production inventory sorts by mission ID. Numeric
                    // hex suffixes put the tail fixture after all 32 ordinary
                    // rows without depending on hash ordering or SQLite.
                    Mission::new(
                        format!("sha256:{n:064x}"),
                        objective,
                        "fixture-lead".into(),
                        1,
                    )
                    .unwrap()
                };
                snapshot.state["missions"] =
                    serde_json::to_value((1..=33).rev().map(mission).collect::<Vec<_>>()).unwrap();
                Ok(())
            },
        )
        .unwrap();
    drop(store);
    let service = Service::open(&data, Path::new(&initial.project_path)).unwrap();
    let view = service.view().unwrap();
    assert_eq!(view.missions.len(), 33);
    (service, view)
}

fn page_selector(view: &Workspace, offset: u64) -> Value {
    let mut input = selector(view, None);
    input["offset"] = json!(offset);
    input
}

#[tokio::test]
async fn native_inventory_pages_are_exact_scoped_and_do_not_truncate_search() {
    const A_TAIL: &str = "Review unique-tail-alpha in this project.";
    const B_TAIL: &str = "Review unique-tail-beta in this project.";
    let _guard = SINGLE_FLIGHT.lock().await;
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let empty = tempdir().unwrap();
    let (se, ve) = seeded(empty.path(), None);
    let he = embedded(se);
    let (sa, va) = paged_fixture(a.path(), A_TAIL);
    let (sb, vb) = paged_fixture(b.path(), B_TAIL);
    let (ha, hb) = (embedded(sa), embedded(sb));
    assert_eq!(va.revision, vb.revision);
    assert_ne!(va.project_id, vb.project_id);

    // Compare exact user-visible durable state, not just its revision counter,
    // across paging/search and a rejected foreign selector.
    async fn readback(host: &Embedded) -> [Value; 2] {
        [
            accepted(host.handle(WINDOW, native_get("/api/v1/workspace")).await),
            accepted(host.handle(WINDOW, native_get("/api/v1/chat")).await),
        ]
    }
    let (before_a, before_b) = (readback(&ha).await, readback(&hb).await);

    let first = query(&ha, &va, None).await;
    let first_items = first["result"]["items"].as_array().unwrap();
    assert_eq!(first["result"]["total"], 33);
    assert_eq!(first_items.len(), 32);
    for (i, row) in first_items.iter().enumerate() {
        assert_eq!(row["missionId"], format!("sha256:{:064x}", i + 1));
        assert_eq!(
            row["displayLine"],
            format!("Review ordinary project objective {:02}.", i + 1)
        );
    }
    assert!(!first.to_string().contains("unique-tail"));

    // A search still scans the authorized corpus, not just the last listed
    // page. It can identify the only match before anybody visits that page.
    let found = query(&ha, &va, Some("unique-tail-alpha")).await;
    let matches = found["result"]["matches"].as_array().unwrap();
    assert_eq!(found["mode"], "search");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["excerpt"], A_TAIL);
    assert_eq!(matches[0]["line"], 1);
    assert_eq!(found["result"]["hasMore"], false);

    let next_body = page_selector(&va, 32);
    let next = accepted(
        ha.handle(WINDOW, post(KNOWLEDGE, next_body.to_string()))
            .await,
    );
    let next_items = next["result"]["items"].as_array().unwrap();
    assert_eq!(next["mode"], "inventory");
    assert_eq!(next["projectId"], va.project_id);
    assert_eq!(next["revision"], va.revision);
    assert_eq!(next["result"]["offset"], 32);
    assert_eq!(next["result"]["total"], 33);
    assert_eq!(next_items.len(), 1);
    assert_eq!(next_items[0]["displayLine"], A_TAIL);
    assert_eq!(next_items[0]["missionId"], format!("sha256:{:064x}", 33));
    assert_eq!(next_items[0]["sourceId"], matches[0]["sourceId"]);
    assert!(first_items
        .iter()
        .all(|row| row["sourceId"] != next_items[0]["sourceId"]));

    let previous = accepted(
        ha.handle(WINDOW, post(KNOWLEDGE, page_selector(&va, 0).to_string()))
            .await,
    );
    assert_eq!(previous, first);
    assert_eq!(previous["result"]["offset"], 0);

    denied(
        hb.handle(WINDOW, post(KNOWLEDGE, next_body.to_string()))
            .await,
        StatusCode::CONFLICT,
    );
    let own = accepted(
        hb.handle(WINDOW, post(KNOWLEDGE, page_selector(&vb, 32).to_string()))
            .await,
    );
    assert_eq!(own["result"]["items"][0]["displayLine"], B_TAIL);
    // Both fixtures intentionally have the same mission IDs. The source
    // fingerprint still stays project-scoped.
    assert_eq!(
        own["result"]["items"][0]["missionId"],
        next_items[0]["missionId"]
    );
    assert_ne!(
        own["result"]["items"][0]["sourceId"],
        next_items[0]["sourceId"]
    );

    // Even the correct selector on the other project cannot search a tail it
    // did not save. Both native windows have equal revisions in this fixture.
    for (host, view, foreign) in [
        (&ha, &va, "unique-tail-beta"),
        (&hb, &vb, "unique-tail-alpha"),
    ] {
        let miss = query(host, view, Some(foreign)).await;
        assert_eq!(miss["mode"], "search");
        assert_eq!(miss["result"]["matches"], json!([]));
        assert_eq!(miss["result"]["hasMore"], false);
    }

    for offset in [64, 128, 160] {
        let response = ha
            .handle(
                WINDOW,
                post(KNOWLEDGE, page_selector(&va, offset).to_string()),
            )
            .await;
        assert!(!std::str::from_utf8(response.body())
            .unwrap()
            .contains("unique-tail"));
        denied(response, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for malformed in [json!(1), json!(null), json!(-32), json!(32.5), json!("32")] {
        let mut input = selector(&va, None);
        input["offset"] = malformed;
        denied(
            ha.handle(WINDOW, post(KNOWLEDGE, input.to_string())).await,
            StatusCode::BAD_REQUEST,
        );
    }
    for offset in [0, 32] {
        let mut input = page_selector(&va, offset);
        input["query"] = json!("unique-tail-alpha");
        denied(
            ha.handle(WINDOW, post(KNOWLEDGE, input.to_string())).await,
            StatusCode::BAD_REQUEST,
        );
    }

    let empty_start = query(&he, &ve, None).await;
    let empty_zero = accepted(
        he.handle(WINDOW, post(KNOWLEDGE, page_selector(&ve, 0).to_string()))
            .await,
    );
    assert_eq!(empty_start, empty_zero);
    assert_eq!(
        empty_zero["result"],
        json!({"items": [], "total": 0, "offset": 0})
    );
    denied(
        he.handle(WINDOW, post(KNOWLEDGE, page_selector(&ve, 32).to_string()))
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
    );

    assert_eq!(readback(&ha).await, before_a);
    assert_eq!(readback(&hb).await, before_b);

    // Advance the same project's durable revision through its existing
    // local-planning command, not by feeding a fictional revision to the UI.
    let current = accepted(
        ha.handle(
            WINDOW,
            post(
                "/api/v1/commands",
                json!({
                    "action": "start",
                    "requestId": "advance-paged-workspace",
                    "projectId": va.project_id,
                    "expectedRevision": va.revision,
                    "payload": {
                        "objective": "Advance the active project revision.",
                        "profileId": "local-planning",
                        "profileVersion": 1
                    }
                })
                .to_string(),
            ),
        )
        .await,
    );
    assert_eq!(current["revision"], va.revision + 1);
    denied(
        ha.handle(WINDOW, post(KNOWLEDGE, next_body.to_string()))
            .await,
        StatusCode::CONFLICT,
    );
    denied(
        ha.handle(WINDOW, post(KNOWLEDGE, page_selector(&va, 0).to_string()))
            .await,
        StatusCode::CONFLICT,
    );
    let current: Workspace = serde_json::from_value(current).unwrap();
    let fresh = accepted(
        ha.handle(
            WINDOW,
            post(KNOWLEDGE, page_selector(&current, 32).to_string()),
        )
        .await,
    );
    assert_eq!(fresh["revision"], va.revision + 1);
    assert_eq!(fresh["result"]["offset"], 32);
    assert_eq!(fresh["result"]["total"], 34);
    assert_eq!(fresh["result"]["items"].as_array().unwrap().len(), 2);
}
