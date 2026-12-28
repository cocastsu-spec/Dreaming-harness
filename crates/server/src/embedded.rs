//! Private transport for one app-owned WebView2. Not a network handler:
//! never expose the bridge through a listener or a general IPC command.
//! Only the native process owns the Router and the grant for its database.
pub mod chat_export;
pub mod owner_rules;
use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Request, Response as Reply},
};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{watch, RwLock, RwLockWriteGuard};
use tower::ServiceExt;

pub const ORIGIN: &str = "https://dreaming.localhost";
const HOST: &str = "dreaming.localhost";
pub const WINDOW: &str = "dreaming";
const MARKER: &str = "x-dreaming-view";

/// Native imports and installed skill choices must agree on the bytes
/// that are safe to represent as a non-empty Markdown instruction.
pub fn valid_skill_body(bytes: &[u8]) -> bool {
    (1..=65_536).contains(&bytes.len())
        && std::str::from_utf8(bytes).is_ok_and(|text| {
            !text
                .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .is_empty()
                && !text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
        })
}

pub struct Embedded {
    app: Router,
    // Private native entry points only, never exported as renderer IPC.
    native_host: Host,
    service: Arc<Mutex<Service>>,
    chat: native::Chat,
    project: Arc<same_file::Handle>,
    observing: AtomicBool,
    grant: Arc<Mutex<Pairing>>,
    rotation: RwLock<()>,
}

fn denied(status: StatusCode) -> Reply<Vec<u8>> {
    let mut reply = Reply::new(Vec::new());
    *reply.status_mut() = status;
    reply
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    reply
}

// The marker is NOT a credential. Same-origin fetch can set it, but forms,
// links, image tags etc. cannot. No OPTIONS or CORS route is registered.
// Wry translates the WebView2 HTTPS URL back to this precise custom URI.
fn trusted_source(label: &str, req: &Request<Vec<u8>>) -> bool {
    let uri = req.uri();
    let h = req.headers();
    label == WINDOW
        && uri.scheme_str() == Some("dreaming")
        && uri.authority().map(|a| a.as_str()) == Some("localhost")
        && uri.query().is_none()
        && !h.contains_key(header::COOKIE)
        && !h.contains_key(header::AUTHORIZATION)
        && !h.contains_key(header::PROXY_AUTHORIZATION)
        && (!h.contains_key(header::HOST) || unique(h, header::HOST) == Some(HOST))
        && (!h.contains_key(header::ORIGIN) || unique(h, header::ORIGIN) == Some(ORIGIN))
}

fn marked(h: &HeaderMap) -> bool {
    unique(h, HeaderName::from_static(MARKER)) == Some("workspace")
        && (!h.contains_key("sec-fetch-site")
            || unique(h, HeaderName::from_static("sec-fetch-site")) == Some("same-origin"))
}

/// Non-secret presentation preferences belong to the app-data directory,
/// never the network router, project, or native workspace session.
pub fn allows_local_appearance(label: &str, req: &Request<Vec<u8>>) -> bool {
    use dreaming_ui_contract::appearance::{DESKTOP_PATH, MAX_BYTES};
    req.uri().path() == DESKTOP_PATH
        && trusted_source(label, req)
        && marked(req.headers())
        && match *req.method() {
            Method::GET => req.body().is_empty(),
            Method::POST => {
                req.body().len() <= MAX_BYTES
                    && unique(req.headers(), header::CONTENT_TYPE) == Some("application/json")
                    && unique(req.headers(), header::ORIGIN) == Some(ORIGIN)
            }
            _ => false,
        }
}

fn permits(label: &str, req: &Request<Vec<u8>>) -> bool {
    if !trusted_source(label, req) {
        return false;
    }
    let uri = req.uri();
    let h = req.headers();
    let post = req.method() == Method::POST;
    if !post && (req.method() != Method::GET || !req.body().is_empty()) {
        return false;
    }
    if !post
        && matches!(
            uri.path(),
            "/" | "/app.css"
                | "/boot.js"
                | "/brand.png"
                | "/dreaming_web.js"
                | "/dreaming_web_bg.wasm"
        )
    {
        return true;
    }
    marked(h)
        && if post {
            matches!(
                uri.path(),
                "/api/v1/commands"
                    | "/api/v1/profile-detail"
                    | "/api/v1/profile-options"
                    | "/api/v1/worktrees"
                    | "/api/v1/worktree-inventory"
                    | "/api/v1/chat/changes"
                    | crate::service::page::ROUTE
                    | native::fork_draft::ROUTE
                    | "/api/v1/chat/send"
                    | "/api/v1/chat/title"
                    | "/api/v1/chat/pin"
                    | "/api/v1/chat/archive"
                    | "/api/v1/chat/interrupt"
                    | "/api/v1/chat/approval"
                    | native::project_knowledge::ROUTE
                    | native::project_notes::ROUTE
                    | native::agent_enrollment::ROUTE
                    | native::agent_memory::ROUTE
            ) && unique(h, header::CONTENT_TYPE) == Some("application/json")
                && unique(h, header::ORIGIN) == Some(ORIGIN)
        } else {
            matches!(uri.path(), "/api/v1/workspace" | "/api/v1/chat")
        }
}

