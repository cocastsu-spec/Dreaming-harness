//! Private transport for one app-owned WebView2. Not a network handler:
//! never expose the bridge through a listener or a general IPC command.
//! Only the native process owns the Router and the grant for its database.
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
                    | native::fork_draft::ROUTE
                    | "/api/v1/chat/send"
                    | "/api/v1/chat/title"
                    | "/api/v1/chat/pin"
                    | "/api/v1/chat/archive"
                    | "/api/v1/chat/interrupt"
                    | "/api/v1/chat/approval"
                    | native::project_knowledge::ROUTE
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
