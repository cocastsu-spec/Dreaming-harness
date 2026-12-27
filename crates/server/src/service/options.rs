//! The editor resolves owner-only choices on demand. Never wait for Git
//! under the service lock, and recheck the router grant at response time.
#[cfg(feature = "desktop")]
mod skills;
use super::*;
use crate::native::profile;
use crate::{response, Host};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    Json,
};
use dreaming_providers::{Provider, Readiness};
use dreaming_slp::checkout::{Inventory, LinkedOptions, OwnershipReceipt, ReadError};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct List {
    #[serde(default)]
    discover_local_codex: bool,
    #[serde(default)]
    list_installed_skills: bool,
    // Absent is ordinary editor discovery. Explicit null must not silently
    // fall through to an unrelated Git or CLI operation.
    #[serde(default, deserialize_with = "desktop_selector")]
    check_desktop_profile: Option<profile::Selection>,
    project_id: String,
    expected_revision: u64,
}

fn desktop_selector<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<profile::Selection>, D::Error> {
    profile::Selection::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Create {
    project_id: String,
    expected_revision: u64,
    request_id: String,
    expected_base_commit: Option<String>,
    expected_base_ref: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InventoryQuery {
    project_id: String,
    expected_revision: u64,
    #[serde(default)]
    preview_cleanup: bool,
}

pub(crate) async fn inventory(
    State(host): State<Host>,
    headers: HeaderMap,
    Json(input): Json<InventoryQuery>,
) -> Response {
    let Ok(permit) = host.option_readers.clone().try_acquire_owned() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    let pairing = host.pairing.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        // An in-flight registered checkout creation never becomes a half-row.
        // A competing explicit read gets a conflict instead of waiting.
        let _writer = host
            .worktree_writer
            .try_lock()
            .map_err(|_| Error::Conflict)?;
        let query = List {
            discover_local_codex: false,
            list_installed_skills: false,
            check_desktop_profile: None,
            project_id: input.project_id,
            expected_revision: input.expected_revision,
        };
        let path = {
            let service = host.service.lock().map_err(|_| Error::Invalid)?;
            service.match_options(&query)?;
            service.path.clone()
        };
        let path = Path::new(&path);
        let anchor = same_file::Handle::from_path(path).ok();
        let exe = anchor.as_ref().and_then(|_| local_git(path));
        let mut inventory = exe
            .as_ref()
            .and_then(|exe| Inventory::inspect(exe, path).ok());
        if let (Some(list), Some(exe)) = (inventory.as_mut(), exe) {
            let (receipts, active, profile_claims) = {
                let service = host.service.lock().map_err(|_| Error::Invalid)?;
                service.match_options(&query)?;
                let mut receipts = std::collections::BTreeMap::new();
                for id in list.linked_ids() {
                    if let Some(record) = service
                        .store
                        .linked_checkout_receipt::<OwnershipReceipt>(id)?
                    {
                        receipts.insert(id.to_owned(), record);
                    }
                }
                let active =
                    input.preview_cleanup && (!host.native.idle() || !service.can_rebind());
                let profile_claims = if input.preview_cleanup {
                    service
                        .chat_profiles()?
                        .current_worktree_claims()
                        .map(str::to_owned)
                        .collect()
                } else {
                    Default::default()
                };
                (receipts, active, profile_claims)
            };
            list.review(
                &exe,
                path,
                &receipts,
                input.preview_cleanup,
                active,
                &profile_claims,
            );
        }
        let service = host.service.lock().map_err(|_| Error::Invalid)?;
        service.match_options(&query)?;
        if anchor != same_file::Handle::from_path(path).ok() {
            return Err(Error::Conflict);
        }
        if input.preview_cleanup && (!host.native.idle() || !service.can_rebind()) {
            if let Some(list) = inventory.as_mut() {
                list.fence_activity();
            }
        }
        Ok(json!({
            "projectId": query.project_id,
            "revision": query.expected_revision,
            "inventory": inventory,
        }))
    })
    .await;
    if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    response(result)
}