impl Embedded {
    /// UI bytes must be trusted build-time assets: index, boot, CSS, JS, WASM.
    pub fn new(service: Service, assets: [&'static [u8]; 5]) -> Result<Self, Error> {
        let project = Arc::new(same_file::Handle::from_path(&service.path)?);
        let mut host = host(service, HOST.into(), ORIGIN.into(), None, |i, _| {
            Ok(Bytes::from_static(assets[i]))
        })?;
        host.knowledge_root = Some(project.clone());
        host.native.configure_status(false);
        Ok(Self {
            service: host.service.clone(),
            grant: host.pairing.clone(),
            chat: host.native.clone(),
            project,
            observing: AtomicBool::new(false),
            rotation: RwLock::new(()),
            native_host: host.clone(),
            app: router(host, false),
        })
    }

    /// Native owner check only. Do not expose the handle or a renderer route.
    pub fn matches_project(&self, approved: &same_file::Handle) -> bool {
        self.project.as_ref() == approved
    }

    /// Host-only capability. Never register this as a web or IPC command.
    /// Require the original directory object to still occupy the chosen path.
    pub fn set_project_edits(&self, enabled: bool) -> bool {
        self.chat.set_edits(enabled.then(|| self.project.clone()))
    }

    /// Only for a private host attached to a folder explicitly selected by
    /// its owner. This makes the feature available, not authorized.
    pub fn with_local_status(self) -> Self {
        self.chat.configure_status(true);
        self
    }

    /// Presentation for an explicitly selected external project, independently
    /// of edit/status grants. The private notes route rechecks real authority.
    /// The native owner constructs this host before publishing it to the view.
    pub fn with_project_notes(self) -> Self {
        self.chat.configure_project_notes();
        self
    }

    /// Independent presentation for an explicitly selected external project.
    /// This is not a permission to enroll, send, or recall anything.
    pub fn with_agent_enrollment(self) -> Self {
        self.chat.configure_agent_enrollment();
        self
    }

    /// Independent presentation for explicit owner-managed private memory.
    /// No enrollment, provider, recall or grant is conferred by this flag.
    pub fn with_agent_memory(self) -> Self {
        self.chat.configure_agent_memory();
        self
    }

    /// Trusted host-only consent. Never expose via IPC or a browser route.
    pub fn set_status_access(&self, enabled: bool) -> bool {
        self.chat
            .set_status_grant(enabled.then(|| self.project.clone()))
    }

    /// A project switch must not strand a live turn in the old host.
    pub fn chat_idle(&self) -> bool {
        self.chat.idle()
    }

    /// The trusted owner holds an exclusive request gate during this check.
    /// Rebinding an in-flight or resumable Mission would silently reroute it.
    pub fn can_rebind(&self) -> bool {
        self.chat.idle()
            && self.service.try_lock().is_ok_and(|s| {
                same_file::Handle::from_path(&s.path).is_ok_and(|p| p == *self.project)
                    && s.can_rebind()
            })
    }

    /// Install one payload-free hint stream per service, before the first
    /// authorized chat read. No renderer command, URL or session is exported.
    pub fn take_chat_hints(
        &self,
        label: &str,
        request: &Request<Vec<u8>>,
    ) -> Option<watch::Receiver<()>> {
        if request.uri().path() != "/api/v1/chat"
            || !permits(label, request)
            || self.observing.swap(true, Ordering::Relaxed)
        {
            return None;
        }
        Some(self.chat.changes())
    }

    /// Only a valid native navigation can start or retry a private workspace.
    pub fn opens(label: &str, req: &Request<Vec<u8>>) -> bool {
        req.uri().path() == "/" && permits(label, req)
    }

    /// Recovery is never initiated by a command or a profile/worktree POST.
    pub fn reads_workspace(label: &str, req: &Request<Vec<u8>>) -> bool {
        req.uri().path() == "/api/v1/workspace" && permits(label, req)
    }

    // Native ownership replaces the operator code. Keep the ordinary session
    // guard intact. Rotate BEFORE dispatch, never replay a write. In-flight
    // requests share a read lease so rotation cannot race their guard check.
    fn fresh(&self) -> Option<bool> {
        let p = self.grant.lock().ok()?;
        Some(p.session.is_some() && p.issued.elapsed() < SESSION_TTL - Duration::from_secs(60))
    }

    async fn credential(&self) -> Option<(tokio::sync::RwLockReadGuard<'_, ()>, HeaderValue)> {
        let mut lease = self.rotation.read().await;
        if !self.fresh()? {
            drop(lease);
            let exclusive = self.rotation.write().await;
            if !self.fresh()? {
                let mut p = self.grant.lock().ok()?;
                p.session = Some(key().ok()?);
                p.issued = Instant::now();
                self.chat.invalidate_readbacks();
            }
            lease = RwLockWriteGuard::downgrade(exclusive);
        }
        let p = self.grant.lock().ok()?;
        let mut value =
            HeaderValue::from_str(&format!("dreaming_session={}", p.session.as_ref()?)).ok()?;
        value.set_sensitive(true);
        Some((lease, value))
    }

    pub async fn handle(&self, label: &str, req: Request<Vec<u8>>) -> Reply<Vec<u8>> {
        if !permits(label, &req) {
            return denied(StatusCode::FORBIDDEN);
        }
        if req.body().len() > 128 * 1024 {
            return denied(StatusCode::PAYLOAD_TOO_LARGE);
        }
        // Rebuild from the allowlist. No caller cookies, headers, query,
        // address, extension or relative redirect can select another service.
        let path = req.uri().path();
        let mut inner = Request::builder()
            .method(req.method())
            .uri(path)
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN);
        let _lease;
        if path.starts_with("/api/") {
            let Some((lease, cookie)) = self.credential().await else {
                return denied(StatusCode::SERVICE_UNAVAILABLE);
            };
            _lease = lease;
            inner = inner.header(header::COOKIE, cookie);
            if req.method() == Method::POST {
                inner = inner.header(header::CONTENT_TYPE, "application/json");
            } else if path == "/api/v1/chat" {
                // Only after window, origin, method, URI and session admission.
                // Reconstruct a single bounded value, never forward other headers.
                if let Some(key) = native::prefix::request(req.headers()) {
                    inner = inner.header(native::prefix::HEADER, key);
                }
            }
        }
        let Ok(inner) = inner.body(Body::from(req.into_body())) else {
            return denied(StatusCode::BAD_REQUEST);
        };
        let Ok(response) = self.app.clone().oneshot(inner).await;
        let (mut parts, body) = response.into_parts();
        if parts.headers.contains_key(header::SET_COOKIE) || parts.status.is_redirection() {
            return denied(StatusCode::FORBIDDEN);
        }
        parts
            .headers
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        let Ok(bytes) = to_bytes(body, 32 * 1024 * 1024).await else {
            return denied(StatusCode::INTERNAL_SERVER_ERROR);
        };
        Reply::from_parts(parts, bytes.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: &str = "dreaming://localhost/api/v1/workspace";

    fn fixture() -> (tempfile::TempDir, Embedded) {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        let service = Service::open(&dir.path().join("data"), &project).unwrap();
        (dir, Embedded::new(service, [b"static"; 5]).unwrap())
    }

    fn view() -> Request<Vec<u8>> {
        Request::get(READ)
            .header(MARKER, "workspace")
            .body(Vec::new())
            .unwrap()
    }

    #[tokio::test]
    async fn only_the_confined_webview_can_use_the_private_adapter() {
        let (_dir, host) = fixture();
        assert!(host.grant.lock().unwrap().code.is_none());
        assert_eq!(host.handle("other", view()).await.status(), 403);
        let mut no_marker = view();
        no_marker.headers_mut().remove(MARKER);
        assert_eq!(host.handle(WINDOW, no_marker).await.status(), 403);
        for uri in [
            "https://dreaming.localhost/api/v1/workspace",
            "dreaming://localhost:80/api/v1/workspace",
            "dreaming://other.invalid/api/v1/workspace",
            "dreaming://localhost/api/v1/workspace?extra",
            "dreaming://localhost/api/v1/events",
            "dreaming://localhost/api/v1/pair",
        ] {
            let mut req = view();
            *req.uri_mut() = uri.parse().unwrap();
            assert_eq!(host.handle(WINDOW, req).await.status(), 403);
        }
        for (k, v) in [
            ("cookie", "other=value"),
            ("authorization", "Basic"),
            ("origin", "http://127.0.0.1"),
            ("host", "localhost"),
            ("sec-fetch-site", "same-site"),
            (MARKER, "workspace"),
        ] {
            let mut req = view();
            req.headers_mut().append(k, HeaderValue::from_static(v));
            assert_eq!(host.handle(WINDOW, req).await.status(), 403);
        }
        for (path, origin, size, status) in [
            ("pair", ORIGIN, 2, 403),
            ("commands", "null", 2, 403),
            ("commands", ORIGIN, 128 * 1024 + 1, 413),
        ] {
            let req = Request::post(format!("dreaming://localhost/api/v1/{path}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, origin)
                .header(MARKER, "workspace")
                .body(vec![0; size])
                .unwrap();
            assert_eq!(host.handle(WINDOW, req).await.status(), status);
        }
        assert!(host.grant.lock().unwrap().session.is_none());
        // Headers alone confer no authority, even on the private router.
        let inner = Request::get("/api/v1/workspace")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header(MARKER, "workspace")
            .body(Body::empty())
            .unwrap();
        assert_eq!(host.app.clone().oneshot(inner).await.unwrap().status(), 401);
    }

    #[tokio::test]
    async fn expiry_rotates_single_flight_without_leaking_the_session() {
        let (_dir, host) = fixture();
        let first = host.handle(WINDOW, view()).await;
        let previous = {
            let mut p = host.grant.lock().unwrap();
            p.issued -= SESSION_TTL;
            p.session.clone().unwrap()
        };
        let (a, b) = tokio::join!(host.handle(WINDOW, view()), host.handle(WINDOW, view()));
        let grant = host.grant.lock().unwrap();
        let current = grant.session.as_ref().unwrap();
        assert!(current != &previous);
        for reply in [&first, &a, &b] {
            assert_eq!(reply.status(), 200);
            assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
            assert!(!reply.headers().contains_key(header::SET_COOKIE));
            assert!(!reply
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
            for secret in [&previous, current] {
                assert!(!reply
                    .body()
                    .windows(secret.len())
                    .any(|w| w == secret.as_bytes()));
            }
            assert_eq!(reply.body(), first.body());
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("dreaming_session={previous}").parse().unwrap(),
        );
        assert!(!grant.authorized(&headers));
    }
    fn chat() -> Request<Vec<u8>> {
        Request::get("dreaming://localhost/api/v1/chat")
            .header(MARKER, "workspace")
            .body(vec![])
            .unwrap()
    }
    fn prefix_read(value: &str) -> Request<Vec<u8>> {
        let mut r = chat();
        r.headers_mut()
            .insert(native::prefix::HEADER, value.parse().unwrap());
        r
    }

    async fn compact(app: &Embedded, value: &str) -> serde_json::Value {
        let response = app.handle(WINDOW, prefix_read(value)).await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        serde_json::from_slice(response.body()).unwrap()
    }

    #[tokio::test]
    async fn private_prefix_is_not_authority_and_never_hides_grant_changes() {
        let (_dir, app) = fixture();
        let full = compact(&app, "v1").await;
        let key = full["messagePrefix"]["id"].as_str().unwrap();
        assert_eq!(app.handle("other", prefix_read(key)).await.status(), 403);
        for (header, value) in [
            ("origin", "https://other.invalid"),
            ("authorization", "denied"),
            ("cookie", "unknown=denied"),
            ("host", "localhost"),
            ("sec-fetch-site", "same-site"),
            (MARKER, "workspace"),
        ] {
            let mut req = prefix_read(key);
            req.headers_mut()
                .append(header, HeaderValue::from_static(value));
            assert_eq!(app.handle(WINDOW, req).await.status(), 403);
        }
        let mut req = prefix_read(key);
        req.headers_mut().remove(MARKER);
        assert_eq!(app.handle(WINDOW, req).await.status(), 403);
        let mut repeat = prefix_read(key);
        repeat
            .headers_mut()
            .append(native::prefix::HEADER, key.parse().unwrap());
        let no_hint = state(&app).await;
        let repeated = app.handle(WINDOW, repeat).await;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(repeated.body()).unwrap(),
            no_hint
        );
        assert_eq!(compact(&app, "v1,v1").await, no_hint);
        assert_eq!(compact(&app, &"x".repeat(1024)).await, no_hint);
        assert_eq!(compact(&app, key).await["messagePrefix"]["reused"], true);
        app.grant.lock().unwrap().issued -= SESSION_TTL;
        let renewed = compact(&app, key).await;
        assert_eq!(renewed["messagePrefix"]["reused"], false);
        let mut current = renewed["messagePrefix"]["id"].as_str().unwrap().to_owned();
        for granted in [true, false, true] {
            assert!(app.set_project_edits(granted));
            let next = compact(&app, &current).await;
            assert_eq!(next["messagePrefix"]["reused"], false);
            assert_eq!(next["workspaceWriteAvailable"], granted);
            current = next["messagePrefix"]["id"].as_str().unwrap().to_owned();
            assert_eq!(
                compact(&app, &current).await["messagePrefix"]["reused"],
                true
            );
        }
        // Even a revoke and regrant between two reads is a new boundary.
        assert!(app.set_project_edits(false));
        assert!(app.set_project_edits(true));
        assert_eq!(
            compact(&app, &current).await["messagePrefix"]["reused"],
            false
        );
    }

    #[tokio::test]
    async fn private_prefix_cannot_cross_a_project_handoff_or_service_restart() {
        let dir = tempfile::tempdir().unwrap();
        let open = |project: &str| {
            let path = dir.path().join(project);
            fs::create_dir_all(&path).unwrap();
            let mut service =
                Service::open(&dir.path().join(format!("{project}.db")), &path).unwrap();
            service.store.chat_write(&json!({"receipts":{},"threads":[{
                "id":"t","provider":"codex","turnId":"turn","title":"example","status":"completed",
                "messages":[{"role":"user","text":"hello"},{"role":"assistant","text":project}],
                "stopping":false
            }]})).unwrap();
            Embedded::new(service, [b"static"; 5]).unwrap()
        };
        let first = open("a");
        let full = compact(&first, "v1").await;
        let key = full["messagePrefix"]["id"].as_str().unwrap();
        assert_eq!(full["threads"][0]["messages"][1]["text"], "a");
        let short = compact(&first, key).await;
        assert_eq!(short["messagePrefix"]["reused"], true);
        assert_eq!(short["threads"][0]["messages"], json!([]));
        drop(first);
        for project in ["b", "a"] {
            let next = open(project);
            let fresh = compact(&next, key).await;
            assert_eq!(fresh["messagePrefix"]["reused"], false);
            assert_ne!(fresh["messagePrefix"]["id"], key);
            assert_eq!(fresh["threads"][0]["messages"][1]["text"], project);
        }
    }

    fn post_json(path: &str, body: serde_json::Value) -> Request<Vec<u8>> {
        Request::post(format!("dreaming://localhost/api/v1/chat/{path}"))
            .header(MARKER, "workspace")
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&body).unwrap())
            .unwrap()
    }

    async fn state(app: &Embedded) -> serde_json::Value {
        let res = app.handle(WINDOW, chat()).await;
        assert_eq!(res.status(), 200);
        assert!(!res.headers().contains_key(header::SET_COOKIE));
        serde_json::from_slice(res.body()).unwrap()
    }

    #[tokio::test]
    async fn private_chat_honors_the_same_view_origin_and_authority_checks() {
        let (_dir, app) = fixture();
        let mut req = chat();
        req.headers_mut().remove(MARKER);
        assert_eq!(app.handle(WINDOW, req).await.status(), 403);
        assert_eq!(app.handle("other", chat()).await.status(), 403);
        for action in ["send", "approval", "interrupt"] {
            let mut req = post_json(action, json!({}));
            req.headers_mut().remove(header::ORIGIN);
            assert_eq!(app.handle(WINDOW, req).await.status(), 403);
            let mut req = post_json(action, json!({}));
            req.headers_mut()
                .append(MARKER, HeaderValue::from_static("workspace"));
            assert_eq!(app.handle(WINDOW, req).await.status(), 403);
            // These valid routes reach the inner JSON extractor; none can
            // manufacture a turn, project, or approval from an empty object.
            assert_eq!(
                app.handle(WINDOW, post_json(action, json!({})))
                    .await
                    .status(),
                422
            );
        }
        for action in [
            "allow",
            "grant",
            "session",
            "peer",
            "supervisor",
            "send?extra",
        ] {
            assert_eq!(
                app.handle(WINDOW, post_json(action, json!({})))
                    .await
                    .status(),
                403
            );
        }
        let snapshot = state(&app).await;
        assert_eq!(snapshot["workspaceWriteAvailable"], false);
        assert_eq!(snapshot["threads"], json!([]));
        let send = json!({"requestId":"t1","projectId":snapshot["projectId"],"provider":"codex","prompt":"Edit file","mode":"workspace-write"});
        let res = app.handle(WINDOW, post_json("send", send.clone())).await;
        assert_eq!(res.status(), 422);
        assert!(String::from_utf8_lossy(res.body()).contains("desktop workspace authorization"));
        let mut denied = send.clone();
        denied["workspaceWriteAvailable"] = json!(true);
        assert_eq!(
            app.handle(WINDOW, post_json("send", denied)).await.status(),
            422
        );
        assert_eq!(state(&app).await, snapshot);
        assert!(app.set_project_edits(true));
        let granted = state(&app).await;
        assert_eq!(granted["workspaceWriteAvailable"], true);
        let initial_epoch = snapshot["forkDraftEpochV1"].as_str().unwrap();
        let granted_epoch = granted["forkDraftEpochV1"].as_str().unwrap();
        assert_ne!(initial_epoch, granted_epoch);
        for (key, value) in [("provider", "claude"), ("routerInstanceId", "cockpit")] {
            let mut req = send.clone();
            req[key] = json!(value);
            let res = app.handle(WINDOW, post_json("send", req)).await;
            assert_eq!(res.status(), 422);
            assert!(String::from_utf8_lossy(res.body()).contains("desktop workspace authorization"));
        }
        assert_eq!(state(&app).await, granted);
        assert!(app.set_project_edits(false));
        let revoked = state(&app).await;
        let revoked_epoch = revoked["forkDraftEpochV1"].as_str().unwrap();
        assert_ne!(revoked_epoch, granted_epoch);
        assert_ne!(revoked_epoch, initial_epoch);

        // Restoring the denied state must not restore an old draft readback.
        // Every other field must be identical to the original denied view.
        let mut expected = snapshot;
        expected["forkDraftEpochV1"] = json!(revoked_epoch);
        assert_eq!(revoked, expected);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replacing_a_granted_directory_invalidates_its_identity_even_if_path_is_unchanged() {
        let (dir, app) = fixture();
        assert!(app.set_project_edits(true));
        assert_eq!(state(&app).await["workspaceWriteAvailable"], true);
        let old = compact(&app, "v1").await;
        let path = dir.path().join("project");
        fs::rename(&path, dir.path().join("old")).unwrap();
        fs::create_dir(&path).unwrap();
        let replacement = compact(&app, old["messagePrefix"]["id"].as_str().unwrap()).await;
        assert_eq!(replacement["workspaceWriteAvailable"], false);
        assert_eq!(replacement["messagePrefix"]["reused"], false);
        assert!(!app.set_project_edits(true));
    }
}

#[cfg(test)]
mod changes_admission {
    use super::*;

    // Both tests exercise the same process-wide native status slot.
    static STATUS_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn request(value: &serde_json::Value) -> Request<Vec<u8>> {
        Request::post("dreaming://localhost/api/v1/chat/changes")
            .header(MARKER, "workspace")
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(value).unwrap())
            .unwrap()
    }

    async fn chat(host: &Embedded) -> serde_json::Value {
        let req = Request::get("dreaming://localhost/api/v1/chat")
            .header(MARKER, "workspace")
            .body(vec![])
            .unwrap();
        let reply = host.handle(WINDOW, req).await;
        assert_eq!(reply.status(), 200);
        serde_json::from_slice(reply.body()).unwrap()
    }

    #[tokio::test]
    async fn working_tree_requires_native_admission_and_live_epoch_without_path_inputs() {
        let _status_test = STATUS_TEST.lock().await;
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        fs::create_dir(&project).unwrap();
        let app = Embedded::new(
            Service::open(&tmp.path().join("data"), &project).unwrap(),
            [b"asset"; 5],
        )
        .unwrap();
        assert_eq!(chat(&app).await["workspaceStatusSupported"], false);
        assert!(!app.set_status_access(true));
        let app = app.with_local_status();
        let v = chat(&app).await;
        assert_eq!(v["workspaceStatusSupported"], true);
        assert!(v.get("workspaceStatusScope").is_none());
        let mut q = json!({"projectId":v["projectId"],"expectedRevision":0,"expectedStatusScope":"unknown"});
        assert_eq!(app.handle("other", request(&q)).await.status(), 403);
        let mut wrong = request(&q);
        wrong.headers_mut().remove(MARKER);
        assert_eq!(app.handle(WINDOW, wrong).await.status(), 403);
        let mut wrong = request(&q);
        wrong.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_static("https://other.invalid"),
        );
        assert_eq!(app.handle(WINDOW, wrong).await.status(), 403);
        assert_eq!(app.handle(WINDOW, request(&q)).await.status(), 409);
        assert!(app.set_project_edits(true));
        assert!(chat(&app).await.get("workspaceStatusScope").is_none());
        assert_eq!(app.handle(WINDOW, request(&q)).await.status(), 409);
        assert!(app.set_project_edits(false));
        assert!(app.set_status_access(true));
        let granted = chat(&app).await;
        assert_eq!(granted["workspaceWriteAvailable"], false);
        let legacy = json!({"projectId":v["projectId"], "expectedRevision":0,
            "expectedEditScope":granted["workspaceStatusScope"]});
        assert_eq!(app.handle(WINDOW, request(&legacy)).await.status(), 422);
        q["expectedStatusScope"] = granted["workspaceStatusScope"].clone();
        assert!(q["expectedStatusScope"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        for key in ["path", "project", "argv", "ref", "cwd", "run"] {
            let mut wrong = q.clone();
            wrong[key] = json!("other");
            assert_eq!(
                app.handle(WINDOW, request(&wrong)).await.status(),
                422,
                "{key}"
            );
        }
        assert!(app.set_status_access(false));
        assert!(app.set_status_access(true));
        assert_eq!(app.handle(WINDOW, request(&q)).await.status(), 409);
        q["expectedStatusScope"] = chat(&app).await["workspaceStatusScope"].clone();
        app.grant.lock().unwrap().issued = Instant::now() - SESSION_TTL;
        assert_eq!(app.handle(WINDOW, request(&q)).await.status(), 409);
        // Keep the positive path in this same test: the bounded scanner
        // allows one outstanding inspection for the entire process.
        #[cfg(target_os = "linux")]
        {
            inspect_fixture(&app, &project, &mut q).await;
            inspect_staged_listing_cap().await;
        }
        assert!(app.set_status_access(false));
        assert!(chat(&app).await.get("workspaceStatusScope").is_none());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn git_ignored_only_stays_clean_across_tracked_edit_and_restore() {
        let _status_test = STATUS_TEST.lock().await;
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("ignored-project");
        fs::create_dir(&project).unwrap();
        fixture_git(&project, &["init", "--template=", "-b", "fixture-ignored"]);
        fs::write(project.join(".gitignore"), b"/ignored-output.log\n").unwrap();
        fs::write(project.join("tracked.rs"), b"original tracked bytes\n").unwrap();
        fixture_git(&project, &["add", "--", ".gitignore", "tracked.rs"]);
        fixture_git(&project, &["commit", "-m", "fixture"]);
        fs::write(project.join("ignored-output.log"), b"ignored-fixture-canary\n").unwrap();

        let app = Embedded::new(
            Service::open(&tmp.path().join("ignored-data"), &project).unwrap(),
            [b"asset"; 5],
        )
        .unwrap()
        .with_local_status();
        assert!(app.set_status_access(true));
        let initial = chat(&app).await;
        let mut query = json!({
            "projectId": initial["projectId"],
            "expectedRevision": 0,
            "expectedStatusScope": initial["workspaceStatusScope"],
        });
        let capture = || {
            [
                ".git/HEAD",
                ".git/index",
                ".git/refs/heads/fixture-ignored",
                ".gitignore",
                "tracked.rs",
                "ignored-output.log",
            ]
            .map(|path| fs::read(project.join(path)).unwrap())
        };
        let inspect = async |q: &serde_json::Value| {
            let before = capture();
            let reply = app.handle(WINDOW, request(q)).await;
            assert_eq!(reply.status(), 200);
            assert_eq!(before, capture());
            assert!(!project.join(".git/index.lock").exists());
            let value: serde_json::Value = serde_json::from_slice(reply.body()).unwrap();
            assert!(value["checkId"].as_str().is_some_and(|id| id.len() == 64));
            assert_eq!(value["changes"]["omitted"], 0);
            let serialized = value.to_string();
            assert!(!serialized.contains("ignored-output.log"));
            assert!(!serialized.contains("ignored-fixture-canary"));
            value
        };
        let clean = inspect(&query).await;
        assert_eq!(clean["changes"]["repository"]["dirty"], false);
        assert_eq!(clean["changes"]["files"], json!([]));
        assert!(clean["comparison"].is_null());
        query["previousCheck"] = clean["checkId"].clone();

        fs::write(project.join("tracked.rs"), b"edited tracked bytes\n").unwrap();
        let dirty = inspect(&query).await;
        assert_eq!(dirty["changes"]["repository"]["dirty"], true);
        assert_eq!(
            dirty["changes"]["files"],
            json!([{"path":"tracked.rs","index":"unchanged","worktree":"modified"}])
        );
        assert_eq!(
            dirty["comparison"],
            json!({"newlyListed":[0],"statusChanged":[],"noLongerListed":0})
        );
        query["previousCheck"] = dirty["checkId"].clone();

        fs::write(project.join("tracked.rs"), b"original tracked bytes\n").unwrap();
        let restored = inspect(&query).await;
        assert_eq!(restored["changes"]["repository"]["dirty"], false);
        assert_eq!(restored["changes"]["files"], json!([]));
        assert_eq!(
            restored["comparison"],
            json!({"newlyListed":[],"statusChanged":[],"noLongerListed":1})
        );
    }

    #[cfg(target_os = "linux")]
    fn fixture_git(project: &Path, args: &[&str]) -> Vec<u8> {
        use std::process::Command;
        let result = Command::new("/usr/bin/git")
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .current_dir(project)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=owner@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success());
        result.stdout
    }

    #[cfg(target_os = "linux")]
    async fn inspect_staged_listing_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("cap-project");
        fs::create_dir(&project).unwrap();
        fixture_git(&project, &["init", "--template=", "-b", "fixture-cap"]);
        fixture_git(&project, &["commit", "--allow-empty", "-m", "fixture"]);

        let app = Embedded::new(
            Service::open(&tmp.path().join("cap-data"), &project).unwrap(),
            [b"asset"; 5],
        )
        .unwrap()
        .with_local_status();
        assert!(app.set_status_access(true));
        let initial = chat(&app).await;
        let mut query = json!({
            "projectId": initial["projectId"],
            "expectedRevision": 0,
            "expectedStatusScope": initial["workspaceStatusScope"],
        });
        let reply = app.handle(WINDOW, request(&query)).await;
        assert_eq!(reply.status(), 200);
        let clean: serde_json::Value = serde_json::from_slice(reply.body()).unwrap();
        assert_eq!(clean["changes"]["repository"]["dirty"], false);
        assert_eq!(clean["changes"]["omitted"], 0);
        assert!(clean["checkId"].as_str().is_some_and(|id| id.len() == 64));
        query["previousCheck"] = clean["checkId"].clone();

        let names: Vec<_> = (0..65).map(|i| format!("cap-{i:02}.rs")).collect();
        for name in &names {
            fs::write(project.join(name), format!("fixture {name}\n")).unwrap();
        }
        fixture_git(&project, &["add", "--", "."]);
        let capture = || {
            [".git/HEAD", ".git/index", ".git/refs/heads/fixture-cap"]
                .into_iter()
                .chain(names.iter().map(String::as_str))
                .map(|name| fs::read(project.join(name)).unwrap())
                .collect::<Vec<_>>()
        };
        let before = capture();
        let porcelain = fixture_git(
            &project,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--no-renames",
                "--ignore-submodules=all",
                "--",
            ],
        );
        let expected: Vec<_> = porcelain
            .strip_suffix(b"\0")
            .unwrap()
            .split(|&byte| byte == 0)
            .map(|row| std::str::from_utf8(row.strip_prefix(b"A  ").unwrap()).unwrap())
            .collect();
        assert_eq!(expected.len(), 65);
        let reply = app.handle(WINDOW, request(&query)).await;
        assert_eq!(reply.status(), 200);
        let capped: serde_json::Value = serde_json::from_slice(reply.body()).unwrap();
        let changes = &capped["changes"];
        assert_eq!(
            changes["repository"],
            json!({"headKind": "attached", "branch": "fixture-cap", "dirty": true})
        );
        assert_eq!(changes["omitted"], 1);
        let files = changes["files"].as_array().unwrap();
        assert_eq!(files.len(), 64);
        let mut seen = std::collections::BTreeSet::new();
        for (row, expected_path) in files.iter().zip(&expected[..64]) {
            let name = row["path"].as_str().unwrap();
            assert_eq!(name, *expected_path);
            assert!(names.iter().any(|candidate| candidate == name));
            assert!(seen.insert(name));
            assert_eq!(row["index"], "added");
            assert_eq!(row["worktree"], "unchanged");
        }
        assert!(!seen.contains(expected[64]));
        assert_eq!(capped["comparisonOmitted"], true);
        assert!(capped["comparison"].is_null());
        assert_eq!(capture(), before);
        assert!(!project.join(".git/index.lock").exists());
    }

    #[cfg(target_os = "linux")]
    async fn inspect_fixture(app: &Embedded, project: &Path, query: &mut serde_json::Value) {
        let run = |args: &[&str]| {
            fixture_git(project, args);
        };
        let initial = chat(app).await;
        query["expectedStatusScope"] = initial["workspaceStatusScope"].clone();
        assert_eq!(app.handle(WINDOW, request(query)).await.status(), 422);
        run(&["init", "-b", "main"]);
        fs::write(project.join("demo.rs"), "before").unwrap();
        run(&["add", "demo.rs"]);
        run(&["commit", "-m", "fixture"]);
        fs::write(project.join("demo.rs"), "private local edit").unwrap();
        fs::write(project.join("add.rs"), "private staged edit").unwrap();
        run(&["add", "add.rs"]);
        fs::write(project.join("mẫu.rs"), "private untracked file").unwrap();
        fs::write(project.join(".env"), "private omitted content").unwrap();
        let before = fs::read(project.join(".git/index")).unwrap();
        let reply = app.handle(WINDOW, request(query)).await;
        assert_eq!(reply.status(), 200);
        assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
        let result: serde_json::Value = serde_json::from_slice(reply.body()).unwrap();
        for forbidden in [".env", "private", project.to_str().unwrap()] {
            assert!(!result.to_string().contains(forbidden));
        }
        assert_eq!(result["projectId"], query["projectId"]);
        assert_eq!(result["revision"], query["expectedRevision"]);
        assert_eq!(result["workspaceStatusScope"], query["expectedStatusScope"]);
        let changes = &result["changes"];
        assert_eq!(changes["omitted"], 1);
        let files = changes["files"].as_array().unwrap();
        assert_eq!(files.len(), 3);
        for (name, index, tree) in [
            ("demo.rs", "unchanged", "modified"),
            ("add.rs", "added", "unchanged"),
            ("mẫu.rs", "unchanged", "untracked"),
        ] {
            assert!(files.contains(&json!({"path":name,"index":index,"worktree":tree})));
        }
        assert_eq!(before, fs::read(project.join(".git/index")).unwrap());
        assert_eq!(initial, chat(app).await);
        // Consecutive explicit checks compare status labels only. A missing
        // or omitted path must not become a positive claim about its contents.
        assert!(result["checkId"].as_str().is_some_and(|id| id.len() == 64));
        assert!(result["comparison"].is_null());
        let inspect = async |q: &serde_json::Value| {
            let reply = app.handle(WINDOW, request(q)).await;
            assert_eq!(reply.status(), 200);
            serde_json::from_slice::<serde_json::Value>(reply.body()).unwrap()
        };
        query["previousCheck"] = result["checkId"].clone();
        fs::remove_file(project.join(".env")).unwrap();
        let first = inspect(query).await;
        assert!(
            first["comparison"].is_null(),
            "prior snapshot omitted a path"
        );
        assert_ne!(first["checkId"], result["checkId"]);
        query["previousCheck"] = first["checkId"].clone();
        fs::remove_file(project.join("mẫu.rs")).unwrap();
        fs::write(project.join("second.rs"), "first text").unwrap();
        run(&["add", "demo.rs"]);
        let second = inspect(query).await;
        assert_eq!(
            second["comparison"],
            json!({
                "newlyListed":[2],"statusChanged":[1],"noLongerListed":1
            })
        );
        assert!(!second.to_string().contains("mẫu.rs"));
        query["previousCheck"] = second["checkId"].clone();
        fs::write(project.join("second.rs"), "other text").unwrap();
        let third = inspect(query).await;
        assert_eq!(
            third["comparison"],
            json!({
                "newlyListed":[],"statusChanged":[],"noLongerListed":0
            })
        );
        assert!(inspect(query).await["comparison"].is_null(), "replay");
        let before_switch = inspect(query).await;
        query["previousCheck"] = before_switch["checkId"].clone();
        run(&["checkout", "-b", "other"]);
        let switched = inspect(query).await;
        assert!(switched["comparison"].is_null(), "branch changed, same tip");
        query["previousCheck"] = switched["checkId"].clone();
        fs::write(project.join(".env"), "private").unwrap();
        assert!(inspect(query).await["comparison"].is_null(), "new omission");
        fs::remove_file(project.join(".env")).unwrap();
        query["previousCheck"] = inspect(query).await["checkId"].clone();
        assert!(app.set_status_access(false));
        assert!(app.set_status_access(true));
        query["expectedStatusScope"] = chat(app).await["workspaceStatusScope"].clone();
        assert!(
            inspect(query).await["comparison"].is_null(),
            "grant changed"
        );
        query["previousCheck"] = json!("relative/project.rs");
        assert_eq!(app.handle(WINDOW, request(query)).await.status(), 422);
    }
}

#[cfg(test)]
mod project_notes_admission {
    use super::*;
    use dreaming_ui_contract::project_notes::{MAX_REQUEST_BYTES, ROUTE};
    use serde_json::{json, Value};

