//! Authenticated, project-local chat. Persist a single-use intent before
//! launching a process. Only translate operator decisions against live turns.
#[cfg(feature = "desktop")]
pub(crate) mod agent_enrollment;
#[cfg(feature = "desktop")]
pub(crate) mod agent_memory;
mod archive;
mod owner_request;
#[cfg(feature = "desktop")]
pub(crate) mod chat_export;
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
#[cfg(feature = "desktop")]
pub(crate) mod project_notes;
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
    #[cfg(feature = "desktop")]
    project_notes: Arc<project_notes::Access>,
    #[cfg(feature = "desktop")]
    agent_enrollment: Arc<agent_enrollment::Access>,
    #[cfg(feature = "desktop")]
    agent_memory: Arc<agent_memory::Access>,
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
    // The saved proof is already a prerequisite for ordinary direct Codex
    // continuation. Expose only the known negative, never the private tip,
    // native session, positive readiness or live provider verification.
    fn continuation_unavailable(&self) -> bool {
        self.provider == Provider::Codex
            && self.status == "completed"
            && self.profile.is_none()
            && self.supervisor_for.is_none()
            && self.cockpit_pin.is_none()
            && !self.archived
            && !self.stopping
            && self.approval.is_none()
            && !self.id.is_empty()
            && !self.turn_id.is_empty()
            && self.session.is_some()
            && self.direct_tip.is_none()
    }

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
            #[cfg(feature = "desktop")]
            project_notes: Arc::default(),
            #[cfg(feature = "desktop")]
            agent_enrollment: Arc::default(),
            #[cfg(feature = "desktop")]
            agent_memory: Arc::default(),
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
        // Clear metadata only; never acquire history/service/pairing from
        // the notes ticket lock. This also runs under credential rotation.
        self.retire_project_notes();
        self.retire_agent_enrollment();
        self.retire_agent_memory();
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
        let owner_drafts = owner_request::draft_indices(h);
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
            "usage":t.usage.as_ref().filter(|report| direct_report && report.is_valid()),
            "startModel":t.start_model.as_ref().filter(|_| direct_report),
            "model":t.model,"effort":t.effort,"cockpitPin":t.cockpit_pin,"stopping":t.stopping,"supervisorFor":t.supervisor_for});
                if let Some(index) = owner_drafts.get(t.id.as_str()) {
                    row["ownerRequestDraftV1"] = json!(index);
                }
                if archive_dependencies.contains(t.id.as_str()) {
                    row["archiveBlocked"] = json!(true);
                }
                if t.continuation_unavailable() {
                    row["continuationUnavailableV1"] = json!(true);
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
    // The direct Codex adapter already refuses a continuation without
    // its private previous-turn proof before launching a CLI. A missing
    // saved tip is known here, before replacing the completed chat or
    // admitting another user message. A present tip still needs live proof.
    if t.provider == Provider::Codex
        && route.is_none()
        && t.session.is_some()
        && t.direct_tip.is_none()
    {
        return Err(Error::Rejected(
            "This follow-up was not sent. The previous Codex turn is not verified for continuation. Your chat is unchanged. Keep the draft or copy it into a separate new Codex chat.",
        ));
    }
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
        let mut terminal_reports = TerminalReports::default();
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
            observe(&worker, &turn_id, event, &reports, &mut terminal_reports)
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
        finish_worker_result(&worker, &turn_id, &reports, sent, result, &terminal_reports);
    });
}