pub(crate) async fn list(
    State(host): State<Host>,
    headers: HeaderMap,
    Json(mut input): Json<List>,
) -> Response {
    if input.list_installed_skills {
        #[cfg(feature = "desktop")]
        return skills::list(host, headers, input).await;
        #[cfg(not(feature = "desktop"))]
        return crate::problem(StatusCode::UNPROCESSABLE_ENTITY);
    }
    if let Some(selection) = input.check_desktop_profile.take() {
        if input.discover_local_codex {
            return crate::problem(StatusCode::UNPROCESSABLE_ENTITY);
        }
        return desktop(host, headers, input, selection).await;
    }
    if !input.discover_local_codex {
        // A read admitted at the HTTP guard can outlive its original
        // pairing while the real Git/options projection finishes. As for
        // inventory and the other read-only options, authorize publication
        // again with that same original cookie, not a later session.
        let pairing = host.pairing.clone();
        let reply = options(host, input, None).await;
        if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
            return crate::problem(StatusCode::UNAUTHORIZED);
        }
        return reply;
    }
    // This is a separate, explicitly requested projection. Merely opening a
    // profile or creating a worktree must never spawn the native CLI.
    static DISCOVERY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let Ok(slot) = DISCOVERY.try_acquire() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    let pairing = host.pairing.clone();
    let result = tokio::spawn(async move {
        // Keep the slot through cleanup even when the HTTP reader disconnects.
        let _slot = slot;
        let (project, data, runtime) = {
            let service = host.service.lock().map_err(|_| Error::Invalid)?;
            service.match_options(&input)?;
            (
                service.path.clone(),
                service.data.clone(),
                service.runtime.clone(),
            )
        };
        let catalog = runtime.local_codex_models(Path::new(&project), &data).await;
        let service = host.service.lock().map_err(|_| Error::Invalid)?;
        service.match_options(&input)?;
        if !service.runtime.same_codex_binding(&runtime) {
            return Err(Error::Conflict);
        }
        Ok(json!({
            "projectId": input.project_id,
            "revision": input.expected_revision,
            "localCodex": catalog,
        }))
    })
    .await;
    if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    response(result)
}

// A check never configures or starts a provider. Resolve saved skills
// outside the service lock; revision and pairing still gate the reply.
async fn desktop(
    host: Host,
    headers: HeaderMap,
    input: List,
    selection: profile::Selection,
) -> Response {
    let Ok(permit) = host.option_readers.clone().try_acquire_owned() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    let pairing = host.pairing.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (profiles, data, runtime) = {
            let service = host.service.lock().map_err(|_| Error::Invalid)?;
            service.match_options(&input)?;
            (service.chat_profiles()?, service.data.clone(), service.native_runtime())
        };
        let report = profile::diagnose(&profiles, &data, &selection, runtime.available(Provider::Codex))?;
        let service = host.service.lock().map_err(|_| Error::Invalid)?;
        service.match_options(&input)?;
        Ok(json!({"projectId":input.project_id,"revision":input.expected_revision,"desktopProfile":report}))
    }).await;
    if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    response(result)
}

pub(crate) async fn create(State(host): State<Host>, Json(input): Json<Create>) -> Response {
    if input.expected_base_ref.is_some() && input.expected_base_commit.is_none() {
        return crate::problem(StatusCode::UNPROCESSABLE_ENTITY);
    }
    options(
        host,
        List {
            discover_local_codex: false,
            list_installed_skills: false,
            check_desktop_profile: None,
            project_id: input.project_id.clone(),
            expected_revision: input.expected_revision,
        },
        Some(input),
    )
    .await
}