    fn fixture(dir:&Path,name:&str) -> Embedded {
        let project=dir.join(format!("{name}-project"));
        let data=dir.join(format!("{name}-data"));
        fs::create_dir_all(&project).unwrap();
        Embedded::new(Service::open(&data,&project).unwrap(),[b"notes-fixture";5]).unwrap()
    }

    fn raw(method:Method, path:&str, body:Vec<u8>) -> Request<Vec<u8>> {
        Request::builder().method(method).uri(format!("dreaming://localhost{path}"))
            .header(MARKER,"workspace").header(header::ORIGIN,ORIGIN)
            .header(header::CONTENT_TYPE,"application/json").body(body).unwrap()
    }

    fn post(value:&Value) -> Request<Vec<u8>> {
        raw(Method::POST,ROUTE,serde_json::to_vec(value).unwrap())
    }

    async fn workspace(app:&Embedded) -> Value {
        let request=Request::get("dreaming://localhost/api/v1/workspace")
            .header(MARKER,"workspace").body(vec![]).unwrap();
        let reply=app.handle(WINDOW,request).await;
        assert_eq!(reply.status(),200);
        assert!(!reply.headers().contains_key(header::SET_COOKIE));
        serde_json::from_slice(reply.body()).unwrap()
    }

    async fn call(app:&Embedded,value:&Value,expected:u16) -> Value {
        let reply=app.handle(WINDOW,post(value)).await;
        assert_eq!(reply.status().as_u16(),expected);
        assert_eq!(reply.headers()[header::CACHE_CONTROL],"no-store");
        assert!(!reply.headers().contains_key(header::SET_COOKIE));
        if expected==200 {
            assert_eq!(reply.headers()[header::CONTENT_TYPE],"application/json");
            let v:Value=serde_json::from_slice(reply.body()).unwrap();
            for key in ["stamp","witness","scope","owner","cookie","provider","session"] {
                assert!(v.get(key).is_none());
            }
            v
        } else {
            if let Ok(v)=serde_json::from_slice::<Value>(reply.body()) {
                for key in ["ticket","notes","body","noteId","stamp"] {
                    assert!(v.get(key).is_none());
                }
            }
            Value::Null
        }
    }

    fn list(project:&Value,rev:&str) -> Value {
        json!({"operation":"list","projectId":project,"expectedRevision":rev})
    }

    fn save(project:&Value,rev:&str,ticket:&Value,body:&str) -> Value {
        json!({"operation":"save","projectId":project,"expectedRevision":rev,"ticket":ticket,"body":body})
    }

    fn note(project:&Value,rev:&str,ticket:&Value,id:&Value,operation:&str) -> Value {
        json!({"operation":operation,"projectId":project,"expectedRevision":rev,"ticket":ticket,"noteId":id})
    }

    fn unaffected(app:&Embedded) -> (u64,Value,Value,i64,Option<String>,bool,bool,bool) {
        let service=app.service.lock().unwrap();
        let project=service.store.read::<Value>().unwrap();
        let chat=service.store.chat_read::<Value>().unwrap();
        let scope=owner_rules::identity(Path::new(&service.path),&app.project).unwrap();
        let rule=service.store.owner_rule_read(&scope).unwrap();
        (project.revision,project.state,chat,rule.version,rule.text,rule.enabled,
            service.store.next_queued(dreaming_store::PLANNING_PENDING).unwrap().is_some(),
            service.store.next_queued("native.slp.step.v1").unwrap().is_some())
    }

    #[tokio::test]
    async fn private_project_notes_require_explicit_native_selection_and_closed_wire() {
        let dir=tempfile::tempdir().unwrap();
        let home=fixture(dir.path(),"home");
        let home_view=workspace(&home).await;
        assert!(home_view.get("projectNotesV1").is_none());
        call(&home,&list(&home_view["projectId"],"0"),403).await;
        let status=fixture(dir.path(),"status").with_local_status();
        let status_view=workspace(&status).await;
        assert!(status_view.get("projectNotesV1").is_none());
        call(&status,&list(&status_view["projectId"],"0"),403).await;

        let app=fixture(dir.path(),"owner").with_project_notes();
        let view=workspace(&app).await;
        assert_eq!(view["projectNotesV1"],true);
        let q=list(&view["projectId"],"0");
        assert_eq!(app.handle("other",post(&q)).await.status(),403);
        for header in [header::ORIGIN,HeaderName::from_static(MARKER),header::CONTENT_TYPE] {
            let mut wrong=post(&q);
            wrong.headers_mut().remove(header);
            assert_eq!(app.handle(WINDOW,wrong).await.status(),403);
        }
        for (name,value) in [
            (header::ORIGIN,"https://other.invalid"),
            (header::COOKIE,"dreaming_session=forged"),
            (header::AUTHORIZATION,"Bearer not-admitted"),
            (header::CONTENT_TYPE,"text/plain"),
        ] {
            let mut wrong=post(&q);
            wrong.headers_mut().insert(name,HeaderValue::from_static(value));
            assert_eq!(app.handle(WINDOW,wrong).await.status(),403);
        }
        let mut duplicate=post(&q);
        duplicate.headers_mut().append(MARKER,HeaderValue::from_static("workspace"));
        assert_eq!(app.handle(WINDOW,duplicate).await.status(),403);
        assert_eq!(app.handle(WINDOW,raw(Method::GET,ROUTE,vec![])).await.status(),403);
        assert_eq!(app.handle(WINDOW,raw(Method::POST,&format!("{ROUTE}?path=x"),serde_json::to_vec(&q).unwrap())).await.status(),403);
        let project=view["projectId"].as_str().unwrap();
        let duplicate=format!(r#"{{"operation":"list","projectId":"{project}","expectedRevision":"0","expectedRevision":"0"}}"#);
        for invalid in [b"[]".to_vec(),duplicate.into_bytes(),
            br#"{"operation":"unknown"}"#.to_vec()] {
            assert_eq!(app.handle(WINDOW,raw(Method::POST,ROUTE,invalid)).await.status(),400);
        }
        for key in ["path","provider","scope","stamp","actor","ticket"] {
            let mut wrong=q.clone();
            wrong[key]=json!("unexpected");
            call(&app,&wrong,400).await;
        }
        let mut wrong=q.clone();wrong["expectedRevision"]=json!(0);
        call(&app,&wrong,400).await;
        let mut wrong=q.clone();wrong["expectedRevision"]=json!("00");
        call(&app,&wrong,422).await;
        assert_eq!(app.handle(WINDOW,raw(Method::POST,ROUTE,vec![b' ';MAX_REQUEST_BYTES+1])).await.status(),413);
        let empty=call(&app,&q,200).await;
        assert_eq!(empty["notes"],json!([]));
        assert_eq!(empty["noteRevision"],"0");

        // Even an authenticated browser-mode router built around this same
        // otherwise eligible Host can neither advertise nor route notes.
        // The native credential is only a fixture input to the inner guard.
        let (_lease,cookie)=app.credential().await.unwrap();
        let browser=router(app.native_host.clone(),true);
        let read=Request::get("/api/v1/workspace").header(header::HOST,HOST)
            .header(header::COOKIE,cookie.clone()).body(Body::empty()).unwrap();
        let response=browser.clone().oneshot(read).await.unwrap();
        assert_eq!(response.status(),200);
        let bytes=to_bytes(response.into_body(),MAX_REQUEST_BYTES).await.unwrap();
        let remote_view:Value=serde_json::from_slice(&bytes).unwrap();
        assert!(remote_view.get("projectNotesV1").is_none());
        let post=Request::post(ROUTE).header(header::HOST,HOST).header(header::ORIGIN,ORIGIN)
            .header(header::COOKIE,cookie).header(header::CONTENT_TYPE,"application/json")
            .body(Body::from(serde_json::to_vec(&q).unwrap())).unwrap();
        let denied=browser.oneshot(post).await.unwrap();
        assert!(!denied.status().is_success());
    }

    #[tokio::test]
    async fn private_project_notes_real_save_read_withdraw_restart_and_stale_ticket() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner").with_project_notes();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let rule=app.owner_rule().unwrap();
        app.save_owner_rule(&rule,"separate owner rule").unwrap();
        let before=unaffected(&app);
        let zero=call(&app,&list(project,"0"),200).await;
        assert_eq!(zero["noteRevision"],"0");
        assert!(zero["notes"].as_array().unwrap().is_empty());
        let body="  exact Tiếng Việt 🧪\t\nsecond line  ";
        let pending=save(project,"0",&zero["ticket"],body);
        let saved=call(&app,&pending,200).await;
        assert_eq!(saved["operation"],"save");
        assert_eq!(saved["revision"],"0");
        assert_eq!(saved["noteRevision"],"1");
        assert_eq!(saved["ticket"],zero["ticket"]);
        assert!(saved.get("body").is_none());
        call(&app,&pending,409).await; // lost acknowledgment cannot append twice.
        let one=call(&app,&list(project,"0"),200).await;
        assert_eq!(one["noteRevision"],"1");
        assert_eq!(one["notes"].as_array().unwrap().len(),1);
        assert_eq!(one["notes"][0]["id"],saved["noteId"]);
        assert_eq!(one["notes"][0]["bodyBytes"],body.len());
        assert_eq!(one["notes"][0]["previewTruncated"],true);
        let read=note(project,"0",&one["ticket"],&saved["noteId"],"read");
        for _ in 0..2 {
            let exact=call(&app,&read,200).await;
            assert_eq!(exact["body"],body);
            assert_eq!(exact["provenance"],"owner-statement");
            assert_eq!(exact["ticket"],one["ticket"]);
        }
        let newer=call(&app,&list(project,"0"),200).await;
        assert_ne!(newer["ticket"],one["ticket"]);
        call(&app,&read,409).await;
        let exact=call(&app,&note(project,"0",&newer["ticket"],&saved["noteId"],"read"),200).await;
        assert_eq!(exact["body"],body); // old attempt did not retire newer ticket.
        assert!(unaffected(&app)==before);
        drop(app);

        // Reopen the exact same physical project and database. The old
        // presentation is not persistent, but the explicitly saved note is.
        let reopened=fixture(dir.path(),"owner").with_project_notes();
        let fresh_view=workspace(&reopened).await;
        assert_eq!(fresh_view["projectId"],*project);
        call(&reopened,&note(project,"0",&newer["ticket"],&saved["noteId"],"read"),409).await;
        let after=call(&reopened,&list(project,"0"),200).await;
        assert_eq!(after["noteRevision"],"1");
        assert_eq!(after["notes"][0]["id"],saved["noteId"]);
        assert_ne!(after["ticket"],newer["ticket"]);
        let exact=call(&reopened,&note(project,"0",&after["ticket"],&saved["noteId"],"read"),200).await;
        assert_eq!(exact["body"],body);
        let withdraw=note(project,"0",&after["ticket"],&saved["noteId"],"withdraw");
        let removed=call(&reopened,&withdraw,200).await;
        assert_eq!(removed["operation"],"withdraw");
        assert_eq!(removed["noteRevision"],"2");
        assert_eq!(removed["ticket"],after["ticket"]);
        assert_eq!(removed["noteId"],saved["noteId"]);
        call(&reopened,&withdraw,409).await;
        let empty=call(&reopened,&list(project,"0"),200).await;
        assert_eq!(empty["noteRevision"],"2");
        assert_eq!(empty["notes"],json!([]));
        call(&reopened,&note(project,"0",&empty["ticket"],&saved["noteId"],"read"),409).await;
        assert!(unaffected(&reopened)==before);
    }

