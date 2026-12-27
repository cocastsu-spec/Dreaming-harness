//! A single-origin browser and desktop host. Local, non-default, no tunnel.
mod assets;
#[cfg(feature = "desktop")]
mod changes;
#[allow(dead_code)]
mod context;
#[cfg(feature = "desktop")]
pub mod embedded;
mod events;
mod native;
mod orchestration;
pub mod service;
mod supervisor;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use dreaming_store::Error;
use dreaming_ui_contract::Command;
use serde::Deserialize;
use serde_json::json;
use service::{ProfileQuery, Service};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const SESSION_TTL: Duration = Duration::from_secs(28800);

#[derive(Clone)]
struct Host {
    native: native::Chat,
    #[cfg(feature = "desktop")]
    knowledge_root: Option<Arc<same_file::Handle>>,
    worktree_writer: Arc<Mutex<()>>,
    option_readers: Arc<tokio::sync::Semaphore>,
    revisions: tokio::sync::watch::Receiver<u64>,
    subscribers: Arc<tokio::sync::Semaphore>,
    service: Arc<Mutex<Service>>,
    pairing: Arc<Mutex<Pairing>>,
    assets: Arc<HashMap<&'static str, assets::Asset>>,
    authority: String,
    origin: String,
}

struct Pairing {
    code: Option<String>,
    session: Option<String>,
    issued: Instant,
}

fn key() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::Invalid)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn unique(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let mut found = headers.get_all(name).iter();
    let first = found.next()?.to_str().ok()?;
    if found.next().is_some() {
        return None;
    }
    Some(first)
}

impl Pairing {
    fn exchange(&mut self, value: &str) -> Option<String> {
        if self.issued.elapsed() >= Duration::from_secs(600)
            || !bool::from(self.code.as_ref()?.as_bytes().ct_eq(value.as_bytes()))
        {
            return None;
        }
        let session = key().ok()?;
        self.session = Some(session.clone());
        self.code = None;
        self.issued = Instant::now();
        Some(session)
    }
    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(key) = self.session.as_ref() else {
            return false;
        };
        let Some(cookies) = unique(headers, header::COOKIE) else {
            return false;
        };
        let mut found = cookies
            .split(';')
            .filter_map(|c| c.trim().strip_prefix("dreaming_session="));
        let Some(value) = found.next() else {
            return false;
        };
        found.next().is_none()
            && self.issued.elapsed() < SESSION_TTL
            && bool::from(key.as_bytes().ct_eq(value.as_bytes()))
    }
}

fn problem(code: StatusCode) -> Response {
    (
        code,
        Json(json!({"error":code.canonical_reason().unwrap_or("Request failed")})),
    )
        .into_response()
}

async fn guard(State(host): State<Host>, req: axum::extract::Request, next: Next) -> Response {
    let headers = req.headers();
    let post = req.method() == Method::POST;
    let path = req.uri().path();
    let revalidate = matches!(*req.method(), Method::GET | Method::HEAD) && assets::eligible(path);
    let mut response = if unique(headers, header::HOST) != Some(host.authority.as_str())
        || (post || headers.contains_key(header::ORIGIN))
            && unique(headers, header::ORIGIN) != Some(host.origin.as_str())
        || req.uri().authority().is_some()
        || req.uri().query().is_some()
    {
        problem(StatusCode::FORBIDDEN)
    } else if path.starts_with("/api/")
        && path != "/api/v1/pair"
        && !host.pairing.lock().is_ok_and(|p| p.authorized(headers))
    {
        problem(StatusCode::UNAUTHORIZED)
    } else {
        next.run(req).await
    };
    let policy = if revalidate
        && matches!(response.status(), StatusCode::OK | StatusCode::NOT_MODIFIED)
        && response.headers().contains_key(header::ETAG)
    {
        "private, no-cache"
    } else {
        "no-store"
    };
    for (k,v) in [
        ("cache-control", policy),
        ("x-content-type-options","nosniff"),
        ("referrer-policy","no-referrer"),
        ("cross-origin-resource-policy","same-origin"),
        ("content-security-policy","default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'self'"),
    ] {response.headers_mut().insert(k,HeaderValue::from_static(v));}
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    token: String,
}
async fn pair(State(host): State<Host>, Json(input): Json<Pair>) -> Response {
    let Some(key) = host
        .pairing
        .lock()
        .ok()
        .and_then(|mut p| p.exchange(&input.token))
    else {
        return problem(StatusCode::FORBIDDEN);
    };
    let cookie =
        format!("dreaming_session={key}; Path=/api/v1; HttpOnly; SameSite=Strict; Max-Age=28800");
    ([(header::SET_COOKIE, cookie)], Json(json!({"paired":true}))).into_response()
}

