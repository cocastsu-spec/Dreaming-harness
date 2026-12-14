//! A single-origin browser and desktop host. Local, non-default, no tunnel.
mod assets;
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
    worktree_writer: Arc<Mutex<()>>,
    option_readers: Arc<tokio::sync::Semaphore>,
    revisions: tokio::sync::watch::Receiver<u64>,
    subscribers: Arc<tokio::sync::Semaphore>,
    service: Arc<Mutex<Service>>,
    pairing: Arc<Mutex<Pairing>>,
    assets: Arc<HashMap<&'static str, assets::Asset>>,
    authority: String,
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
    let origin = format!("http://{}", host.authority);
    let path = req.uri().path();
    let revalidate = matches!(*req.method(), Method::GET | Method::HEAD) && assets::eligible(path);
    let mut response = if unique(headers, header::HOST) != Some(host.authority.as_str())
        || (post || headers.contains_key(header::ORIGIN))
            && unique(headers, header::ORIGIN) != Some(origin.as_str())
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
    run(host, None).await
}
async fn write(State(host): State<Host>, Json(cmd): Json<Command>) -> Response {
    run(host, Some(cmd)).await
}
async fn profile(State(host): State<Host>, Json(query): Json<ProfileQuery>) -> Response {
    respond(host, move |service| service.profile(query)).await
}
async fn run(host: Host, command: Option<Command>) -> Response {
    respond(host, move |service| match command {
        Some(cmd) => service.command(cmd),
        None => service.view(),
    })
    .await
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
pub fn application(mut service: Service, dist: &Path, port: u16) -> Result<(Router, String), Error> {
    let mut assets = HashMap::new();
    for (path, mime) in [
        ("/index.html", "text/html; charset=utf-8"),
        ("/boot.js", "text/javascript; charset=utf-8"),
        ("/app.css", "text/css; charset=utf-8"),
        ("/dreaming_web.js", "text/javascript; charset=utf-8"),
        ("/dreaming_web_bg.wasm", "application/wasm"),
    ] {
        let file = dist.join(&path[1..]);
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > 32 * 1024 * 1024 {
            return Err(Error::Invalid);
        }
        assets.insert(
            path,
            assets::Asset::new(path, mime, Bytes::from(fs::read(file)?))?,
        );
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
    let code = key()?;
    service.configure_cockpit()?;
    let host = Host {
        native: native::Chat::new(&service)?,
        worktree_writer: Arc::new(Mutex::new(())),
        option_readers: Arc::new(tokio::sync::Semaphore::new(4)),
        revisions: service.subscribe(),
        subscribers: Arc::new(tokio::sync::Semaphore::new(events::MAX_STREAMS)),
        service: Arc::new(Mutex::new(service)),
        authority: format!("127.0.0.1:{port}"),
        assets: Arc::new(assets),
        pairing: Arc::new(Mutex::new(Pairing {
            code: Some(code.clone()),
            session: None,
            issued: Instant::now(),
        })),
    };
    service::worker::attach(&host.service, native::observer(&host))?;
    let app = Router::new()
        .route("/api/v1/pair", post(pair))
        .route("/api/v1/workspace", get(read))
        .route("/api/v1/events", get(events::events))
        .route("/api/v1/commands", post(write))
        .route("/api/v1/profile-detail", post(profile))
        .route("/api/v1/profile-options", post(service::options::list))
        .route("/api/v1/worktrees", post(service::options::create))
        .merge(native::routes())
        .merge(service::router::routes())
        .merge(supervisor::routes())
        .fallback(asset)
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(middleware::from_fn_with_state(host.clone(), guard))
        .with_state(host);
    Ok((app, code))
}