    #[tokio::test]
    async fn private_project_notes_rotation_workspace_revision_and_foreign_scope_refuse_old_ticket() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner").with_local_status().with_project_notes();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let first=call(&app,&list(project,"0"),200).await;
        let command=json!({"action":"start","requestId":"notes-scope-revision-fixture","projectId":project,
            "expectedRevision":0,"payload":{"objective":"Local planning fixture",
                "profileId":"local-planning","profileVersion":1}});
        let reply=app.handle(WINDOW,raw(Method::POST,"/api/v1/commands",serde_json::to_vec(&command).unwrap())).await;
        assert_eq!(reply.status(),200);
        let advanced:Value=serde_json::from_slice(reply.body()).unwrap();
        assert_eq!(advanced["revision"],1);
        assert_eq!(advanced["projectNotesV1"],true);
        // The fixture command is local planning only; no native provider start.
        let before=unaffected(&app);
        call(&app,&save(project,"0",&first["ticket"],"old workspace"),409).await;
        let current=call(&app,&list(project,"1"),200).await;
        assert_eq!(current["notes"],json!([]));
        assert_eq!(current["noteRevision"],"0");
        assert!(app.set_status_access(true));
        call(&app,&save(project,"1",&current["ticket"],"old grant epoch"),409).await;
        let current=call(&app,&list(project,"1"),200).await;
        assert!(app.set_status_access(false));
        call(&app,&save(project,"1",&current["ticket"],"old revoked epoch"),409).await;
        let current=call(&app,&list(project,"1"),200).await;
        // Actual Embedded rotation, not a synthetic success reply. The
        // original ticket must not revive under its newly issued cookie.
        app.grant.lock().unwrap().issued=Instant::now()-SESSION_TTL;
        call(&app,&save(project,"1",&current["ticket"],"old pairing"),409).await;
        let current=call(&app,&list(project,"1"),200).await;

        let foreign=fixture(dir.path(),"other").with_project_notes();
        let other=workspace(&foreign).await;
        call(&foreign,&save(&other["projectId"],"0",&current["ticket"],"foreign ticket"),409).await;
        call(&app,&save(&other["projectId"],"1",&current["ticket"],"foreign project"),409).await;
        // A foreign attempted use retires only its exact matching ticket, if
        // any. Re-list explicitly, never convert an unknown operation to Save.
        let checked=call(&app,&list(project,"1"),200).await;
        assert_eq!(checked["notes"],json!([]));
        assert_eq!(checked["noteRevision"],"0");
        let other_list=call(&foreign,&list(&other["projectId"],"0"),200).await;
        assert_eq!(other_list["notes"],json!([]));
        assert!(unaffected(&app)==before);

        // Real busy service admission does not queue a hidden write.
        let guard=app.service.lock().unwrap();
        call(&app,&save(project,"1",&checked["ticket"],"blocked"),409).await;
        drop(guard);
        let after=call(&app,&list(project,"1"),200).await;
        assert_eq!(after["noteRevision"],"0");
        assert_eq!(after["notes"],json!([]));
        assert!(unaffected(&app)==before);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_project_notes_physical_replacement_cannot_use_old_or_fresh_ticket() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner").with_project_notes();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let zero=call(&app,&list(project,"0"),200).await;
        let saved=call(&app,&save(project,"0",&zero["ticket"],"old physical statement"),200).await;
        let old=call(&app,&list(project,"0"),200).await;
        let path=dir.path().join("owner-project");
        let original=dir.path().join("original");
        fs::rename(&path,&original).unwrap();
        fs::create_dir(&path).unwrap();
        call(&app,&note(project,"0",&old["ticket"],&saved["noteId"],"read"),409).await;
        call(&app,&list(project,"0"),409).await;
        drop(app);
        // Same path now points to a different object. The database can be
        // opened by the fixture but the independently pinned notes scope
        // refuses its inherited live ledger; not even a new List reveals it.
        let impostor=fixture(dir.path(),"owner").with_project_notes();
        call(&impostor,&list(project,"0"),409).await;
        drop(impostor);
        fs::remove_dir(&path).unwrap();
        fs::rename(&original,&path).unwrap();
        let restored=fixture(dir.path(),"owner").with_project_notes();
        let fresh=call(&restored,&list(project,"0"),200).await;
        let exact=call(&restored,&note(project,"0",&fresh["ticket"],&saved["noteId"],"read"),200).await;
        assert_eq!(exact["body"],"old physical statement");
    }

    #[tokio::test]
    async fn private_project_notes_committed_expiry_returns_no_receipt_or_duplicate() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner").with_project_notes();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let before=unaffected(&app);
        let empty=call(&app,&list(project,"0"),200).await;
        let pending=save(project,"0",&empty["ticket"],"committed before expiry");
        let grant=app.grant.clone();
        app.chat.after_project_notes_commit_for_test(move || {
            // Deterministic expiry of the real admitted cookie, immediately
            // after the genuine Store mutation, never a fabricated reply.
            grant.lock().unwrap().issued=Instant::now()-SESSION_TTL;
        });
        call(&app,&pending,401).await;
        // No automatic resend. The next explicit List rotates the private
        // credential and reveals the durable outcome exactly once.
        let current=call(&app,&list(project,"0"),200).await;
        assert_eq!(current["noteRevision"],"1");
        assert_eq!(current["notes"].as_array().unwrap().len(),1);
        call(&app,&pending,409).await;
        let exact=call(&app,&note(project,"0",&current["ticket"],&current["notes"][0]["id"],"read"),200).await;
        assert_eq!(exact["body"],"committed before expiry");
        assert_eq!(exact["noteRevision"],"1");
        assert!(unaffected(&app)==before);
    }
}

#[cfg(test)]
mod agent_enrollment_admission {
    use super::*;
    use dreaming_ui_contract::agent_enrollment::{Reply as EnrollmentReply,MAX_REQUEST_BYTES,ROUTE};
    use serde_json::{json,Value};

    fn fixture(dir:&Path,name:&str,seed:bool)->Embedded {
        let project=dir.join(format!("{name}-project"));
        let data=dir.join(format!("{name}-data"));
        fs::create_dir_all(&project).unwrap();
        let mut service=Service::open(&data,&project).unwrap();
        if seed {service.store.chat_write(&native::agent_enrollment::enrollment_fixture_history()).unwrap();}
        Embedded::new(service,[b"enrollment-fixture";5]).unwrap()
    }
    fn raw(method:Method,path:&str,body:Vec<u8>)->Request<Vec<u8>> {
        Request::builder().method(method).uri(format!("dreaming://localhost{path}"))
            .header(MARKER,"workspace").header(header::ORIGIN,ORIGIN)
            .header(header::CONTENT_TYPE,"application/json").body(body).unwrap()
    }
    fn post(value:&Value)->Request<Vec<u8>> {
        raw(Method::POST,ROUTE,serde_json::to_vec(value).unwrap())
    }
    async fn workspace(app:&Embedded)->Value {
        let request=Request::get("dreaming://localhost/api/v1/workspace")
            .header(MARKER,"workspace").body(vec![]).unwrap();
        let reply=app.handle(WINDOW,request).await;
        assert_eq!(reply.status(),200);
        assert!(!reply.headers().contains_key(header::SET_COOKIE));
        serde_json::from_slice(reply.body()).unwrap()
    }
    async fn call(app:&Embedded,value:&Value,expected:u16)->Value {
        let response=app.handle(WINDOW,post(value)).await;
        assert_eq!(response.status().as_u16(),expected);
        assert_eq!(response.headers()[header::CACHE_CONTROL],"no-store");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        let bytes=response.body();
        if expected==200 {
            assert_eq!(response.headers()[header::CONTENT_TYPE],"application/json");
            assert!(bytes.len()<=dreaming_ui_contract::agent_enrollment::MAX_RESPONSE_BYTES);
            let typed:EnrollmentReply=serde_json::from_slice(bytes).unwrap();
            assert!(typed.valid());
            let text=std::str::from_utf8(bytes).unwrap();
            for absent in ["fixture-private-session","fixture-provider-turn","fixture private owner prompt",
                "fixture private answer","fixture-only owner chat","originTipDigest","physical","\"stamp\"","\"session\""] {
                assert!(!text.contains(absent),"private field {absent}");
            }
            serde_json::from_slice(bytes).unwrap()
        } else {
            if let Ok(v)=serde_json::from_slice::<Value>(bytes) {
                for absent in ["ticket","enrollment","selection","enrollmentEpoch","inspection","stamp"] {
                    assert!(v.get(absent).is_none());
                }
            }
            Value::Null
        }
    }
    fn selected(archive:u32)->Value {
        json!({"threadId":"a".repeat(64),"turnId":"b".repeat(64),"archiveRevision":archive})
    }
    fn inspect(project:&Value,revision:&str,selection:&Value)->Value {
        json!({"operation":"inspect","projectId":project,"expectedRevision":revision,"selection":selection})
    }
    fn enroll(project:&Value,revision:&str,selection:&Value,ticket:&Value)->Value {
        json!({"operation":"enroll","projectId":project,"expectedRevision":revision,"selection":selection,"ticket":ticket})
    }
    fn revoke(project:&Value,revision:&str,enrollment:&Value,ticket:&Value)->Value {
        json!({"operation":"revoke","projectId":project,"expectedRevision":revision,"enrollment":enrollment,"ticket":ticket})
    }
    fn unaffected(app:&Embedded)->(u64,Value,Value,dreaming_store::project_notes::Listing,
        i64,Option<String>,bool,bool,bool)
    {
        let service=app.service.lock().unwrap();
        let project=service.store.read::<Value>().unwrap();
        let chat=service.store.chat_read::<Value>().unwrap();
        let scope=owner_rules::identity(Path::new(&service.path),&app.project).unwrap();
        let notes=service.store.project_notes_list(&scope).unwrap();
        let rule=service.store.owner_rule_read(&scope).unwrap();
        (project.revision,project.state,chat,notes,rule.version,rule.text,rule.enabled,
            service.store.next_queued(dreaming_store::PLANNING_PENDING).unwrap().is_some(),
            service.store.next_queued("native.slp.step.v1").unwrap().is_some())
    }
    async fn archive(app:&Embedded,project:&Value,revision:u32,archived:bool) {
        let body=json!({"projectId":project,"threadId":"a".repeat(64),"turnId":"b".repeat(64),
            "titleRevision":0,"pinRevision":0,"archiveRevision":revision,"archived":archived});
        let reply=app.handle(WINDOW,raw(Method::POST,"/api/v1/chat/archive",serde_json::to_vec(&body).unwrap())).await;
        assert_eq!(reply.status(),200);
        let result:Value=serde_json::from_slice(reply.body()).unwrap();
        assert_eq!(result["archiveRevision"],revision+1);
        assert_eq!(result["archived"],archived);
    }

    #[tokio::test]
    async fn private_enrollment_only_external_embedded_owner_and_closed_typed_route() {
        let dir=tempfile::tempdir().unwrap();
        let home=fixture(dir.path(),"home",true);
        let view=workspace(&home).await;
        assert!(view.get("agentEnrollmentV1").is_none());
        call(&home,&inspect(&view["projectId"],"0",&selected(4)),403).await;
        let status=fixture(dir.path(),"status",true).with_local_status();
        let view=workspace(&status).await;
        assert!(view.get("agentEnrollmentV1").is_none());
        call(&status,&inspect(&view["projectId"],"0",&selected(4)),403).await;
        let notes=fixture(dir.path(),"notes",true).with_project_notes();
        let view=workspace(&notes).await;
        assert_eq!(view["projectNotesV1"],true);
        assert!(view.get("agentEnrollmentV1").is_none());
        call(&notes,&inspect(&view["projectId"],"0",&selected(4)),403).await;

        let app=fixture(dir.path(),"owner",true).with_agent_enrollment();
        let view=workspace(&app).await;
        assert_eq!(view["agentEnrollmentV1"],true);
        assert!(view.get("projectNotesV1").is_none());
        let project=&view["projectId"];
        let q=inspect(project,"0",&selected(4));
        let before=unaffected(&app);
        assert_eq!(app.handle("other",post(&q)).await.status(),403);
        for name in [header::ORIGIN,HeaderName::from_static(MARKER),header::CONTENT_TYPE] {
            let mut wrong=post(&q);wrong.headers_mut().remove(name);
            assert_eq!(app.handle(WINDOW,wrong).await.status(),403);
        }
        for (name,value) in [
            (header::ORIGIN,"https://other.invalid"),(header::COOKIE,"dreaming_session=forged"),
            (header::AUTHORIZATION,"Bearer not-admitted"),(header::CONTENT_TYPE,"text/plain")
        ] {
            let mut wrong=post(&q);wrong.headers_mut().insert(name,HeaderValue::from_static(value));
            assert_eq!(app.handle(WINDOW,wrong).await.status(),403);
        }
        let mut duplicate=post(&q);duplicate.headers_mut().append(MARKER,HeaderValue::from_static("workspace"));
        assert_eq!(app.handle(WINDOW,duplicate).await.status(),403);
        assert_eq!(app.handle(WINDOW,raw(Method::GET,ROUTE,vec![])).await.status(),403);
        let duplicate=format!(r#"{{"operation":"inspect","projectId":"{}","expectedRevision":"0","expectedRevision":"0"}}"#,
            project.as_str().unwrap());
        for invalid in [b"[]".to_vec(),duplicate.into_bytes(),br#"{"operation":"capture"}"#.to_vec()] {
            assert_eq!(app.handle(WINDOW,raw(Method::POST,ROUTE,invalid)).await.status(),400);
        }
        for key in ["path","provider","scope","stamp","actor","ticket","body","session"] {
            let mut wrong=q.clone();wrong[key]=json!("unexpected");
            call(&app,&wrong,400).await;
        }
        let mut wrong=q.clone();wrong["expectedRevision"]=json!(0);
        call(&app,&wrong,400).await;
        let mut wrong=q.clone();wrong["expectedRevision"]=json!("00");
        call(&app,&wrong,422).await;
        assert_eq!(app.handle(WINDOW,raw(Method::POST,ROUTE,vec![b' ';MAX_REQUEST_BYTES+1])).await.status(),413);
        let empty=call(&app,&inspect(project,"0",&Value::Null),200).await;
        assert_eq!(empty["inspection"]["state"],"unavailable");
        assert_eq!(empty["enrollmentEpoch"],"0");
        let ready=call(&app,&q,200).await;
        assert_eq!(ready["inspection"]["state"],"eligible");
        assert_eq!(ready["selection"],selected(4));
        assert!(unaffected(&app)==before);

        // Same actual host with its current native cookie, but browser-mode
        // Router cannot advertise or invoke the private enrollment route.
        let (_lease,cookie)=app.credential().await.unwrap();
        let browser=router(app.native_host.clone(),true);
        let read=Request::get("/api/v1/workspace").header(header::HOST,HOST)
            .header(header::COOKIE,cookie.clone()).body(Body::empty()).unwrap();
        let response=browser.clone().oneshot(read).await.unwrap();
        assert_eq!(response.status(),200);
        let bytes=to_bytes(response.into_body(),128*1024).await.unwrap();
        let remote_view:Value=serde_json::from_slice(&bytes).unwrap();
        assert!(remote_view.get("agentEnrollmentV1").is_none());
        let post=Request::post(ROUTE).header(header::HOST,HOST).header(header::ORIGIN,ORIGIN)
            .header(header::COOKIE,cookie).header(header::CONTENT_TYPE,"application/json")
            .body(Body::from(serde_json::to_vec(&q).unwrap())).unwrap();
        assert!(!browser.oneshot(post).await.unwrap().status().is_success());
        assert!(unaffected(&app)==before);
    }