impl Service {
    fn match_options(&self, input: &List) -> Result<(), Error> {
        if self.id != input.project_id || *self.revisions.borrow() != input.expected_revision {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn runtime(&self, provider: Provider, label: &str) -> Value {
        if provider == Provider::Codex && self.runtime.available(provider) {
            return json!({"id":provider,"label":label,"status":"cli_configured","available":true});
        }
        let readiness = self.clients.readiness(provider);
        // A configured native Claude CLI serves restricted direct chat. It
        // does not establish a profile transport, and must not look missing
        // simply because its owner-pinned binary is not on PATH.
        if provider == Provider::Claude
            && readiness != Readiness::Ready
            && self.runtime.available(provider)
        {
            return json!({"id":provider,"label":label,"status":"cli_chat_only","available":false});
        }
        let status = match readiness {
            Readiness::NotDetected => "not_detected",
            Readiness::NotApproved => "not_approved",
            Readiness::Disconnected => "disconnected",
            Readiness::Ready => "transport_ready",
        };
        json!({"id":provider,"label":label,"status":status,"available":status=="transport_ready"})
    }
}

fn local_git(project: &Path) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .filter_map(|dir| {
            dir.join(format!("git{}", std::env::consts::EXE_SUFFIX))
                .canonicalize()
                .ok()
        })
        .find(|exe| exe.is_file() && !exe.starts_with(project))
}

async fn options(host: Host, input: List, create: Option<Create>) -> Response {
    // Bound editor-specific subprocesses even if a reader closes a tab.
    // The independent explicit checkout writer has its own single slot.
    let permit = if create.is_none() {
        let Ok(permit) = host.option_readers.clone().try_acquire_owned() else {
            return crate::problem(axum::http::StatusCode::TOO_MANY_REQUESTS);
        };
        Some(permit)
    } else {
        None
    };
    response(
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _writer = create
                .as_ref()
                .map(|_| host.worktree_writer.try_lock().map_err(|_| Error::Conflict))
                .transpose()?;
            let (project, data) = {
                let service = host.service.lock().map_err(|_| Error::Invalid)?;
                service.match_options(&input)?;
                (service.path.clone(), service.data.clone())
            };
            let project = Path::new(&project);
            let options = local_git(project).map(|exe| {
                LinkedOptions::inspect_from(
                    &exe,
                    project,
                    &data,
                    create.as_ref().map(|c| c.request_id.as_str()),
                    create
                        .as_ref()
                        .and_then(|c| c.expected_base_commit.as_deref()),
                    create.as_ref().and_then(|c| c.expected_base_ref.as_deref()),
                )
                .map_err(|e| {
                    if e == ReadError::Changed {
                        Error::Conflict
                    } else {
                        Error::Rejected("worktree unavailable")
                    }
                })
            });
            let options = match (options, create.is_some()) {
                (Some(Ok(result)), _) => result,
                (Some(Err(err)), true) => return Err(err),
                (None, true) => return Err(Error::Rejected("worktree unavailable")),
                (_, false) => LinkedOptions::default(),
            };
            let mut service = host.service.lock().map_err(|_| Error::Invalid)?;
            service.match_options(&input)?;
            if let Some(receipt) = options.ownership_receipt() {
                service
                    .store
                    .record_linked_checkout(receipt.id(), receipt)?;
            }
            let mut result = serde_json::to_value(options)?;
            result["projectId"] = json!(input.project_id);
            result["revision"] = json!(input.expected_revision);
            result["router"] = serde_json::to_value(service.router_view())?;
            result["runtimes"] = json!([
                {"id":"planning","label":"Local planning","available":true,"status":"local"},
                service.runtime(Provider::Codex,"Codex"),service.runtime(Provider::Claude,"Claude")
            ]);
            Ok(result)
        })
        .await,
    )
}

