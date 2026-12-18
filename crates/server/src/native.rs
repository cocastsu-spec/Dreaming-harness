//! Authenticated, project-local chat. Persist a single-use intent before
//! launching a process. Only translate operator decisions against live turns.
mod archive;
#[cfg(feature = "desktop")]
pub(crate) mod fork_draft;
#[cfg(feature = "desktop")]
pub(crate) mod owner_direct;
mod pin;
pub(crate) mod prefix;
mod prefix_text;
pub(crate) mod profile;
#[cfg(feature = "desktop")]
pub(crate) mod project_changes;
#[cfg(feature = "desktop")]
pub(crate) mod project_knowledge;
mod relay;
mod start_note;
mod title;
use crate::{service::Service, Host};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use dreaming_providers::{
    process::{
        DirectTip, NativeControl, NativeEvent, NativeRuntime, NativeTurn, ReportedPlan, TokenUsage,
    },
    Provider,
};
use dreaming_store::Error;
pub(crate) use relay::observer;
pub(crate) use relay::routes as supervisor_routes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use start_note::Reports;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::mpsc;

#[derive(Clone)]
pub(crate) struct Chat {
    project: String,
    cwd: PathBuf,
    scratch: PathBuf,
    runtime: NativeRuntime,
    peer: Option<dreaming_providers::process::peer::Peer>,
    state: Arc<Mutex<History>>,
    // Coalescing, host-local invalidations only. A hint is not a transcript,
    // a grant, or proof a streaming delta has been persisted.
    changes: tokio::sync::watch::Sender<()>,
    // A browser host can issue only one session. Private desktop rotation
    // and grant boundaries also advance this non-credential generation.
    prefix_scope: String,
    read_generation: Arc<AtomicU64>,
    #[cfg(feature = "desktop")]
    previous_status: Arc<Mutex<Option<project_changes::Previous>>>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct History {
    #[serde(default)]
    relay: relay::Relay,
    threads: Vec<Thread>,
    #[serde(default)]
    pin_sequence: u32,
    receipts: HashMap<String, String>,
    #[serde(default)]
    selections: HashMap<String, String>,
    // Native menu grant for this service instance, never part of a chat
    // receipt, cookie, renderer request, or persisted project snapshot.
    #[serde(skip)]
    edits: Option<Arc<same_file::Handle>>,
    // None for a preview. A private desktop can support a separate, revocable
    // status-only grant; neither authority ever implies the other.
    #[cfg(feature = "desktop")]
    #[serde(skip)]
    status_supported: Option<bool>,
    #[cfg(feature = "desktop")]
    #[serde(skip)]
    status_grant: Option<Arc<same_file::Handle>>,
    #[serde(skip)]
    active: HashMap<String, mpsc::Sender<NativeControl>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    profile: Option<profile::Pin>,
    id: String,
    provider: Provider,
    title: String,
    #[serde(default)]
    title_revision: u32,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    pin_revision: u32,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    archive_revision: u32,
    turn_id: String,
    status: String,
    messages: Vec<Message>,
    approval: Option<Approval>,
    session: Option<String>,
    // Host-only, never part of the public snapshot or accepted from an owner request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direct_tip: Option<DirectTip>,
    #[serde(default)]
    usage: Option<TokenUsage>,
    #[serde(default)]
    start_model: Option<String>,
    // Current direct run only. Never replay a stale plan on restart.
    #[serde(skip)]
    reported_plan: Option<ReportedPlan>,
    #[serde(skip)]
    retry_reported: bool,
    model: Option<String>,
    effort: Option<String>,
    stopping: bool,
    #[serde(default)]
    supervisor_for: Option<String>,
    #[serde(default)]
    cockpit_pin: Option<dreaming_cockpit::Pin>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Message {
    #[serde(default)]
    at_ms: u64,
    role: String,
    text: prefix_text::Text,
}
#[derive(Clone, Serialize, Deserialize)]
struct Approval {
    id: String,
    description: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    #[default]
    ReadOnly,
    WorkspaceWrite,
}

impl Thread {
    fn message(&mut self, role: &str, text: String) {
        if role == "assistant" {
            if let Some(last) = self.messages.last_mut().filter(|m| m.role == role) {
                last.text.push_str(&text);
                return;
            }
        }
        self.messages.push(Message {
            at_ms: relay::now(),
            role: role.into(),
            text: text.into(),
        });
    }
    fn fail(&mut self, why: String) {
        self.reported_plan = None;
        self.retry_reported = false;
        self.status = "failed".into();
        self.direct_tip = None;
        self.approval = None;
        self.stopping = false;
        self.message("system", why);
    }
}

impl Chat {
    pub(crate) fn new(service: &Service) -> Result<Self, Error> {
        let mut history: History = service.store.chat_read()?;
        history.relay.recover();
        for t in &mut history.threads {
            if matches!(t.status.as_str(), "running" | "approval") {
                t.fail("Host restarted during delivery. The turn was not replayed. Start a new conversation.".into());
            }
        }
        Ok(Self {
            project: service.id.clone(),
            cwd: service.path.clone().into(),
            scratch: service.data.clone(),
            runtime: service.native_runtime(),
            peer: dreaming_providers::process::peer::Peer::from_env(&service.path, &service.data),
            state: Arc::new(Mutex::new(history)),
            changes: tokio::sync::watch::channel(()).0,
            prefix_scope: crate::key()?,
            read_generation: Arc::new(AtomicU64::new(0)),
            #[cfg(feature = "desktop")]
            previous_status: Arc::default(),
        })
    }

    fn edits_allowed(&self, h: &History) -> bool {
        self.same_project(h.edits.as_deref())
    }

    // A display precondition, never a permission. The host has independently
    // checked its native edit grant under the history lock before calling this.
    // A service restart replaces prefix_scope; status/edit changes and private
    // view rotation advance read_generation. Never reuse a saturated epoch.
    fn edit_scope_v1(&self) -> Option<String> {
        let epoch = self.read_generation.load(Ordering::Relaxed);
        (epoch != u64::MAX).then(|| {
            dreaming_slp::sha256(format!("direct-edit-v1:{}:{epoch}", self.prefix_scope).as_bytes())
        })
    }

    fn same_project(&self, grant: Option<&same_file::Handle>) -> bool {
        grant.is_some_and(|granted| {
            self.cwd.canonicalize().as_ref().ok() == Some(&self.cwd)
                && same_file::Handle::from_path(&self.cwd).as_ref().ok() == Some(granted)
        })
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn set_edits(&self, grant: Option<Arc<same_file::Handle>>) -> bool {
        let Ok(mut h) = self.state.try_lock() else {
            return false;
        };
        if !h.active.is_empty() {
            return false;
        }
        h.edits = grant;
        let ok = h.edits.is_none() || self.edits_allowed(&h);
        if !ok {
            h.edits = None;
        }
        self.invalidate_readbacks();
        self.changes.send_replace(());
        ok
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn invalidate_readbacks(&self) {
        // Private requests hold the existing rotation lease; grant changes
        // hold the history lock. Saturation disables reuse, never wraps.
        let _ = self
            .read_generation
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1));
        if let Ok(mut previous) = self.previous_status.lock() {
            *previous = None;
        }
    }

    pub(crate) fn idle(&self) -> bool {
        self.state.try_lock().is_ok_and(|h| h.active.is_empty())
    }

    pub(crate) fn changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.changes.subscribe()
    }

    fn snapshot(&self, h: &History) -> Value {
        self.snapshot_with_prefix(h, None)
    }

    fn snapshot_with_prefix(&self, h: &History, prior: Option<(&str, u64)>) -> Value {
        let edit_scope = self
            .edits_allowed(h)
            .then(|| self.edit_scope_v1())
            .flatten();
        let edits_allowed = edit_scope.is_some();
        let prefix = prior.and_then(|(key, revision)| {
            let generation = self.read_generation.load(Ordering::Relaxed);
            if generation == u64::MAX {
                return None;
            }
            // No session value or provider credential enters the comparison.
            let scope = format!(
                "{}:{generation}:{revision}:{edits_allowed}",
                self.prefix_scope
            );
            prefix::Prefix::for_view(&scope, &self.project, h, key)
        });
        let codex_available = self.runtime.available(Provider::Codex);
        let providers=[Provider::Codex,Provider::Claude].map(|provider|{
            let available = if provider == Provider::Codex { codex_available } else { self.runtime.available(provider) };
            let detail=match (provider,available) {
                (Provider::Codex,false)=>"Configure DREAMING_CODEX_BIN with an absolute native executable path.",
                (Provider::Claude,false)=>"Configure DREAMING_CLAUDE_BIN with an absolute native executable path.",
                (Provider::Codex,true) if edits_allowed=>"Configured. Read-only by default. Explicit workspace turns may edit this project and run sandboxed commands.",
                (Provider::Codex,true)=>"Configured. CLI login checked on send. Read-only sandbox with individual approvals.",
                (Provider::Claude,true)=>"Configured. Claude Code restricted chat with tools disabled. CLI login checked on send.",
            };
            json!({"provider":provider,"available":available,"detail":detail})
        });
        // Single pass, irrespective of the number of archived exchanges or chats.
        let archive_dependencies = h
            .relay
            .archive_dependencies()
            .collect::<std::collections::HashSet<_>>();
        let threads = h
            .threads
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let start = prefix.as_ref().map_or(0, |p| p.skip(i));
                let direct_report = t.status=="completed" && t.provider==Provider::Codex
                    && t.supervisor_for.is_none() && t.cockpit_pin.is_none();
                let mut row = json!({"id":t.id,"provider":t.provider,"title":t.title,"titleRevision":t.title_revision,"pinned":t.pinned,"pinRevision":t.pin_revision,
            "archived":t.archived,"archiveRevision":t.archive_revision,
            "mode":t.mode,"profile":t.profile,"turnId":t.turn_id,"status":t.status,"messages":&t.messages[start..],"approval":t.approval,
            "usage":t.usage.as_ref().filter(|_| direct_report),
            "startModel":t.start_model.as_ref().filter(|_| direct_report),
            "model":t.model,"effort":t.effort,"cockpitPin":t.cockpit_pin,"stopping":t.stopping,"supervisorFor":t.supervisor_for});
                if archive_dependencies.contains(t.id.as_str()) {
                    row["archiveBlocked"] = json!(true);
                }
                if t.retry_reported && t.provider == Provider::Codex
                    && t.supervisor_for.is_none() && t.cockpit_pin.is_none()
                    && t.status=="running" && !t.stopping && t.approval.is_none()
                    && (t.mode != Mode::WorkspaceWrite || edits_allowed)
                    && codex_available {
                    row["retryReported"]=json!(true);
                }
                if let Some(plan) = t.reported_plan.as_ref().filter(|_| {
                    t.provider==Provider::Codex && t.supervisor_for.is_none() && t.cockpit_pin.is_none()
                        && t.status=="running" && !t.stopping && t.approval.is_none()
                }) {
                    row["reportedPlan"]=json!({"turnId":t.turn_id,"steps":plan});
                }
                row
            })
            .collect::<Vec<_>>();
        let mut view = json!({"projectId":self.project,"threadRenameV1":true,"threadPinV1":true,"threadArchiveV1":true,"workspaceWriteAvailable":edits_allowed,"providers":providers,"threads":threads,
            "externalAvailable":self.peer.as_ref().is_some_and(|peer|peer.available()),
            "supervisors":h.relay.snapshot(h), "inbox":h.relay.inbox()});
        if let Some(scope) = edit_scope {
            view["editScopeV1"] = json!(scope);
        }
        #[cfg(feature = "desktop")]
        if let Some(supported) = h.status_supported {
            view["workspaceStatusSupported"] = json!(supported);
            if let Some(scope) = self.status_scope(h) {
                view["workspaceStatusScope"] = json!(scope);
            }
        }
        if let Some(prefix) = prefix {
            view["messagePrefix"] = json!(prefix);
        }
        view
    }
}