fn finish_worker_result(
    worker: &Host,
    turn_id: &str,
    reports: &Reports,
    sent: bool,
    result: Result<(), String>,
    terminal_reports: &TerminalReports,
) {
    // Only the local checked terminal commit can set this flag. The worker
    // already retired the exact active turn and exposed uncertainty. Never
    // retry its write, duplicate the failure note or drain Relay here.
    if terminal_reports.durability_failed {
        return;
    }
    if let Err(reason) = result {
        if let Ok(mut h) = worker.native.state.lock() {
            if let Some(t) = h.threads.iter_mut().find(|t| t.turn_id == turn_id) {
                let note = sent.then(|| reports.stop_note(t, Some(&reason))).flatten();
                t.fail(reason);
                if let Some(text) = note {
                    t.message("context", text.into());
                }
                h.active.remove(turn_id);
                relay::finish(worker, &mut h, turn_id, false);
            }
        }
    }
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

// The adapter emits these terminal observations before it reaps the owned
// child. Keep them private to that worker until the host accepts its terminal
// result. A concurrent Stop or failed reap must not persist a partial sample.
const TERMINAL_PERSIST_UNCERTAIN: &str = "Chat persistence failed. Delivery is uncertain.";

#[derive(Default)]
struct TerminalReports {
    compacted: bool,
    start_model: Option<String>,
    usage: Option<TokenUsage>,
    // Worker-local witness, never provider text, wire state or durable grant.
    durability_failed: bool,
}

impl TerminalReports {
    fn publish(&mut self, t: &mut Thread) {
        if std::mem::take(&mut self.compacted) {
            // Inert owner history, not an assistant reply, a tool, or a
            // prompt. The report does not say what context was retained.
            t.message(
                "context",
                "Codex reported that it compacted the conversation context.".into(),
            );
        }
        if let Some(model) = self.start_model.take() {
            t.start_model = Some(model);
        }
        if let Some(report) = self.usage.take() {
            t.usage = Some(report);
        }
    }
}

fn observe(
    host: &Host,
    turn_id: &str,
    event: NativeEvent,
    reports: &Reports,
    terminal_reports: &mut TerminalReports,
) -> Result<(), String> {
    if terminal_reports.durability_failed {
        return Err(TERMINAL_PERSIST_UNCERTAIN.into());
    }
    let mut data = host
        .native
        .state
        .lock()
        .map_err(|_| "Chat state unavailable.")?;
    relay::progress(host, &mut data, turn_id, &event)?;
    let edits_allowed = !matches!(event, NativeEvent::Sending | NativeEvent::AnswerTail(_))
        || host.native.edits_allowed(&data);
    let checked_direct_terminal = matches!(&event, NativeEvent::Completed | NativeEvent::Interrupted)
        && matches!(reports, Reports::Direct(_))
        && data.active.contains_key(turn_id)
        && !relay::has_exchange_turn(&data, turn_id);
    let index = data
        .threads
        .iter()
        .position(|t| t.turn_id == turn_id)
        .ok_or("Stale native turn.")?;
    let t = &mut data.threads[index];
    // Check ordinary unlinked local read-only Direct Codex and Claude here.
    // The History lock hides tentative terminal values until the Store result.
    // Retain the existing transcript without cloning it; terminal notes append.
    let rollback_to = (checked_direct_terminal
        && matches!(t.provider, Provider::Codex | Provider::Claude)
        && t.mode == Mode::ReadOnly && !t.archived && t.profile.is_none()
        && t.supervisor_for.is_none() && t.cockpit_pin.is_none())
        .then_some(t.messages.len());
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
        // Stage only observations of this live direct turn. Like the old
        // per-event gate, these still pass the relay/stale-turn checks above.
        // No mutable History or Store receipt exists until host completion.
        NativeEvent::ContextCompacted => {
            if direct_report && reports.is_direct() {
                terminal_reports.compacted = true;
            }
            return Ok(());
        }
        NativeEvent::StartModel(model) => {
            if direct_report && reports.is_direct() {
                terminal_reports.start_model = Some(model);
            }
            return Ok(());
        }
        NativeEvent::Usage(report) => {
            if direct_report && reports.is_direct() {
                terminal_reports.usage = Some(report);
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
            if success && direct_report && reports.is_direct() {
                // A Stop arriving during any terminal observation or reap
                // wins at this single host boundary. Keep report publication
                // and the existing model-change note in the same lock.
                // No model/window/count is inferred when a sample is missing.
                terminal_reports.publish(t);
                if let Some(note) = reports.change(t) {
                    t.message("context", note);
                }
            } else {
                *terminal_reports = TerminalReports::default();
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
        // The native adapter has already reaped its owned child (or stopped
        // before launch). Retire only this slot even if the Store is unavailable.
        data.active.remove(turn_id);
        if let Some(messages) = rollback_to {
            if relay::finish_unlinked(host, &mut data, turn_id).is_err() {
                // The checked unlinked commit did not enter drain on error,
                // and did not change this index or any other thread.
                let t = &mut data.threads[index];
                t.messages.truncate(messages);
                t.usage = None;
                t.start_model = None;
                t.fail(TERMINAL_PERSIST_UNCERTAIN.into());
                *terminal_reports = TerminalReports {
                    durability_failed: true,
                    ..TerminalReports::default()
                };
                // This is a live uncertainty readback, not proof of storage.
                host.native.changes.send_replace(());
                return Err(TERMINAL_PERSIST_UNCERTAIN.into());
            }
        } else {
            relay::finish(host, &mut data, turn_id, success);
        }
        return Ok(());
    }
    persist(host, &data).map_err(|_| "Chat persistence failed. Delivery is uncertain.".to_owned())
}

#[cfg(test)]
mod usage_projection_tests {
    use super::*;

    const SAFE: u64 = (1_u64 << 53) - 1;

    fn thread(id: &str, usage: Value) -> Value {
        json!({"id":id,"provider":"codex","title":"Synthetic usage fixture",
            "turnId":format!("turn-{id}"),"status":"completed","stopping":false,
            "model":"fixture-requested","startModel":"fixture-startup","effort":"medium",
            "session":format!("synthetic-resume-{id}"),"usage":usage,
            "messages":[{"role":"user","text":"Synthetic question","at_ms":1},
                        {"role":"assistant","text":"Synthetic answer","at_ms":2}]})
    }

    struct Case {
        seed: Value,
        public_usage: Value,
        stored_valid: Option<bool>,
        direct: bool,
    }

    #[test]
    fn direct_continuation_projection_is_negative_only_and_prefix_safe() {
        let blocked = thread("blocked", Value::Null);
        let mut writable = thread("write-blocked", Value::Null);
        writable["mode"] = json!("workspace-write");
        let mut verified = thread("present-proof", Value::Null);
        verified["directTip"] = json!(DirectTip::observed(
            "synthetic-resume-present-proof", "PRIVATE-native-turn"
        ).unwrap());
        let mut cases = vec![(blocked, true), (writable, true), (verified, false)];
        let digest = dreaming_slp::sha256(b"unrelated fixture profile");
        for (id, field, value) in [
            ("legacy", "session", Value::Null),
            ("claude", "provider", json!("claude")),
            ("failed", "status", json!("failed")),
            ("interrupted", "status", json!("interrupted")),
            ("archived", "archived", json!(true)),
            ("stopping", "stopping", json!(true)),
            ("approval", "approval", json!({"id":"PRIVATE-approval","description":"fixture"})),
            ("supervisor", "supervisorFor", json!("synthetic-supervision")),
            ("cockpit", "cockpitPin", json!({"instanceId":"synthetic-instance",
                "execution":"native_codex","requested":"fixture-requested",
                "effective":"fixture-effective","reasoning":null,"observedAt":1})),
            ("profile", "profile", json!({"id":"fixture-profile","version":1,"name":"fixture",
                "manifestDigest":digest,"contextDigest":digest,"injection":dreaming_slp::Injection::System,
                "requested":[],"effective":[],"loadedSkills":0,"omittedOptional":0,"sent":true})),
        ] {
            let mut row = thread(id, Value::Null);
            row[field] = value;
            cases.push((row, false));
        }
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let mut service = Service::open(&tmp.path().join("data"), &project).unwrap();
        let seed = json!({"receipts":{},"threads":cases.iter().map(|(row,_)| row.clone()).collect::<Vec<_>>()});
        service.store.chat_write(&seed).unwrap();
        let stored_before: Value = service.store.chat_read().unwrap();
        let chat = Chat::new(&service).unwrap();
        let history = chat.state.lock().unwrap();
        let before = serde_json::to_value(&*history).unwrap();
        let full = chat.snapshot(&history);
        let rows = full["threads"].as_array().unwrap();
        assert_eq!(rows.len(), cases.len());
        for (row, (input, blocked)) in rows.iter().zip(&cases) {
            assert_eq!(row["id"], input["id"]);
            if *blocked {
                assert_eq!(row.get("continuationUnavailableV1"), Some(&Value::Bool(true)));
            } else {
                assert!(row.get("continuationUnavailableV1").is_none());
            }
            assert!(row.get("session").is_none() && row.get("directTip").is_none());
            assert!(!row.to_string().contains("synthetic-resume-")
                && !row.to_string().contains("PRIVATE-native-turn"));
        }
        let first = chat.snapshot_with_prefix(&history, Some(("v1", 0)));
        assert_eq!(first["threads"], full["threads"]);
        let key = first["messagePrefix"]["id"].as_str().unwrap();
        let reused = chat.snapshot_with_prefix(&history, Some((key, 0)));
        assert_eq!(reused["messagePrefix"]["reused"], true);
        let mut reconstructed = reused["threads"].clone();
        for (row, full) in reconstructed.as_array_mut().unwrap().iter_mut().zip(rows) {
            assert_eq!(row["messages"], json!([]));
            assert_eq!(row.get("continuationUnavailableV1"), full.get("continuationUnavailableV1"));
            row["messages"] = full["messages"].clone();
        }
        assert_eq!(reconstructed, full["threads"]);
        // Full metadata must follow the same accepted reused transcript,
        // not be cached by the unchanged prefix/turn/role positions.
        let mut changed = history.clone();
        changed.threads[0].direct_tip = DirectTip::observed("synthetic-resume-blocked", "PRIVATE-new-tip");
        changed.threads[2].direct_tip = None;
        let corrected = chat.snapshot_with_prefix(&changed, Some((key, 0)));
        assert_eq!(corrected["messagePrefix"]["reused"], true);
        assert_eq!(corrected["messagePrefix"]["id"], key);
        assert!(corrected["threads"][0].get("continuationUnavailableV1").is_none());
        assert_eq!(corrected["threads"][2]["continuationUnavailableV1"], true);
        assert_eq!(serde_json::to_value(&*history).unwrap(), before);
        let stored_after: Value = service.store.chat_read().unwrap();
        assert_eq!(stored_after, stored_before);
        assert!(!before.to_string().contains("continuationUnavailableV1"));
    }

    #[test]
    fn restored_usage_snapshot_and_reused_prefix_validate_whole_sample_without_mutation() {
        // Deliberately independent counts; preserve the provider's reported
        // values rather than imposing sums, monotonicity or context fit.
        let valid = json!({
            "last":{"inputTokens":3,"cachedInputTokens":3,"outputTokens":4,
                "reasoningOutputTokens":4,"totalTokens":1,"cacheWriteInputTokens":8},
            "total":{"inputTokens":1,"cachedInputTokens":1,"outputTokens":1,
                "reasoningOutputTokens":1,"totalTokens":0,"cacheWriteInputTokens":9},
            "modelContextWindow":1
        });
        let zero = json!({"inputTokens":0,"cachedInputTokens":0,"outputTokens":0,
            "reasoningOutputTokens":0,"totalTokens":0});
        let zero_missing = json!({"last":zero,"total":zero});
        let zero_public = json!({"last":zero,"total":zero,"modelContextWindow":null});
        let mut zero_null = zero_public.clone();
        zero_null["last"]["cacheWriteInputTokens"] = Value::Null;
        zero_null["total"]["cacheWriteInputTokens"] = Value::Null;
        let safe = json!({"inputTokens":SAFE,"cachedInputTokens":SAFE,"outputTokens":SAFE,
            "reasoningOutputTokens":SAFE,"totalTokens":SAFE,"cacheWriteInputTokens":SAFE});
        let safe = json!({"last":safe,"total":safe,"modelContextWindow":SAFE});
        let mut cases = vec![
            Case { seed:thread("valid",valid.clone()), public_usage:valid.clone(), stored_valid:Some(true), direct:true },
            Case { seed:thread("zero-missing",zero_missing), public_usage:zero_public.clone(), stored_valid:Some(true), direct:true },
            Case { seed:thread("zero-null",zero_null), public_usage:zero_public, stored_valid:Some(true), direct:true },
            Case { seed:thread("safe",safe.clone()), public_usage:safe, stored_valid:Some(true), direct:true },
            Case { seed:thread("null",Value::Null), public_usage:Value::Null, stored_valid:None, direct:true },
        ];
        // All negatives below are well-typed restored values; only their
        // display predicate fails. No missing/wrong scalar can mask the bug.
        for row in ["last", "total"] {
            for (key, value) in [
                ("inputTokens", SAFE + 1), ("outputTokens", SAFE + 1),
                ("totalTokens", SAFE + 1), ("cacheWriteInputTokens", SAFE + 1),
                ("cachedInputTokens", valid[row]["inputTokens"].as_u64().unwrap() + 1),
                ("reasoningOutputTokens", valid[row]["outputTokens"].as_u64().unwrap() + 1),
            ] {
                let mut invalid = valid.clone();
                invalid[row][key] = json!(value);
                cases.push(Case { seed:thread(&format!("{row}-{key}"), invalid),
                    public_usage:Value::Null, stored_valid:Some(false), direct:true });
            }
        }
        for window in [0, SAFE + 1] {
            let mut invalid = valid.clone();
            invalid["modelContextWindow"] = json!(window);
            cases.push(Case { seed:thread(&format!("window-{window}"), invalid),
                public_usage:Value::Null, stored_valid:Some(false), direct:true });
        }
        // Use valid counters for all existing scope exclusions. Noncompleted
        // rows are settled failed/interrupted: no recovery of running turns.
        for (id, field, value) in [
            ("claude", "provider", json!("claude")),
            ("failed", "status", json!("failed")),
            ("interrupted", "status", json!("interrupted")),
            ("supervisor", "supervisorFor", json!("synthetic-supervision")),
            ("cockpit", "cockpitPin", json!({"instanceId":"synthetic-instance",
                "execution":"native_codex","requested":"fixture-requested","effective":"fixture-effective",
                "reasoning":null,"observedAt":1})),
        ] {
            let mut seed = thread(id, valid.clone());
            seed[field] = value;
            cases.push(Case { seed, public_usage:Value::Null, stored_valid:Some(true), direct:false });
        }

        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let mut service = Service::open(&tmp.path().join("data"), &project).unwrap();
        // Private fixture store only. No provider dispatch, environment writes,
        // authentication, or listener. Do not depend on ambient availability.
        let seed = json!({"receipts":{},"threads":cases.iter().map(|c| c.seed.clone()).collect::<Vec<_>>()});
        service.store.chat_write(&seed).unwrap();
        let stored_before: Value = service.store.chat_read().unwrap();
        assert_eq!(stored_before, seed);
        let typed_before: History = service.store.chat_read().unwrap();
        let typed_before = serde_json::to_value(&typed_before).unwrap();
        let chat = Chat::new(&service).unwrap();
        let history = chat.state.lock().unwrap();
        let memory_before = serde_json::to_value(&*history).unwrap();
        assert_eq!(memory_before, typed_before);
        assert_eq!(history.threads.len(), cases.len());
        for (t, case) in history.threads.iter().zip(&cases) {
            let retained = serde_json::from_value::<Option<TokenUsage>>(case.seed["usage"].clone()).unwrap();
            assert_eq!(t.usage.as_ref(), retained.as_ref());
            assert_eq!(t.usage.as_ref().map(TokenUsage::is_valid), case.stored_valid);
            assert_eq!(t.session.as_deref(), case.seed["session"].as_str());
        }

        let full = chat.snapshot(&history);
        assert_eq!(full["projectId"].as_str(), Some(service.id.as_str()));
        let full_rows = full["threads"].as_array().unwrap();
        assert_eq!(full_rows.len(), cases.len());
        for ((row, private), case) in full_rows.iter().zip(&history.threads).zip(&cases) {
            // Null is explicit: a missing key would hide a wire regression.
            assert_eq!(row.get("usage"), Some(&case.public_usage));
            for key in ["id","provider","title","turnId","status","stopping","model","effort"] {
                assert_eq!(row.get(key), case.seed.get(key));
            }
            assert_eq!(row["messages"], serde_json::to_value(&private.messages).unwrap());
            let expected_start = if case.direct { case.seed["startModel"].clone() } else { Value::Null };
            assert_eq!(row.get("startModel"), Some(&expected_start));
            assert!(row.get("session").is_none());
        }

        // The real opt-in prefix bootstrap and same-revision reuse share the
        // projection. An omitted transcript prefix is not omitted usage.
        let boot = chat.snapshot_with_prefix(&history, Some(("v1", 0)));
        assert_eq!(boot["messagePrefix"]["reused"], false);
        let key = boot["messagePrefix"]["id"].as_str().unwrap();
        assert_eq!(boot["threads"], full["threads"]);
        let compact = chat.snapshot_with_prefix(&history, Some((key, 0)));
        assert_eq!(compact["messagePrefix"]["id"], key);
        assert_eq!(compact["messagePrefix"]["reused"], true);
        assert_eq!(compact["messagePrefix"]["counts"], json!(vec![2; cases.len()]));
        let mut reconstructed = compact["threads"].clone();
        let compact_rows = reconstructed.as_array_mut().unwrap();
        assert_eq!(compact_rows.len(), full_rows.len());
        for (row, original) in compact_rows.iter_mut().zip(full_rows) {
            assert_eq!(row["messages"], json!([]));
            assert_eq!(row.get("usage"), original.get("usage"));
            row["messages"] = original["messages"].clone();
        }
        assert_eq!(reconstructed, full["threads"]);

        // Neither projection changed private usage, identity, status, model,
        // messages, session, or any other serialized History field.
        assert_eq!(serde_json::to_value(&*history).unwrap(), memory_before);
        let stored_after: Value = service.store.chat_read().unwrap();
        assert_eq!(stored_after, stored_before);
        let typed_after: History = service.store.chat_read().unwrap();
        assert_eq!(serde_json::to_value(&typed_after).unwrap(), typed_before);
    }
}


// Exercise the actual host callback, control and persistence boundaries in
// a disposable store, with synthetic typed native events and no CLI process.
#[cfg(test)]
mod terminal_report_tests {
    use super::*;

    const THREAD: &str = "fixture-thread";
    const TURN: &str = "fixture-turn";
    const NOTE: &str = "Codex reported that it compacted the conversation context.";
    const STOP_COMPLETED: &str =
        "Stop was requested, but Codex reported this turn completed. Cancellation was not confirmed.";

    fn fixture() -> (tempfile::TempDir, Host, mpsc::Receiver<NativeControl>, Reports) {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let service = Service::open(&temp.path().join("data"), &project).unwrap();
        // Construct the real local host without invoking configure_cockpit or
        // creating any listener. The fixture never dispatches a provider.
        let chat = Chat::new(&service).unwrap();
        let host = Host {
            native: chat,
            #[cfg(feature = "desktop")]
            knowledge_root: None,
            worktree_writer: Arc::new(Mutex::new(())),
            option_readers: Arc::new(tokio::sync::Semaphore::new(4)),
            revisions: service.subscribe(),
            subscribers: Arc::new(tokio::sync::Semaphore::new(crate::events::MAX_STREAMS)),
            service: Arc::new(Mutex::new(service)),
            authority: "dreaming.test".into(),
            origin: "http://dreaming.test".into(),
            assets: Arc::new(HashMap::new()),
            pairing: Arc::new(Mutex::new(crate::Pairing {
                code: None, session: None, issued: std::time::Instant::now(),
            })),
        };
        let mut thread: Thread = serde_json::from_value(json!({
            "id": THREAD, "provider":"codex", "title":"Synthetic direct terminal",
            "turnId":"previous-turn", "status":"completed", "stopping":false,
            "session":"fixture-session", "startModel":"fixture-previous",
            "messages":[{"role":"context","text":NOTE,"at_ms":1},
                        {"role":"user","text":"Prior question","at_ms":2},
                        {"role":"assistant","text":"Prior answer","at_ms":3}]
        })).unwrap();
        let reports = Reports::direct(&thread);
        // The normal host admission clears prior usage/start model before
        // the running turn; retain only its genuine previous context note.
        thread.turn_id = TURN.into();
        thread.status = "running".into();
        thread.start_model = None;
        thread.usage = None;
        thread.message("user", "Current question".into());
        thread.message("assistant", "Current answer".into());
        let (sender, receiver) = mpsc::channel(4);
        {
            let mut data = host.native.state.lock().unwrap();
            data.threads.push(thread);
            data.active.insert(TURN.into(), sender);
            persist(&host, &data).unwrap();
        }
        (temp, host, receiver, reports)
    }

    fn sample_value() -> Value {
        json!({
            "last":{"inputTokens":30,"cachedInputTokens":2,"outputTokens":5,
                    "reasoningOutputTokens":1,"totalTokens":35},
            "total":{"inputTokens":100,"cachedInputTokens":12,"outputTokens":50,
                     "reasoningOutputTokens":3,"totalTokens":150},
            "modelContextWindow":4096
        })
    }

    fn sample() -> TokenUsage {
        serde_json::from_value(sample_value()).unwrap()
    }

    fn observations() -> [NativeEvent; 3] {
        [
            NativeEvent::ContextCompacted,
            NativeEvent::StartModel("fixture-current".into()),
            NativeEvent::Usage(sample()),
        ]
    }

    fn send_report(host: &Host, reports: &Reports, staged: &mut TerminalReports, event: NativeEvent) {
        observe(host, TURN, event, reports, staged).unwrap();
    }

    fn memory(host: &Host) -> Value {
        serde_json::to_value(&*host.native.state.lock().unwrap()).unwrap()
    }

    fn stored(host: &Host) -> Value {
        host.service.lock().unwrap().store.chat_read().unwrap()
    }

    fn public(host: &Host) -> Value {
        host.native.snapshot(&host.native.state.lock().unwrap())["threads"][0].clone()
    }

    fn context_count(thread: &Value, text: &str) -> usize {
        thread["messages"].as_array().unwrap().iter()
            .filter(|m| m["role"] == "context" && m["text"] == text)
            .count()
    }

    fn assert_no_reports(host: &Host) {
        let recorded = stored(host);
        let row = &recorded["threads"][0];
        assert!(row["usage"].is_null() && row["startModel"].is_null());
        assert_eq!(context_count(row, NOTE), 1, "previous note retained; no provisional note");
        let visible = public(host);
        assert!(visible["usage"].is_null() && visible["startModel"].is_null());
        assert_eq!(context_count(&visible, NOTE), 1);
    }

    #[test]
    fn direct_terminal_reports_commit_together_after_accepted_host_completion() {
        let (_temp, host, _receiver, reports) = fixture();
        let pre = memory(&host);
        let disk = stored(&host);
        let mut staged = TerminalReports::default();
        for event in observations() {
            send_report(&host, &reports, &mut staged, event);
            assert_eq!(memory(&host), pre);
            assert_eq!(stored(&host), disk);
            assert_no_reports(&host);
        }
        send_report(&host, &reports, &mut staged, NativeEvent::Completed);
        let row = public(&host);
        assert_eq!(row["status"], "completed");
        assert_eq!(row["usage"], sample_value());
        assert_eq!(row["startModel"], "fixture-current");
        assert_eq!(context_count(&row, NOTE), 2);
        let messages = row["messages"].as_array().unwrap();
        assert_eq!(messages[messages.len() - 2]["text"], NOTE);
        assert_eq!(messages.last().unwrap()["role"], "context");
        assert!(messages.last().unwrap()["text"].as_str().unwrap()
            .contains("fixture-previous at the previous turn start and fixture-current at this one"));
        let private = stored(&host);
        assert_eq!(private["threads"][0]["usage"], sample_value());
        assert_eq!(private["threads"][0]["startModel"], "fixture-current");
        assert_eq!(private["threads"][0]["messages"], row["messages"]);
        assert!(host.native.state.lock().unwrap().active.is_empty());
        assert!(!staged.compacted && staged.start_model.is_none() && staged.usage.is_none());
    }

    #[test]
    fn direct_terminal_reports_cannot_escape_stop_between_any_observation_and_completion() {
        for prefix in 0..=3 {
            let (_temp, host, mut receiver, reports) = fixture();
            let mut staged = TerminalReports::default();
            let mut events = observations().into_iter();
            for event in events.by_ref().take(prefix) {
                send_report(&host, &reports, &mut staged, event);
            }
            {
                let mut history = host.native.state.lock().unwrap();
                control(
                    &host, &mut history,
                    Interrupt {
                        project_id: host.native.project.clone(),
                        thread_id: THREAD.into(), turn_id: TURN.into(),
                    },
                    None,
                ).unwrap();
            }
            assert!(matches!(receiver.try_recv(), Ok(NativeControl::Interrupt)));
            // Stop's real persistence must not capture the pre-Stop subset.
            assert_no_reports(&host);
            for event in events {
                send_report(&host, &reports, &mut staged, event);
            }
            send_report(&host, &reports, &mut staged, NativeEvent::Completed);
            let row = public(&host);
            assert_eq!(row["status"], "completed", "not a fabricated interruption");
            assert_eq!(context_count(&row, STOP_COMPLETED), 1);
            assert_no_reports(&host);
            assert_eq!(context_count(&stored(&host)["threads"][0], STOP_COMPLETED), 1);
            assert!(host.native.state.lock().unwrap().active.is_empty());
            assert!(!staged.compacted && staged.start_model.is_none() && staged.usage.is_none());
        }
    }

    #[test]
    fn direct_terminal_usage_only_does_not_infer_startup_or_compaction() {
        let (_temp, host, _receiver, reports) = fixture();
        let mut staged = TerminalReports::default();
        send_report(&host, &reports, &mut staged, NativeEvent::Usage(sample()));
        assert_no_reports(&host);
        send_report(&host, &reports, &mut staged, NativeEvent::Completed);
        let row = public(&host);
        assert_eq!(row["usage"], sample_value());
        assert!(row["startModel"].is_null());
        assert_eq!(context_count(&row, NOTE), 1);
        assert_eq!(stored(&host)["threads"][0]["usage"], sample_value());
        assert_eq!(row["messages"].as_array().unwrap().last().unwrap()["role"], "assistant");
    }

    // The existing Host/Store boundary must not expose a durable success
    // when persistence is unavailable. The synthetic failure is a poisoned
    // fixture service mutex, not a SQLite disk/transaction fault.
    #[cfg(unix)]
    #[test]
    fn direct_terminal_failed_persistence_withholds_completion_and_continuation() {
        use dreaming_providers::process::LocalImage;
        use std::{cell::Cell, os::unix::fs::PermissionsExt};
        assert!([
            "DREAMING_COCKPIT_GRANT", "DREAMING_CODEX_BIN",
            "DREAMING_CLAUDE_BIN", "DREAMING_PEER_BIN",
        ].iter().all(|name| std::env::var_os(name).is_none()));

        let (temp, mut host, _receiver, reports) = fixture();
        // As in direct_resume_admission_tests, this inert image qualifies
        // availability only. The fail-only commit below precludes launch.
        let executable = temp.path().canonicalize().unwrap().join("inert-terminal-codex");
        std::fs::write(&executable, b"# Inert fixture; no executable commands.\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let image = LocalImage::inspect(&executable).unwrap();
        host.native.runtime = NativeRuntime::from_env().with_image(Provider::Codex, Some(image));
        assert!(host.native.runtime.available(Provider::Codex));
        let disk_before = stored(&host);
        assert_eq!(disk_before["threads"][0]["status"], "running");
        assert!(disk_before["threads"][0]["directTip"].is_null());
        let mut staged = TerminalReports::default();
        let tip = DirectTip::observed("fixture-session", "fixture-terminal-native-turn").unwrap();
        send_report(&host, &reports, &mut staged, NativeEvent::ConfirmedTip(tip));
        for event in observations() {
            send_report(&host, &reports, &mut staged, event);
        }
        assert_eq!(stored(&host), disk_before);
        assert_eq!(host.native.state.lock().unwrap().threads[0].direct_tip, Some(tip));
        assert_no_reports(&host);
        let changes = host.native.changes();

        // No production fault hook, SQL mutation, real provider, or shared
        // environment change. Catch only this owned fixture's deliberate panic.
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _owned = host.service.lock().unwrap();
            panic!("synthetic terminal fixture service mutex unavailable");
        }));
        assert!(poisoned.is_err() && host.service.is_poisoned());

        let outcome = observe(&host, TURN, NativeEvent::Completed, &reports, &mut staged);
        let row = public(&host);
        let live_before_probe = memory(&host);
        let (tip_retained, active_retired) = {
            let history = host.native.state.lock().unwrap();
            (history.threads[0].direct_tip.is_some(), history.active.is_empty())
        };
        // Only the test observer reads the poisoned fixture's existing Store.
        // Never clear poison, retry a write, or allow a production bypass.
        let disk_read = || -> Value {
            let service = match host.service.lock() {
                Err(poison) => poison.into_inner(),
                Ok(_) => panic!("fixture fault was cleared unexpectedly"),
            };
            service.store.chat_read().unwrap()
        };
        let disk_unchanged = disk_read() == disk_before;
        let request: SendRequest = serde_json::from_value(json!({
            "requestId":"fixture-failed-persistence-followup",
            "projectId":host.native.project,"threadId":THREAD,
            "provider":"codex","prompt":"Unsent continuation probe"
        })).unwrap();
        let digest = dreaming_slp::sha256(&serde_json::to_vec(&request).unwrap());
        let commit_calls = Cell::new(0usize);
        let result = {
            let mut history = host.native.state.lock().unwrap();
            start_bound(&host, &mut history, request, digest, None, |_| {
                commit_calls.set(commit_calls.get() + 1);
                Err(Error::Rejected("Fixture committer refused before launch."))
            })
        };
        // The follow-up probe is admission-only, with an unconditional
        // committer rejection. Both live and durable histories must stay exact.
        assert!(result.is_err());
        assert_eq!(memory(&host), live_before_probe);
        assert_eq!(disk_read(), disk_before);
        assert!(host.native.state.lock().unwrap().active.is_empty());
        assert!(host.service.is_poisoned());

        let answer_retained = row["messages"].as_array().unwrap().iter().any(|m| {
            m["role"] == "assistant" && m["text"] == "Current answer"
        });
        let generic_uncertainty = row["messages"].as_array().unwrap().iter().any(|m| {
            m["role"] == "system"
                && m["text"] == "Chat persistence failed. Delivery is uncertain."
        });
        let report_retained = !row["usage"].is_null() || !row["startModel"].is_null()
            || context_count(&row, NOTE) != 1;
        let readback_notified = changes.has_changed().unwrap();
        eprintln!("TERMINAL_DURABILITY_RED fault=service_mutex_poison observation_ok={} status={} tip_retained={} reports_retained={} compaction_notes={} durable_preimage_unchanged={} active_retired={} answer_retained={} generic_uncertainty={} readback_notified={} committer_calls={} launch_path_reached=false",
            outcome.is_ok(), row["status"], tip_retained, report_retained,
            context_count(&row, NOTE), disk_unchanged, active_retired, answer_retained,
            generic_uncertainty, readback_notified, commit_calls.get());

        assert!(disk_unchanged && active_retired && answer_retained);
        assert!(
            outcome.is_err() && row["status"] == "failed" && !tip_retained
                && !report_retained && generic_uncertainty && readback_notified
                && commit_calls.get() == 0,
            "undurable terminal result must not publish completion or admit continuation"
        );
    }

    fn inert_unlinked_exchange(data: &mut History) {
        // An unrelated, unclaimable synthetic exchange makes drain visible.
        // It has no route/recipient/session to launch, and no provider call.
        let mut value = serde_json::to_value(&data.relay).unwrap();
        value["exchanges"] = json!([{
            "sender":"missing-fixture-source","recipient":"missing-fixture-destination",
            "mission":null,"generation":0,"turn":null,"offset":0,
            "route":null,"seq":null,"delivery":null,"done":false
        }]);
        data.relay = serde_json::from_value(value).unwrap();
    }

    #[test]
    fn checked_ordinary_terminal_commits_tip_before_unrelated_drain() {
        let (_temp, host, _receiver, reports) = fixture();
        {
            let mut data = host.native.state.lock().unwrap();
            inert_unlinked_exchange(&mut data);
            persist(&host, &data).unwrap();
        }
        let before = stored(&host);
        let mut staged = TerminalReports::default();
        let tip = DirectTip::observed("fixture-session", "fixture-checked-terminal").unwrap();
        send_report(&host, &reports, &mut staged, NativeEvent::ConfirmedTip(tip));
        for event in observations() {
            send_report(&host, &reports, &mut staged, event);
        }
        assert_eq!(stored(&host), before);
        let changes = host.native.changes();
        send_report(&host, &reports, &mut staged, NativeEvent::Completed);
        let live = memory(&host);
        let durable = stored(&host);
        assert_eq!(live, durable);
        assert_eq!(public(&host)["status"], "completed");
        assert_eq!(public(&host)["usage"], sample_value());
        assert_eq!(live["threads"][0]["directTip"], serde_json::to_value(tip).unwrap());
        assert_eq!(live["relay"]["exchanges"][0]["done"], true);
        assert!(!staged.durability_failed && changes.has_changed().unwrap());
        assert!(host.native.state.lock().unwrap().active.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn checked_ordinary_terminal_failure_retains_sibling_and_never_repeats() {
        for interrupted in [false, true] {
            let (temp, host, mut receiver, reports) = fixture();
            let replay: SendRequest = serde_json::from_value(json!({
                "requestId":"fixture-accepted-original",
                "projectId":host.native.project,"threadId":THREAD,
                "provider":"codex","prompt":"Current question"
            })).unwrap();
            let replay_digest = dreaming_slp::sha256(&serde_json::to_vec(&replay).unwrap());
            let (sibling_sender, _sibling_receiver) = mpsc::channel(4);
            {
                let mut data = host.native.state.lock().unwrap();
                let mut sibling = data.threads[0].clone();
                sibling.id = "sibling-thread".into();
                sibling.turn_id = "sibling-turn".into();
                sibling.session = Some("sibling-session".into());
                sibling.message("assistant", "Sibling observation".into());
                data.threads.push(sibling);
                data.active.insert("sibling-turn".into(), sibling_sender.clone());
                data.receipts.insert(replay.request_id.clone(), replay_digest.clone());
                data.selections.insert(replay.request_id.clone(), THREAD.into());
                inert_unlinked_exchange(&mut data);
                persist(&host, &data).unwrap();
            }
            let mut staged = TerminalReports::default();
            let tip = DirectTip::observed("fixture-session", "fixture-checked-failure").unwrap();
            send_report(&host, &reports, &mut staged, NativeEvent::ConfirmedTip(tip));
            for event in observations() {
                send_report(&host, &reports, &mut staged, event);
            }
            if interrupted {
                let mut data = host.native.state.lock().unwrap();
                control(&host, &mut data, Interrupt {
                    project_id: host.native.project.clone(),
                    thread_id: THREAD.into(), turn_id: TURN.into(),
                }, None).unwrap();
                assert!(matches!(receiver.try_recv(), Ok(NativeControl::Interrupt)));
            }
            let prev = memory(&host);
            let disk_before = stored(&host);
            let mut changes = host.native.changes();
            let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _owned = host.service.lock().unwrap();
                panic!("synthetic checked terminal fixture service mutex unavailable");
            }));
            assert!(poisoned.is_err() && host.service.is_poisoned());
            let event = if interrupted { NativeEvent::Interrupted } else { NativeEvent::Completed };
            let outcome = observe(&host, TURN, event, &reports, &mut staged);
            assert_eq!(outcome, Err(TERMINAL_PERSIST_UNCERTAIN.into()));
            assert!(staged.durability_failed && !staged.compacted
                && staged.usage.is_none() && staged.start_model.is_none());
            let after = memory(&host);
            let row = &after["threads"][0];
            assert_eq!(row["status"], "failed");
            assert!(row["directTip"].is_null() && row["usage"].is_null()
                && row["startModel"].is_null() && row["approval"].is_null());
            assert_eq!(row["stopping"], false);
            let old_messages = prev["threads"][0]["messages"].as_array().unwrap();
            let current_messages = row["messages"].as_array().unwrap();
            assert_eq!(&current_messages[..old_messages.len()], old_messages.as_slice());
            assert_eq!(current_messages.len(), old_messages.len()+1);
            assert_eq!(current_messages.last().unwrap()["role"], "system");
            assert_eq!(current_messages.last().unwrap()["text"], TERMINAL_PERSIST_UNCERTAIN);
            assert_eq!(after["threads"][1], prev["threads"][1]);
            assert_eq!(after["receipts"], prev["receipts"]);
            assert_eq!(after["selections"], prev["selections"]);
            assert_eq!(after["relay"], prev["relay"]); // no unrelated drain
            {
                let data = host.native.state.lock().unwrap();
                assert_eq!(data.active.len(), 1);
                assert!(!data.active.contains_key(TURN));
                assert!(data.active["sibling-turn"].same_channel(&sibling_sender));
            }
            assert!(changes.has_changed().unwrap());
            let _ = changes.borrow_and_update();
            // The actual outer worker-result helper consumes no provider text
            // authority. Its local flag keeps an already-finalized fault from
            // retrying a write, appending another note or draining other actors.
            finish_worker_result(&host, TURN, &reports, true, outcome, &staged);
            assert_eq!(observe(&host, TURN, NativeEvent::Completed, &reports, &mut staged),
                Err(TERMINAL_PERSIST_UNCERTAIN.into()));
            assert_eq!(memory(&host), after);
            assert!(!changes.has_changed().unwrap());
            {
                let mut data = host.native.state.lock().unwrap();
                let selected = start_bound(&host, &mut data, replay, replay_digest, None, |_| {
                    panic!("historical accepted receipt must never reach new commit")
                }).unwrap();
                assert_eq!(selected.as_deref(), Some(THREAD));
            }
            assert_eq!(memory(&host), after);
            let service = match host.service.lock() {
                Err(poison) => poison.into_inner(),
                Ok(_) => panic!("fixture fault was cleared unexpectedly"),
            };
            let durable: Value = service.store.chat_read().unwrap();
            assert_eq!(durable, disk_before);
            drop(service);
            assert!(host.service.is_poisoned());
            drop(host);
            // Real reopen reads the old durable running state and applies the
            // existing restart rule in memory; it does not fabricate a commit.
            let service = Service::open(&temp.path().join("data"), &temp.path().join("project")).unwrap();
            let restarted = Chat::new(&service).unwrap();
            let data = restarted.state.lock().unwrap();
            assert_eq!(data.threads[0].status, "failed");
            assert!(data.threads[0].direct_tip.is_none() && data.active.is_empty());
            assert_eq!(data.threads[0].messages.last().unwrap().text.as_str(),
                "Host restarted during delivery. The turn was not replayed. Start a new conversation.");
            let durable: Value = service.store.chat_read().unwrap();
            assert_eq!(durable, disk_before);
        }
    }

    // The same ordinary Direct terminal commit boundary applies to Claude,
    // which resumes by its confirmed UUID rather than a Codex tip. No real
    // CLI, tool call, compaction report or other provider witness is invented.
    #[cfg(unix)]
    fn claude_terminal_fixture() -> (tempfile::TempDir, Host, mpsc::Receiver<NativeControl>, Reports) {
        use dreaming_providers::process::LocalImage;
        use std::os::unix::fs::PermissionsExt;
        assert!([
            "DREAMING_COCKPIT_GRANT", "DREAMING_CODEX_BIN",
            "DREAMING_CLAUDE_BIN", "DREAMING_PEER_BIN",
        ].iter().all(|name| std::env::var_os(name).is_none()));
        let (temp, mut host, receiver, _) = fixture();
        // The inert image proves availability so the continuation assertion
        // reaches the actual admission policy. Its committer always refuses
        // before launch; an executable comment is never run.
        let executable = temp.path().canonicalize().unwrap().join("inert-terminal-claude");
        std::fs::write(&executable, b"# Inert fixture; no executable commands.\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let image = LocalImage::inspect(&executable).unwrap();
        host.native.runtime = NativeRuntime::from_env().with_image(Provider::Claude, Some(image));
        assert!(host.native.runtime.available(Provider::Claude));
        let mut thread: Thread = serde_json::from_value(json!({
            "id": THREAD, "provider":"claude", "title":"Synthetic Direct Claude terminal",
            "turnId":"previous-turn", "status":"completed", "stopping":false,
            "session":"7d582a89-86e2-43fd-a214-4088c34bcc42",
            "messages":[{"role":"user","text":"Prior Claude question","at_ms":1},
                        {"role":"assistant","text":"Prior Claude answer","at_ms":2}]
        })).unwrap();
        let reports = Reports::direct(&thread);
        assert!(matches!(&reports, Reports::Direct(None)));
        thread.turn_id = TURN.into();
        thread.status = "running".into();
        thread.message("user", "Current Claude question".into());
        thread.message("assistant", "Current Claude answer".into());
        {
            let mut data = host.native.state.lock().unwrap();
            data.threads[0] = thread;
            persist(&host, &data).unwrap();
        }
        (temp, host, receiver, reports)
    }

    #[cfg(unix)]
    fn claude_followup(host: &Host, id: &str, prompt: &str) -> SendRequest {
        serde_json::from_value(json!({
            "requestId":id,"projectId":host.native.project,"threadId":THREAD,
            "provider":"claude","prompt":prompt
        })).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn checked_claude_ordinary_terminal_commits_before_drain_and_preserves_continuation() {
        use std::cell::Cell;
        for interrupted in [false, true] {
            let (_temp, host, mut receiver, reports) = claude_terminal_fixture();
            {
                let mut data = host.native.state.lock().unwrap();
                inert_unlinked_exchange(&mut data);
                persist(&host, &data).unwrap();
            }
            if interrupted {
                let mut data = host.native.state.lock().unwrap();
                control(&host, &mut data, Interrupt {
                    project_id: host.native.project.clone(),
                    thread_id: THREAD.into(), turn_id: TURN.into(),
                }, None).unwrap();
                assert!(matches!(receiver.try_recv(), Ok(NativeControl::Interrupt)));
            }
            let before = memory(&host);
            assert_eq!(before, stored(&host));
            let changes = host.native.changes();
            let mut staged = TerminalReports::default();
            let event = if interrupted { NativeEvent::Interrupted } else { NativeEvent::Completed };
            observe(&host, TURN, event, &reports, &mut staged).unwrap();
            let live = memory(&host);
            assert_eq!(live, stored(&host));
            let row = &live["threads"][0];
            assert_eq!(row["status"], if interrupted { "interrupted" } else { "completed" });
            assert_eq!(row["messages"], before["threads"][0]["messages"]);
            assert_eq!(row["session"], before["threads"][0]["session"]);
            assert!(row["usage"].is_null() && row["startModel"].is_null()
                && row["directTip"].is_null() && row["approval"].is_null());
            assert_eq!(row["stopping"], false);
            assert_eq!(live["relay"]["exchanges"][0]["done"], true);
            assert!(host.native.state.lock().unwrap().active.is_empty());
            assert!(changes.has_changed().unwrap() && !staged.durability_failed);

            // Positive completed Claude remains eligible to reach its normal
            // committer; that synthetic committer refuses before any launch.
            let request = claude_followup(&host, "fixture-claude-positive-followup", "Unsent probe");
            let digest = dreaming_slp::sha256(&serde_json::to_vec(&request).unwrap());
            let calls = Cell::new(0usize);
            let result = {
                let mut data = host.native.state.lock().unwrap();
                start_bound(&host, &mut data, request, digest, None, |_| {
                    calls.set(calls.get() + 1);
                    Err(Error::Rejected("Fixture committer refused before launch."))
                })
            };
            assert!(result.is_err());
            assert_eq!(calls.get(), if interrupted { 0 } else { 1 });
            assert_eq!(memory(&host), live);
            assert_eq!(stored(&host), live);
            assert!(host.native.state.lock().unwrap().active.is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn checked_claude_ordinary_terminal_failure_withholds_terminal_and_continuation() {
        use std::cell::Cell;
        for interrupted in [false, true] {
            let (_temp, host, mut receiver, reports) = claude_terminal_fixture();
            let replay = claude_followup(&host, "fixture-claude-accepted", "Current Claude question");
            let replay_digest = dreaming_slp::sha256(&serde_json::to_vec(&replay).unwrap());
            let (sibling_sender, _sibling_receiver) = mpsc::channel(4);
            {
                let mut data = host.native.state.lock().unwrap();
                let mut sibling = data.threads[0].clone();
                sibling.id = "sibling-thread".into();
                sibling.turn_id = "sibling-turn".into();
                sibling.session = Some("8d582a89-86e2-43fd-a214-4088c34bcc43".into());
                sibling.message("assistant", "Sibling observation".into());
                data.threads.push(sibling);
                data.active.insert("sibling-turn".into(), sibling_sender.clone());
                data.receipts.insert(replay.request_id.clone(), replay_digest.clone());
                data.selections.insert(replay.request_id.clone(), THREAD.into());
                inert_unlinked_exchange(&mut data);
                persist(&host, &data).unwrap();
            }
            if interrupted {
                let mut data = host.native.state.lock().unwrap();
                control(&host, &mut data, Interrupt {
                    project_id: host.native.project.clone(),
                    thread_id: THREAD.into(), turn_id: TURN.into(),
                }, None).unwrap();
                assert!(matches!(receiver.try_recv(), Ok(NativeControl::Interrupt)));
            }
            let prev = memory(&host);
            let disk_before = stored(&host);
            assert_eq!(disk_before, prev);
            let mut changes = host.native.changes();
            // Actual fixture Host/Store boundary fails closed. Never clear
            // its poison, retry a write, or touch another project's Store.
            let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _owned = host.service.lock().unwrap();
                panic!("synthetic Claude terminal fixture service mutex unavailable");
            }));
            assert!(poisoned.is_err() && host.service.is_poisoned());
            let event = if interrupted { NativeEvent::Interrupted } else { NativeEvent::Completed };
            let mut staged = TerminalReports::default();
            let outcome = observe(&host, TURN, event, &reports, &mut staged);
            assert_eq!(outcome, Err(TERMINAL_PERSIST_UNCERTAIN.into()));
            assert!(staged.durability_failed);
            let after = memory(&host);
            let row = &after["threads"][0];
            assert_eq!(row["status"], "failed");
            assert_eq!(public(&host)["status"], "failed");
            assert_eq!(row["session"], prev["threads"][0]["session"]);
            assert!(row["directTip"].is_null() && row["usage"].is_null()
                && row["startModel"].is_null() && row["approval"].is_null());
            assert_eq!(row["stopping"], false);
            let old_messages = prev["threads"][0]["messages"].as_array().unwrap();
            let current_messages = row["messages"].as_array().unwrap();
            assert_eq!(&current_messages[..old_messages.len()], old_messages.as_slice());
            assert_eq!(current_messages.len(), old_messages.len() + 1);
            assert_eq!(current_messages.last().unwrap()["role"], "system");
            assert_eq!(current_messages.last().unwrap()["text"], TERMINAL_PERSIST_UNCERTAIN);
            assert_eq!(after["threads"][1], prev["threads"][1]);
            assert_eq!(after["receipts"], prev["receipts"]);
            assert_eq!(after["selections"], prev["selections"]);
            assert_eq!(after["relay"], prev["relay"]);
            {
                let data = host.native.state.lock().unwrap();
                assert_eq!(data.active.len(), 1);
                assert!(!data.active.contains_key(TURN));
                assert!(data.active["sibling-turn"].same_channel(&sibling_sender));
            }
            assert!(changes.has_changed().unwrap());
            let _ = changes.borrow_and_update();
            finish_worker_result(&host, TURN, &reports, true, outcome, &staged);
            assert_eq!(observe(&host, TURN, NativeEvent::Completed, &reports, &mut staged),
                Err(TERMINAL_PERSIST_UNCERTAIN.into()));
            assert_eq!(memory(&host), after);
            assert!(!changes.has_changed().unwrap());

            let request = claude_followup(&host, "fixture-claude-failed-followup", "Unsent probe");
            let digest = dreaming_slp::sha256(&serde_json::to_vec(&request).unwrap());
            let calls = Cell::new(0usize);
            {
                let mut data = host.native.state.lock().unwrap();
                let result = start_bound(&host, &mut data, request, digest, None, |_| {
                    calls.set(calls.get() + 1);
                    Err(Error::Rejected("Fixture committer refused before launch."))
                });
                assert!(result.is_err());
                assert_eq!(calls.get(), 0);
                let selected = start_bound(&host, &mut data, replay, replay_digest, None, |_| {
                    panic!("historical accepted receipt must never reach new commit")
                }).unwrap();
                assert_eq!(selected.as_deref(), Some(THREAD));
            }
            assert_eq!(memory(&host), after);
            assert!(!changes.has_changed().unwrap());
            let disk: Value = match host.service.lock() {
                Err(poison) => poison.into_inner().store.chat_read().unwrap(),
                Ok(_) => panic!("fixture fault was cleared unexpectedly"),
            };
            assert_eq!(disk, disk_before);
            assert!(host.service.is_poisoned());
        }
    }

    #[test]
    fn terminal_reports_reject_stale_and_non_direct_events_and_failed_outcomes() {
        for scope in ["relay", "cockpit", "supervisor", "claude", "interrupted", "failed"] {
            let (_temp, host, _receiver, original) = fixture();
            let reports = if scope == "relay" { Reports::Relay } else { original };
            {
                let mut data = host.native.state.lock().unwrap();
                let t = &mut data.threads[0];
                match scope {
                    "cockpit" => {
                        t.cockpit_pin = Some(serde_json::from_value(json!({
                            "instanceId":"fixture-instance","execution":"native_codex",
                            "requested":"fixture-model","effective":"fixture-model",
                            "reasoning":null,"observedAt":1
                        })).unwrap());
                    }
                    "supervisor" => t.supervisor_for = Some("fixture-target".into()),
                    "claude" => t.provider = Provider::Claude,
                    _ => {}
                }
                persist(&host, &data).unwrap();
            }
            let pre = memory(&host);
            let disk = stored(&host);
            let mut staged = TerminalReports::default();
            assert_eq!(
                observe(&host, "stale-turn", NativeEvent::Usage(sample()), &reports, &mut staged),
                Err("Stale native turn.".into())
            );
            assert!(staged.usage.is_none());
            for event in observations() {
                send_report(&host, &reports, &mut staged, event);
                assert_eq!(memory(&host), pre);
                assert_eq!(stored(&host), disk);
            }
            if scope == "failed" {
                // Same host failure path used when owned cleanup or the
                // provider exchange returns an error, after staged events.
                let mut data = host.native.state.lock().unwrap();
                data.threads[0].fail("Synthetic cleanup failure".into());
                data.active.remove(TURN);
                relay::finish(&host, &mut data, TURN, false);
            } else {
                let result = if scope == "interrupted" { NativeEvent::Interrupted } else { NativeEvent::Completed };
                send_report(&host, &reports, &mut staged, result);
            }
            assert_no_reports(&host);
        }
    }
}

#[cfg(all(test, unix))]
mod direct_resume_admission_tests {
    use super::*;
    use dreaming_providers::process::LocalImage;
    use std::{cell::Cell, os::unix::fs::PermissionsExt};

    #[test]
    fn missing_direct_tip_rejects_before_mutating_the_completed_chat() {
        // Real local Host/SQLite admission, not a live provider. Use an
        // inert comment-only image and make every attempted commit fail,
        // so the launch boundary cannot be reached by this fixture.
        assert!(["DREAMING_COCKPIT_GRANT", "DREAMING_CODEX_BIN",
                 "DREAMING_CLAUDE_BIN", "DREAMING_PEER_BIN"]
            .iter().all(|name| std::env::var_os(name).is_none()));
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let executable = tmp.path().canonicalize().unwrap().join("inert-fixture-codex");
        std::fs::write(&executable, b"# Inert fixture; no executable commands.\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let image = LocalImage::inspect(&executable).unwrap();
        let runtime = NativeRuntime::from_env().with_image(Provider::Codex, Some(image));
        assert!(runtime.available(Provider::Codex));
        let service = Service::open_with_runtime(&tmp.path().join("data"), &project, runtime).unwrap();
        let chat = Chat::new(&service).unwrap();
        let host = Host {
            native: chat,
            #[cfg(feature = "desktop")]
            knowledge_root: None,
            worktree_writer: Arc::new(Mutex::new(())),
            option_readers: Arc::new(tokio::sync::Semaphore::new(4)),
            revisions: service.subscribe(),
            subscribers: Arc::new(tokio::sync::Semaphore::new(crate::events::MAX_STREAMS)),
            service: Arc::new(Mutex::new(service)),
            authority: "dreaming.test".into(),
            origin: "http://dreaming.test".into(),
            assets: Arc::new(HashMap::new()),
            pairing: Arc::new(Mutex::new(crate::Pairing {
                code: None, session: None, issued: std::time::Instant::now(),
            })),
        };
        let request = |id: &str| serde_json::from_value::<SendRequest>(json!({
            "requestId":id,"projectId":host.native.project,"threadId":"fixture-thread",
            "provider":"codex","prompt":"Unsent follow-up β"
        })).unwrap();
        let digest = |r: &SendRequest| dreaming_slp::sha256(&serde_json::to_vec(r).unwrap());
        let replay = request("known-replay");
        let replay_digest = digest(&replay);
        let thread: Thread = serde_json::from_value(json!({
            "id":"fixture-thread","provider":"codex","title":"Retained completed chat",
            "turnId":"previous-turn","status":"completed","stopping":false,
            "session":"fixture-native-session","model":"fixture",
            "messages":[{"role":"user","text":"Previous question","at_ms":1},
                        {"role":"assistant","text":"Previous answer","at_ms":2}]
        })).unwrap();
        assert!(thread.session.is_some() && thread.direct_tip.is_none());
        let mut data = host.native.state.lock().unwrap();
        data.threads.push(thread);
        data.receipts.insert("known-replay".into(), replay_digest.clone());
        data.selections.insert("known-replay".into(), "fixture-thread".into());
        persist(&host, &data).unwrap();
        let before = serde_json::to_vec(&*data).unwrap();
        let stored_before: Value = host.service.lock().unwrap().store.chat_read().unwrap();

        let commit_calls = Cell::new(0);
        let refuse_commit = |_: &History| -> Result<Option<String>, Error> {
            commit_calls.set(commit_calls.get()+1);
            Err(Error::Rejected("Fixture committer refused before launch."))
        };
        let next = request("missing-tip");
        let next_digest = digest(&next);
        let result = start_bound(&host, &mut data, next, next_digest, None, &refuse_commit);
        assert!(matches!(result, Err(Error::Rejected(
            "This follow-up was not sent. The previous Codex turn is not verified for continuation. Your chat is unchanged. Keep the draft or copy it into a separate new Codex chat."
        ))));
        assert_eq!(commit_calls.get(),0);
        assert!(data.active.is_empty());
        assert_eq!(serde_json::to_vec(&*data).unwrap(), before);
        let stored_after: Value = host.service.lock().unwrap().store.chat_read().unwrap();
        assert_eq!(stored_after, stored_before);

        // A matching previous request still returns its existing selection
        // without re-admission; a conflicting replay remains a conflict.
        assert_eq!(start_bound(&host, &mut data, replay, replay_digest, None, &refuse_commit).unwrap(),
                   Some("fixture-thread".into()));
        let conflicting = request("known-replay");
        assert!(matches!(start_bound(&host, &mut data, conflicting,
            "different-fixture-digest".into(), None, &refuse_commit), Err(Error::Conflict)));
        assert_eq!(commit_calls.get(),0);
        assert_eq!(serde_json::to_vec(&*data).unwrap(), before);
        assert!(data.active.is_empty());

        // Presence of a tip does not prove live equality. It only preserves
        // the old admission path, which reaches our fail-only committer and
        // rolls back. A new separate chat has no preceding tip requirement.
        let mut with_tip = data.clone();
        with_tip.threads[0].direct_tip = DirectTip::observed(
            "fixture-native-session", "previous-native-turn",
        );
        assert!(with_tip.threads[0].direct_tip.is_some());
        let with_tip_before = serde_json::to_value(&with_tip).unwrap();
        let follow = request("with-tip");
        let follow_digest = digest(&follow);
        assert!(matches!(start_bound(&host, &mut with_tip, follow, follow_digest, None,
            &refuse_commit), Err(Error::Rejected("Fixture committer refused before launch."))));
        assert_eq!(commit_calls.get(),1);
        assert!(with_tip.active.is_empty());
        assert_eq!(serde_json::to_value(&with_tip).unwrap(), with_tip_before);

        let mut separate = request("new-chat");
        separate.thread_id = None;
        let separate_digest = digest(&separate);
        assert!(matches!(start_bound(&host, &mut data, separate, separate_digest, None,
            &refuse_commit), Err(Error::Rejected("Fixture committer refused before launch."))));
        assert_eq!(commit_calls.get(),2);
        assert!(data.active.is_empty());
        assert_eq!(serde_json::to_vec(&*data).unwrap(), before);
        let stored_final: Value = host.service.lock().unwrap().store.chat_read().unwrap();
        assert_eq!(stored_final, stored_before);
    }
}
