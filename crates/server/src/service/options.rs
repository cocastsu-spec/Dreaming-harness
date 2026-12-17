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
        return options(host, input, None).await;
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
        let status = match self.clients.readiness(provider) {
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