pub(crate) fn routes() -> Router<Host> {
    Router::new()
        .route("/api/v1/chat", get(read))
        .route("/api/v1/chat/send", post(send))
        .route("/api/v1/chat/title", post(title::rename))
        .route("/api/v1/chat/pin", post(pin::update))
        .route("/api/v1/chat/archive", post(archive::update))
        .route("/api/v1/chat/approval", post(approve))
        .route("/api/v1/chat/interrupt", post(interrupt))
}

type ResultView = Result<Value, Error>;
async fn run(
    host: Host,
    f: impl FnOnce(&Host, &mut History) -> ResultView + Send + 'static,
) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        let mut data = host.native.state.lock().map_err(|_| Error::Invalid)?;
        f(&host, &mut data)
    })
    .await;
    match result {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(Error::Rejected(text))) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":text})),
        )
            .into_response(),
        Ok(Err(Error::Conflict)) => crate::problem(StatusCode::CONFLICT),
        _ => crate::problem(StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn read(State(host): State<Host>, headers: axum::http::HeaderMap) -> Response {
    // Only authenticated reads opt in; commands retain their complete receipts.
    let prior = prefix::request(&headers);
    run(host, move |h, data| {
        let prior = prior.as_deref().map(|key| (key, *h.revisions.borrow()));
        let view = h.native.snapshot_with_prefix(data, prior);
        #[cfg(feature = "desktop")]
        let view = {
            let archived = profile::archived_turns(h, &data.threads);
            let mut view = view;
            if !archived.is_empty() {
                view["archivedProfileTurns"] = json!(archived);
            }
            view
        };
        // Presentation only. Do not persist an extra pointer or disclose the
        // underlying provider session. A fresh read derives it from the newest
        // direct send in this store. Never silently fall back to an older chat.
        #[cfg(feature = "desktop")]
        if h.origin == crate::embedded::ORIGIN {
            let mut view = view;
            // A lightweight presentation hint; only a deliberate readback
            // checks the actual saved project registration on disk.
            if let Some(epoch) = h.native.fork_draft_epoch(*h.revisions.borrow()) {
                view["forkDraftEpochV1"] = json!(epoch);
            }
            if let Some(t) = data.threads.first().filter(|t| {
                t.status == "completed"
                    && !t.archived
                    && !t.stopping
                    && t.approval.is_none()
                    && t.supervisor_for.is_none()
                    && t.cockpit_pin.is_none()
                    && t.session.as_ref().is_some_and(|v| !v.is_empty())
                    && t.messages
                        .iter()
                        .rev()
                        .find(|m| matches!(m.role.as_str(), "user" | "peer"))
                        .is_some_and(|m| m.role == "user")
            }) {
                view["recentDirectTurn"] = json!(t.turn_id);
            }
            return Ok(view);
        }
        Ok(view)
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedEditV1 {
    scope: String,
    previous_turn_id: Option<String>,
}

impl ExpectedEditV1 {
    // An absent field is a legacy client. An explicit null or malformed
    // envelope is not a request to turn off concurrency checks.
    fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error> {
        Self::deserialize(d).map(Some)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendRequest {
    // The precondition is not part of the operation's identity. If an
    // acknowledgment was lost, a refreshed retry must find the existing
    // receipt even if the turn or scope advanced. Never dispatch it twice.
    #[serde(
        default,
        skip_serializing,
        deserialize_with = "ExpectedEditV1::present"
    )]
    expected_edit_v1: Option<ExpectedEditV1>,
    #[serde(default, skip_serializing, deserialize_with = "archive::present")]
    expected_archive_revision: Option<u32>,
    request_id: String,
    project_id: String,
    thread_id: Option<String>,
    provider: Provider,
    prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    router_instance_id: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<profile::Selection>,
}

#[test]
fn archive_precondition_is_not_a_second_request_or_optional_null() {
    let mut wire = json!({"requestId":"one", "projectId":"p", "threadId":"t",
        "provider":"codex", "prompt":"continue", "expectedArchiveRevision":4});
    let bound = serde_json::from_value::<SendRequest>(wire.clone()).unwrap();
    assert_eq!(bound.expected_archive_revision, Some(4));
    wire.as_object_mut()
        .unwrap()
        .remove("expectedArchiveRevision");
    let old = serde_json::from_value::<SendRequest>(wire.clone()).unwrap();
    assert_eq!(
        serde_json::to_vec(&old).unwrap(),
        serde_json::to_vec(&bound).unwrap()
    );
    for invalid in [
        Value::Null,
        json!(-1),
        json!(4.5),
        json!("4"),
        json!(u64::MAX),
    ] {
        wire["expectedArchiveRevision"] = invalid;
        assert!(serde_json::from_value::<SendRequest>(wire.clone()).is_err());
    }
}

#[test]
fn edit_precondition_is_not_a_second_identity_or_a_provider_selector() {
    let mut wire = json!({"requestId":"one", "projectId":"p", "threadId":"t",
        "provider":"codex", "mode":"workspace-write", "prompt":"fix"});
    let parse = |v: &Value| serde_json::from_value::<SendRequest>(v.clone());
    let legacy = serde_json::to_vec(&parse(&wire).unwrap()).unwrap();
    for bad in [
        Value::Null,
        json!({}),
        json!({"scope":false}),
        json!({"scope":"a","previousTurnId":1}),
        json!({"scope":"a","session":"never"}),
    ] {
        wire["expectedEditV1"] = bad;
        assert!(parse(&wire).is_err());
    }
    wire["expectedEditV1"] = json!({"scope":"a","previousTurnId":"last"});
    let guarded = parse(&wire).unwrap();
    assert!(guarded.expected_edit_v1.is_some());
    assert_eq!(legacy, serde_json::to_vec(&guarded).unwrap());
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Interrupt {
    project_id: String,
    thread_id: String,
    turn_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Decide {
    project_id: String,
    thread_id: String,
    turn_id: String,
    id: String,
    allow: bool,
}

async fn send(State(host): State<Host>, Json(req): Json<SendRequest>) -> Response {
    run(host, move |h, data| start(h, data, req)).await
}
async fn approve(State(host): State<Host>, Json(req): Json<Decide>) -> Response {
    run(host, move |h, data| {
        control(
            h,
            data,
            Interrupt {
                project_id: req.project_id,
                thread_id: req.thread_id,
                turn_id: req.turn_id,
            },
            Some((req.id, req.allow)),
        )
    })
    .await
}
async fn interrupt(State(host): State<Host>, Json(req): Json<Interrupt>) -> Response {
    run(host, move |h, data| control(h, data, req, None)).await
}

fn persist(host: &Host, data: &History) -> Result<(), Error> {
    host.service
        .lock()
        .map_err(|_| Error::Invalid)?
        .store
        .chat_write(data)?;
    host.native.changes.send_replace(());
    Ok(())
}

fn start(host: &Host, data: &mut History, request: SendRequest) -> ResultView {
    let digest = dreaming_slp::sha256(&serde_json::to_vec(&request)?);
    let selected = start_bound(host, data, request, digest, None, |history| {
        persist(host, history)?;
        Ok(None)
    })?;
    let mut view = host.native.snapshot(data);
    view["selectedThreadId"] = json!(selected);
    Ok(view)
}

// A successful commit is the admission boundary. The optional private
// committer checks owner-only state and supplies ephemeral provider input;
// it cannot alter the destination, model, grants, or stored user message.
fn start_bound(
    host: &Host,
    data: &mut History,
    request: SendRequest,
    digest: String,
    project_guard: Option<Arc<same_file::Handle>>,
    commit: impl FnOnce(&History) -> Result<Option<String>, Error>,
) -> Result<Option<String>, Error> {
    let chat = &host.native;
    if request.project_id != chat.project {
        return Err(Error::Conflict);
    }
    if request.request_id.trim().is_empty()
        || request.request_id.len() > 128
        || request.request_id.chars().any(char::is_control)
        || request.prompt.trim().is_empty()
        || request.prompt.len() > 64 * 1024
        || request.prompt.contains('\0')
        || request.model.as_ref().is_some_and(|v| {
            v.is_empty()
                || v.len() > 256
                || v.starts_with('-')
                || v.trim() != v
                || v.chars().any(char::is_control)
        })
        || request.effort.as_deref().is_some_and(|v| {
            !matches!(
                v,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        })
    {
        return Err(Error::Rejected(
            "Invalid prompt, model, effort or request ID.",
        ));
    }
    if request.expected_archive_revision.is_some() && request.thread_id.is_none() {
        return Err(Error::Conflict);
    }
    if request.expected_edit_v1.is_some() && request.mode != Some(Mode::WorkspaceWrite) {
        return Err(Error::Conflict);
    }
    if let Some(prior) = data.receipts.get(&request.request_id) {
        if prior == &digest {
            return Ok(data.selections.get(&request.request_id).cloned());
        }
        return Err(Error::Conflict);
    }
    let mode = request.mode.unwrap_or_default();
    let writable = mode == Mode::WorkspaceWrite;
    if writable
        && (request.provider != Provider::Codex
            || request.router_instance_id.is_some()
            || !chat.edits_allowed(data))
    {
        return Err(Error::Rejected(
            "Project edits require direct Codex and current desktop workspace authorization.",
        ));
    }
    // Serialize native writers per project. A second conversation should
    // not silently race an existing agent over the same checkout.
    if writable
        && data
            .threads
            .iter()
            .any(|t| t.mode == Mode::WorkspaceWrite && data.active.contains_key(&t.turn_id))
    {
        return Err(Error::Rejected(
            "Another conversation is editing this project. Wait for it to finish.",
        ));
    }
    if !chat.runtime.available(request.provider) {
        return Err(Error::Rejected(match request.provider {
            Provider::Codex=>"Codex unavailable. Set DREAMING_CODEX_BIN to a trusted native executable and restart the host.",
            Provider::Claude=>"Claude unavailable. Set DREAMING_CLAUDE_BIN to a trusted native executable and restart the host.",
        }));
    }
    if data.active.len() >= 4
        || data.receipts.len() >= 10_000
        || data.threads.len() >= 256 && request.thread_id.is_none()
    {
        return Err(Error::Rejected("Chat capacity reached."));
    }
    let turn_id = crate::key()?;
    let prior = if let Some(id) = &request.thread_id {
        let index = data
            .threads
            .iter()
            .position(|t| &t.id == id)
            .ok_or(Error::Conflict)?;
        let t = &data.threads[index];
        if t.supervisor_for.is_some()
            || t.archived
            || t.archive_revision != request.expected_archive_revision.unwrap_or_default()
            || t.mode != mode
            || t.profile.is_some() != request.profile.is_some()
            || t.provider != request.provider
            || t.status != "completed"
            || t.session.is_none()
            || request
                .router_instance_id
                .as_ref()
                .is_some_and(|id| t.cockpit_pin.as_ref().map(|p| &p.instance_id) != Some(id))
            || request.model.is_some() && request.model != t.model
            || request.effort.is_some() && request.effort != t.effort
        {
            return Err(Error::Conflict);
        }
        Some((index, t.clone()))
    } else {
        None
    };
    // Compare the user's observed host turn, not the provider's session
    // ID. A second window may already have finished a newer turn here.
    if let Some(expected) = &request.expected_edit_v1 {
        if chat.edit_scope_v1().as_ref() != Some(&expected.scope)
            || prior.as_ref().map(|(_, t)| &t.turn_id) != expected.previous_turn_id.as_ref()
        {
            return Err(Error::Conflict);
        }
    }
    let mut t = match &prior {
        Some((_, t)) => t.clone(),
        None => Thread {
            mode,
            profile: None,
            id: crate::key()?,
            provider: request.provider,
            title: request.prompt.trim().chars().take(72).collect(),
            title_revision: 0,
            pinned: false,
            pin_revision: 0,
            archived: false,
            archive_revision: 0,
            turn_id: String::new(),
            status: String::new(),
            messages: vec![],
            approval: None,
            session: None,
            direct_tip: None,
            usage: None,
            start_model: None,
            reported_plan: None,
            retry_reported: false,
            model: request.model,
            effort: request.effort,
            stopping: false,
            supervisor_for: None,
            cockpit_pin: None,
        },
    };
    if writable && t.cockpit_pin.is_some() {
        return Err(Error::Conflict);
    }
    let instance = t
        .cockpit_pin
        .as_ref()
        .map(|p| &p.instance_id)
        .or(request.router_instance_id.as_ref());
    let route = if let Some(instance) = instance {
        if t.provider != Provider::Codex {
            return Err(Error::Rejected("Cockpit routing requires Codex."));
        }
        let model = t
            .model
            .as_deref()
            .ok_or(Error::Rejected("Choose a Cockpit model."))?;
        let (pin, route) = host
            .service
            .lock()
            .map_err(|_| Error::Invalid)?
            .cockpit_launch(instance, model, t.effort.as_deref())?;
        t.cockpit_pin = Some(pin);
        Some(route)
    } else {
        None
    };
    let prompt = profile::bind(
        host,
        &mut t,
        request.profile.as_ref(),
        writable,
        &request.prompt,
    )?;
    let mut turn = NativeTurn {
        provider: t.provider,
        cwd: chat.cwd.clone(),
        prompt,
        resume: t.session.clone(),
        model: t.model.clone(),
        effort: t.effort.clone(),
        writable,
        no_tools: false,
    };
    let reports = match project_guard {
        Some(root) => Reports::OwnerDirect(root),
        None => Reports::direct(&t),
    };
    t.turn_id = turn_id.clone();
    t.usage = None;
    t.start_model = None;
    t.reported_plan = None;
    t.retry_reported = false;
    t.status = "running".into();
    t.message("user", request.prompt);
    if matches!(reports, Reports::OwnerDirect(_)) {
        t.message("context", "Owner included a saved project note as user context for this turn. This is not a provider delivery receipt.".into());
    }
    if let Some((index, _)) = &prior {
        data.threads.remove(*index);
    }
    data.selections
        .insert(request.request_id.clone(), t.id.clone());
    data.threads.insert(0, t);
    data.receipts.insert(request.request_id.clone(), digest);
    match commit(data) {
        Ok(Some(input)) => turn.prompt = input,
        Ok(None) => (),
        Err(e) => {
            data.threads.remove(0);
            if let Some((index, t)) = prior {
                data.threads.insert(index, t);
            }
            data.receipts.remove(&request.request_id);
            data.selections.remove(&request.request_id);
            return Err(e);
        }
    }
    launch(host, data, turn, turn_id, None, route, reports);
    Ok(Some(data.threads[0].id.clone()))
}

fn launch(
    host: &Host,
    data: &mut History,
    turn: NativeTurn,
    turn_id: String,
    system: Option<String>,
    route: Option<dreaming_providers::process::CodexRoute>,
    reports: Reports,
) {
    let (tx, rx) = mpsc::channel(4);
    data.active.insert(turn_id.clone(), tx);
    // A relay turn also retires this proof: its policy cannot grant a
    // direct-chat continuation by reusing the same native session.
    let previous = data
        .threads
        .iter_mut()
        .find(|t| t.turn_id == turn_id)
        .and_then(|t| t.direct_tip.take());
    let worker = host.clone();
    tokio::spawn(async move {
        // Do not warn about an unconfirmed remote stop if the request
        // was cancelled locally before its provider write.
        let mut sent = false;
        let emit = |event| {
            sent |= event == NativeEvent::Sent;
            if matches!(reports, Reports::Relay)
                && matches!(
                    event,
                    NativeEvent::Usage(_)
                        | NativeEvent::ReportedPlan(_)
                        | NativeEvent::RetryReported(_)
                        | NativeEvent::StartModel(_)
                        | NativeEvent::ContextCompacted
                )
            {
                return Ok(());
            }
            observe(&worker, &turn_id, event, &reports)
        };
        let runtime = &worker.native.runtime;
        let result = match (system.as_deref(), route.as_ref()) {
            _ if !reports.valid_project(&worker.native) => {
                Err("Project changed before provider start.".into())
            }
            (Some(_), Some(_)) => Err("Unsupported Cockpit route.".into()),
            (Some(instructions), None) => {
                runtime
                    .run_supervisor(turn, rx, emit, instructions, &worker.native.scratch)
                    .await
            }
            (None, None) if reports.is_direct() && turn.provider == Provider::Codex => {
                runtime.run_direct_codex(turn, rx, emit, previous).await
            }
            (None, route) => runtime.run_routed(turn, rx, emit, None, route).await,
        };
        if let Err(reason) = result {
            if let Ok(mut h) = worker.native.state.lock() {
                if let Some(t) = h.threads.iter_mut().find(|t| t.turn_id == turn_id) {
                    let note = sent.then(|| reports.stop_note(t, Some(&reason))).flatten();
                    t.fail(reason);
                    if let Some(text) = note {
                        t.message("context", text.into());
                    }
                    h.active.remove(&turn_id);
                    relay::finish(&worker, &mut h, &turn_id, false);
                }
            }
        }
    });
}

fn control(
    host: &Host,
    data: &mut History,
    req: Interrupt,
    decision: Option<(String, bool)>,
) -> ResultView {
    if req.project_id != host.native.project {
        return Err(Error::Conflict);
    }
    let sender = data.active.get(&req.turn_id).ok_or(Error::Conflict)?;
    let slot = sender.try_reserve().map_err(|_| Error::Conflict)?;
    let i = data
        .threads
        .iter()
        .position(|t| t.id == req.thread_id && t.turn_id == req.turn_id && !t.stopping)
        .ok_or(Error::Conflict)?;
    let t = &mut data.threads[i];
    let prior = t.clone();
    let op = if let Some((id, allow)) = decision {
        if !t.approval.as_ref().is_some_and(|a| a.id == id) {
            return Err(Error::Conflict);
        }
        t.message(
            "system",
            format!(
                "{} request {id}",
                if allow { "Approved" } else { "Declined" }
            ),
        );
        NativeControl::Decide { id, allow }
    } else {
        t.stopping = true;
        t.retry_reported = false;
        t.message("system", "Interrupt requested.".into());
        NativeControl::Interrupt
    };
    t.approval = None;
    t.status = "running".into();
    if let Err(e) = persist(host, data) {
        data.threads[i] = prior;
        return Err(e);
    }
    slot.send(op);
    Ok(host.native.snapshot(data))
}

fn observe(
    host: &Host,
    turn_id: &str,
    event: NativeEvent,
    reports: &Reports,
) -> Result<(), String> {
    let mut data = host
        .native
        .state
        .lock()
        .map_err(|_| "Chat state unavailable.")?;
    relay::progress(host, &mut data, turn_id, &event)?;
    let edits_allowed = !matches!(event, NativeEvent::Sending | NativeEvent::AnswerTail(_))
        || host.native.edits_allowed(&data);
    let t = data
        .threads
        .iter_mut()
        .find(|t| t.turn_id == turn_id)
        .ok_or("Stale native turn.")?;
    let mut terminal = false;
    let success = event == NativeEvent::Completed && !t.stopping;
    let direct_report = t.provider == Provider::Codex
        && t.supervisor_for.is_none()
        && t.cockpit_pin.is_none()
        && !t.stopping;
    match event {
        NativeEvent::Session(id) => t.session = Some(id),
        NativeEvent::Sending if t.stopping => return Err("Cancelled before send.".into()),
        NativeEvent::Sending => {
            if !reports.valid_project(&host.native) {
                return Err("Project changed before send.".into());
            }
            if t.mode == Mode::WorkspaceWrite
                && (!edits_allowed
                    || t.provider != Provider::Codex
                    || t.cockpit_pin.is_some()
                    || t.supervisor_for.is_some())
            {
                return Err("Project authorization changed before send.".into());
            }
            profile::revalidate(host, t).map_err(|_| "Profile or skills changed before send.")?;
            if let Some(pin) = &t.cockpit_pin {
                host.service
                    .lock()
                    .map_err(|_| "Host unavailable.")?
                    .cockpit_launch(&pin.instance_id, &pin.effective, pin.reasoning.as_deref())
                    .map_err(|_| "Cockpit authorization or quota changed before send.")?;
            }
            return Ok(());
        }
        NativeEvent::ConfirmedTip(tip) => {
            if direct_report && reports.is_direct() && t.status == "running" && t.approval.is_none()
            {
                t.direct_tip = Some(tip);
            }
            return Ok(());
        }
        NativeEvent::Sent if t.profile.is_some() => profile::sent(t),
        NativeEvent::Sent | NativeEvent::Started(_) => return Ok(()),
        NativeEvent::Text(text) | NativeEvent::Tool(text) if text.is_empty() => return Ok(()),
        NativeEvent::AnswerTail(_)
            if !direct_report
                || !reports.is_direct()
                || t.status != "running"
                || t.approval.is_some()
                || t.mode == Mode::WorkspaceWrite && !edits_allowed
                || !t
                    .messages
                    .last()
                    .is_some_and(|m| m.role == "assistant" && !m.text.trim().is_empty()) =>
        {
            return Ok(())
        }
        NativeEvent::Text(text) | NativeEvent::AnswerTail(text) => {
            t.message("assistant", text);
            host.native.changes.send_replace(());
            return Ok(());
        }
        NativeEvent::RetryReported(value) => {
            if direct_report
                && t.status == "running"
                && t.approval.is_none()
                && t.retry_reported != value
            {
                t.retry_reported = value;
                host.native.changes.send_replace(());
            }
            return Ok(());
        }
        // Wake only the local readback path. The list is never a transcript row.
        NativeEvent::ReportedPlan(plan) => {
            if direct_report && t.reported_plan != plan {
                t.reported_plan = plan;
                host.native.changes.send_replace(());
            }
            return Ok(());
        }
        // The terminal receipt handles persistence and projection. These
        // observations never change the requested model or wake a tool feed.
        NativeEvent::ContextCompacted => {
            if direct_report {
                // Inert owner history, not an assistant reply, a tool, or a
                // prompt. The report does not say what context was retained.
                t.message(
                    "context",
                    "Codex reported that it compacted the conversation context.".into(),
                );
            }
            return Ok(());
        }
        NativeEvent::StartModel(model) => {
            if direct_report {
                t.start_model = Some(model);
            }
            return Ok(());
        }
        NativeEvent::Usage(report) => {
            if direct_report {
                t.usage = Some(report);
            }
            return Ok(());
        }
        NativeEvent::Tool(text) => {
            t.message("tool", text);
            host.native.changes.send_replace(());
            return Ok(());
        }
        NativeEvent::Approval { id, description } if !t.stopping => {
            t.status = "approval".into();
            t.message("tool", description.clone());
            t.approval = Some(Approval { id, description });
        }
        NativeEvent::Approval { .. } => return Ok(()),
        NativeEvent::ApprovalResolved(id) => {
            if !t.approval.as_ref().is_some_and(|a| a.id == id) {
                return Ok(());
            }
            t.approval = None;
            t.status = "running".into();
        }
        NativeEvent::Completed | NativeEvent::Interrupted => {
            if !success {
                // A Stop can arrive between the native tip and terminal persistence.
                t.direct_tip = None;
            }
            t.reported_plan = None;
            t.retry_reported = false;
            if success && direct_report {
                if let Some(note) = reports.change(t) {
                    t.message("context", note);
                }
            }
            t.status = if event == NativeEvent::Completed {
                if let Some(note) = reports.stop_note(t, None) {
                    t.message("context", note.into());
                }
                "completed"
            } else {
                "interrupted"
            }
            .into();
            t.stopping = false;
            t.approval = None;
            terminal = true;
        }
    }
    if terminal {
        data.active.remove(turn_id);
        relay::finish(host, &mut data, turn_id, success);
        return Ok(());
    }
    persist(host, &data).map_err(|_| "Chat persistence failed. Delivery is uncertain.".to_owned())
}