// Exercise the real router guard, ordinary options handler and blocking
// read. The request must be admitted before its original pairing retires.
#[cfg(test)]
mod ordinary_options_expiry_tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{header, HeaderValue, Request},
    };
    use std::{
        sync::{mpsc, Arc, Mutex},
        time::{Duration, Instant},
    };
    use tower::ServiceExt;

    const AUTHORITY: &str = "127.0.0.1:39129";
    const ORIGIN: &str = "http://127.0.0.1:39129";

    fn post(path: &str, body: Value, cookie: Option<&HeaderValue>) -> Request<Body> {
        let mut request = Request::post(path)
            .header(header::HOST, AUTHORITY)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie.clone());
        }
        request.body(Body::from(body.to_string())).unwrap()
    }

    fn state(host: &Host) -> (u64, Vec<u8>, Vec<u8>) {
        let service = host.service.lock().unwrap();
        let snapshot = service.store.read::<super::super::Project>().unwrap();
        let chat: Value = service.store.chat_read().unwrap();
        (snapshot.revision, serde_json::to_vec(&snapshot.state).unwrap(),
         serde_json::to_vec(&chat).unwrap())
    }

    #[derive(Clone, Copy, Debug)]
    enum Boundary {
        Keep,
        Expire,
        Revoke,
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ordinary_profile_options_rechecks_the_original_pairing_after_real_read() {
        // No provider path, peer identity or deployment is consulted for this
        // disposable router. Fail the fixture precondition instead of
        // inspecting a configured executable or changing the process env.
        for name in ["DREAMING_CODEX_BIN", "DREAMING_CLAUDE_BIN", "DREAMING_PEER_BIN"] {
            assert!(std::env::var_os(name).is_none(), "isolated provider-free test required");
        }
        for boundary in [Boundary::Keep, Boundary::Expire, Boundary::Revoke] {
            let tmp = tempfile::tempdir().unwrap();
            let project = tmp.path().join("options-project");
            std::fs::create_dir(&project).unwrap();
            let service = Service::open(&tmp.path().join("data"), &project).unwrap();
            let current = service.view().unwrap();
            let code = crate::key().unwrap();
            // Reuse the real router with a test-owned isolated Host. Avoid
            // host() deployment discovery entirely; this fixture has no
            // assets, externally configured Cockpit reader or provider.
            let host = Host {
                native: crate::native::Chat::new(&service).unwrap(),
                #[cfg(feature = "desktop")]
                knowledge_root: None,
                worktree_writer: Arc::new(Mutex::new(())),
                option_readers: Arc::new(tokio::sync::Semaphore::new(4)),
                revisions: service.subscribe(),
                subscribers: Arc::new(tokio::sync::Semaphore::new(crate::events::MAX_STREAMS)),
                service: Arc::new(Mutex::new(service)),
                authority: AUTHORITY.into(),
                origin: ORIGIN.into(),
                assets: Arc::new(Default::default()),
                pairing: Arc::new(Mutex::new(crate::Pairing {
                    code: Some(code.clone()), session: None, issued: Instant::now(),
                })),
            };
            let app = crate::router(host.clone(), true);
            let paired = app.clone().oneshot(post("/api/v1/pair", json!({"token":code}), None))
                .await.unwrap();
            assert_eq!(paired.status(), StatusCode::OK);
            let raw = paired.headers()[header::SET_COOKIE].to_str().unwrap();
            let mut cookie = HeaderValue::from_str(raw.split(';').next().unwrap()).unwrap();
            cookie.set_sensitive(true);
            drop(paired);
            let query = json!({"projectId":current.project_id,"expectedRevision":current.revision});
            let unchanged = state(&host);
            let baseline = app.clone().oneshot(post("/api/v1/profile-options", query.clone(), Some(&cookie)))
                .await.unwrap();
            assert_eq!(baseline.status(),StatusCode::OK);
            let baseline: Value = serde_json::from_slice(&to_bytes(baseline.into_body(),128 * 1024).await.unwrap()).unwrap();
            assert_eq!(baseline["projectId"],query["projectId"]);
            assert_eq!(baseline["revision"],query["expectedRevision"]);
            assert!(baseline["worktrees"].is_array() && baseline["runtimes"].is_array()
                && baseline["router"].is_object());
            assert!(baseline["createdWorktree"].is_null());
            assert_eq!(host.option_readers.available_permits(),4);
            assert_eq!(state(&host),unchanged);

            // Hold the actual fixture Service mutex on a bounded dedicated
            // thread. The real router checks the cookie and the handler
            // acquires its read permit before the blocked service read.
            // Thus the permit proves admission; a timer-only delay would
            // not establish whether the middleware had already run.
            let service = host.service.clone();
            let (ready_tx,ready_rx) = mpsc::sync_channel(0);
            let (release_tx,release_rx) = mpsc::channel();
            let blocker = std::thread::spawn(move || {
                let lock = service.lock().unwrap();
                if ready_tx.send(()).is_ok() {
                    let _ = release_rx.recv_timeout(Duration::from_secs(10));
                }
                drop(lock);
            });
            ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let request = post("/api/v1/profile-options",query.clone(),Some(&cookie));
            assert!(host.pairing.lock().unwrap().authorized(request.headers()));
            let delayed = tokio::spawn(async move { app.oneshot(request).await.unwrap() });
            tokio::time::timeout(Duration::from_secs(3),async {
                while host.option_readers.available_permits() != 3 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }).await.expect("ordinary read did not acquire its real permit");
            assert!(!delayed.is_finished());
            {
                let mut pairing = host.pairing.lock().unwrap();
                match boundary {
                    Boundary::Keep => {}
                    Boundary::Expire => pairing.issued = Instant::now()
                        .checked_sub(crate::SESSION_TTL).expect("test clock cannot express expiry"),
                    Boundary::Revoke => pairing.session = None,
                }
            }
            release_tx.send(()).unwrap();
            blocker.join().unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(10),delayed).await.unwrap().unwrap();
            assert_eq!(reply.headers()[header::CACHE_CONTROL],"no-store");
            assert!(!reply.headers().contains_key(header::SET_COOKIE));
            let status=reply.status();
            let body:Value=serde_json::from_slice(&to_bytes(reply.into_body(),128 * 1024).await.unwrap()).unwrap();
            match boundary {
                Boundary::Keep => {
                    assert_eq!(status,StatusCode::OK);
                    assert_eq!(body,baseline);
                }
                Boundary::Expire | Boundary::Revoke => {
                    assert_eq!(status,StatusCode::UNAUTHORIZED);
                    assert_eq!(body,json!({"error":"Unauthorized"}));
                }
            }
            assert_eq!(host.option_readers.available_permits(),4);
            assert_eq!(state(&host),unchanged);
            assert_eq!(std::fs::read_dir(&project).unwrap().count(),0);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn profile_options_distinguish_configured_claude_chat_from_launchable_profiles() {
        use dreaming_providers::process::{LocalImage, NativeRuntime};
        use std::os::unix::fs::PermissionsExt;

        // No real configured application or peer is inspected or invoked.
        for name in ["DREAMING_CODEX_BIN", "DREAMING_CLAUDE_BIN", "DREAMING_PEER_BIN"] {
            assert!(std::env::var_os(name).is_none(), "isolated provider-free test required");
        }
        for configured in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let project = root.join("options-project");
            std::fs::create_dir(&project).unwrap();
            // These non-PATH-named images are owner-inspected and pinned.
            // Any accidental launch leaves an exact fixture-local marker.
            let codex = root.join("owner-codex-pin");
            let claude = root.join("owner-claude-pin");
            for image in [&codex, &claude] {
                std::fs::write(image, b"#!/bin/sh\nprintf 'unexpected launch' > \"$0.launched\"\nexit 91\n").unwrap();
                std::fs::set_permissions(image, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            assert!(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .all(|dir| dir.canonicalize().ok().as_ref() != Some(&root)));
            let runtime = NativeRuntime::from_env()
                .with_image(Provider::Codex, Some(LocalImage::inspect(&codex).unwrap()))
                .with_image(Provider::Claude, configured.then(|| LocalImage::inspect(&claude).unwrap()));
            assert!(runtime.available(Provider::Codex));
            assert_eq!(runtime.available(Provider::Claude), configured);
            let service = Service::open_with_runtime(&root.join("data"), &project, runtime).unwrap();
            // A new NativeClients has no approved slots. PATH detection may
            // differ on hosts, so assert the exact old fallback for that host.
            let fallback = match service.clients.readiness(Provider::Claude) {
                Readiness::NotDetected => "not_detected",
                Readiness::NotApproved => "not_approved",
                _ => panic!("new fixture unexpectedly has a transport"),
            };
            let current = service.view().unwrap();
            let code = crate::key().unwrap();
            let host = Host {
                native: crate::native::Chat::new(&service).unwrap(),
                #[cfg(feature = "desktop")]
                knowledge_root: None,
                worktree_writer: Arc::new(Mutex::new(())),
                option_readers: Arc::new(tokio::sync::Semaphore::new(4)),
                revisions: service.subscribe(),
                subscribers: Arc::new(tokio::sync::Semaphore::new(crate::events::MAX_STREAMS)),
                service: Arc::new(Mutex::new(service)),
                authority: AUTHORITY.into(),
                origin: ORIGIN.into(),
                assets: Arc::new(Default::default()),
                pairing: Arc::new(Mutex::new(crate::Pairing {
                    code: Some(code.clone()), session: None, issued: Instant::now(),
                })),
            };
            let app = crate::router(host.clone(), true);
            let query = json!({"projectId":current.project_id,"expectedRevision":current.revision});
            let denied = app.clone().oneshot(post("/api/v1/profile-options", query.clone(), None))
                .await.unwrap();
            assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
            let paired = app.clone().oneshot(post("/api/v1/pair", json!({"token":code}), None))
                .await.unwrap();
            assert_eq!(paired.status(), StatusCode::OK);
            let raw = paired.headers()[header::SET_COOKIE].to_str().unwrap();
            let mut cookie = HeaderValue::from_str(raw.split(';').next().unwrap()).unwrap();
            cookie.set_sensitive(true);
            drop(paired);
            let unchanged = state(&host);
            let mut foreign = query.clone();
            foreign["projectId"] = json!("foreign-fixture-project");
            let denied = app.clone().oneshot(post("/api/v1/profile-options", foreign, Some(&cookie)))
                .await.unwrap();
            assert_eq!(denied.status(), StatusCode::CONFLICT);
            let options = app.clone().oneshot(post("/api/v1/profile-options", query.clone(), Some(&cookie)))
                .await.unwrap();
            assert_eq!(options.status(), StatusCode::OK);
            let options: Value = serde_json::from_slice(&to_bytes(options.into_body(), 128 * 1024).await.unwrap()).unwrap();
            assert_eq!(options["projectId"], query["projectId"]);
            assert_eq!(options["revision"], query["expectedRevision"]);
            assert_eq!(options["runtimes"], json!([
                {"id":"planning","label":"Local planning","available":true,"status":"local"},
                {"id":"codex","label":"Codex","available":true,"status":"cli_configured"},
                {"id":"claude","label":"Claude","available":false,
                 "status":if configured {"cli_chat_only"} else {fallback}}
            ]));
            let read = Request::get("/api/v1/chat")
                .header(header::HOST, AUTHORITY)
                .header(header::ORIGIN, ORIGIN)
                .header(header::COOKIE, cookie.clone())
                .body(Body::empty()).unwrap();
            let chat = app.oneshot(read).await.unwrap();
            assert_eq!(chat.status(), StatusCode::OK);
            let chat: Value = serde_json::from_slice(&to_bytes(chat.into_body(), 128 * 1024).await.unwrap()).unwrap();
            assert_eq!(chat["projectId"], query["projectId"]);
            assert_eq!(chat["threads"], json!([]));
            assert_eq!(chat["providers"][0]["provider"], "codex");
            assert_eq!(chat["providers"][0]["available"], true);
            assert_eq!(chat["providers"][1], json!({
                "provider":"claude","available":configured,
                "detail":if configured {
                    "Configured. Claude Code restricted chat with tools disabled. CLI login checked on send."
                } else {
                    "Configure DREAMING_CLAUDE_BIN with an absolute native executable path."
                }
            }));
            assert!(host.native.idle());
            assert_eq!(host.option_readers.available_permits(), 4);
            assert_eq!(state(&host), unchanged);
            assert_eq!(std::fs::read_dir(&project).unwrap().count(), 0);
            assert!(!root.join("owner-codex-pin.launched").exists());
            assert!(!root.join("owner-claude-pin.launched").exists());
        }
    }
}