    #[tokio::test]
    async fn private_enrollment_real_store_reopen_archive_revoke_and_new_lifetime() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let before=unaffected(&app);
        let first=call(&app,&inspect(project,"0",&selected(4)),200).await;
        let newer=call(&app,&inspect(project,"0",&selected(4)),200).await;
        assert_ne!(first["inspection"]["ticket"],newer["inspection"]["ticket"]);
        call(&app,&enroll(project,"0",&selected(4),&first["inspection"]["ticket"]),409).await;
        let pending=enroll(project,"0",&selected(4),&newer["inspection"]["ticket"]);
        let enrolled=call(&app,&pending,200).await;
        assert_eq!(enrolled["enrollmentEpoch"],"1");
        assert_eq!(enrolled["selection"],selected(4));
        assert_eq!(enrolled["ticket"],newer["inspection"]["ticket"]);
        assert_eq!(enrolled["operation"],"enroll");
        call(&app,&pending,409).await;
        let current=call(&app,&inspect(project,"0",&selected(4)),200).await;
        assert_eq!(current["inspection"]["state"],"enrolled");
        assert_eq!(current["inspection"]["relation"],"selected");
        assert_eq!(current["inspection"]["enrollment"],enrolled["enrollment"]);
        let wrong_purpose=enroll(project,"0",&selected(4),&current["inspection"]["ticket"]);
        call(&app,&wrong_purpose,409).await;
        assert!(unaffected(&app)==before);
        let active=call(&app,&inspect(project,"0",&selected(4)),200).await;
        drop(app);
        let app=fixture(dir.path(),"owner",false).with_agent_enrollment();
        assert_eq!(workspace(&app).await["projectId"],*project);
        call(&app,&revoke(project,"0",&enrolled["enrollment"],&active["inspection"]["ticket"]),409).await;
        let active=call(&app,&inspect(project,"0",&selected(4)),200).await;
        assert_eq!(active["enrollmentEpoch"],"1");
        assert_eq!(active["inspection"]["enrollment"],enrolled["enrollment"]);
        assert_eq!(active["inspection"]["relation"],"selected");
        assert!(unaffected(&app)==before);

        archive(&app,project,4,true).await;
        let retired=call(&app,&inspect(project,"0",&selected(5)),200).await;
        assert_eq!(retired["inspection"]["relation"],"otherOrUnavailable");
        archive(&app,project,5,false).await;
        // Restoration is a new archive epoch; it cannot revive the
        // historical enrollment's selected relation.
        let restored=call(&app,&inspect(project,"0",&selected(6)),200).await;
        assert_eq!(restored["enrollmentEpoch"],"1");
        assert_eq!(restored["inspection"]["relation"],"otherOrUnavailable");
        assert_eq!(restored["inspection"]["enrollment"],enrolled["enrollment"]);
        let active=call(&app,&inspect(project,"0",&Value::Null),200).await;
        let before_revoke=unaffected(&app);
        let actual=revoke(project,"0",&enrolled["enrollment"],&active["inspection"]["ticket"]);
        let revoked=call(&app,&actual,200).await;
        assert_eq!(revoked["enrollmentEpoch"],"2");
        assert_eq!(revoked["enrollment"],enrolled["enrollment"]);
        assert_eq!(revoked["ticket"],active["inspection"]["ticket"]);
        call(&app,&actual,409).await;
        let second=call(&app,&inspect(project,"0",&selected(6)),200).await;
        assert_eq!(second["enrollmentEpoch"],"2");
        assert_eq!(second["inspection"]["state"],"eligible");
        let reenrolled=call(&app,&enroll(project,"0",&selected(6),&second["inspection"]["ticket"]),200).await;
        assert_eq!(reenrolled["enrollmentEpoch"],"3");
        assert_ne!(reenrolled["enrollment"]["agentId"],enrolled["enrollment"]["agentId"]);
        assert_ne!(reenrolled["enrollment"]["lifetimeId"],enrolled["enrollment"]["lifetimeId"]);
        assert!(unaffected(&app)==before_revoke);
    }

    #[tokio::test]
    async fn private_enrollment_rejects_other_notes_ticket_stale_workspace_pair_and_durable_chat() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_local_status().with_project_notes().with_agent_enrollment();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let note_list=json!({"operation":"list","projectId":project,"expectedRevision":"0"});
        let notes=app.handle(WINDOW,raw(Method::POST,dreaming_ui_contract::project_notes::ROUTE,
            serde_json::to_vec(&note_list).unwrap())).await;
        assert_eq!(notes.status(),200);
        let notes:Value=serde_json::from_slice(notes.body()).unwrap();
        let current=call(&app,&inspect(project,"0",&selected(4)),200).await;
        call(&app,&enroll(project,"0",&selected(4),&notes["ticket"]),409).await;
        // Wrong independent ticket cannot retire the genuine current one.
        let foreign=fixture(dir.path(),"other",true).with_agent_enrollment();
        let other=workspace(&foreign).await;
        call(&foreign,&enroll(&other["projectId"],"0",&selected(4),&current["inspection"]["ticket"]),409).await;
        call(&app,&enroll(&other["projectId"],"0",&selected(4),&current["inspection"]["ticket"]),409).await;
        let before=call(&app,&inspect(project,"0",&selected(4)),200).await;
        let command=json!({"action":"start","requestId":"enroll-scope-revision-fixture","projectId":project,
            "expectedRevision":0,"payload":{"objective":"Local planning fixture","profileId":"local-planning","profileVersion":1}});
        let response=app.handle(WINDOW,raw(Method::POST,"/api/v1/commands",serde_json::to_vec(&command).unwrap())).await;
        assert_eq!(response.status(),200);
        let advanced:Value=serde_json::from_slice(response.body()).unwrap();
        assert_eq!(advanced["revision"],1);
        assert_eq!(advanced["agentEnrollmentV1"],true);
        call(&app,&enroll(project,"0",&selected(4),&before["inspection"]["ticket"]),409).await;
        let current=call(&app,&inspect(project,"1",&selected(4)),200).await;
        assert!(app.set_status_access(true));
        call(&app,&enroll(project,"1",&selected(4),&current["inspection"]["ticket"]),409).await;
        let current=call(&app,&inspect(project,"1",&selected(4)),200).await;
        app.grant.lock().unwrap().issued=Instant::now()-SESSION_TTL;
        call(&app,&enroll(project,"1",&selected(4),&current["inspection"]["ticket"]),409).await;
        let current=call(&app,&inspect(project,"1",&selected(4)),200).await;

        // Simulate the independently observable durable side of the known
        // final-persist failure: live native history remains completed but
        // the same Store holds a different actual previously settled row.
        // Do not manufacture a provider response or mutate live History.
        let old=app.service.lock().unwrap().store.chat_read::<Value>().unwrap();
        let mut previous=old.clone();previous["threads"][0]["turnId"]=json!("c".repeat(64));
        app.service.lock().unwrap().store.chat_write(&previous).unwrap();
        call(&app,&enroll(project,"1",&selected(4),&current["inspection"]["ticket"]),409).await;
        let unavailable=call(&app,&inspect(project,"1",&selected(4)),200).await;
        assert_eq!(unavailable["inspection"]["state"],"unavailable");
        assert_eq!(unavailable["enrollmentEpoch"],"0");
        app.service.lock().unwrap().store.chat_write(&old).unwrap();
        let restored=call(&app,&inspect(project,"1",&selected(4)),200).await;
        assert_eq!(restored["inspection"]["state"],"eligible");
        assert_eq!(restored["enrollmentEpoch"],"0");
        // No hidden new lifetime. No enroll was accepted in this test.
        let service=app.service.lock().unwrap();
        let scope=owner_rules::identity(Path::new(&service.path),&app.project).unwrap();
        assert!(service.store.agent_enrollment_read(&scope).unwrap().active.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_enrollment_physical_replacement_never_adopts_active_lifetime() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let first=call(&app,&inspect(project,"0",&selected(4)),200).await;
        let enrolled=call(&app,&enroll(project,"0",&selected(4),&first["inspection"]["ticket"]),200).await;
        let current=call(&app,&inspect(project,"0",&Value::Null),200).await;
        let path=dir.path().join("owner-project");
        let original=dir.path().join("original");
        fs::rename(&path,&original).unwrap();
        fs::create_dir(&path).unwrap();
        call(&app,&revoke(project,"0",&enrolled["enrollment"],&current["inspection"]["ticket"]),409).await;
        call(&app,&inspect(project,"0",&Value::Null),409).await;
        drop(app);
        let impostor=fixture(dir.path(),"owner",false).with_agent_enrollment();
        call(&impostor,&inspect(project,"0",&Value::Null),409).await;
        drop(impostor);
        fs::remove_dir(&path).unwrap();fs::rename(&original,&path).unwrap();
        let restored=fixture(dir.path(),"owner",false).with_agent_enrollment();
        let active=call(&restored,&inspect(project,"0",&Value::Null),200).await;
        assert_eq!(active["enrollmentEpoch"],"1");
        assert_eq!(active["inspection"]["enrollment"],enrolled["enrollment"]);
    }

    #[tokio::test]
    async fn private_enrollment_committed_original_cookie_expiry_no_receipt_or_replay() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment();
        let view=workspace(&app).await;
        let project=&view["projectId"];
        let before=unaffected(&app);
        let current=call(&app,&inspect(project,"0",&selected(4)),200).await;
        let pending=enroll(project,"0",&selected(4),&current["inspection"]["ticket"]);
        let grant=app.grant.clone();
        app.chat.after_agent_enrollment_commit_for_test(move || {
            // The actual durable enrollment already committed. Expire the
            // original genuine private cookie before its publication guard.
            grant.lock().unwrap().issued=Instant::now()-SESSION_TTL;
        });
        call(&app,&pending,401).await;
        let active=call(&app,&inspect(project,"0",&selected(4)),200).await;
        assert_eq!(active["enrollmentEpoch"],"1");
        assert_eq!(active["inspection"]["state"],"enrolled");
        call(&app,&pending,409).await;
        let fresh=call(&app,&inspect(project,"0",&Value::Null),200).await;
        assert_eq!(fresh["enrollmentEpoch"],"1");
        assert_eq!(fresh["inspection"]["enrollment"],active["inspection"]["enrollment"]);
        assert!(unaffected(&app)==before);
    }
}

#[cfg(test)]
mod agent_memory_admission {
    use super::*;
    use dreaming_ui_contract::{
        agent_enrollment::{Reply as EnrollmentReply,ROUTE as ENROLLMENT},
        agent_memory::{Reply as MemoryReply,MAX_REQUEST_BYTES,ROUTE},
    };
    use serde_json::{json,Value};

    fn fixture(dir:&Path,name:&str,seed:bool)->Embedded {
        let project=dir.join(format!("{name}-project"));
        let data=dir.join(format!("{name}-data"));
        fs::create_dir_all(&project).unwrap();
        let mut service=Service::open(&data,&project).unwrap();
        if seed {service.store.chat_write(&native::agent_enrollment::enrollment_fixture_history()).unwrap();}
        Embedded::new(service,[b"memory-fixture";5]).unwrap()
    }
    fn raw(method:Method,path:&str,body:Vec<u8>)->Request<Vec<u8>> {
        Request::builder().method(method).uri(format!("dreaming://localhost{path}"))
            .header(MARKER,"workspace").header(header::ORIGIN,ORIGIN)
            .header(header::CONTENT_TYPE,"application/json").body(body).unwrap()
    }
    fn post(path:&str,value:&Value)->Request<Vec<u8>> {
        raw(Method::POST,path,serde_json::to_vec(value).unwrap())
    }
    async fn workspace(app:&Embedded)->Value {
        let request=Request::get("dreaming://localhost/api/v1/workspace")
            .header(MARKER,"workspace").body(vec![]).unwrap();
        let reply=app.handle(WINDOW,request).await;
        assert_eq!(reply.status(),200);
        serde_json::from_slice(reply.body()).unwrap()
    }
    async fn call(app:&Embedded,path:&str,query:&Value,expected:u16)->Value {
        let response=app.handle(WINDOW,post(path,query)).await;
        assert_eq!(response.status().as_u16(),expected);
        assert_eq!(response.headers()[header::CACHE_CONTROL],"no-store");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        if expected==200 {
            assert_eq!(response.headers()[header::CONTENT_TYPE],"application/json");
            assert!(response.body().len()<=dreaming_ui_contract::agent_memory::MAX_RESPONSE_BYTES);
            if path==ROUTE {
                assert!(serde_json::from_slice::<MemoryReply>(response.body()).unwrap().valid());
            } else if path==ENROLLMENT {
                assert!(serde_json::from_slice::<EnrollmentReply>(response.body()).unwrap().valid());
            }
            let text=std::str::from_utf8(response.body()).unwrap();
            for private in ["fixture-private-session","fixture-provider-turn","fixture private owner prompt",
                "fixture private answer","fixture-only owner chat","originTipDigest","\"stamp\"","\"physical\"","\"session\""] {
                assert!(!text.contains(private),"unexpected private transport field {private}");
            }
            serde_json::from_slice(response.body()).unwrap()
        } else {
            if let Ok(v)=serde_json::from_slice::<Value>(response.body()) {
                for absent in ["ticket","consumedTicket","notes","body","selection","enrollment","memoryRevision","withdrawnCount"] {
                    assert!(v.get(absent).is_none());
                }
            }
            Value::Null
        }
    }
    fn selected(turn:char,archive:u32)->Value {
        json!({"threadId":"a".repeat(64),"turnId":turn.to_string().repeat(64),"archiveRevision":archive})
    }
    fn inspect(project:&Value,selection:&Value)->Value {
        json!({"operation":"inspect","projectId":project,"expectedRevision":"0","selection":selection})
    }
    fn enrollment_revoke(project:&Value,identity:&Value,ticket:&Value)->Value {
        json!({"operation":"revoke","projectId":project,"expectedRevision":"0","enrollment":identity,"ticket":ticket})
    }
    async fn enroll(app:&Embedded,project:&Value,selection:&Value)->Value {
        let old=call(app,ENROLLMENT,&inspect(project,selection),200).await;
        assert_eq!(old["inspection"]["state"],"eligible");
        let action=json!({"operation":"enroll","projectId":project,"expectedRevision":"0","selection":selection,
            "ticket":old["inspection"]["ticket"]});
        call(app,ENROLLMENT,&action,200).await["enrollment"].clone()
    }
    fn list(project:&Value,identity:&Value,selection:&Value)->Value {
        json!({"operation":"list","projectId":project,"expectedRevision":"0","enrollment":identity,"selection":selection})
    }
    fn save(project:&Value,identity:&Value,selection:&Value,ticket:&Value,body:&str)->Value {
        json!({"operation":"save","projectId":project,"expectedRevision":"0","enrollment":identity,
            "selection":selection,"ticket":ticket,"body":body})
    }
    fn note(project:&Value,identity:&Value,ticket:&Value,note_id:&Value,operation:&str)->Value {
        json!({"operation":operation,"projectId":project,"expectedRevision":"0","enrollment":identity,
            "ticket":ticket,"noteId":note_id})
    }
    fn prepare(project:&Value,identity:&Value,ticket:&Value)->Value {
        json!({"operation":"prepareRevoke","projectId":project,"expectedRevision":"0","enrollment":identity,"ticket":ticket})
    }
    fn revoke(project:&Value,identity:&Value,ticket:&Value,count:u64)->Value {
        json!({"operation":"revokeWithMemory","projectId":project,"expectedRevision":"0","enrollment":identity,
            "ticket":ticket,"confirmedLiveCount":count})
    }
    fn unaffected(app:&Embedded)->(u64,Value,Value,dreaming_store::project_notes::Listing,
        i64,Option<String>,bool,Option<(String,String)>,Option<(String,String)>)
    {
        let service=app.service.lock().unwrap();
        let project=service.store.read::<Value>().unwrap();
        let chat=service.store.chat_read::<Value>().unwrap();
        let scope=owner_rules::identity(Path::new(&service.path),&app.project).unwrap();
        let notes=service.store.project_notes_list(&scope).unwrap();
        let rule=service.store.owner_rule_read(&scope).unwrap();
        (project.revision,project.state,chat,notes,rule.version,rule.text,rule.enabled,
            service.store.next_queued(dreaming_store::PLANNING_PENDING).unwrap(),
            service.store.next_queued("native.slp.step.v1").unwrap())
    }
    fn memory_listing(app:&Embedded)->dreaming_store::agent_enrollment::memory::Listing {
        let service=app.service.lock().unwrap();
        let scope=owner_rules::identity(Path::new(&service.path),&app.project).unwrap();
        let enrollment=service.store.agent_enrollment_read(&scope).unwrap();
        service.store.agent_memory_list(&scope,&enrollment.stamp).unwrap()
    }
    async fn archive(app:&Embedded,project:&Value,turn:char,revision:u32,archived:bool) {
        let body=json!({"projectId":project,"threadId":"a".repeat(64),"turnId":turn.to_string().repeat(64),
            "titleRevision":0,"pinRevision":0,"archiveRevision":revision,"archived":archived});
        let response=app.handle(WINDOW,post("/api/v1/chat/archive",&body)).await;
        assert_eq!(response.status(),200);
        let result:Value=serde_json::from_slice(response.body()).unwrap();
        assert_eq!(result["archiveRevision"],revision+1);
        assert_eq!(result["archived"],archived);
    }