async fn asset(State(host): State<Host>, uri: Uri, method: Method, headers: HeaderMap) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return problem(StatusCode::METHOD_NOT_ALLOWED);
    }
    let path = match uri.path() {
        "/" => "/index.html",
        p => p,
    };
    match host.assets.get(path) {
        Some(file) => file.response(&headers),
        None => problem(StatusCode::NOT_FOUND),
    }
}

async fn read(State(host): State<Host>) -> Response {
    run(host, None, true).await
}
async fn write(State(host): State<Host>, Json(cmd): Json<Command>) -> Response {
    run(host, Some(cmd), true).await
}
async fn browser_read(State(host): State<Host>) -> Response {
    run(host, None, false).await
}
async fn browser_write(State(host): State<Host>, Json(cmd): Json<Command>) -> Response {
    run(host, Some(cmd), false).await
}
async fn profile(State(host): State<Host>, Json(query): Json<ProfileQuery>) -> Response {
    respond(host, move |service| service.profile(query)).await
}
async fn run(host: Host, command: Option<Command>, _private_transport: bool) -> Response {
    // Project selection can construct the router on a synchronous UI thread.
    // Only an authorized async request starts its project-local scheduler.
    if service::worker::attach(&host.service, native::observer(&host)).is_err() {
        return problem(StatusCode::SERVICE_UNAVAILABLE);
    }
    #[cfg(feature = "desktop")]
    let project_notes = _private_transport && host.origin == embedded::ORIGIN
        && host.knowledge_root.is_some()
        && host.native.project_notes_supported();
    #[cfg(feature = "desktop")]
    let agent_enrollment = _private_transport && host.origin == embedded::ORIGIN
        && host.knowledge_root.is_some() && host.native.agent_enrollment_supported();
    #[cfg(feature = "desktop")]
    let agent_memory = agent_enrollment && host.native.agent_memory_supported();
    // Presentation for the already registered confined read-only route.
    // Neither this marker nor a client-supplied value authorizes paging.
    #[cfg(feature = "desktop")]
    let mission_page = _private_transport && host.origin == embedded::ORIGIN;
    respond(host, move |service| {
        let view=match command {
            Some(cmd) => service.command(cmd),
            None => service.view(),
        }?;
        #[cfg(feature = "desktop")]
        let view={
            let mut view=view;
            view.project_notes_v1=project_notes;
            view.agent_enrollment_v1=agent_enrollment;
            view.agent_memory_v1=agent_memory;
            view.mission_page_v1=mission_page;
            view
        };
        Ok(view)
    }).await
}
async fn respond<T: serde::Serialize + Send + 'static>(
    host: Host,
    handler: impl FnOnce(&mut Service) -> Result<T, Error> + Send + 'static,
) -> Response {
    response(
        tokio::task::spawn_blocking(move || {
            let mut service = host.service.lock().map_err(|_| Error::Invalid)?;
            handler(&mut service)
        })
        .await,
    )
}
fn response<T: serde::Serialize>(
    result: Result<Result<T, Error>, tokio::task::JoinError>,
) -> Response {
    match result {
        Ok(Ok(view)) => Json(view).into_response(),
        Ok(Err(Error::Conflict)) => problem(StatusCode::CONFLICT),
        Ok(Err(Error::Rejected(_))) => problem(StatusCode::UNPROCESSABLE_ENTITY),
        _ => problem(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// The pairing code must go only to the local operator or parent pipe, never
/// to a URL, durable log, provider transcript or a child process argument.
pub fn application(service: Service, dist: &Path, port: u16) -> Result<(Router, String), Error> {
    let code = key()?;
    let authority = format!("127.0.0.1:{port}");
    let host = host(
        service,
        authority.clone(),
        format!("http://{authority}"),
        Some(code.clone()),
        |_, path| {
            let file = dist.join(&path[1..]);
            let meta = file.symlink_metadata()?;
            if !meta.is_file() || meta.len() == 0 || meta.len() > 32 * 1024 * 1024 {
                return Err(Error::Invalid);
            }
            Ok(Bytes::from(fs::read(file)?))
        },
    )?;
    Ok((router(host, true), code))
}

fn host(
    mut service: Service,
    authority: String,
    origin: String,
    code: Option<String>,
    load: impl Fn(usize, &'static str) -> Result<Bytes, Error>,
) -> Result<Host, Error> {
    let mut assets = HashMap::new();
    for (index, (path, mime)) in [
        ("/index.html", "text/html; charset=utf-8"),
        ("/boot.js", "text/javascript; charset=utf-8"),
        ("/app.css", "text/css; charset=utf-8"),
        ("/dreaming_web.js", "text/javascript; charset=utf-8"),
        ("/dreaming_web_bg.wasm", "application/wasm"),
    ]
    .into_iter()
    .enumerate()
    {
        let bytes = load(index, path)?;
        if bytes.is_empty() || bytes.len() > 32 * 1024 * 1024 {
            return Err(Error::Invalid);
        }
        assets.insert(path, assets::Asset::new(path, mime, bytes)?);
    }
    assets.insert(
        "/brand.png",
        assets::Asset::new(
            "/brand.png",
            "image/png",
            Bytes::from_static(include_bytes!(
                "../../../assets/dreaming-slp/icon-192x192.png"
            )),
        )?,
    );
    service.configure_cockpit()?;
    Ok(Host {
        native: native::Chat::new(&service)?,
        #[cfg(feature = "desktop")]
        knowledge_root: None,
        worktree_writer: Arc::new(Mutex::new(())),
        option_readers: Arc::new(tokio::sync::Semaphore::new(4)),
        revisions: service.subscribe(),
        subscribers: Arc::new(tokio::sync::Semaphore::new(events::MAX_STREAMS)),
        service: Arc::new(Mutex::new(service)),
        authority,
        origin,
        assets: Arc::new(assets),
        pairing: Arc::new(Mutex::new(Pairing {
            code,
            session: None,
            issued: Instant::now(),
        })),
    })
}

fn router(host: Host, browser: bool) -> Router {
    let mut app = Router::new();
    if browser {
        app = app
            .route("/api/v1/pair", post(pair))
            .route("/api/v1/events", get(events::events))
            .merge(service::router::routes())
            .merge(supervisor::routes());
    }
    #[cfg(feature = "desktop")]
    if !browser {
        app = app
            .route(service::page::ROUTE, post(service::page::read))
            .route("/api/v1/chat/changes", post(native::project_changes::read))
            .route(native::fork_draft::ROUTE, post(native::fork_draft::prepare))
            .route(
                native::project_knowledge::ROUTE,
                post(native::project_knowledge::read),
            )
            .route(native::project_notes::ROUTE,post(native::project_notes::operate))
            .route(native::agent_enrollment::ROUTE,post(native::agent_enrollment::operate))
            .route(native::agent_memory::ROUTE,post(native::agent_memory::operate));
    }
    let workspace_read=if browser {get(browser_read)} else {get(read)};
    let workspace_write=if browser {post(browser_write)} else {post(write)};
    app.merge(native::routes())
        .route("/api/v1/workspace", workspace_read)
        .route("/api/v1/commands", workspace_write)
        .route("/api/v1/profile-detail", post(profile))
        .route("/api/v1/profile-options", post(service::options::list))
        .route("/api/v1/worktrees", post(service::options::create))
        .route(
            "/api/v1/worktree-inventory",
            post(service::options::inventory),
        )
        .fallback(asset)
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(middleware::from_fn_with_state(host.clone(), guard))
        .with_state(host)
}

// Unwired B1 prerequisite. The caller supplies an already built Workspace;
// equality here is not proof of authentication, readback, or delivery.
#[allow(dead_code)]
mod publication_prep {
    use dreaming_ui_contract::Workspace;
    use std::collections::{BTreeMap, BTreeSet};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Role { Lead, Engineer }

    pub(super) struct Mission {
        pub(super) generation: u64,
        pub(super) revision: u64,
        lead: String,
        owners: BTreeMap<String, usize>,
    }

    impl Mission {
        pub(super) fn membership(&self, id: &str) -> Option<Role> {
            if !valid_id(id) { return None; }
            match (self.lead == id, self.owners.get(id)) {
                (true, None) => Some(Role::Lead),
                (false, Some(1)) => Some(Role::Engineer),
                _ => None,
            }
        }
    }

    pub(super) struct Publication {
        pub(super) project: String,
        pub(super) revision: u64,
        pub(super) missions: BTreeMap<String, Mission>,
    }

    pub(super) fn valid_id(s: &str) -> bool {
        // Reject blank/embedded-NUL identity without changing any valid bytes.
        s.len() <= 256 && !s.trim().is_empty() && !s.contains('\0')
    }

    fn copy_id(s: &str, bytes: &mut usize) -> Option<String> {
        if !valid_id(s) { return None; }
        *bytes = bytes.checked_add(s.len()).filter(|n| *n <= 65536)?;
        Some(s.to_owned())
    }

    pub(super) fn extract(w: &Workspace, project: &str, revision: u64) -> Option<Publication> {
        if !valid_id(project) || project != w.project_id || revision != w.revision
            || w.missions.len() > 64 { return None; }
        let mut bytes = 0usize;
        let mut entries = 0usize;
        let mut p = Publication { project: copy_id(project, &mut bytes)?, revision, missions: BTreeMap::new() };
        for m in &w.missions {
            // Count each Lead, each task (even unassigned), and each assignment.
            entries = entries.checked_add(1)?.checked_add(m.tasks.len()).filter(|n| *n <= 512)?;
            if m.generation == 0 || m.revision == 0 || !valid_id(&m.id)
                || p.missions.contains_key(&m.id) { return None; }
            let key = copy_id(&m.id, &mut bytes)?;
            let mut visible = Mission {
                generation: m.generation, revision: m.revision,
                lead: copy_id(&m.lead, &mut bytes)?, owners: BTreeMap::new(),
            };
            let mut tasks = BTreeSet::new();
            for t in &m.tasks {
                if !valid_id(&t.id) || !tasks.insert(t.id.as_str()) { return None; }
                if let Some(owner) = t.owner.as_deref() {
                    entries = entries.checked_add(1).filter(|n| *n <= 512)?;
                    if !valid_id(owner) { return None; }
                    if let Some(count) = visible.owners.get_mut(owner) {
                        *count = count.checked_add(1)?;
                    } else {
                        visible.owners.insert(copy_id(owner, &mut bytes)?, 1);
                    }
                }
            }
            p.missions.insert(key, visible);
        }
        Some(p)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use dreaming_ui_contract::{MissionRow, TaskRow};
        fn ws() -> Workspace {
            Workspace { project_id: "p".into(), revision: 9,
                missions: vec![MissionRow { id:"m".into(), generation: 4, revision: 2,
                    lead: "l".into(), tasks: vec![task("t", Some("e"))], ..Default::default() }],
                ..Default::default() }
        }
        fn task(id: &str, owner: Option<&str>) -> TaskRow {
            TaskRow { id:id.into(), owner:owner.map(str::to_owned), ..Default::default() }
        }
        #[test]
        fn publication_scope_and_ambiguous_membership() {
            let mut w = ws();
            assert!(extract(&w,"wrong",9).is_none() && extract(&w,"p",8).is_none());
            let p = extract(&w,"p",9).unwrap();
            assert_eq!(p.missions["m"].membership("l"), Some(Role::Lead));
            assert_eq!(p.missions["m"].membership("e"), Some(Role::Engineer));
            w.missions[0].tasks.extend([task("s",Some("e")), task("r",Some("l"))]);
            let p = extract(&w,"p",9).unwrap();
            assert_eq!(p.missions["m"].membership("e"),None);
            assert_eq!(p.missions["m"].membership("l"),None);
            w.missions[0].tasks.push(task("t",None));
            assert!(extract(&w,"p",9).is_none());
            let mut w = ws(); w.missions.push(w.missions[0].clone());
            assert!(extract(&w,"p",9).is_none());
            for (g,r) in [(0,2),(4,0)] {
                let mut w = ws(); w.missions[0].generation=g; w.missions[0].revision=r;
                assert!(extract(&w,"p",9).is_none());
            }
        }
        #[test]
        fn publication_bounds_include_unassigned_and_utf8_bytes() {
            let mut w=ws();
            w.missions[0].tasks=(0..511).map(|i|task(&i.to_string(),None)).collect();
            assert!(extract(&w,"p",9).is_some());
            w.missions[0].tasks.push(task("extra",None));
            assert!(extract(&w,"p",9).is_none());
            let mut w=ws(); w.missions[0].lead="é".repeat(128);
            assert!(extract(&w,"p",9).is_some());
            w.missions[0].lead.push('a'); assert!(extract(&w,"p",9).is_none());
            let mut w=ws();
            let m=w.missions[0].clone();
            w.missions=(0..65).map(|i|MissionRow {id:i.to_string(), ..m.clone()}).collect();
            assert!(extract(&w,"p",9).is_none()); w.missions.pop();
            // 64 missions x 4 copied 256-byte IDs = 65536, plus project.
            for (i,m) in w.missions.iter_mut().enumerate() {
                m.id=format!("{i:0256}"); m.lead="l".repeat(256);
                m.tasks=vec![task("a",Some(&"a".repeat(256))),task("b",Some(&"b".repeat(256)))];
            }
            assert!(extract(&w,"p",9).is_none());
            w.missions[0].lead.pop(); assert!(extract(&w,"p",9).is_some());
        }

        #[test]
        fn publication_rejects_blank_and_nul_ids_preserves_unicode_spaces() {
            for bad in ["", "   ", "\t\n", "\u{2003}", " \u{2003}\t", "p\0x", "\0"] {
                assert!(!valid_id(bad));
                let mut w=ws(); w.project_id=bad.into();
                // The expected identity is exactly equal; mismatch cannot mask the rejection.
                assert!(extract(&w,bad,9).is_none());
                let mut w=ws(); w.missions[0].id=bad.into();
                assert!(extract(&w,"p",9).is_none());
                let mut w=ws(); w.missions[0].lead=bad.into();
                assert!(extract(&w,"p",9).is_none());
                let mut w=ws(); w.missions[0].tasks[0].id=bad.into();
                assert!(extract(&w,"p",9).is_none());
                let mut w=ws(); w.missions[0].tasks[0].owner=Some(bad.into());
                assert!(extract(&w,"p",9).is_none());
            }
            let mut w=ws();
            w.project_id=" dự án / α ".into();
            let m=&mut w.missions[0];
            m.id=" m/đ ".into();
            m.lead=" lead/β ".into();
            m.tasks[0].id=" task/δ ".into();
            m.tasks[0].owner=Some(" actor/γ ".into());
            // Distinct exact IDs remain distinct; no trim/unicode normalization.
            m.tasks.push(task("task/δ",Some("actor/γ")));
            let p=extract(&w," dự án / α ",9).unwrap();
            assert_eq!(p.project," dự án / α ");
            assert!(extract(&w,"dự án / α",9).is_none());
            assert!(!p.missions.contains_key("m/đ"));
            let m=&p.missions[" m/đ "];
            assert_eq!(m.lead," lead/β ");
            assert_eq!(m.membership(" lead/β "),Some(Role::Lead));
            assert_eq!(m.membership("lead/β"),None);
            assert_eq!(m.membership(" actor/γ "),Some(Role::Engineer));
            assert_eq!(m.membership("actor/γ"),Some(Role::Engineer));
            assert_eq!(m.owners.len(),2);
        }

    }
}