    #[tokio::test]
    async fn private_agent_memory_external_only_closed_wire_and_wrong_ticket_namespace() {
        let dir=tempfile::tempdir().unwrap();
        let home=fixture(dir.path(),"home",true);
        let view=workspace(&home).await;
        assert!(view.get("agentMemoryV1").is_none());
        let fake=json!({"agentId":format!("ag-v1-0000000000000001-{}","a".repeat(64)),
            "lifetimeId":format!("al-v1-0000000000000001-{}","b".repeat(64))});
        call(&home,ROUTE,&list(&view["projectId"],&fake,&Value::Null),403).await;
        let only_enrollment=fixture(dir.path(),"enrollment",true).with_agent_enrollment();
        let view=workspace(&only_enrollment).await;
        assert_eq!(view["agentEnrollmentV1"],true);
        assert!(view.get("agentMemoryV1").is_none());
        call(&only_enrollment,ROUTE,&list(&view["projectId"],&fake,&Value::Null),403).await;
        let only_memory=fixture(dir.path(),"memory",true).with_agent_memory();
        let view=workspace(&only_memory).await;
        assert!(view.get("agentMemoryV1").is_none());
        call(&only_memory,ROUTE,&list(&view["projectId"],&fake,&Value::Null),403).await;
        let only_notes=fixture(dir.path(),"notes",true).with_project_notes().with_local_status();
        let view=workspace(&only_notes).await;
        assert_eq!(view["projectNotesV1"],true);
        assert!(view.get("agentMemoryV1").is_none());
        call(&only_notes,ROUTE,&list(&view["projectId"],&fake,&Value::Null),403).await;

        let app=fixture(dir.path(),"owner",true).with_project_notes().with_agent_enrollment().with_agent_memory();
        let view=workspace(&app).await;
        assert_eq!(view["agentMemoryV1"],true);
        let project=&view["projectId"];let sel=selected('b',4);
        let id=enroll(&app,project,&sel).await;
        let q=list(project,&id,&sel);
        let before=unaffected(&app);
        assert_eq!(app.handle("other",post(ROUTE,&q)).await.status(),403);
        for name in [header::ORIGIN,HeaderName::from_static(MARKER),header::CONTENT_TYPE] {
            let mut wrong=post(ROUTE,&q);wrong.headers_mut().remove(name);
            assert_eq!(app.handle(WINDOW,wrong).await.status(),403);
        }
        for (name,value) in [(header::ORIGIN,"https://other.invalid"),(header::COOKIE,"dreaming_session=forged"),
            (header::AUTHORIZATION,"Bearer forbidden"),(header::CONTENT_TYPE,"text/plain")]
        {
            let mut wrong=post(ROUTE,&q);wrong.headers_mut().insert(name,HeaderValue::from_static(value));
            assert_eq!(app.handle(WINDOW,wrong).await.status(),403);
        }
        let mut duplicate=post(ROUTE,&q);duplicate.headers_mut().append(MARKER,HeaderValue::from_static("workspace"));
        assert_eq!(app.handle(WINDOW,duplicate).await.status(),403);
        assert_eq!(app.handle(WINDOW,raw(Method::GET,ROUTE,vec![])).await.status(),403);
        for key in ["scope","stamp","provider","session","prompt","ticket","body"] {
            let mut wrong=q.clone();wrong[key]=json!("unexpected");
            call(&app,ROUTE,&wrong,400).await;
        }
        let mut wrong=q.clone();wrong["enrollment"]=json!([id["agentId"],id["lifetimeId"]]);
        call(&app,ROUTE,&wrong,400).await;
        let duplicate=format!(r#"{{"operation":"list","projectId":"{}","expectedRevision":"0","expectedRevision":"0","enrollment":{},"selection":null}}"#,
            project.as_str().unwrap(),serde_json::to_string(&id).unwrap());
        assert_eq!(app.handle(WINDOW,raw(Method::POST,ROUTE,duplicate.into_bytes())).await.status(),400);
        assert_eq!(app.handle(WINDOW,raw(Method::POST,ROUTE,vec![b' ';MAX_REQUEST_BYTES+1])).await.status(),413);
        let ready=call(&app,ROUTE,&q,200).await;
        assert!(ready["canSave"].as_bool().unwrap());
        let enrollment=call(&app,ENROLLMENT,&inspect(project,&sel),200).await;
        call(&app,ROUTE,&save(project,&id,&sel,&enrollment["inspection"]["ticket"],"wrong namespace"),422).await;
        let notes=app.handle(WINDOW,post(dreaming_ui_contract::project_notes::ROUTE,
            &json!({"operation":"list","projectId":project,"expectedRevision":"0"}))).await;
        assert_eq!(notes.status(),200);
        let notes:Value=serde_json::from_slice(notes.body()).unwrap();
        call(&app,ROUTE,&save(project,&id,&sel,&notes["ticket"],"wrong namespace"),422).await;
        call(&app,ROUTE,&save(project,&id,&sel,&ready["ticket"],&"🧪".repeat(1025)),422).await;
        assert!(memory_listing(&app).notes.is_empty());
        assert!(unaffected(&app)==before);

        // Even the same actual local Host cookie in a browser-mode Router
        // cannot advertise or invoke private memory.
        let (_lease,cookie)=app.credential().await.unwrap();
        let browser=router(app.native_host.clone(),true);
        let read=Request::get("/api/v1/workspace").header(header::HOST,HOST)
            .header(header::COOKIE,cookie.clone()).body(Body::empty()).unwrap();
        let response=browser.clone().oneshot(read).await.unwrap();
        assert_eq!(response.status(),200);
        let bytes=to_bytes(response.into_body(),128*1024).await.unwrap();
        let remote:Value=serde_json::from_slice(&bytes).unwrap();
        assert!(remote.get("agentMemoryV1").is_none());
        let inner=Request::post(ROUTE).header(header::HOST,HOST).header(header::ORIGIN,ORIGIN)
            .header(header::COOKIE,cookie).header(header::CONTENT_TYPE,"application/json")
            .body(Body::from(serde_json::to_vec(&q).unwrap())).unwrap();
        assert!(!browser.oneshot(inner).await.unwrap().status().is_success());
        assert!(memory_listing(&app).notes.is_empty());
    }

    #[tokio::test]
    async fn private_agent_memory_real_owner_save_read_withdraw_prepare_and_dual_revoke() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment().with_agent_memory();
        let view=workspace(&app).await;let project=&view["projectId"];let sel=selected('b',4);
        let id=enroll(&app,project,&sel).await;
        let before=unaffected(&app);
        let wrong_selection=call(&app,ROUTE,&list(project,&id,&selected('c',4)),200).await;
        assert_eq!(wrong_selection["canSave"],false);
        call(&app,ROUTE,&save(project,&id,&selected('c',4),&wrong_selection["ticket"],"wrong"),409).await;
        let no_selection=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        assert_eq!(no_selection["canSave"],false);
        let empty=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        let body="  Chủ sở hữu 🧪\n\tprivate exact";
        let pending=save(project,&id,&sel,&empty["ticket"],body);
        let saved=call(&app,ROUTE,&pending,200).await;
        assert_eq!(saved["memoryRevision"],"1");assert_eq!(saved["liveCount"],1);
        assert_eq!(saved["ticket"],empty["ticket"]);
        call(&app,ROUTE,&pending,409).await;
        let current=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        let exact=call(&app,ROUTE,&note(project,&id,&current["ticket"],&saved["noteId"],"read"),200).await;
        assert_eq!(exact["body"],body);assert_eq!(exact["provenance"],"owner-statement");
        assert_eq!(exact["ticket"],current["ticket"]);
        let second=call(&app,ROUTE,&save(project,&id,&sel,&current["ticket"],"second statement"),200).await;
        let current=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        let removed=call(&app,ROUTE,&note(project,&id,&current["ticket"],&saved["noteId"],"withdraw"),200).await;
        assert_eq!(removed["memoryRevision"],"3");assert_eq!(removed["liveCount"],1);
        let active=call(&app,ENROLLMENT,&inspect(project,&sel),200).await;
        let managed=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        assert_eq!(managed["canSave"],false);
        // Original enrollment action refuses live memory and retires both
        // related books before attempting actual Store revoke.
        call(&app,ENROLLMENT,&enrollment_revoke(project,&id,&active["inspection"]["ticket"]),422).await;
        call(&app,ROUTE,&note(project,&id,&managed["ticket"],&second["noteId"],"read"),409).await;
        let managed=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        let snapshot=memory_listing(&app);
        let prepared=call(&app,ROUTE,&prepare(project,&id,&managed["ticket"]),200).await;
        assert_eq!(prepared["liveCount"],1);assert_eq!(prepared["memoryRevision"],"3");
        assert_eq!(prepared["consumedTicket"],managed["ticket"]);
        assert_ne!(prepared["ticket"],managed["ticket"]);
        assert!(prepared.get("notes").is_none());assert!(prepared.get("body").is_none());
        assert!(memory_listing(&app)==snapshot);
        call(&app,ROUTE,&note(project,&id,&managed["ticket"],&second["noteId"],"read"),409).await;
        call(&app,ROUTE,&note(project,&id,&prepared["ticket"],&second["noteId"],"read"),422).await;
        call(&app,ROUTE,&revoke(project,&id,&managed["ticket"],1),422).await;
        // Wrong positive count consumes a revoke-purpose token, without
        // changing either ledger. Never silently reuse it or old List.
        call(&app,ROUTE,&revoke(project,&id,&prepared["ticket"],2),409).await;
        call(&app,ROUTE,&revoke(project,&id,&prepared["ticket"],1),409).await;
        assert!(memory_listing(&app)==snapshot);
        let managed=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        let prepared=call(&app,ROUTE,&prepare(project,&id,&managed["ticket"]),200).await;
        let action=revoke(project,&id,&prepared["ticket"],1);
        let revoked=call(&app,ROUTE,&action,200).await;
        assert_eq!(revoked["withdrawnCount"],1);assert_eq!(revoked["liveCount"],0);
        assert_eq!(revoked["enrollmentEpoch"],"2");assert_eq!(revoked["memoryRevision"],"0");
        assert_eq!(revoked["enrollment"],id);assert_eq!(revoked["ticket"],prepared["ticket"]);
        call(&app,ROUTE,&action,409).await;
        call(&app,ROUTE,&list(project,&id,&Value::Null),409).await;
        let retired=call(&app,ENROLLMENT,&inspect(project,&sel),200).await;
        assert_eq!(retired["enrollmentEpoch"],"2");
        assert!(unaffected(&app)==before);
        let new_id=enroll(&app,project,&sel).await;
        assert_ne!(new_id,id);
        let empty=call(&app,ROUTE,&list(project,&new_id,&sel),200).await;
        assert_eq!(empty["enrollmentEpoch"],"3");
        assert_eq!(empty["memoryRevision"],"0");assert_eq!(empty["liveCount"],0);
        assert!(empty["notes"].as_array().unwrap().is_empty());
        assert!(unaffected(&app)==before);
    }

    #[tokio::test]
    async fn private_agent_memory_current_same_thread_continuation_and_unavailable_owner_management() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment().with_agent_memory();
        let view=workspace(&app).await;let project=&view["projectId"];let orig=selected('b',4);
        let id=enroll(&app,project,&orig).await;
        let empty=call(&app,ROUTE,&list(project,&id,&orig),200).await;
        let first=call(&app,ROUTE,&save(project,&id,&orig,&empty["ticket"],"original private"),200).await;
        let old=call(&app,ROUTE,&list(project,&id,&orig),200).await;
        drop(app);
        // Controlled fixture of a later completed ordinary Direct row in
        // the same chat. Real reopened durable Store, not a provider run or
        // a manufactured successful NativeEvent.
        let root=dir.path().join("owner-project");let data=dir.path().join("owner-data");
        let mut service=Service::open(&data,&root).unwrap();
        let mut history=service.store.chat_read::<Value>().unwrap();
        history["threads"][0]["turnId"]=json!("c".repeat(64));
        history["threads"][0]["directTip"]=json!(dreaming_providers::process::DirectTip::observed(
            "fixture-private-session","fixture-provider-turn-next").unwrap());
        history["threads"][0]["messages"].as_array_mut().unwrap().extend([
            json!({"role":"user","text":"fixture second owner row","at_ms":3}),
            json!({"role":"assistant","text":"fixture second answer","at_ms":4})
        ]);
        history["selections"]["fixture-owner-send-next"]=json!("a".repeat(64));
        history["receipts"]["fixture-owner-send-next"]=json!(dreaming_slp::sha256(b"fixture next native send"));
        service.store.chat_write(&history).unwrap();
        let app=Embedded::new(service,[b"memory-fixture";5]).unwrap().with_agent_enrollment().with_agent_memory();
        assert_eq!(workspace(&app).await["projectId"],*project);
        call(&app,ROUTE,&save(project,&id,&orig,&old["ticket"],"old host"),409).await;
        let stale=call(&app,ROUTE,&list(project,&id,&orig),200).await;
        assert_eq!(stale["canSave"],false);
        assert_eq!(stale["enrollment"],id);
        let current=selected('c',4);
        let managed=call(&app,ROUTE,&list(project,&id,&current),200).await;
        assert_eq!(managed["canSave"],true);
        let second=call(&app,ROUTE,&save(project,&id,&current,&managed["ticket"],"same lifetime new settled turn"),200).await;
        assert_eq!(second["enrollmentEpoch"],"1");
        archive(&app,project,'c',4,true).await;
        let archived=call(&app,ROUTE,&list(project,&id,&selected('c',5)),200).await;
        assert_eq!(archived["canSave"],false);
        archive(&app,project,'c',5,false).await;
        let restored=call(&app,ROUTE,&list(project,&id,&selected('c',6)),200).await;
        assert_eq!(restored["canSave"],false); // old enrollment archive epoch cannot revive
        call(&app,ROUTE,&save(project,&id,&selected('c',6),&restored["ticket"],"not allowed"),409).await;
        let managed=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        let body=call(&app,ROUTE,&note(project,&id,&managed["ticket"],&first["noteId"],"read"),200).await;
        assert_eq!(body["body"],"original private");
        call(&app,ROUTE,&note(project,&id,&managed["ticket"],&first["noteId"],"withdraw"),200).await;
        let current=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        assert_eq!(current["liveCount"],1);
        let exact=call(&app,ROUTE,&note(project,&id,&current["ticket"],&second["noteId"],"read"),200).await;
        assert_eq!(exact["body"],"same lifetime new settled turn");
        let prepared=call(&app,ROUTE,&prepare(project,&id,&current["ticket"]),200).await;
        call(&app,ROUTE,&revoke(project,&id,&prepared["ticket"],1),200).await;
    }

    #[tokio::test]
    async fn private_agent_memory_both_routes_share_actual_final_publication_gate() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment().with_agent_memory();
        let view=workspace(&app).await;let project=&view["projectId"];let sel=selected('b',4);
        let id=enroll(&app,project,&sel).await;
        let list_reply=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        let pending=save(project,&id,&sel,&list_reply["ticket"],"after publication");
        let query=inspect(project,&sel);
        // The actual C1b worker has built its issued token and returned the
        // blocking result. Pause before its outer publication, permit held.
        let (arrived,resume)=app.chat.hold_enrollment_publication_for_test();
        let (old,())=tokio::join!(
            call(&app,ENROLLMENT,&query,200),
            async {
                tokio::time::timeout(std::time::Duration::from_secs(5),arrived).await.unwrap().unwrap();
                call(&app,ROUTE,&pending,429).await;
                assert!(memory_listing(&app).notes.is_empty());
                resume.send(()).unwrap();
            }
        );
        assert_eq!(old["inspection"]["state"],"enrolled");
        let saved=call(&app,ROUTE,&pending,200).await;
        // The previously published C1b ticket was retired by accepted Save,
        // not left as a stale old revoke attempt (which would give 422).
        call(&app,ENROLLMENT,&enrollment_revoke(project,&id,&old["inspection"]["ticket"]),409).await;
        let (arrived,resume)=app.chat.hold_memory_publication_for_test();
        let q=list(project,&id,&Value::Null);
        let (managed,())=tokio::join!(
            call(&app,ROUTE,&q,200),
            async {
                tokio::time::timeout(std::time::Duration::from_secs(5),arrived).await.unwrap().unwrap();
                call(&app,ENROLLMENT,&query,429).await;
                resume.send(()).unwrap();
            }
        );
        let active=call(&app,ENROLLMENT,&query,200).await;
        // Pure inspection did not mutate either ledger. An admitted ordinary
        // revoke then refuses live rows and retires both actual books.
        call(&app,ENROLLMENT,&enrollment_revoke(project,&id,&active["inspection"]["ticket"]),422).await;
        call(&app,ROUTE,&note(project,&id,&managed["ticket"],&saved["noteId"],"read"),409).await;
        assert_eq!(memory_listing(&app).notes.len(),1);
    }

    #[tokio::test]
    async fn private_agent_memory_committed_expiry_retires_both_books_without_replay() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment().with_agent_memory();
        let view=workspace(&app).await;let project=&view["projectId"];let sel=selected('b',4);
        let id=enroll(&app,project,&sel).await;
        let old=call(&app,ENROLLMENT,&inspect(project,&sel),200).await;
        let managed=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        let before=unaffected(&app);
        let action=save(project,&id,&sel,&managed["ticket"],"committed before original expiry");
        let grant=app.grant.clone();
        app.chat.after_agent_memory_commit_for_test(move || {
            grant.lock().unwrap().issued=Instant::now()-SESSION_TTL;
        });
        call(&app,ROUTE,&action,401).await;
        let active=call(&app,ENROLLMENT,&inspect(project,&sel),200).await;
        assert_eq!(active["inspection"]["enrollment"],id);
        let actual=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        assert_eq!(actual["liveCount"],1);assert_eq!(actual["memoryRevision"],"1");
        call(&app,ROUTE,&action,409).await;
        call(&app,ENROLLMENT,&enrollment_revoke(project,&id,&old["inspection"]["ticket"]),409).await;
        let body=call(&app,ROUTE,&note(project,&id,&actual["ticket"],&actual["notes"][0]["id"],"read"),200).await;
        assert_eq!(body["body"],"committed before original expiry");
        let prepared=call(&app,ROUTE,&prepare(project,&id,&actual["ticket"]),200).await;
        let action=revoke(project,&id,&prepared["ticket"],1);
        let grant=app.grant.clone();
        app.chat.after_agent_memory_commit_for_test(move || {
            grant.lock().unwrap().issued=Instant::now()-SESSION_TTL;
        });
        call(&app,ROUTE,&action,401).await;
        let retired=call(&app,ENROLLMENT,&inspect(project,&sel),200).await;
        assert_eq!(retired["enrollmentEpoch"],"2");
        call(&app,ROUTE,&action,409).await;
        assert!(unaffected(&app)==before);
        let next=enroll(&app,project,&sel).await;
        let empty=call(&app,ROUTE,&list(project,&next,&sel),200).await;
        assert_eq!(empty["enrollmentEpoch"],"3");assert_eq!(empty["liveCount"],0);
        assert!(empty["notes"].as_array().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_agent_memory_foreign_host_and_replaced_root_cannot_read_or_mutate() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment().with_agent_memory();
        let view=workspace(&app).await;let project=&view["projectId"];let sel=selected('b',4);
        let id=enroll(&app,project,&sel).await;
        let empty=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        let saved=call(&app,ROUTE,&save(project,&id,&sel,&empty["ticket"],"private original physical"),200).await;
        let current=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        let foreign=fixture(dir.path(),"other",true).with_agent_enrollment().with_agent_memory();
        let other_view=workspace(&foreign).await;let other_id=enroll(&foreign,&other_view["projectId"],&sel).await;
        call(&foreign,ROUTE,&list(&other_view["projectId"],&id,&Value::Null),409).await;
        call(&foreign,ROUTE,&note(&other_view["projectId"],&other_id,&current["ticket"],&saved["noteId"],"read"),409).await;
        let path=dir.path().join("owner-project");let original=dir.path().join("original");
        fs::rename(&path,&original).unwrap();fs::create_dir(&path).unwrap();
        call(&app,ROUTE,&note(project,&id,&current["ticket"],&saved["noteId"],"read"),409).await;
        call(&app,ROUTE,&list(project,&id,&Value::Null),409).await;
        drop(app);
        let impostor=fixture(dir.path(),"owner",false).with_agent_enrollment().with_agent_memory();
        call(&impostor,ROUTE,&list(project,&id,&Value::Null),409).await;
        drop(impostor);
        fs::remove_dir(&path).unwrap();fs::rename(&original,&path).unwrap();
        let restored=fixture(dir.path(),"owner",false).with_agent_enrollment().with_agent_memory();
        let actual=call(&restored,ROUTE,&list(project,&id,&Value::Null),200).await;
        let note=call(&restored,ROUTE,&note(project,&id,&actual["ticket"],&saved["noteId"],"read"),200).await;
        assert_eq!(note["body"],"private original physical");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_agent_memory_held_read_rechecks_physical_root_before_publication() {
        let dir=tempfile::tempdir().unwrap();
        let app=fixture(dir.path(),"owner",true).with_agent_enrollment().with_agent_memory();
        let view=workspace(&app).await;let project=&view["projectId"];let sel=selected('b',4);
        let id=enroll(&app,project,&sel).await;
        let empty=call(&app,ROUTE,&list(project,&id,&sel),200).await;
        let body="held physical read owner-only 🧪\nsecond line";
        let saved=call(&app,ROUTE,&save(project,&id,&sel,&empty["ticket"],body),200).await;
        let current=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        let prior_stamp=memory_listing(&app).stamp;
        let read=note(project,&id,&current["ticket"],&saved["noteId"],"read");
        let path=dir.path().join("owner-project");let original=dir.path().join("held-original");
        let issued=app.grant.lock().unwrap().issued;
        let revision=*app.native_host.revisions.borrow();
        let (arrived,resume)=app.chat.hold_memory_publication_for_test();
        let (response,())=tokio::join!(
            app.handle(WINDOW,post(ROUTE,&read)),
            async {
                tokio::time::timeout(std::time::Duration::from_secs(5),arrived).await.unwrap().unwrap();
                // The worker already encoded the private Read. Only the path
                // occupant changes; no command changes pairing or revision.
                fs::rename(&path,&original).unwrap();
                fs::create_dir(&path).unwrap();
                assert!(app.fresh()==Some(true));
                assert!(app.grant.lock().unwrap().issued==issued);
                assert_eq!(*app.native_host.revisions.borrow(),revision);
                resume.send(()).unwrap();
            }
        );
        assert_eq!(response.status(),StatusCode::CONFLICT);
        assert_eq!(response.headers()[header::CACHE_CONTROL],"no-store");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        assert_eq!(response.body().as_slice(),br#"{"error":"Conflict"}"#);
        fs::remove_dir(&path).unwrap();
        fs::rename(&original,&path).unwrap();
        assert!(memory_listing(&app).stamp==prior_stamp);
        // Restoration of the actual original object does not revive the
        // denied presentation. A fresh accepted List permits an exact Read.
        let stale=app.handle(WINDOW,post(ROUTE,&read)).await;
        assert_eq!(stale.status(),StatusCode::CONFLICT);
        assert_eq!(stale.body().as_slice(),br#"{"error":"Conflict"}"#);
        let fresh=call(&app,ROUTE,&list(project,&id,&Value::Null),200).await;
        assert_eq!(fresh["memoryRevision"],current["memoryRevision"]);
        assert_eq!(fresh["liveCount"],1);
        let actual=call(&app,ROUTE,&note(project,&id,&fresh["ticket"],&saved["noteId"],"read"),200).await;
        assert_eq!(actual["body"],body);
    }
}


#[cfg(test)]
mod mission_page_admission {
    use super::*;
    use crate::service::page::ROUTE;
    use dreaming_ui_contract::{Command, Workspace};
    use serde_json::{json, Value};

    fn start(service: &mut Service, index: usize, revision: u64) -> Workspace {
        service.command(Command {
            request_id: format!("private-page-{index}"), action: "start".into(),
            project_id: service.id.clone(), mission_id: None, generation: None,
            expected_revision: Some(revision),
            payload: json!({"objective":format!("Mission tiếng Việt {index}"),"profileId":"local-planning","profileVersion":1}),
        }).unwrap()
    }

    fn fixture(n: usize) -> (tempfile::TempDir, Embedded, Workspace) {
        for key in ["DREAMING_CODEX_BIN", "DREAMING_CLAUDE_BIN", "DREAMING_COCKPIT_GRANT",
            "DREAMING_PEER_BIN", "DREAMING_TERMINAL_BIN"] {
            assert!(std::env::var_os(key).is_none(), "controlled local fixture only");
        }
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        let mut service = Service::open(&dir.path().join("data"), &project).unwrap();
        let mut full = service.view().unwrap();
        for i in 0..n {
            full = start(&mut service, i, full.revision);
        }
        // Genuine local planning changes are complete before the adapter.
        // Page requests do not invoke workspace run() or attach a scheduler.
        let app = Embedded::new(service, [b"private-page-fixture"; 5]).unwrap();
        (dir, app, full)
    }

    fn body(full: &Workspace, limit: usize, cursor: Value) -> Value {
        json!({"projectId":full.project_id,"expectedRevision":full.revision.to_string(),
               "limit":limit,"cursor":cursor})
    }

    fn raw(method: Method, uri: &str, bytes: Vec<u8>) -> Request<Vec<u8>> {
        Request::builder().method(method).uri(uri)
            .header(header::ORIGIN, ORIGIN).header(header::CONTENT_TYPE, "application/json")
            .header(MARKER, "workspace").body(bytes).unwrap()
    }

    fn post(input: &Value) -> Request<Vec<u8>> {
        raw(Method::POST, &format!("dreaming://localhost{ROUTE}"), serde_json::to_vec(input).unwrap())
    }

    fn inner(input: &Value, cookie: Option<HeaderValue>, mime: &'static str) -> Request<Body> {
        let mut req = Request::post(ROUTE).header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN).header(MARKER, "workspace")
            .header(header::CONTENT_TYPE, mime);
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        req.body(Body::from(serde_json::to_vec(input).unwrap())).unwrap()
    }

    async fn call(app: &Embedded, input: &Value, expected: u16) -> Value {
        let reply = app.handle(WINDOW, post(input)).await;
        assert_eq!(reply.status().as_u16(), expected);
        assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
        assert!(!reply.headers().contains_key(header::SET_COOKIE));
        assert!(!reply.headers().contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
        if expected == 200 {
            serde_json::from_slice(reply.body()).unwrap()
        } else {
            assert!(!reply.body().windows(b"beforeMissionId".len()).any(|w|w==b"beforeMissionId"));
            Value::Null
        }
    }

    fn unchanged(app: &Embedded) -> (Workspace, Vec<u8>) {
        let service = app.service.lock().unwrap();
        (service.view().unwrap(), fs::read(service.data.join("dreaming.sqlite3")).unwrap())
    }

    #[tokio::test]
    async fn private_page_is_a_fresh_bounded_owner_read_and_not_a_workspace_replacement() {
        let (_dir, app, full) = fixture(70);
        let before = unchanged(&app);
        let first = call(&app, &body(&full,64,Value::Null),200).await;
        let mut keys: Vec<_> = first.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["next","projectId","revision","rows","totalMissions"]);
        assert_eq!(first["projectId"],full.project_id);
        assert_eq!(first["revision"],full.revision.to_string());
        assert_eq!(first["totalMissions"],70);
        assert_eq!(first["rows"],serde_json::to_value(&full.missions[..64]).unwrap());
        assert_eq!(first["next"]["beforeMissionId"],full.missions[63].id);
        assert_eq!(first["next"]["revision"],full.revision.to_string());
        assert_eq!(first["next"]["projectId"],full.project_id);
        let second = call(&app,&body(&full,64,first["next"].clone()),200).await;
        assert_eq!(second["rows"],serde_json::to_value(&full.missions[64..]).unwrap());
        assert_eq!(second["next"],Value::Null);
        let cursor = json!({"projectId":full.project_id,"revision":full.revision.to_string(),
                            "beforeMissionId":full.missions[69].id});
        let final_page = call(&app,&body(&full,64,cursor),200).await;
        assert_eq!(final_page["rows"],json!([]));
        assert_eq!(final_page["totalMissions"],70);
        assert_eq!(final_page["next"],Value::Null);
        let again = call(&app,&body(&full,64,Value::Null),200).await;
        assert_eq!(again,first);
        // Exact durable bytes/revision and full owner projection unchanged.
        assert!(unchanged(&app)==before);
    }

    #[tokio::test]
    async fn private_page_rejects_untrusted_transport_and_rotates_only_a_real_admitted_session() {
        let (_dir, app, full) = fixture(2);
        let input = body(&full,1,Value::Null);
        let before = unchanged(&app);
        let uri = format!("dreaming://localhost{ROUTE}");
        assert_eq!(app.handle("other-window",post(&input)).await.status(),403);
        for method in [Method::GET,Method::DELETE,Method::OPTIONS] {
            assert_eq!(app.handle(WINDOW,raw(method,&uri,vec![])).await.status(),403);
        }
        for bad in [
            format!("https://dreaming.localhost{ROUTE}"),
            format!("dreaming://localhost:80{ROUTE}"),
            format!("dreaming://other.invalid{ROUTE}"),
            format!("{uri}?project=other"),
        ] {
            assert_eq!(app.handle(WINDOW,raw(Method::POST,&bad,serde_json::to_vec(&input).unwrap())).await.status(),403);
        }
        let mut no_marker = post(&input);
        no_marker.headers_mut().remove(MARKER);
        assert_eq!(app.handle(WINDOW,no_marker).await.status(),403);
        let mut no_origin = post(&input);
        no_origin.headers_mut().remove(header::ORIGIN);
        assert_eq!(app.handle(WINDOW,no_origin).await.status(),403);
        for (k,v) in [
            ("cookie","untrusted=1"),("authorization","Basic"),("proxy-authorization","Basic"),
            ("origin","null"),("host","other"),("sec-fetch-site","cross-site"),
            ("content-type","text/plain"),(MARKER,"workspace"),
        ] {
            let mut req=post(&input);
            req.headers_mut().append(k,HeaderValue::from_static(v));
            assert_eq!(app.handle(WINDOW,req).await.status(),403);
        }
        let mut wrong_mime=post(&input);
        wrong_mime.headers_mut().insert(header::CONTENT_TYPE,HeaderValue::from_static("text/plain"));
        assert_eq!(app.handle(WINDOW,wrong_mime).await.status(),403);
        assert_eq!(app.handle(WINDOW,raw(Method::POST,&uri,vec![b' ';128*1024+1])).await.status(),413);
        assert!(app.grant.lock().unwrap().session.is_none());
        // Direct private router: renderer headers alone are not credentials.
        assert_eq!(app.app.clone().oneshot(inner(&input,None,"application/json")).await.unwrap().status(),401);
        let first=call(&app,&input,200).await;
        let previous={
            let mut grant=app.grant.lock().unwrap();
            let previous=grant.session.clone().unwrap();
            grant.issued-=SESSION_TTL;
            previous
        };
        let fresh=call(&app,&input,200).await;
        assert_eq!(fresh,first);
        let current=app.grant.lock().unwrap().session.clone().unwrap();
        assert!(current!=previous);
        let response_bytes=serde_json::to_vec(&fresh).unwrap();
        for secret in [&previous,&current] {
            assert!(!response_bytes.windows(secret.len()).any(|w|w==secret.as_bytes()));
        }
        let old_cookie=HeaderValue::from_str(&format!("dreaming_session={previous}")).unwrap();
        let new_cookie=HeaderValue::from_str(&format!("dreaming_session={current}")).unwrap();
        assert_eq!(app.app.clone().oneshot(inner(&input,Some(old_cookie),"application/json")).await.unwrap().status(),401);
        assert_eq!(app.app.clone().oneshot(inner(&input,Some(new_cookie.clone()),"text/plain")).await.unwrap().status(),415);
        // Even valid native-cookie authority cannot make this path exist in
        // the browser-mode router. No external browser/provider is invoked.
        let browser=router(app.native_host.clone(),true);
        assert_eq!(browser.oneshot(inner(&input,Some(new_cookie),"application/json")).await.unwrap().status(),405);
        assert!(unchanged(&app)==before);
    }

    #[tokio::test]
    async fn private_page_requires_canonical_exact_revision_and_rejects_malformed_or_foreign_cursor() {
        let (_dir, app, full) = fixture(2);
        let before=unchanged(&app);
        let first=call(&app,&body(&full,1,Value::Null),200).await;
        let valid=body(&full,1,first["next"].clone());
        let uri=format!("dreaming://localhost{ROUTE}");
        for bytes in [b"{}".to_vec(),b"[]".to_vec(),b"not JSON".to_vec(),
            format!(r#"{{"projectId":"{}","expectedRevision":"{}","expectedRevision":"{}","limit":1}}"#,full.project_id,full.revision,full.revision).into_bytes()] {
            assert_eq!(app.handle(WINDOW,raw(Method::POST,&uri,bytes)).await.status(),400);
        }
        // Well-formed positional arrays must not stand in for either
        // strict named object. Keep duplicate cursor keys visible to serde.
        let positional_root=json!([full.project_id,full.revision.to_string(),1,valid["cursor"]]);
        call(&app,&positional_root,400).await;
        let mut positional_cursor=valid.clone();
        positional_cursor["cursor"]=json!([full.project_id,full.revision.to_string(),valid["cursor"]["beforeMissionId"]]);
        call(&app,&positional_cursor,400).await;
        let duplicate_cursor=format!(r#"{{"projectId":"{}","expectedRevision":"{}","limit":1,"cursor":{{"projectId":"{}","revision":"{}","revision":"{}","beforeMissionId":"{}"}}}}"#,
            full.project_id,full.revision,full.project_id,full.revision,full.revision,
            valid["cursor"]["beforeMissionId"].as_str().unwrap());
        assert_eq!(app.handle(WINDOW,raw(Method::POST,&uri,duplicate_cursor.into_bytes())).await.status(),400);
        let duplicate_null_cursor=format!(r#"{{"projectId":"{}","expectedRevision":"{}","limit":1,"cursor":null,"cursor":null}}"#,full.project_id,full.revision);
        assert_eq!(app.handle(WINDOW,raw(Method::POST,&uri,duplicate_null_cursor.into_bytes())).await.status(),400);
        for revision in [json!(full.revision),json!(null),json!(""),json!("00"),json!("+1"),json!(" 1"),json!("18446744073709551616")] {
            let mut wrong=valid.clone();wrong["expectedRevision"]=revision;
            call(&app,&wrong,400).await;
        }
        for limit in [json!(0),json!(65),json!(-1),json!("1")] {
            let mut wrong=valid.clone();wrong["limit"]=limit;call(&app,&wrong,400).await;
        }
        let mut unknown=valid.clone();unknown["actor"]=json!("untrusted");call(&app,&unknown,400).await;
        let mut unknown=valid.clone();unknown["cursor"]["grant"]=json!("untrusted");call(&app,&unknown,400).await;
        let mut wrong=valid.clone();wrong["cursor"]["revision"]=json!(full.revision);call(&app,&wrong,400).await;
        let mut wrong=valid.clone();wrong["cursor"]["beforeMissionId"]=json!("bad\0");call(&app,&wrong,400).await;
        let mut wrong=valid.clone();wrong["expectedRevision"]=json!("9007199254740993");call(&app,&wrong,409).await;
        let mut wrong=valid.clone();wrong["cursor"]["beforeMissionId"]=json!("missing");call(&app,&wrong,409).await;
        let mut wrong=valid.clone();wrong["projectId"]=json!("foreign-project");call(&app,&wrong,422).await;
        let mut wrong=valid.clone();wrong["cursor"]["projectId"]=json!("foreign-project");call(&app,&wrong,422).await;
        assert!(unchanged(&app)==before);
    }

    #[tokio::test]
    async fn private_page_refuses_held_old_selection_revision_then_reads_exact_older_id() {
        let (_dir,app,full)=fixture(70);
        let selected=full.missions.last().unwrap().id.clone();
        let first=call(&app,&body(&full,64,Value::Null),200).await;
        assert!(first["rows"].as_array().unwrap().iter().all(|r|r["id"]!=selected));
        let held=body(&full,64,first["next"].clone());
        let newer={
            let mut service=app.service.lock().unwrap();
            start(&mut service,70,full.revision)
        };
        let before=unchanged(&app);
        assert_eq!(newer.revision,full.revision+1);
        call(&app,&held,409).await;
        let mut forged=held.clone();forged["expectedRevision"]=json!(newer.revision.to_string());
        call(&app,&forged,409).await;
        // A first-page request must also carry the accepted current revision.
        call(&app,&body(&full,64,Value::Null),409).await;
        let refreshed=call(&app,&body(&newer,64,Value::Null),200).await;
        let next=call(&app,&body(&newer,64,refreshed["next"].clone()),200).await;
        assert_eq!(next["rows"],serde_json::to_value(&newer.missions[64..]).unwrap());
        assert_eq!(next["rows"].as_array().unwrap().iter().filter(|r|r["id"]==selected).count(),1);
        assert!(unchanged(&app)==before);
    }


    #[tokio::test]
    async fn private_page_marker_only_on_authorized_full_workspace_readback() {
        let (_dir,app,direct)=fixture(1);
        assert!(!direct.mission_page_v1);
        assert!(serde_json::to_value(&direct).unwrap().get("missionPageV1").is_none());
        let fetched=app.handle(WINDOW,Request::get("dreaming://localhost/api/v1/workspace")
            .header(MARKER,"workspace").body(vec![]).unwrap()).await;
        assert_eq!(fetched.status(),200);
        let fetched_wire:Value=serde_json::from_slice(fetched.body()).unwrap();
        assert_eq!(fetched_wire["missionPageV1"],true);
        let full:Workspace=serde_json::from_value(fetched_wire).unwrap();
        assert!(full.mission_page_v1);
        assert_eq!(full.project_id,direct.project_id);
        assert_eq!(full.revision,direct.revision);

        // A genuine ordinary local-planning owner command returns another
        // complete private readback, not a paging grant or new command.
        let cmd=json!({"requestId":"marker-local-start","action":"start","projectId":full.project_id,
            "expectedRevision":full.revision,"payload":{"objective":"Marker fixture",
            "profileId":"local-planning","profileVersion":1}});
        let after=app.handle(WINDOW,raw(Method::POST,"dreaming://localhost/api/v1/commands",
            serde_json::to_vec(&cmd).unwrap())).await;
        assert_eq!(after.status(),200);
        let after_wire:Value=serde_json::from_slice(after.body()).unwrap();
        assert_eq!(after_wire["missionPageV1"],true);
        let after:Workspace=serde_json::from_value(after_wire).unwrap();
        assert_eq!(after.revision,full.revision+1);
        assert_eq!(after.missions.len(),full.missions.len()+1);
        assert!(after.mission_page_v1);
        let before=unchanged(&app);
        assert!(!before.0.mission_page_v1);
        assert!(serde_json::to_value(&before.0).unwrap().get("missionPageV1").is_none());
        assert_eq!(before.0.missions,after.missions);
        let request=body(&after,1,Value::Null);
        let page=call(&app,&request,200).await;
        assert!(page.get("missionPageV1").is_none());
        assert_eq!(page["rows"],serde_json::to_value(&after.missions[..1]).unwrap());
        // Supplying the presentation marker is neither valid typed input
        // nor a way to manufacture authority for this route.
        let mut spoof=request.clone();spoof["missionPageV1"]=json!(true);
        call(&app,&spoof,400).await;
        assert!(unchanged(&app)==before);
    }

    #[tokio::test]
    async fn ordinary_browser_pairing_cannot_use_the_private_page_route() {
        // Exercise application(), not only a browser-mode view of the
        // embedded host. A real generated loopback pairing code is consumed
        // by the ordinary browser pair route; no listener/socket is started.
        let dir=tempfile::tempdir().unwrap();
        let project=dir.path().join("browser-project");
        let data=dir.path().join("browser-data");
        fs::create_dir(&project).unwrap();
        for name in ["index.html","app.css","boot.js","dreaming_web.js","dreaming_web_bg.wasm"] {
            fs::write(dir.path().join(name),b"browser-fixture").unwrap();
        }
        let service=Service::open(&data,&project).unwrap();
        let (browser,code)=crate::application(service,dir.path(),39123).unwrap();
        const WEB_HOST:&str="127.0.0.1:39123";
        const WEB_ORIGIN:&str="http://127.0.0.1:39123";
        let paired=browser.clone().oneshot(Request::post("/api/v1/pair")
            .header(header::HOST,WEB_HOST).header(header::ORIGIN,WEB_ORIGIN)
            .header(header::CONTENT_TYPE,"application/json")
            .body(Body::from(serde_json::to_vec(&json!({"token":code})).unwrap())).unwrap())
            .await.unwrap();
        assert_eq!(paired.status(),200);
        let set_cookie=paired.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap();
        assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict"));
        let mut cookie=HeaderValue::from_str(set_cookie.split(';').next().unwrap()).unwrap();
        cookie.set_sensitive(true);
        drop(paired);
        let accepted=browser.clone().oneshot(Request::get("/api/v1/workspace")
            .header(header::HOST,WEB_HOST).header(header::COOKIE,cookie.clone())
            .body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(accepted.status(),200);
        let fetched=to_bytes(accepted.into_body(),128*1024).await.unwrap();
        let fetched_wire:Value=serde_json::from_slice(&fetched).unwrap();
        assert!(fetched_wire.get("missionPageV1").is_none());
        let full:Workspace=serde_json::from_value(fetched_wire).unwrap();
        assert!(!full.mission_page_v1);
        // Ordinary authenticated browser command receipts stay full and
        // omit the private presentation flag too.
        let cmd=json!({"requestId":"browser-marker-start","action":"start","projectId":full.project_id,
            "expectedRevision":full.revision,"payload":{"objective":"Browser marker fixture",
            "profileId":"local-planning","profileVersion":1}});
        let written=browser.clone().oneshot(Request::post("/api/v1/commands")
            .header(header::HOST,WEB_HOST).header(header::ORIGIN,WEB_ORIGIN)
            .header(header::COOKIE,cookie.clone()).header(header::CONTENT_TYPE,"application/json")
            .body(Body::from(serde_json::to_vec(&cmd).unwrap())).unwrap()).await.unwrap();
        assert_eq!(written.status(),200);
        let written_wire:Value=serde_json::from_slice(&to_bytes(written.into_body(),128*1024).await.unwrap()).unwrap();
        assert!(written_wire.get("missionPageV1").is_none());
        let written:Workspace=serde_json::from_value(written_wire).unwrap();
        assert!(!written.mission_page_v1);
        assert_eq!(written.revision,full.revision+1);
        assert_eq!(written.missions.len(),full.missions.len()+1);
        let before=fs::read(data.join("dreaming.sqlite3")).unwrap();
        let input=body(&written,1,Value::Null);
        // Same-origin marker is not a grant. Even actual valid browser auth
        // cannot make this private-only path exist on application().
        for (auth,expected) in [(None,401),(Some(cookie),405)] {
            let mut req=Request::post(ROUTE)
                .header(header::HOST,WEB_HOST).header(header::ORIGIN,WEB_ORIGIN)
                .header(header::CONTENT_TYPE,"application/json").header(MARKER,"workspace");
            if let Some(c)=auth {req=req.header(header::COOKIE,c);}
            let denied=browser.clone().oneshot(req.body(Body::from(serde_json::to_vec(&input).unwrap())).unwrap())
                .await.unwrap();
            assert_eq!(denied.status().as_u16(),expected);
            assert_eq!(denied.headers()[header::CACHE_CONTROL],"no-store");
            assert!(!denied.headers().contains_key(header::SET_COOKIE));
            let bytes=to_bytes(denied.into_body(),4096).await.unwrap();
            let error:Value=serde_json::from_slice(&bytes).unwrap();
            assert!(error.get("rows").is_none());
            assert!(error.get("next").is_none());
        }
        assert_eq!(fs::read(data.join("dreaming.sqlite3")).unwrap(),before);
    }

    #[tokio::test]
    async fn admitted_private_page_body_held_past_expiry_or_revocation_returns_no_rows() {
        for revoke in [false,true] {
            let (_dir,app,full)=fixture(2);
            let input=body(&full,1,Value::Null);
            let first=call(&app,&input,200).await;
            let before=unchanged(&app);
            let (lease,cookie)=app.credential().await.unwrap();
            let payload=Bytes::from(serde_json::to_vec(&input).unwrap());
            let (entered_tx,entered_rx)=tokio::sync::oneshot::channel();
            let (release_tx,release_rx)=tokio::sync::oneshot::channel();
            // A real inner-router request with a gated request stream. The
            // Bytes extractor cannot poll the stream until guard() admitted
            // the valid cookie and route. No production hook is necessary.
            let gated=Body::from_stream(futures_util::stream::once(async move {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Ok::<Bytes,std::io::Error>(payload)
            }));
            let req=Request::post(ROUTE).header(header::HOST,HOST)
                .header(header::ORIGIN,ORIGIN).header(header::CONTENT_TYPE,"application/json")
                .header(header::COOKIE,cookie).body(gated).unwrap();
            let held=tokio::spawn(app.app.clone().oneshot(req));
            tokio::time::timeout(Duration::from_secs(5),entered_rx).await.unwrap().unwrap();
            assert!(!held.is_finished());
            // Deterministically change the existing authority only after
            // admission, while the request cannot yet complete. Expiry uses
            // the actual session clock; revocation emulates the existing
            // session becoming absent. Keep the native lease held.
            {
                let mut grant=app.grant.lock().unwrap();
                if revoke {grant.session=None;}
                else {grant.issued-=SESSION_TTL;}
            }
            release_tx.send(()).unwrap();
            let denied=tokio::time::timeout(Duration::from_secs(5),held).await.unwrap().unwrap().unwrap();
            assert_eq!(denied.status(),401);
            assert_eq!(denied.headers()[header::CACHE_CONTROL],"no-store");
            assert!(!denied.headers().contains_key(header::SET_COOKIE));
            let bytes=to_bytes(denied.into_body(),4096).await.unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(),json!({"error":"Unauthorized"}));
            assert!(unchanged(&app)==before);
            drop(lease);
            // Only the next explicit valid Embedded request rotates and
            // obtains the same exact owner read. No automatic replay/mutation.
            assert_eq!(call(&app,&input,200).await,first);
            assert!(unchanged(&app)==before);
        }
    }
}
