//! Owner-only projections. A chat can resume only its own completed provider session.
mod access;
mod approval;
pub(crate) mod changes;
mod composer;
mod diff;
pub(crate) mod find;
pub(crate) mod fork_draft;
pub(crate) mod held;
pub(crate) mod insert;
mod jump;
mod local;
mod outcomes;
pub(crate) use outcomes::awaiting;
pub(crate) mod plan;
mod prefix;
mod receipt;
pub(crate) mod recent;
mod recover;
mod reuse;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod session_info;
mod usage;
use super::*;
use crate::view::icon;
pub(crate) use access::Choice;
pub(crate) use local::Local;
use maud::{html, Html};
use serde::Deserialize;
use std::{collections::BTreeMap, rc::Rc};

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    message_prefix: Option<prefix::Prefix>,
    // Set only from the renderer origin after an authenticated readback.
    // A JSON field cannot turn an ordinary browser into a local WebView.
    #[serde(skip)]
    pub(crate) local: bool,
    #[serde(default)]
    pub workspace_write_available: bool,
    #[serde(default)]
    pub(crate) thread_rename_v1: bool,
    #[serde(default)]
    pub(crate) thread_pin_v1: bool,
    #[serde(default)]
    pub(crate) thread_archive_v1: bool,
    edit_scope_v1: Option<String>,
    pub(crate) fork_draft_epoch_v1: Option<String>,
    pub(crate) workspace_status_supported: Option<bool>,
    pub(crate) workspace_status_scope: Option<String>,
    pub project_id: String,
    pub selected_thread_id: Option<String>,
    recent_direct_turn: Option<String>,
    #[serde(default)]
    pub(crate) archived_profile_turns: std::collections::BTreeSet<String>,
    pub providers: Vec<Provider>,
    pub threads: Vec<Thread>,
    #[serde(default)]
    pub supervisors: Vec<Value>,
    #[serde(default)]
    pub inbox: Vec<Value>,
    #[serde(default)]
    pub external_available: bool,
}

#[derive(Deserialize, PartialEq)]
pub struct Provider {
    pub provider: String,
    pub available: bool,
    pub detail: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    #[serde(default = "read_only")]
    pub mode: String,
    pub profile: Option<Value>,
    pub id: String,
    pub provider: String,
    pub title: String,
    #[serde(default)]
    pub(crate) title_revision: u32,
    #[serde(default)]
    pub(crate) pinned: bool,
    #[serde(default)]
    pub(crate) pin_revision: u32,
    #[serde(default)]
    pub(crate) archived: bool,
    #[serde(default)]
    pub(crate) archive_revision: u32,
    #[serde(default)]
    pub(crate) archive_blocked: bool,
    pub cockpit_pin: Option<Value>,
    pub supervisor_for: Option<String>,
    pub turn_id: String,
    pub status: String,
    // Optional negative-only owner projection. Missing/false is not proof
    // of readiness and does not replace native live continuation checks.
    #[serde(default)]
    pub(crate) continuation_unavailable_v1: bool,
    // Optional positive source marker, not a grant or a replay witness.
    #[serde(default, deserialize_with = "reuse::owner_request_index")]
    pub(crate) owner_request_draft_v1: Option<u32>,
    pub stopping: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub usage: Option<Value>,
    pub start_model: Option<String>,
    pub reported_plan: Option<Value>,
    #[serde(default)]
    pub retry_reported: bool,
    pub messages: Vec<Message>,
    pub approval: Option<Approval>,
}

#[derive(Clone, Deserialize)]
pub struct Message {
    pub role: String,
    // A compact read borrows this completed body from the previous view.
    // Never copy an entire transcript just to compare a new live tail.
    #[serde(deserialize_with = "shared_text")]
    pub text: Rc<String>,
}

fn shared_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Rc<String>, D::Error> {
    String::deserialize(d).map(Rc::new)
}

impl PartialEq for Message {
    fn eq(&self, other: &Self) -> bool {
        self.role == other.role && (Rc::ptr_eq(&self.text, &other.text) || self.text == other.text)
    }
}

// The final read can contain an answer or tool *and* an inert context
// receipt. Inspect the changed suffix, not just the last row. Retention
// deliberately stops at peer rows, so verify equality again after those.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn arrived(old: &[Message], now: &[Message], retained: usize) -> bool {
    now.iter().enumerate().skip(retained).any(|(i, message)| {
        matches!(message.role.as_str(), "assistant" | "tool") && old.get(i) != Some(message)
    })
}

#[derive(Deserialize, PartialEq)]
pub struct Approval {
    pub id: String,
    description: String,
}

fn read_only() -> String {
    "read-only".into()
}
impl Thread {
    pub fn active(&self) -> bool {
        matches!(self.status.as_str(), "running" | "approval")
    }
}

// Presentation state only; no host timestamp or session ordering is inferred.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum OtherChatSort {
    #[default]
    Server,
    TitleAscending,
    TitleDescending,
}

impl OtherChatSort {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "server" => Self::Server,
            "title-asc" => Self::TitleAscending,
            "title-desc" => Self::TitleDescending,
            _ => return None,
        })
    }
    fn value(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::TitleAscending => "title-asc",
            Self::TitleDescending => "title-desc",
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum OtherChatSortAvailability {
    NotOffered,
    OverBudget,
    Available,
}

pub(crate) const OTHER_CHAT_SORT_ID: &str = "chat-other-sort";
pub(crate) const OTHER_CHAT_ROWS_ID: &str = "chat-other-rows";
const SORT_THREAD_LIMIT: usize = 256;
const SORT_TITLE_BYTES: usize = 1024;

#[derive(Default)]
pub struct Chat {
    pub(crate) local: Local,
    pub(crate) choice: Choice,
    pub(crate) profile: Option<(String, u64)>,
    pub open: bool,
    pub(crate) archive_open: bool,
    // Session-local preference, scoped to the project that admitted it.
    other_chat_sort: Option<(String, OtherChatSort)>,
    pub selected: Option<String>,
    pub snapshot: Option<Snapshot>,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub route: Option<String>,
    pub(crate) confirm_provider: bool,
    pub(crate) held: held::Held,
    // Only for the unsent New chat draft. Other conversations stay usable.
    pub(crate) review_settings: bool,
    pub drafts: BTreeMap<Option<String>, String>,
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) draft_positions: BTreeMap<Option<String>, (u32, u32, String)>,
    pub pending: bool,
    stop: composer::Stops,
    pub error: Option<String>,
    pub retry: Option<Value>,
    pub relay_retry: Option<Value>,
}

// A pending direct choice is local, ephemeral presentation intent only.
// Pair/navigation/transport/choice epochs and the previous destination
// must still match before a deferred change may clear any settings.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DirectChoiceEpochs {
    pub(crate) pairing: u32,
    pub(crate) navigation: u32,
    pub(crate) workspace_sequence: u32,
    pub(crate) chat_sequence: u32,
    pub(crate) choice_sequence: u32,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(PartialEq, Eq)]
pub(crate) struct DirectChoiceStamp {
    epochs: DirectChoiceEpochs,
    project: String,
    revision: u64,
    provider: String,
    proposed: String,
    route: Option<String>,
    confirm_provider: bool,
    mode: Choice,
    profile: Option<(String, u64)>,
    model: String,
    effort: String,
}

// Match the native chat prompt and both HTTP/embedded request body ceilings.
#[cfg(any(target_arch = "wasm32", test))]
const MAX_SEND_PROMPT_BYTES: usize = 64 * 1024;
#[cfg(any(target_arch = "wasm32", test))]
const MAX_SEND_REQUEST_BYTES: usize = 128 * 1024;

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SendBudgetError {
    PromptBytes,
    NullCharacter,
    RequestBytes,
}

#[cfg(any(target_arch = "wasm32", test))]
impl SendBudgetError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::PromptBytes => "Nothing was sent. Message exceeds 65,536 UTF-8 bytes. Shorten the draft.",
            Self::NullCharacter => "Nothing was sent. The message contains a NUL character. Remove it from the draft.",
            Self::RequestBytes => "Nothing was sent. The encoded request exceeds 131,072 bytes. Shorten the draft.",
        }
    }
}

impl Chat {
    pub(crate) fn archive_badge_ready(&self) -> bool {
        self.error.is_none() && !self.pending
    }

    pub fn threads(&self) -> &[Thread] {
        self.snapshot.as_ref().map_or(&[], |d| &d.threads)
    }
    pub fn thread(&self) -> Option<&Thread> {
        self.threads()
            .iter()
            .find(|t| t.supervisor_for.is_none() && Some(&t.id) == self.selected.as_ref())
    }
    fn provider(&self) -> Option<&Provider> {
        let providers = &self.snapshot.as_ref()?.providers;
        let key = self.thread().map_or(&self.provider, |t| &t.provider);
        if key.is_empty() {
            providers
                .iter()
                .find(|p| p.available)
                .or_else(|| providers.first())
        } else {
            providers.iter().find(|p| &p.provider == key)
        }
    }
    // A direct choice must name one currently offered native provider. A
    // missing, duplicated or foreign-project row is not availability.
    fn direct_provider_available(&self, w: &Workspace, value: &str) -> bool {
        if !matches!(value, "codex" | "claude") || w.project_id.is_empty() {
            return false;
        }
        let Some(snapshot) = self.snapshot.as_ref().filter(|s| s.project_id == w.project_id) else {
            return false;
        };
        let mut rows = snapshot.providers.iter().filter(|p| p.provider == value);
        rows.next().is_some_and(|p| p.available) && rows.next().is_none()
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn displayed_provider(&self) -> &str {
        if self.confirm_provider {
            ""
        } else if self.route.is_some() {
            "cockpit"
        } else if self.provider.is_empty() {
            self.provider().map_or("", |p| p.provider.as_str())
        } else {
            &self.provider
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn direct_choice_allowed(&self, w: &Workspace, value: &str) -> bool {
        self.open && !self.pending && self.selected.is_none()
            && self.direct_provider_available(w, value)
            && (self.confirm_provider || self.route.is_some() || self.displayed_provider() != value)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn direct_choice_stamp(&self, w: &Workspace, value: &str, epochs: DirectChoiceEpochs) -> Option<DirectChoiceStamp> {
        self.direct_choice_allowed(w, value).then(|| DirectChoiceStamp {
            epochs, project: w.project_id.clone(), revision: w.revision,
            provider: self.provider.clone(), proposed: value.into(), route: self.route.clone(),
            confirm_provider: self.confirm_provider, mode: self.choice, profile: self.profile.clone(),
            model: self.model.clone(), effort: self.effort.clone(),
        })
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn choose_direct_provider(&mut self, w: &Workspace, value: &str) -> bool {
        if !self.direct_choice_allowed(w, value) {
            return false;
        }
        self.confirm_provider = false;
        self.reset_access();
        self.local = Local::default();
        self.route = None;
        self.provider = value.to_owned();
        self.model.clear();
        self.effort.clear();
        true
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn replace_snapshot(&mut self, snapshot: Snapshot) -> Option<Snapshot> {
        self.check_held(&snapshot);
        self.expire_profile_draft(&snapshot);
        // The first displayed provider becomes a choice, not a live fallback.
        // If its executable disappears never route this draft, model, effort
        // or workspace access to another available provider.
        if self.provider.is_empty() {
            if let Some(provider) = snapshot
                .providers
                .iter()
                .find(|p| p.available)
                .or_else(|| snapshot.providers.first())
            {
                self.provider.clone_from(&provider.provider);
            }
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|old| old.providers != snapshot.providers)
        {
            self.invalidate_local();
        }
        self.snapshot.replace(snapshot)
    }

    pub fn title(&self) -> &str {
        self.thread().map_or("New chat", |t| &t.title)
    }
    pub fn can_send(&self, w: &Workspace) -> bool {
        (self.selected.is_some() || !self.review_settings) && self.destination_ready(w)
    }

    pub(super) fn continuation_unavailable(&self, w: &Workspace) -> bool {
        let (Some(snapshot), Some(t)) = (&self.snapshot, self.thread()) else {
            return false;
        };
        t.continuation_unavailable_v1
            && self.open
            && !w.project_id.is_empty()
            && snapshot.project_id == w.project_id
            && t.provider == "codex"
            && t.status == "completed"
            && matches!(t.mode.as_str(), "read-only" | "workspace-write")
            && t.profile.is_none()
            && t.supervisor_for.is_none()
            && t.cockpit_pin.is_none()
            && !t.archived
            && !t.stopping
            && t.approval.is_none()
            && !t.id.is_empty()
            && !t.turn_id.is_empty()
            && snapshot.threads.iter().filter(|row| row.id == t.id || row.turn_id == t.turn_id)
                .count() == 1
    }

    fn destination_ready(&self, w: &Workspace) -> bool {
        (self.selected.is_some() || !self.confirm_provider)
            && !(self.retry.is_none() && self.continuation_unavailable(w))
            && self.access_valid(w)
            && self.valid_model(w)
            && !self.pending
            && self.provider().is_some_and(|p| p.available
                && (self.selected.is_some() || self.route.is_some()
                    || self.direct_provider_available(w, &p.provider)))
            && (self.selected.is_none()
                || self
                    .thread()
                    .is_some_and(|t| t.status == "completed" && !t.archived))
    }
    /// Do not bind a send to whichever thread happened to finish first.
    /// A new draft typed in flight stays with the composer the user chose.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn accept_send(
        &mut self,
        snapshot: &Snapshot,
        selection: &Option<String>,
        prompt: &str,
    ) -> bool {
        let Some(target) = snapshot.selected_thread_id.as_ref().filter(|id| {
            selection.as_ref().is_none_or(|old| old == *id)
                && snapshot
                    .threads
                    .iter()
                    .any(|t| &t.id == *id && t.supervisor_for.is_none())
        }) else {
            self.error = Some(
                "No matching conversation was confirmed. Refresh chats before resending.".into(),
            );
            return false;
        };
        self.retry = None;
        if self
            .drafts
            .get(selection)
            .is_some_and(|draft| draft != prompt)
        {
            return false;
        }
        self.drafts.remove(selection);
        self.draft_positions.remove(selection);
        if self.open && self.selected == *selection && self.selected.as_ref() != Some(target) {
            self.selected = Some(target.clone());
            return true;
        }
        false
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn send_payload(&self, w: &Workspace, prompt: &str, request_id: &str) -> Option<Value> {
        let project = &w.project_id;
        let t = self.thread();
        let mut body =
            json!({"projectId":project,"provider":self.provider()?.provider,"prompt":prompt});
        self.set_access(w, &mut body)?;
        if let Some(t) = t {
            body["threadId"] = json!(t.id);
        } else if self.profile.is_none() {
            if let Some(route) = &self.route {
                if self.model.is_empty() || self.provider()?.provider != "codex" {
                    return None;
                }
                body["routerInstanceId"] = json!(route);
            }
            if !self.model.trim().is_empty() {
                body["model"] = json!(self.model.trim());
            }
            if !self.effort.is_empty() {
                body["effort"] = json!(self.effort);
            }
        }
        let mut old = self.retry.clone().unwrap_or(Value::Null);
        let previous_id = old.as_object_mut().and_then(|v| v.remove("requestId"));
        // A refreshed edit epoch or completed turn is a precondition,
        // not a new intent. Preserve the ID across lost acknowledgments.
        if let Some(old) = old.as_object_mut() {
            old.remove("expectedEditV1");
            old.remove("expectedArchiveRevision");
        }
        let replay = old == body;
        // An admitted request with a lost acknowledgment may still be
        // reconciled using its exact earlier intent/ID. No new request is
        // allowed just because a different draft uses that same chat.
        if !replay && self.continuation_unavailable(w) {
            return None;
        }
        body["requestId"] = if replay {
            previous_id?
        } else {
            json!(request_id)
        };
        if self.choice == Choice::Edit {
            if let Some(scope) = &self.snapshot.as_ref()?.edit_scope_v1 {
                body["expectedEditV1"] = json!({
                    "scope":scope, "previousTurnId":t.map(|thread| &thread.turn_id)
                });
            }
        }
        if let Some(t) =
            t.filter(|_| self.snapshot.as_ref().is_some_and(|s| s.thread_archive_v1))
        {
            body["expectedArchiveRevision"] = json!(t.archive_revision);
        }
        Some(body)
    }

    /// A local veto only: preserve the existing destination and retry identity,
    /// and pass exactly the checked JSON string to transport. The host still
    /// decides admission and authorization.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn prepare_send(
        &mut self,
        w: &Workspace,
        prompt: &str,
        request_id: &str,
    ) -> Result<Option<String>, SendBudgetError> {
        if !self.open || self.pending || !self.can_send(w) || !route_valid(self, w) {
            return Ok(None);
        }
        if prompt.len() > MAX_SEND_PROMPT_BYTES {
            return Err(SendBudgetError::PromptBytes);
        }
        if prompt.contains('\0') {
            return Err(SendBudgetError::NullCharacter);
        }
        if prompt.trim().is_empty() {
            return Ok(None);
        }
        let Some(body) = self.send_payload(w, prompt, request_id) else {
            return Ok(None);
        };
        // This must include every field, including the reused request ID and
        // current edit/archive preconditions; JSON escaping expands some text.
        let encoded = body.to_string();
        if encoded.len() > MAX_SEND_REQUEST_BYTES {
            return Err(SendBudgetError::RequestBytes);
        }
        self.retry = Some(body);
        Ok(Some(encoded))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn command(
        &mut self,
        w: &Workspace,
        action: &str,
        prompt: &str,
        request_id: &str,
    ) -> Option<Value> {
        if !self.open || self.pending {
            return None;
        }
        if action == "chat.send" {
            self.prepare_send(w, prompt, request_id).ok().flatten()?;
            return self.retry.clone();
        }
        let project = &w.project_id;
        let t = self.thread();
        let t = t.filter(|t| t.active() && !t.stopping)?;
        let mut body = json!({"projectId":project,"threadId":t.id,"turnId":t.turn_id});
        match action {
            "chat.allow" | "chat.decline" if t.status == "approval" => {
                body["id"] = json!(t.approval.as_ref()?.id);
                body["allow"] = json!(action == "chat.allow");
            }
            "chat.interrupt" if self.stop_ready(w) => {}
            _ => return None,
        }
        Some(body)
    }
}

fn name(provider: &str) -> &str {
    match provider {
        "codex" => "Codex",
        "claude" => "Claude",
        _ => provider,
    }
}

pub(crate) fn rail_draft(chat: &Chat, thread: &Thread) -> bool {
    !thread.archived
        && thread.supervisor_for.is_none()
        && !chat.drafts.is_empty()
        && chat
            .drafts
            .get(&Some(thread.id.clone()))
            .is_some_and(|draft| !draft.trim().is_empty())
}

pub(crate) fn rail_description(t: &Thread, draft: bool) -> String {
    format!(
        "{} · {}{}{}",
        name(&t.provider),
        t.status,
        if t.archived {
            " · Archived"
        } else if t.pinned {
            " · Pinned"
        } else {
            ""
        },
        if draft { " · Unsent draft" } else { "" }
    )
}

fn rail_row(chat: &Chat, index: usize, t: &Thread) -> Html {
    let draft = rail_draft(chat, t);
    html! {
        button.row id=(format!("chat-row-{index}")) data-action="chat.open" data-id=(t.id)
            data-pinned[t.pinned && !t.archived] data-archived[t.archived] data-draft[draft]
            aria-current=(chat.open && chat.selected.as_deref()==Some(&t.id))
            aria-label=[t.archived.then(|| format!("Archived chat: {}", t.title)).or_else(|| draft.then(|| t.title.clone()))]
            aria-description=(rail_description(t, draft))
            title=(t.title) {
            span dir="auto" { (t.title) }
            i data-state=(t.status) aria-hidden="true" {}
        }
    }
}

fn other_chats(chat: &Chat) -> impl Iterator<Item = (usize, &Thread)> + Clone {
    chat.threads()
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.archived && !t.pinned && t.supervisor_for.is_none())
}

impl Chat {
    fn other_chat_sort_availability(&self) -> OtherChatSortAvailability {
        let Some(snapshot) = self.snapshot.as_ref().filter(|s| {
            s.local && !s.project_id.trim().is_empty()
        }) else {
            return OtherChatSortAvailability::NotOffered;
        };
        let mut rows = other_chats(self);
        // Report a budget fallback only on an otherwise eligible Other list.
        if rows.clone().take(2).count() != 2 {
            return OtherChatSortAvailability::NotOffered;
        }
        // Never truncate a title for ordering, drop rows, or allocate unbounded
        // comparison keys. A legacy/oversized list remains in server order.
        if snapshot.threads.len() > SORT_THREAD_LIMIT
            || rows.any(|(_, t)| t.title.len() > SORT_TITLE_BYTES)
        {
            OtherChatSortAvailability::OverBudget
        } else {
            OtherChatSortAvailability::Available
        }
    }

    pub(crate) fn other_chat_sortable(&self) -> bool {
        self.other_chat_sort_availability() == OtherChatSortAvailability::Available
    }

    fn other_chat_sort_mode(&self) -> OtherChatSort {
        self.other_chat_sort
            .as_ref()
            .filter(|(project, _)| {
                self.other_chat_sortable()
                    && self.snapshot.as_ref().is_some_and(|s| s.project_id == *project)
            })
            .map_or(OtherChatSort::Server, |(_, mode)| *mode)
    }

    pub(crate) fn other_chat_sort_value(&self) -> &'static str {
        self.other_chat_sort_mode().value()
    }

    pub(crate) fn choose_other_chat_sort(&mut self, project: &str, value: &str) -> bool {
        let Some(mode) = OtherChatSort::parse(value) else {
            return false;
        };
        if self.pending
            || self.error.is_some()
            || !self.other_chat_sortable()
            || !self.snapshot.as_ref().is_some_and(|s| s.project_id == project)
        {
            return false;
        }
        self.other_chat_sort = Some((project.to_owned(), mode));
        true
    }
}

pub(crate) fn ordered_other_chats(chat: &Chat) -> Vec<(usize, &Thread)> {
    let mut rows: Vec<_> = other_chats(chat).collect();
    // Stable ties retain the server order in BOTH directions. Index/ID pairs
    // are borrowed from the original snapshot, never re-enumerated or mutated.
    match chat.other_chat_sort_mode() {
        OtherChatSort::Server => {}
        OtherChatSort::TitleAscending => rows.sort_by_cached_key(|(_, t)| t.title.to_lowercase()),
        OtherChatSort::TitleDescending => {
            rows.sort_by_cached_key(|(_, t)| std::cmp::Reverse(t.title.to_lowercase()));
        }
    }
    rows
}

pub(crate) fn other_chat_rows(chat: &Chat) -> Html {
    html! { @for (i, t) in ordered_other_chats(chat) { (rail_row(chat, i, t)) } }
}

pub fn rail(chat: &Chat) -> Html {
    let ordinary = chat
        .threads()
        .iter()
        .enumerate()
        .filter(|(_, t)| t.supervisor_for.is_none());
    let current = ordinary.clone().filter(|(_, t)| !t.archived);
    let mut pinned = current
        .clone()
        .filter(|(_, t)| t.pinned)
        .collect::<Vec<_>>();
    // The host's monotonic metadata revision is independent of turn order.
    // Older pins remain first even when either chat becomes more recent.
    pinned.sort_unstable_by_key(|(_, t)| (t.pin_revision, t.id.as_str()));
    let has_pins = !pinned.is_empty();
    html! {
        @if has_pins {
            h4.chat-group-pinned { "Pinned chats" }
            @for (i, t) in pinned { (rail_row(chat,i,t)) }
        }
        @if current.clone().any(|(_,t)| !t.pinned) {
            @if has_pins {
                h4.chat-group-current { "Other chats" }
            }
            @let sort = chat.other_chat_sort_availability();
            @if sort == OtherChatSortAvailability::Available {
                @let project = chat.snapshot.as_ref().map(|s| s.project_id.as_str()).unwrap_or_default();
                @let choice = chat.other_chat_sort_value();
                label.meta for=(OTHER_CHAT_SORT_ID) { "Sort Other chats" }
                select id=(OTHER_CHAT_SORT_ID) data-project=(project) aria-controls=(OTHER_CHAT_ROWS_ID)
                    aria-description="Unicode lowercase title order, not locale collation. Equal titles keep server order." {
                    @for (value, label) in [("server", "Server order"), ("title-asc", "Title A–Z"), ("title-desc", "Title Z–A")] {
                        option value=(value) selected[choice == value] { (label) }
                    }
                }
                div id=(OTHER_CHAT_ROWS_ID) data-project=(project) { (other_chat_rows(chat)) }
            } @else {
                @if sort == OtherChatSortAvailability::OverBudget {
                    p.meta { "Server order · Sorting unavailable for this loaded list" }
                }
                @for (i, t) in current.filter(|(_,t)|!t.pinned) { (rail_row(chat,i,t)) }
            }
        }
        @if chat.snapshot.is_some() && chat.error.is_none() && ordinary.clone().next().is_none() {
            p.meta { "No chats yet" }
        }
        @if chat.snapshot.as_ref().is_some_and(|s| s.thread_archive_v1) && ordinary.clone().next().is_some() {
            @let archived = ordinary.filter(|(_, t)| t.archived);
            @let count = archived.clone().count();
            @let known = chat.archive_badge_ready();
            button.chat-archive-toggle #chat-archive-toggle type="button" data-action="chat.archive-list"
                aria-controls="chat-archived-list" aria-expanded=(chat.archive_open)
                aria-label="Archived chats" aria-description=[known.then(|| format!("{count} in this list"))] {
                (icon("M3 4h18v5H3z M5 9v11h14V9 M9 13h6")) "Archived chats"
                " " span #chat-archive-count aria-hidden="true" hidden[!known] {
                    @if known { "(" (count) ")" }
                }
            }
            div #chat-archived-list role="group" aria-labelledby="chat-archive-toggle" hidden[!chat.archive_open] {
                @for (i, t) in archived { (rail_row(chat,i,t)) }
                @if count == 0 { small.meta { "No archived chats" } }
            }
        }
    }
}

// Borrow at most 96 Unicode scalar values of the first line. Check LF
// and CRLF before the cutoff so only a 97th scalar, not a line ending,
// marks the preview as clipped. No scan of the remaining line or allocation.
fn activity_excerpt(source: &str) -> (&str, bool) {
    for (count, (index, ch)) in source.char_indices().take(97).enumerate() {
        if ch == '\n'
            || (ch == '\r' && source.as_bytes().get(index + 1) == Some(&b'\n'))
        {
            return (&source[..index], false);
        }
        if count == 96 {
            return (&source[..index], true);
        }
    }
    (source, false)
}

/// Render escaped observations, not inferred outcomes. A provider-reported
/// diff is neither a filesystem check nor a promise that a patch applied.
#[cfg(test)]
fn activity(raw: &str) -> Html {
    activity_in_context(raw, false)
}

fn activity_in_context(raw: &str, ordinary_read_only_codex: bool) -> Html {
    let (kind, label, body) = match raw.split_once('\n') {
        Some(("Command", body)) => ("command", "Command", body),
        Some(("Result", body)) => ("result", "Result", body),
        Some(("Files", body)) => ("files", "File activity", body),
        Some(("Output", body)) => ("output", "Output", body),
        Some(("Diff", body)) => return diff::render(body),
        Some(("Policy", body)) => ("policy", "Policy", body),
        _ => ("tool", "Tool activity", raw),
    };
    let mut details = None;
    let preview = approval::summarize(raw, ordinary_read_only_codex.then_some(&mut details));
    let (label, excerpt) = preview
        .as_ref()
        .map_or((label, body), |(label, cmd)| (*label, cmd.as_str()));
    let (excerpt, clipped) = activity_excerpt(excerpt);
    html! {
        details.tool data-kind=(kind) {
            summary { strong { (label) } " " bdi { (excerpt) @if clipped { "…" } } }
            @if let Some(report)=details {
                (report)
                small.context-note { "Raw activity record (unchanged)" }
            }
            // Preserve the existing No wrap label + raw code adjacency.
            @if matches!(kind, "command" | "result" | "files" | "output") {
                label.tool-line-layout {
                    input type="checkbox";
                    "No wrap"
                }
            }
            code dir="ltr" tabindex="0" aria-label=(label) {
                (body)
            }
        }
    }
}

#[cfg(test)]
mod activity_excerpt_tests {
    use super::*;

    fn previous_excerpt(text: &str) -> (String, bool) {
        let mut chars = text.lines().next().unwrap_or("").chars();
        let prefix = chars.by_ref().take(96).collect();
        (prefix, chars.next().is_some())
    }

    fn check(text: &str) {
        let actual: (&str, bool) = activity_excerpt(text);
        let (expected, clipped) = previous_excerpt(text);
        assert_eq!(actual, (expected.as_str(), clipped));
        // Even a clipped/empty preview is a prefix borrowed from the input.
        assert_eq!(actual.0.as_ptr(), text.as_ptr());
    }

    #[test]
    fn excerpt_preserves_first_line_and_unicode_scalar_limit() {
        for text in [
            "", "\n", "\r", "\r\n", "\nnext", "a\r", "a\rb", "a\r\rb",
            "a\r\r\nnext", "first\nlast", "first\r\nlast",
            "A\u{2028}B\u{2029}C", "a\0b", "a\u{0301}🦀",
        ] {
            check(text);
        }
        // Both sides of the scalar limit, especially CRLF crossing it.
        for n in 93..=99 {
            for suffix in ["", "\r", "\nnext", "\r\nnext", "\r\r\nnext", "\rnext", "🦀λ"] {
                check(&format!("{}{suffix}", "β".repeat(n)));
            }
        }
        let s95 = "β".repeat(95);
        let s96 = "β".repeat(96);
        assert_eq!(activity_excerpt(&s95), (s95.as_str(), false));
        assert_eq!(activity_excerpt(&s96), (s96.as_str(), false));
        for suffix in ["\nnext", "\r\nnext"] {
            let text = format!("{s96}{suffix}");
            assert_eq!(activity_excerpt(&text), (s96.as_str(), false));
        }
        for suffix in ["x", "\r", "\rnext", "\r🦀", "\r\r\nnext", "🦀"] {
            let text = format!("{s96}{suffix}");
            assert_eq!(activity_excerpt(&text), (s96.as_str(), true));
        }
        let last_cr = format!("{s95}\r");
        assert_eq!(activity_excerpt(&last_cr), (last_cr.as_str(), false));
        let next = format!("{last_cr}x");
        assert_eq!(activity_excerpt(&next), (last_cr.as_str(), true));
        for (suffix, last) in [("e\u{0301}", "e"), ("👩\u{200d}💻", "👩")] {
            let text = format!("{s95}{suffix}");
            let expected = format!("{s95}{last}");
            assert_eq!(activity_excerpt(&text), (expected.as_str(), true));
        }
        let emoji = "🦀".repeat(96);
        assert_eq!(activity_excerpt(&emoji), (emoji.as_str(), false));
        check(&"🦀".repeat(131_072)); // Very long first line, no newline.
    }

    #[test]
    fn tool_activity_markup_retains_full_escaped_body_and_preview() {
        for body in [
            format!("{}<script>&\r\nfull second line", "β".repeat(94)),
            format!("{}\r\nfull second line", "β".repeat(96)),
            format!("{}<script>&\nfull second line", "β".repeat(80)),
            format!("{}\r", "β".repeat(96)),
        ] {
            let (old_excerpt, clipped) = previous_excerpt(&body);
            let expected = html! {
                details.tool data-kind="output" {
                    summary { strong { "Output" } " " bdi { (old_excerpt.as_str()) @if clipped { "…" } } }
                    label.tool-line-layout {
                        input type="checkbox";
                        "No wrap"
                    }
                    code dir="ltr" tabindex="0" aria-label="Output" { (body.as_str()) }
                }
            }
            .into_string();
            let actual = activity(&format!("Output\n{body}")).into_string();
            assert_eq!(actual, expected);
            if body.contains("<script>") {
                assert!(actual.contains("&lt;script&gt;&amp;"));
                assert!(!actual.contains("<script>"));
            }
        }

        // The marker follows the selected summary, not the longer raw JSON.
        for n in [96, 97] {
            let path = "β".repeat(n);
            let raw = format!(
                "item/started {}",
                json!({"type":"fileChange","changes":[{"path":path.as_str()}],"extra":"x".repeat(200)})
            );
            let prefix = "β".repeat(96);
            let expected = html! {
                details.tool data-kind="tool" {
                    summary { strong { "File activity" } " " bdi { (prefix.as_str()) @if n == 97 { "…" } } }
                    code dir="ltr" tabindex="0" aria-label="File activity" { (raw.as_str()) }
                }
            }
            .into_string();
            assert_eq!(activity(&raw).into_string(), expected);
        }
    }

    #[test]
    fn retained_command_output_requires_ordinary_read_only_codex_history_context() {
        let raw = r#"item/completed {"type":"commandExecution","command":"fixture","aggregatedOutput":"one\ntwo"}"#;
        for (provider, mode, cockpit, profile, role, duplicate, expected) in [
            ("codex", "read-only", Value::Null, Value::Null, "tool", false, true),
            ("codex", "workspace-write", Value::Null, Value::Null, "tool", false, false),
            ("claude", "read-only", Value::Null, Value::Null, "tool", false, false),
            ("codex", "read-only", json!({}), Value::Null, "tool", false, false),
            // A contradictory or legacy profile-bearing read-only row is
            // not ordinary presentation eligibility, irrespective of what
            // a native producer would admit to run.
            ("codex", "read-only", Value::Null, json!({"id":"profile"}), "tool", false, false),
            ("codex", "read-only", Value::Null, Value::Null, "assistant", false, false),
            ("codex", "unknown", Value::Null, Value::Null, "tool", false, false),
            ("codex", "read-only", Value::Null, Value::Null, "tool", true, false),
        ] {
            let mut chat = Chat {
                selected: Some("fixture-thread".into()),
                snapshot: Some(serde_json::from_value(json!({
                    "projectId":"fixture", "providers":[],
                    "threads":[{"id":"fixture-thread","turnId":"fixture-turn","title":"Fixture",
                        "provider":provider,"mode":mode,"status":"completed","stopping":false,
                        "cockpitPin":cockpit,"profile":profile,"messages":[{"role":role,"text":raw}]}]
                })).unwrap()),
                ..Default::default()
            };
            if duplicate {
                let duplicate = serde_json::from_value(json!({
                    "id":"fixture-thread","turnId":"other-turn","title":"Other fixture","provider":"codex",
                    "mode":"read-only","status":"completed","stopping":false,"messages":[]
                })).unwrap();
                chat.snapshot.as_mut().unwrap().threads.push(duplicate);
            }
            let markup = history(&chat).into_string();
            assert_eq!(markup.contains("reported-command-output"), expected);
            if role == "tool" {
                assert_eq!(markup.matches("<code ").count(), 1);
                assert!(markup.contains(&html! { (raw) }.into_string()));
            }
        }
        // A real old numbered result continues to have one untouched raw
        // code and an immediately preceding No wrap label. No second code
        // or hidden report may break the CSS adjacent-sibling selector.
        let numbered = "Result\n#1 · completed · exit 0 · 1 ms\ncwd: .\nold";
        let old = activity(numbered).into_string();
        let rendered = activity_in_context(numbered, true).into_string();
        assert_eq!(rendered, old);
        assert!(rendered.contains("</label><code "));
        assert_eq!(rendered.matches("<code ").count(), 1);
        assert!(!rendered.contains("reported-command-details"));
    }
}

pub fn history(chat: &Chat) -> Html {
    history_from(chat, 0)
}

/// Every message is exactly one root element so a stream can replace only
/// its changed suffix, retaining focus, open disclosures and code scroll.
pub(crate) fn history_from(chat: &Chat, skip: usize) -> Html {
    history_from_with_context(chat, skip, ordinary_read_only_codex_history_context)
}

fn ordinary_read_only_codex_history_context(chat: &Chat, t: &Thread) -> bool {
    // Same typed compatibility context as before. Older readback can omit
    // mode (historical decoder defaults to read-only); neither this context
    // nor text shape proves execution or grants. Duplicate IDs still deny.
    t.provider == "codex" && t.mode == "read-only"
        && t.profile.is_none() && t.supervisor_for.is_none() && t.cockpit_pin.is_none()
        && !t.id.is_empty() && !t.turn_id.is_empty()
        && chat.threads().iter().filter(|row| row.id == t.id).take(2).count() == 1
}

fn history_from_with_context(
    chat: &Chat,
    skip: usize,
    mut context: impl FnMut(&Chat, &Thread) -> bool,
) -> Html {
    // Only tool rows use the presentation context. A text-only changed
    // suffix must not scan the whole thread inventory just to ignore its
    // result. At most one evaluation per render, never cached across views.
    let mut ordinary_read_only_codex = None;
    html! {
        @if let Some(t)=chat.thread() {
            @for m in t.messages.iter().skip(skip) {
                @match m.role.as_str() {
                    "user" => { p.objective dir="auto" { (m.text) } }
                    "assistant" => { div.answer { strong { (name(&t.provider)) } p dir="auto" { (m.text) } } }
                    "context" => { small.context-note role="note" dir="auto" { (m.text) } }
                    "peer" => { (relay::peer_message(chat,&m.text)) }
                    "tool" => {
                        (activity_in_context(&m.text, *ordinary_read_only_codex.get_or_insert_with(|| context(chat, t))))
                    }
                    "system" => { (approval::decision(&m.text)) }
                    _ => { p.warning dir="auto" { (m.text) } }
                }
            }
        } @else if chat.selected.is_some() {
            p.warning { "This conversation is unavailable. Refresh chat history or start a new chat." }
        }
    }
}

#[cfg(test)]
mod history_context_tests {
    use super::*;

    const RAW: &str = r#"item/completed {"type":"commandExecution","command":"fixture","aggregatedOutput":"one\ntwo"}"#;

    fn fixture(extra_threads: usize) -> Chat {
        let row = |id: &str, turn: &str, messages: Value| json!({
            "id":id, "turnId":turn, "title":"Synthetic history",
            "provider":"codex", "mode":"read-only", "status":"completed",
            "stopping":false, "messages":messages
        });
        let mut threads = vec![row("selected", "selected-turn", json!([
            {"role":"tool","text":RAW},
            {"role":"user","text":"<user> β &"},
            {"role":"assistant","text":"answer 🧪"},
            {"role":"context","text":"context"},
            {"role":"peer","text":"synthetic peer text"},
            {"role":"system","text":"synthetic system text"},
            {"role":"unknown","text":"unknown <row>"},
            {"role":"tool","text":RAW},
            {"role":"tool","text":"Output\nraw <output>"},
            {"role":"tool","text":"item/completed malformed <raw>&"},
            {"role":"assistant","text":"text-only tail β"}
        ]))];
        for i in 0..extra_threads {
            let id = format!("other-{i}");
            threads.push(row(&id, &id, json!([])));
        }
        Chat {
            selected: Some("selected".into()),
            snapshot: Some(serde_json::from_value(json!({
                "projectId":"fixture","providers":[],"threads":threads
            })).unwrap()),
            ..Default::default()
        }
    }

    fn eager_history_from(chat: &Chat, skip: usize) -> Html {
        html! {
            @if let Some(t)=chat.thread() {
                // The typed compatibility read-only history context gates
                // the new presentation only. Older readback can omit mode
                // (the historical decoder defaults to read-only); neither
                // this context nor the text shape proves execution or grants.
                @let ordinary_read_only_codex = t.provider == "codex" && t.mode == "read-only"
                    && t.profile.is_none() && t.supervisor_for.is_none() && t.cockpit_pin.is_none()
                    && !t.id.is_empty() && !t.turn_id.is_empty()
                    && chat.threads().iter().filter(|row| row.id == t.id).take(2).count() == 1;
                @for m in t.messages.iter().skip(skip) {
                    @match m.role.as_str() {
                        "user" => { p.objective dir="auto" { (m.text) } }
                        "assistant" => { div.answer { strong { (name(&t.provider)) } p dir="auto" { (m.text) } } }
                        "context" => { small.context-note role="note" dir="auto" { (m.text) } }
                        "peer" => { (relay::peer_message(chat,&m.text)) }
                        "tool" => { (activity_in_context(&m.text, ordinary_read_only_codex)) }
                        "system" => { (approval::decision(&m.text)) }
                        _ => { p.warning dir="auto" { (m.text) } }
                    }
                }
            } @else if chat.selected.is_some() {
                p.warning { "This conversation is unavailable. Refresh chat history or start a new chat." }
            }
        }
    }

    fn checked_render(chat: &Chat, skip: usize, expected_calls: usize) {
        let mut calls = 0;
        let actual = history_from_with_context(chat, skip, |c, t| {
            calls += 1;
            ordinary_read_only_codex_history_context(c, t)
        }).into_string();
        assert_eq!(calls, expected_calls);
        assert_eq!(actual, eager_history_from(chat, skip).into_string());
        assert_eq!(actual, history_from(chat, skip).into_string());
    }

    #[test]
    fn lazy_history_context_is_only_evaluated_for_rendered_tool_rows() {
        let mut chat = fixture(255);
        for (skip, calls) in [(0, 1), (1, 1), (7, 1), (8, 1), (9, 1), (10, 0), (11, 0), (usize::MAX, 0)] {
            checked_render(&chat, skip, calls);
        }
        chat.snapshot.as_mut().unwrap().threads[0].messages.retain(|m| m.role != "tool");
        checked_render(&chat, 0, 0);
        checked_render(&chat, 1, 0);
        chat.selected = Some("missing".into());
        checked_render(&chat, 0, 0);
        chat.selected = None;
        checked_render(&chat, 0, 0);
    }

    #[test]
    fn lazy_history_context_matches_eager_bytes_for_scope_and_ambiguity() {
        for case in 0..12 {
            let mut chat = fixture(3);
            let threads = &mut chat.snapshot.as_mut().unwrap().threads;
            match case {
                1 => threads[0].provider = "claude".into(),
                2 => threads[0].mode = "workspace-write".into(),
                3 => threads[0].mode = "unknown".into(),
                4 => threads[0].profile = Some(json!(false)),
                5 => threads[0].cockpit_pin = Some(json!("not-a-pin")),
                6 => threads[0].turn_id.clear(),
                7 => threads[1].id = "selected".into(),
                8 => {
                    threads[1].id = "selected".into();
                    threads[1].supervisor_for = Some("mission".into());
                }
                9 => threads[0].supervisor_for = Some("mission".into()),
                10 => {
                    threads[1].id = "selected".into();
                    threads[1].supervisor_for = Some("mission".into());
                    threads.swap(0, 1);
                }
                11 => {
                    threads[1].id = "selected".into();
                    threads[1].messages = serde_json::from_value(json!([
                        {"role":"tool","text":RAW},
                        {"role":"assistant","text":"first ordinary duplicate"}
                    ])).unwrap();
                    threads.swap(0, 1);
                }
                _ => {}
            }
            for skip in [0, 1, 7, 8, 9, 10, 11, usize::MAX] {
                let actual = history_from(&chat, skip).into_string();
                assert_eq!(actual, eager_history_from(&chat, skip).into_string());
                assert_eq!(actual.contains("reported-command-output"), case == 0 && skip <= 7);
            }
        }
        let mut empty_id = fixture(0);
        empty_id.snapshot.as_mut().unwrap().threads[0].id.clear();
        empty_id.selected = Some(String::new());
        let actual = history_from(&empty_id, 0).into_string();
        assert_eq!(actual, eager_history_from(&empty_id, 0).into_string());
        assert!(!actual.contains("reported-command-output"));

        // The historical decoder's omitted mode remains read-only. The
        // presentation gate is the old predicate, not a new policy.
        let mut legacy = fixture(0);
        legacy.snapshot.as_mut().unwrap().threads[0] = serde_json::from_value(json!({
            "id":"selected","turnId":"legacy-turn","title":"Legacy",
            "provider":"codex","status":"completed","stopping":false,
            "messages":[{"role":"tool","text":RAW}]
        })).unwrap();
        let actual = history_from(&legacy, 0).into_string();
        assert_eq!(actual, eager_history_from(&legacy, 0).into_string());
        assert!(actual.contains("reported-command-output"));
    }

    #[test]
    fn lazy_history_context_is_not_reused_after_snapshot_identity_changes() {
        let mut chat = fixture(2);
        let original = history_from(&chat, 7).into_string();
        assert!(original.contains("reported-command-output"));
        checked_render(&chat, 7, 1);
        chat.snapshot.as_mut().unwrap().threads[1].id = "selected".into();
        checked_render(&chat, 7, 1);
        assert!(!history_from(&chat, 7).into_string().contains("reported-command-output"));
        chat.snapshot.as_mut().unwrap().threads[1].id = "other-0".into();
        checked_render(&chat, 7, 1);
        assert_eq!(history_from(&chat, 7).into_string(), original);
    }
}

fn route_models(w: &Workspace) -> impl Iterator<Item = &Value> {
    w.router
        .iter()
        .filter(|r| {
            r["execution"] == "native_codex"
                && r["launchError"].is_null()
                && r["catalog"]["stale"] == false
                && r["quota"]["stale"] == false
                && r["instanceId"].is_string()
        })
        .flat_map(|r| r["catalog"]["data"].as_array().into_iter().flatten())
        .filter(|m| {
            m["id"].is_string()
                && ["completion", "tools"].iter().all(|cap| {
                    m["capabilities"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == cap))
                })
        })
}
pub(crate) fn offers_route(w: &Workspace) -> bool {
    route_models(w).next().is_some()
}

fn efforts(model: &Value) -> impl Iterator<Item = &str> {
    model["reasoningEfforts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| {
            matches!(
                *id,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh"
            )
        })
}
pub fn route_valid(chat: &Chat, w: &Workspace) -> bool {
    let (route, model, effort) = if let Some(t) = chat.thread() {
        let Some(pin) = &t.cockpit_pin else {
            return true;
        };
        (
            pin["instanceId"].as_str(),
            pin["requested"].as_str().unwrap_or_default(),
            pin["reasoning"].as_str().unwrap_or_default(),
        )
    } else {
        let Some(route) = chat.route.as_deref() else {
            return true;
        };
        (Some(route), chat.model.as_str(), chat.effort.as_str())
    };
    route.is_some()
        && w.router.as_ref().and_then(|r| r["instanceId"].as_str()) == route
        && route_models(w)
            .any(|m| m["id"] == model && (effort.is_empty() || efforts(m).any(|e| e == effort)))
}
// A refresh can withdraw an effort without removing its model. A select
// without a selected option silently displays the first choice: it looks
// like Default even though the draft still requests the withdrawn level.
fn lost_effort(chat: &Chat, w: &Workspace) -> bool {
    chat.selected.is_none()
        && !chat.effort.is_empty()
        && chat.route.is_some()
        && chat.route.as_deref() == w.router.as_ref().and_then(|r| r["instanceId"].as_str())
        && route_models(w).any(|m| m["id"] == chat.model)
        && !route_valid(chat, w)
}

/// HTML consumes one leading LF immediately after a textarea start tag.
/// Both live and unsent composers supply it so pasted code remains exact.
pub(crate) fn can_rename(chat: &Chat, w: &Workspace) -> bool {
    find::allowed(chat, w)
        && chat.snapshot.as_ref().is_some_and(|v| v.thread_rename_v1)
        && chat
            .thread()
            .is_some_and(|t| !t.archived && !t.id.is_empty() && !t.turn_id.is_empty())
}

pub(crate) fn can_pin(chat: &Chat, w: &Workspace) -> bool {
    find::allowed(chat, w)
        && chat.snapshot.as_ref().is_some_and(|v| v.thread_pin_v1)
        && chat
            .thread()
            .is_some_and(|t| !t.archived && !t.id.is_empty() && !t.turn_id.is_empty())
}

pub(crate) fn can_archive(chat: &Chat, w: &Workspace) -> bool {
    find::allowed(chat, w)
        && chat.snapshot.as_ref().is_some_and(|v| v.thread_archive_v1)
        && chat
            .thread()
            .is_some_and(|t| !t.archive_blocked && !t.id.is_empty() && !t.turn_id.is_empty())
}

pub(crate) fn pin_label(pinned: bool) -> &'static str {
    if pinned {
        "Unpin"
    } else {
        "Pin"
    }
}

pub fn controls(chat: &Chat, w: &Workspace) -> Html {
    let thread = chat.thread();
    let provider = chat.provider();
    let withdrawn = lost_effort(chat, w);
    html! {
        @if let Some(t)=thread {
            @let commands = t.commands();
            div.chat-state {
                strong { (name(&t.provider)) }
                @if t.provider=="codex" { span.access-label { @match t.mode.as_str() {
                    "workspace-write"=>{ "Project edits" }
                    "read-only"=>{ "Read only" }
                    _=>{ "Unknown access" }
                } } }
                @if let Some(model)=&t.model { span { (model) } }
                @if let Some(effort)=&t.effort { span { (effort) } }
                @if find::allowed(chat, w) {
                    button #thread-find type="button" data-action="chat.find" aria-label="Find in chat"
                        title="Find in chat" aria-expanded="false" {
                        (icon("M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0Zm-2 5 6 6")) "Find"
                    }
                    (jump::control(t))
                }
                @if can_rename(chat, w) {
                    button #thread-rename type="button" data-action="chat.rename" data-id=(t.id)
                        aria-label="Rename chat" aria-haspopup="dialog" title="Rename chat" { "Rename" }
                }
                @if can_pin(chat, w) {
                    button #thread-pin type="button" data-action="chat.pin" data-id=(t.id)
                        aria-label=(format!("{} chat", pin_label(t.pinned))) { (pin_label(t.pinned)) }
                }
                @if can_archive(chat, w) {
                    button #thread-archive type="button" data-action="chat.archive" data-id=(t.id)
                        aria-label=(if t.archived { "Restore chat" } else { "Archive chat" }) {
                        @if t.archived { "Restore" } @else { "Archive" }
                    }
                }
                (fork_draft::button(chat, w))
                @if t.latest_patch().is_some() {
                    button #chat-patch type="button" data-action="chat.patch" data-id=(t.id) { "Latest diff" }
                    @if !t.archived && t.status=="completed" && t.approval.is_none() && !chat.pending
                        && chat.snapshot.as_ref().is_some_and(|v| v.project_id == w.project_id) {
                        button #chat-review type="button" data-action="chat.review" data-id=(t.id)
                            aria-controls="message" aria-expanded="true" { "Focus review" }
                    }
                }
                span.status data-state=(t.status) role="status" {
                    @if t.stopping {"Stopping…"}
                    @else if commands.is_some() { "Turn " (t.status) }
                    @else { (t.status) }
                }
                @if let Some(reported)=commands { (reported.view(t)) }
                @if t.active() {
                    button.stop data-action="chat.interrupt" disabled[chat.pending || !chat.stop_ready(w)] { (icon("M6 6h12v12H6z")) "Stop turn" }
                }
            }
            (receipt::view(chat, w, t))
            (usage::view(t))
            (awaiting::view(chat, w))
            (plan::view(chat, w))
            @if let Some(pin)=&t.cockpit_pin {
                details.identities {
                    summary { "Cockpit · Native Codex" }
                    p { "Requested " code { (pin["requested"].as_str().unwrap_or("Unknown")) } }
                    (crate::view::cockpit_catalog_identity(pin))
                    small { "Pinned · " (crate::view::cockpit_seconds(&pin["observedAt"])) }
                }
            }
            @if let Some(a)=t.approval.as_ref().filter(|_| t.status=="approval" && !t.stopping) {
                section.approval aria-label="Provider approval" {
                    (approval::prompt(&a.description))
                    div.approval-actions { button data-action="chat.decline" disabled[chat.pending] { "Decline" }
                          button.primary data-action="chat.allow" disabled[chat.pending] { "Approve once" } }
                }
            }
        }
        @if chat.snapshot.as_ref().is_some_and(|s|s.local) {
            (chat.held_view(w))
            div #git-check { (changes::button(chat,w)) }
        }
        @if thread.is_some_and(|t| t.archived) {
            section.composer.chat-composer aria-label="Archived chat" {
                small #chat-draft-note {
                    "Archived · Restore before sending. Your unsent draft stays here."
                }
                @if let Some(draft) = chat.drafts.get(&chat.selected).filter(|s| !s.is_empty()) {
                    textarea #message rows="3" maxlength="65536" aria-label="Unsent message"
                        aria-describedby="chat-draft-note" { "\n" (draft) }
                }
            }
        } @else if let Some(reason)=chat.profile_block(w) {
            section.composer.chat-composer aria-label="Unsent draft" {
                small #chat-draft-note role="status" {
                    @match reason {
                        access::Block::Archived => {"Profile archived. This chat can’t continue. Your draft stays here."}
                        access::Block::Unknown => {"Pinned profile unavailable. Refresh to check whether this chat can continue."}
                    }
                }
                textarea #message rows="3" maxlength="65536" aria-label="Unsent message" aria-describedby="chat-draft-note" { "\n" (chat.drafts.get(&chat.selected).map_or("",String::as_str)) }
                @if reason == access::Block::Archived {
                    (recover::view(chat,w))
                } @else {
                    button type="button" data-action="refresh" disabled[chat.pending] { "Refresh workspace" }
                }
            }
        } @else if chat.continuation_unavailable(w) && chat.retry.is_none() && !chat.pending {
            section.composer.chat-composer aria-label="Unsent draft" {
                small #chat-draft-note role="status" {
                    "This chat’s previous Codex turn has no saved verification for continuation. Keep your draft here or copy it into a separate read-only chat."
                }
                textarea #message rows="3" maxlength="65536" aria-label="Unsent message"
                    aria-describedby="chat-draft-note" { "\n" (chat.drafts.get(&chat.selected).map_or("",String::as_str)) }
                (recover::view(chat,w))
            }
        } @else if chat.selected.is_none() || thread.is_some_and(|t|t.status=="completed") {
            @let owner_epoch = chat.snapshot.as_ref()
                .filter(|s| s.local && s.project_id == w.project_id && chat.selected.is_none()
                    && chat.choice == Choice::Read && chat.profile.is_none() && chat.route.is_none()
                    && !chat.pending && !chat.confirm_provider && provider.is_some_and(|p| p.available))
                .and_then(|s| s.fork_draft_epoch_v1.as_deref());
            form.composer.chat-composer data-action="chat.send" data-owner-direct-epoch=[owner_epoch] {
                textarea #message rows="3" required maxlength="65536" aria-label="Chat message"
                    aria-describedby="chat-send-budget-note"
                    placeholder="Ask a question or describe a change…" { "\n" (chat.drafts.get(&chat.selected).map_or("",String::as_str)) }
                @if chat.continuation_unavailable(w) && chat.retry.is_some() {
                    small role="status" {
                        "Only the same earlier request can be checked here. Changing the draft will not send a new follow-up while the previous turn is unverified."
                    }
                }
                // Same layout/folding behavior as the other local draft feedback.
                small.file-feedback #chat-send-budget-note role="alert" hidden {}
                div.file-feedback {
                    small #chat-file-note role="status" {}
                    button #chat-file-undo type="button" data-action="chat.undo-insert" hidden { "Undo" }
                }
                (access::access(chat,w))
                div.chat-options {
                    @if thread.is_none() {
                        select #chat-provider aria-label="Provider" disabled[chat.pending] {
                            @if chat.confirm_provider {
                                option disabled selected value="" { "Choose provider" }
                            } @else if chat.route.is_none() && !chat.provider.is_empty() && provider.is_none() {
                                option disabled selected value=(chat.provider) { (name(&chat.provider)) " · Unavailable" }
                            }
                            @for p in chat.snapshot.iter().flat_map(|d| &d.providers) {
                                @let available = chat.direct_provider_available(w, &p.provider);
                                option value=(p.provider) selected[!chat.confirm_provider && chat.route.is_none() && provider==Some(p)] disabled[!available] {
                                    (name(&p.provider)) @if !available { " · Unavailable" }
                                }
                            }
                            @if offers_route(w) {
                                option value="cockpit" selected[!chat.confirm_provider && chat.route.is_some()] { "Codex via Cockpit" }
                            } @else if chat.route.is_some() {
                                option value="cockpit" selected[!chat.confirm_provider] disabled { "Cockpit · Unavailable" }
                            }
                        }
                        @if chat.route.is_some() && !offers_route(w) {
                            select #chat-model aria-label="Cockpit model" disabled {option disabled selected {"Unavailable"}}
                            select #chat-effort aria-label="Reasoning effort" disabled {option disabled selected {"Unavailable"}}
                        } @else if chat.route.is_some() {
                            select #chat-model aria-label="Cockpit model" required {
                                option value="" disabled selected[chat.model.is_empty()] { "Choose model" }
                                @if !chat.model.is_empty() && !route_models(w).any(|m|m["id"]==chat.model) {
                                    option disabled selected { (chat.model) " · Unavailable" }
                                }
                                @for m in route_models(w) {
                                    @let id=m["id"].as_str().unwrap_or_default();
                                    option value=(id) selected[chat.model==id] {
                                        @if let Some(label)=m["displayName"].as_str().filter(|label|*label!=id) { (label) " · " }
                                        (id)
                                    }
                                }
                            }
                            select #chat-effort aria-label="Reasoning effort"
                                aria-describedby=[withdrawn.then_some("effort-withdrawn")]
                                aria-invalid=[withdrawn.then_some("true")] {
                                option value="" selected[chat.effort.is_empty()] { "Default effort" }
                                @for level in route_models(w).filter(|m|m["id"]==chat.model).flat_map(efforts) {
                                    option value=(level) selected[level==chat.effort] { (level) }
                                }
                                @if withdrawn {
                                    option disabled selected value=(chat.effort) { (chat.effort) " · Unavailable" }
                                }
                            }
                        } @else if chat.profile.is_none() {
                            (local::fields(chat,w))
                        }
                    }
                    (insert::control(chat, w))
                    kbd aria-hidden="true" { "Ctrl + Enter" }
                    button.primary type="button" data-action="chat.send" aria-label="Send message"
                        aria-keyshortcuts="Control+Enter Meta+Enter" title="Send message (Ctrl or ⌘ + Enter)" disabled[!chat.can_send(w) || !route_valid(chat,w)] {
                        (icon("M12 20V4 M5 11l7-7 7 7")) "Send"
                    }
                }
            }
            (reuse::settings(chat,w))
            (local::note(chat,w))
            @if thread.map_or(chat.route.is_some(),|t|t.cockpit_pin.is_some()) {
                small #chat-cockpit-state role="status" {}
            }
            @if thread.is_none() && chat.confirm_provider {
                small.warning role="alert" { "Destination changed. Choose the provider again and review the model before sending. Nothing was sent." }
            } @else if let Some(t)=thread.filter(|_|chat.withdrawn_pin(w)) {
                (recover::followup(chat,w,t))
            } @else if !route_valid(chat,w) {
                @if thread.is_some() {
                    small.warning { "This chat is pinned to its original Cockpit settings. Check that route before continuing." }
                } @else if !offers_route(w) {
                    small.warning { "Cockpit unavailable. Check the current connection before sending." }
                } @else if withdrawn {
                    small.warning #effort-withdrawn role="status" {
                        "Cockpit no longer lists " bdi { (chat.effort) } " for this model. Choose another effort or select Default effort."
                    }
                } @else {
                    small.warning { "Choose a current Cockpit model and supported effort. Existing sessions keep their pinned route." }
                }
                button data-action="router" { "Check Cockpit" }
            } @else if let Some(p)=provider {
                @if !thread.map_or(chat.choice!=Choice::Read, |t| t.mode=="workspace-write") {
                    small #provider-note {
                        @if !p.available && chat.snapshot.as_ref().is_some_and(|s|s.local) && matches!(p.provider.as_str(),"codex"|"claude") {
                            "Use Providers → Choose " (if p.provider=="codex" {"Codex"} else {"Claude Code"}) " executable… for this project. Sign in separately through the CLI."
                        } @else { (p.detail) }
                    }
                }
            } @else if !chat.provider.is_empty() {
                small role="status" { "Provider unavailable. Choose another provider explicitly to start a new chat." }
            } @else if chat.error.is_none() {
                small role="status" { "Checking providers…" }
            }
        } @else if let Some(draft)=chat.unsent_text(w).or_else(|| {
            thread.filter(|t| t.active() && t.cockpit_pin.is_none())
                .filter(|_| chat.snapshot.as_ref().is_some_and(|s| s.project_id == w.project_id))
                .map(|_| "")
        }) {
            section.composer.chat-composer aria-label="Unsent draft" {
                small #chat-draft-note {
                    @if thread.is_some_and(Thread::active) { "Unsent draft · Not queued" }
                    @else { "Unsent draft · This session cannot continue" }
                }
                textarea #message rows="3" maxlength="65536" aria-label="Unsent message" aria-describedby="chat-draft-note" { "\n" (draft) }
                @if !thread.is_some_and(Thread::active) {
                    (recover::view(chat,w))
                }
            }
        } @else if !thread.is_some_and(Thread::active) {
            (reuse::terminal(chat,w))
        }
    }
}

pub fn conversation(s: &Session, w: &Workspace) -> Html {
    let chat = &s.chat;
    let new = chat.selected.is_none();
    html! {
        div.feed #feed data-draft=(new) tabindex="-1" role="region" aria-label="Conversation" {
            div.column {
                @if new {
                    h1.draft-head { "How can I help?" }
                    p.draft-project { (icon("M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2ZM3 10h18"))
                        bdi { (w.project_path.rsplit(['/', '\\']).next().unwrap_or(&w.project_id)) } }
                }
                @if new && s.desktop { div #chat-recent { (recent::recent(s)) } }
                @if let Some(n)=&s.notice { p.warning role="alert" { (n) } }
                div #chat-history { (history(chat)) }
            }
        }
        div.dock.chat-dock data-new=(new) {
            @if chat.thread().is_some_and(|t| t.cockpit_pin.is_none()) {
                button #chat-latest type="button" data-action="chat.latest" hidden
                    aria-label="New activity · Jump to latest" aria-controls="feed" {
                    (icon("M12 4v15m-6-6 6 6 6-6")) "New activity"
                }
            }
            div #updates role="status" {}
            p #busy role="status" {}
            p #chat-pending role="status" {
                @if let Some(status) = chat.pending_feedback() { (status) }
            }
            div #chat-error role="alert" {
                @if let Some(m)=chat.feedback_error() { (m) " " button data-action="chat.refresh" { "Refresh chats" } }
            }
            div #thread-pin-status role="status" {}
            div #thread-archive-status role="status" {}
            @if !new {
                details #session-info hidden {
                    summary { "Session information" }
                    dl #session-info-fields {}
                }
            }
            div #chat-controls { (controls(chat,w)) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archived_twin_has_its_own_named_group_and_accessible_row_label() {
        let snapshot = serde_json::from_value(json!({
        "projectId":"p","providers":[],"threadArchiveV1":true,
        "threads":[
            {"id":"cur","provider":"codex","title":"Twin <β>","turnId":"one",
                "status":"completed","stopping":false,"messages":[]},
            {"id":"arc","provider":"codex","title":"Twin <β>","turnId":"two",
                "status":"completed","stopping":false,"messages":[],"archived":true}
        ]}))
        .unwrap();
        let c = Chat {
            snapshot: Some(snapshot),
            archive_open: true,
            ..Default::default()
        };
        let markup = rail(&c).into_string();
        assert_eq!(
            markup
                .matches("aria-label=\"Archived chat: Twin &lt;β&gt;\"")
                .count(),
            1
        );
        assert!(markup.contains(
            "id=\"chat-archived-list\" role=\"group\" aria-labelledby=\"chat-archive-toggle\""
        ));
        assert!(
            markup.find("data-id=\"cur\"").unwrap()
                < markup.find("id=\"chat-archived-list\"").unwrap()
        );
        assert!(
            markup.find("data-id=\"arc\"").unwrap()
                > markup.find("id=\"chat-archived-list\"").unwrap()
        );
    }

    #[test]
    fn archive_count_matches_list_without_opening_or_including_supervisors() {
        let row = |id: &str, archived: bool, supervisor: Option<&str>| json!({
            "id":id, "provider":"codex", "title":id, "turnId":id, "status":"completed",
            "stopping":false, "messages":[], "archived":archived, "supervisorFor":supervisor
        });
        let snapshot = serde_json::from_value(json!({
            "projectId":"p", "providers":[], "threadArchiveV1":true,
            "threads":[row("current", false, None), row("a", true, None),
                       row("b", true, None), row("private-supervisor", true, Some("m"))]
        }))
        .unwrap();
        let mut c = Chat {
            snapshot: Some(snapshot),
            ..Default::default()
        };
        for open in [false, true] {
            c.archive_open = open;
            let html = rail(&c).into_string();
            assert!(html.contains(&format!("aria-expanded=\"{open}\"")));
            assert!(html.contains(
                "aria-label=\"Archived chats\" aria-description=\"2 in this list\""
            ));
            assert!(html.contains("id=\"chat-archive-count\" aria-hidden=\"true\">(2)</span>"));
            assert_eq!(html.matches("aria-label=\"Archived chat:").count(), 2);
            assert!(!html.contains("private-supervisor"));
        }
        c.archive_open = false;
        for thread in &mut c.snapshot.as_mut().unwrap().threads[..3] {
            thread.archived = false;
        }
        let zero = rail(&c).into_string();
        assert!(zero.contains("id=\"chat-archive-count\" aria-hidden=\"true\">(0)</span>"));
        assert!(zero.contains("aria-description=\"0 in this list\""));
        assert!(zero.contains("No archived chats"));
        c.error = Some("Could not refresh".into());
        let stale = rail(&c).into_string();
        assert!(stale.contains("id=\"chat-archive-toggle\""));
        assert!(stale.contains("id=\"chat-archive-count\" aria-hidden=\"true\" hidden"));
        assert!(!stale.contains("in this list") && !c.archive_badge_ready());
        c.error = None;
        assert!(c.archive_badge_ready());
        c.pending = true;
        assert!(!c.archive_badge_ready());
        c.pending = false;
        assert!(c.archive_badge_ready());
        assert!(rail(&c).into_string().contains("aria-description=\"0 in this list\""));
        c.snapshot.as_mut().unwrap().thread_archive_v1 = false;
        assert!(!rail(&c).into_string().contains("chat-archive-toggle"));
        c.snapshot = None;
        assert!(!rail(&c).into_string().contains("chat-archive-toggle"));
    }

    #[test]
    fn pin_order_keeps_rail_ids_bound_to_the_original_snapshot_positions() {
        let mut c = active();
        let mut values = serde_json::from_value::<Snapshot>(json!({
            "projectId":"p","providers":[],"threads":[
                {"id":"recent","provider":"claude","title":"Recent","turnId":"x",
                    "status":"completed","stopping":false,"messages":[]},
                {"id":"later-pin","provider":"claude","title":"Later pin","turnId":"y",
                    "status":"completed","stopping":false,"messages":[],"pinned":true,"pinRevision":7},
                {"id":"earlier-pin","provider":"claude","title":"Earlier pin","turnId":"z",
                    "status":"completed","stopping":false,"messages":[],"pinned":true,"pinRevision":3}
            ]
        })).unwrap();
        assert!(!values.threads[0].pinned && values.threads[0].pin_revision == 0);
        values.threads[1].supervisor_for = Some("private".into());
        assert!(values.threads[1].pinned);
        c.snapshot = Some(values);
        assert!(!rail(&c).into_string().contains("Later pin"));
        c.snapshot.as_mut().unwrap().threads[1].supervisor_for = None;
        let markup = rail(&c).into_string();
        let pinned_first = markup.find("chat-row-2").unwrap();
        let pinned_second = markup.find("chat-row-1").unwrap();
        let recent = markup.find("chat-row-0").unwrap();
        assert!(pinned_first < pinned_second && pinned_second < recent);
    }

    fn sort_fixture() -> Chat {
        let row = |id, title, pinned, pin_revision, archived, supervisor| json!({
            "id":id,"title":title,"provider":"codex","turnId":id,"status":"completed",
            "stopping":false,"messages":[],"pinned":pinned,"pinRevision":pin_revision,
            "archived":archived,"supervisorFor":supervisor
        });
        let mut snapshot: Snapshot = serde_json::from_value(json!({
            "projectId":"p", "providers":[], "threadArchiveV1":true,
            "threads":[
                row("first","beta",false,0,false,None::<&str>),
                row("pin-late","Zulu",true,7,false,None),
                row("second","Beta",false,0,false,None),
                row("selected","alpha",false,0,false,None),
                row("arch-first","Archived Z",false,0,true,None),
                row("supervisor","Private supervisor",false,0,false,Some("m")),
                row("pin-early","Alpha pin",true,3,false,None),
                row("accent","Éclair",false,0,false,None),
                row("escaped","&<a>",false,0,false,None),
                row("arch-second","Archived A",false,0,true,None)
            ]
        })).unwrap();
        snapshot.local = true;
        let mut c = Chat {
            open: true,
            archive_open: true,
            selected: Some("selected".into()),
            snapshot: Some(snapshot),
            ..Default::default()
        };
        c.drafts.insert(Some("first".into()), "Private draft".into());
        c
    }

    #[test]
    fn other_chat_sort_preserves_snapshot_ids_pins_archive_and_draft() {
        let mut c = sort_fixture();
        let original: Vec<_> = c.threads().iter().map(|t| t.id.clone()).collect();
        for (value, expected) in [
            ("server", [6, 1, 0, 2, 3, 7, 8, 4, 9]),
            ("title-asc", [6, 1, 8, 3, 0, 2, 7, 4, 9]),
            ("title-desc", [6, 1, 7, 0, 2, 3, 8, 4, 9]),
            ("server", [6, 1, 0, 2, 3, 7, 8, 4, 9]),
        ] {
            assert!(c.choose_other_chat_sort("p", value));
            let markup = rail(&c).into_string();
            assert!(markup.contains(&format!(r#"value="{value}" selected"#)));
            assert!(markup.contains(r#"for="chat-other-sort">Sort Other chats</label>"#));
            assert!(markup.contains(r#"aria-controls="chat-other-rows""#));
            assert!(!markup.contains("Sorting unavailable for this loaded list"));
            let positions: Vec<_> = expected.iter().map(|&i| {
                let row = rail_row(&c, i, &c.threads()[i]).into_string();
                assert!(markup.contains(&row));
                markup.find(&format!(r#"id="chat-row-{i}""#)).unwrap()
            }).collect();
            assert!(positions.windows(2).all(|p| p[0] < p[1]));
            assert!(!markup.contains("chat-row-5") && !markup.contains("Private supervisor"));
            assert!(!markup.contains("Private draft") && markup.contains("Unsent draft"));
            assert!(markup.contains("&amp;&lt;a&gt;"));
            assert_eq!(markup.matches("aria-current=\"true\"").count(), 1);
            assert_eq!(c.selected.as_deref(), Some("selected"));
            assert_eq!(c.drafts.get(&Some("first".into())).map(String::as_str), Some("Private draft"));
            assert!(c.threads().iter().map(|t| &t.id).eq(original.iter()));
            assert!(markup.contains(r#"aria-expanded="true""#));
        }
        // A newly accepted title changes only projection order; the host
        // snapshot, selection and draft remain keyed to the original chat.
        assert!(c.choose_other_chat_sort("p", "title-asc"));
        let mut renamed = sort_fixture().snapshot.unwrap();
        renamed.threads[0].title = "aardvark".into();
        let _ = c.replace_snapshot(renamed);
        let order: Vec<_> = ordered_other_chats(&c).iter().map(|(i, _)| *i).collect();
        assert_eq!(order, vec![8, 0, 3, 2, 7]);
        assert_eq!(c.other_chat_sort_value(), "title-asc");
        assert_eq!(c.selected.as_deref(), Some("selected"));
        assert_eq!(c.drafts.get(&Some("first".into())).map(String::as_str), Some("Private draft"));
    }

    #[test]
    fn other_chat_sort_is_local_project_scoped_and_bounded_without_dropping_rows() {
        let mut c = sort_fixture();
        const NOTICE: &str = "Server order · Sorting unavailable for this loaded list";
        assert_eq!(c.other_chat_sort_value(), "server");
        assert!(c.choose_other_chat_sort("p", "title-desc"));
        assert!(!c.choose_other_chat_sort("other", "title-asc"));
        assert!(!c.choose_other_chat_sort("p", "unknown"));
        c.pending = true;
        assert!(!c.choose_other_chat_sort("p", "server"));
        c.pending = false;
        c.error = Some("Readback failed".into());
        assert!(!c.choose_other_chat_sort("p", "server"));
        c.error = None;
        assert_eq!(c.other_chat_sort_value(), "title-desc");
        c.snapshot.as_mut().unwrap().project_id = "other".into();
        assert_eq!(c.other_chat_sort_value(), "server");
        c.snapshot.as_mut().unwrap().project_id = "p".into();
        c.snapshot.as_mut().unwrap().local = false;
        assert!(!c.choose_other_chat_sort("p", "title-asc"));
        assert!(!rail(&c).into_string().contains("chat-other-sort"));
        c.snapshot.as_mut().unwrap().local = true;
        // Title budget is bytes, not character/scalar length. Exactly 1024
        // bytes of non-ASCII title still permit sorting; 1025 must not.
        c.snapshot.as_mut().unwrap().threads[0].title = "β".repeat(SORT_TITLE_BYTES / 2);
        assert!(c.other_chat_sortable());
        assert!(!rail(&c).into_string().contains(NOTICE));
        c.snapshot.as_mut().unwrap().threads[0].title.push('x');
        assert_eq!(c.other_chat_sort_value(), "server");
        assert!(!c.choose_other_chat_sort("p", "title-asc"));
        let markup = rail(&c).into_string();
        assert!(!markup.contains("chat-other-sort") && !markup.contains("chat-other-rows"));
        assert_eq!(markup.matches(NOTICE).count(), 1);
        assert!(markup.contains(&format!("<p class=\"meta\">{NOTICE}</p>")));
        assert!(markup.find("chat-row-0").unwrap() < markup.find("chat-row-2").unwrap());
        assert!(markup.find("chat-row-2").unwrap() < markup.find("chat-row-3").unwrap());
        assert_eq!(markup.matches("data-action=\"chat.open\"").count(), 9);
        // An overlong title alone cannot create a native status in another
        // surface, or without a valid accepted project identity.
        c.snapshot.as_mut().unwrap().local = false;
        assert!(!rail(&c).into_string().contains(NOTICE));
        c.snapshot.as_mut().unwrap().local = true;
        for invalid_project in ["", " "] {
            c.snapshot.as_mut().unwrap().project_id = invalid_project.into();
            assert!(!rail(&c).into_string().contains(NOTICE));
            assert!(!c.other_chat_sortable());
        }
        c.snapshot.as_mut().unwrap().project_id = "p".into();
        assert_eq!(rail(&c).into_string().matches(NOTICE).count(), 1);
        c.snapshot.as_mut().unwrap().threads[0].title = "beta".into();
        while c.threads().len() < SORT_THREAD_LIMIT {
            let n = c.threads().len();
            c.snapshot.as_mut().unwrap().threads.push(serde_json::from_value(json!({
                "id":format!("large-{n}"), "title":"Extra", "provider":"codex", "turnId":"x",
                "status":"completed", "stopping":false, "messages":[]
            })).unwrap());
        }
        assert!(c.other_chat_sortable());
        assert!(c.choose_other_chat_sort("p", "title-asc"));
        let markup = rail(&c).into_string();
        assert!(markup.contains("chat-other-sort") && !markup.contains(NOTICE));
        c.snapshot.as_mut().unwrap().threads.push(serde_json::from_value(json!({
            "id":"over-limit", "title":"Extra", "provider":"codex", "turnId":"x",
            "status":"completed", "stopping":false, "messages":[]
        })).unwrap());
        assert!(!c.other_chat_sortable());
        assert!(!c.choose_other_chat_sort("p", "title-asc"));
        let markup = rail(&c).into_string();
        assert!(!markup.contains("chat-other-sort") && !markup.contains("chat-other-rows"));
        assert_eq!(c.other_chat_sort_value(), "server");
        assert_eq!(markup.matches(NOTICE).count(), 1);
        assert!(markup.contains(&format!("<p class=\"meta\">{NOTICE}</p>")));
        assert_eq!(markup.matches("data-action=\"chat.open\"").count(), SORT_THREAD_LIMIT);
        assert!(markup.contains(&format!("chat-row-{SORT_THREAD_LIMIT}")));
        assert!(markup.find("chat-row-0").unwrap() < markup.find("chat-row-2").unwrap());
        assert!(markup.find("chat-row-2").unwrap() < markup.find("chat-row-3").unwrap());
        // Zero/one eligible Other row never offers sorting in the first
        // place, even when the overall loaded snapshot exceeds the limit.
        for thread in &mut c.snapshot.as_mut().unwrap().threads {
            thread.pinned = true;
        }
        c.snapshot.as_mut().unwrap().threads[0].pinned = false;
        assert!(!rail(&c).into_string().contains(NOTICE));
        c.snapshot.as_mut().unwrap().threads[0].pinned = true;
        assert!(!rail(&c).into_string().contains(NOTICE));
        c.snapshot = None;
        assert!(!c.choose_other_chat_sort("p", "title-asc"));
        let markup = rail(&c).into_string();
        assert!(!markup.contains("chat-other-sort") && !markup.contains(NOTICE));
    }

    #[test]
    fn rail_marks_only_the_owning_ordinary_chat_with_nonblank_unsent_text() {
        let snapshot = serde_json::from_value(json!({
            "projectId":"p", "providers":[],
            "threads":[
                {"id":"a","provider":"codex","title":"First","turnId":"1",
                    "status":"completed","stopping":false,"messages":[]},
                {"id":"b","provider":"codex","title":"Second","turnId":"2",
                    "status":"completed","stopping":false,"messages":[]},
                {"id":"internal","provider":"codex","title":"Internal","turnId":"3",
                    "status":"completed","stopping":false,"messages":[],"supervisorFor":"mission"}
            ]
        }))
        .unwrap();
        let mut c = Chat {
            snapshot: Some(snapshot),
            open: true,
            selected: Some("a".into()),
            ..Default::default()
        };
        let row = |chat: &Chat, index: usize| {
            rail_row(chat, index, &chat.threads()[index]).into_string()
        };
        assert!(!row(&c, 0).contains("data-draft"));
        c.drafts.insert(Some("a".into()), "Unsent private β".into());
        c.drafts.insert(Some("b".into()), " \n\t".into());
        c.drafts.insert(Some("internal".into()), "internal draft".into());
        c.drafts.insert(None, "new chat draft".into());
        c.selected = Some("b".into());
        let first = row(&c, 0);
        assert!(first.contains("data-draft") && first.contains("Unsent draft"));
        assert!(first.contains("aria-label=\"First\""));
        assert!(!first.contains("Unsent private β"));
        assert!(!row(&c, 1).contains("data-draft"));
        assert!(!rail(&c).into_string().contains("internal draft"));
        assert!(!rail_draft(&c, &c.threads()[2]));
        c.drafts.insert(Some("b".into()), "Other draft".into());
        assert!(row(&c, 1).contains("data-draft"));
        c.drafts.insert(Some("a".into()), String::new());
        assert!(!row(&c, 0).contains("data-draft"));
        c.snapshot.as_mut().unwrap().threads[1].archived = true;
        assert!(!row(&c, 1).contains("data-draft"));
    }

    #[test]
    fn trailing_context_does_not_hide_an_answer_or_count_as_one() {
        let row = |role: &str, text: &str| Message {
            role: role.into(),
            text: text.to_owned().into(),
        };
        let mut rows = vec![
            row("peer", "request"),
            row("user", "prompt"),
            row("assistant", "answer"),
        ];
        rows.push(row("context", "context compacted"));
        assert!(arrived(&rows[..2], &rows, 2));
        assert!(!arrived(&rows[..3], &rows, 3));
        assert!(!arrived(&rows[..3], &rows, 0));
        let old = rows.clone();
        rows[2] = row("assistant", "answer extended");
        assert!(arrived(&old, &rows, 2));
        rows.push(row("tool", "command completed"));
        rows.push(row("context", "model changed"));
        assert!(arrived(&rows[..4], &rows, 4));
        assert!(!arrived(&rows[..5], &rows, 5));
    }

    #[test]
    fn routed_chat_never_falls_back_to_a_direct_or_removed_model() {
        let mut c = active();
        c.route = Some("pool".into());
        c.model = "model%3Aβ".into();
        c.effort = "high".into();
        let mut w = Workspace {
            project_id: "p".into(),
            router: Some(
                json!({"instanceId":"pool","execution":"native_codex","catalog":{"stale":false,"data":[
            {"id":"model%3Aβ","capabilities":["completion","tools"],"reasoningEfforts":["high"]}]},"quota":{"stale":false}}),
            ),
            ..Default::default()
        };
        assert!(route_valid(&c, &w));
        assert_eq!(
            c.command(&w, "chat.send", "Hi", "1").unwrap()["routerInstanceId"],
            "pool"
        );
        c.effort = "xhigh".into();
        assert!(!route_valid(&c, &w));
        assert!(c.command(&w, "chat.send", "Hi", "2").is_none());
        let html = controls(&c, &w).into_string();
        assert!(html.contains("xhigh · Unavailable") && html.contains("effort-withdrawn"));
        w.router.as_mut().unwrap()["instanceId"] = json!("other");
        assert!(!lost_effort(&c, &w) && !route_valid(&c, &w));
        w.router.as_mut().unwrap()["instanceId"] = json!("pool");
        c.effort.clear();
        let default = c.command(&w, "chat.send", "Hi", "3").unwrap();
        assert_eq!(default["routerInstanceId"], "pool");
        assert!(default.get("effort").is_none());
        w.router.as_mut().unwrap()["catalog"]["data"] = json!([]);
        assert!(!route_valid(&c, &w));
        assert!(controls(&c, &w).into_string().contains("Unavailable"));
    }
    fn workspace() -> Workspace {
        Workspace {
            project_id: "p".into(),
            ..Default::default()
        }
    }
    fn active() -> Chat {
        Chat {open:true, snapshot:Some(serde_json::from_value(json!({
            "projectId":"p","providers":[{"provider":"codex","detail":"Configured","available":true}],
            "threads":[{"id":"t%3Aβ","provider":"codex","title":"<svg>","turnId":"turn1",
            "status":"approval","stopping":false,"messages":[{"role":"tool","text":"<script>unsafe</script>"}],
            "approval":{"id":"exact","description":"<img>"} }]
        })).unwrap()),..Default::default()}
    }
    fn continuation_fixture(marker: Option<bool>) -> Chat {
        let mut raw = json!({
            "projectId":"p","providers":[{"provider":"codex","detail":"fixture","available":true}],
            "threads":[{"id":"current","provider":"codex","title":"Retained",
                "turnId":"turn","status":"completed","stopping":false,"messages":[
                    {"role":"user","text":"old question"},{"role":"assistant","text":"old answer"}
                ]}]
        });
        if let Some(marker) = marker {
            raw["threads"][0]["continuationUnavailableV1"] = json!(marker);
        }
        let mut c = Chat {
            open:true, selected:Some("current".into()),
            snapshot:Some(serde_json::from_value(raw).unwrap()), ..Default::default()
        };
        c.drafts.insert(c.selected.clone(), "Unsent Việt β".into());
        c.draft_positions.insert(c.selected.clone(), (2, 7, "backward".to_owned()));
        c
    }

    #[test]
    fn continuation_negative_marker_vetoes_fresh_send_but_not_exact_replay() {
        let w = workspace();
        for legacy in [None, Some(false)] {
            let mut c = continuation_fixture(legacy);
            assert!(c.can_send(&w));
            assert!(!c.continuation_unavailable(&w));
            let first = c.command(&w, "chat.send", "Unsent Việt β", "known").unwrap();
            assert_eq!(first["threadId"], "current");
            // Same status, role count, project, thread and turn; only the
            // accepted negative marker changes. The old intent stays frozen.
            c.snapshot.as_mut().unwrap().threads[0].continuation_unavailable_v1 = true;
            assert!(c.continuation_unavailable(&w));
            assert_eq!(c.command(&w, "chat.send", "Unsent Việt β", "unused"), Some(first.clone()));
            assert!(c.command(&w, "chat.send", "Changed draft", "known").is_none());
            assert_eq!(c.retry.as_ref(), Some(&first));
            assert!(!c.can_recover(&w));
            let pending = controls(&c, &w).into_string();
            assert!(pending.contains("Only the same earlier request can be checked here."));
            c.pending = true;
            assert!(c.command(&w, "chat.send", "Unsent Việt β", "unused").is_none());
            assert_eq!(c.retry.as_ref(), Some(&first));
            c.pending = false;
            c.retry = None;
            assert!(!c.can_send(&w));
            assert_eq!(c.prepare_send(&w, "Unsent Việt β", "fresh"), Ok(None));
            assert!(c.command(&w, "chat.send", "Unsent Việt β", "fresh").is_none());
            assert!(c.retry.is_none());
            assert_eq!(c.drafts[&c.selected], "Unsent Việt β");
            assert_eq!(c.draft_positions[&c.selected], (2, 7, "backward".into()));
            let blocked = controls(&c, &w).into_string();
            assert!(blocked.contains("no saved verification for continuation."));
            assert!(blocked.contains("Unsent Việt β") && blocked.contains("id=\"message\""));
            assert!(!blocked.contains("data-action=\"chat.send\""));
            assert!(blocked.contains("data-action=\"chat.recover\""));
            assert!(!history(&c).into_string().contains("Unsent Việt β"));
            c.snapshot.as_mut().unwrap().threads[0].continuation_unavailable_v1 = false;
            assert!(c.can_send(&w));
        }
    }

    #[test]
    fn continuation_negative_marker_needs_exact_plain_current_chat() {
        let w = workspace();
        for case in ["legacy","other-project","closed","wrong-selection","duplicate-id",
                     "duplicate-turn","profile","cockpit","supervisor","claude","running",
                     "failed","interrupted","stopping","approval","archived","empty-turn","invalid-mode"] {
            let mut c = continuation_fixture(Some(true));
            let mut current = workspace();
            let s = c.snapshot.as_mut().unwrap();
            let first = &mut s.threads[0];
            match case {
                "legacy" => first.continuation_unavailable_v1 = false,
                "other-project" => current.project_id = "other".into(),
                "closed" => c.open = false,
                "wrong-selection" => c.selected = Some("other".into()),
                "duplicate-id" | "duplicate-turn" => {
                    let duplicate: Thread = serde_json::from_value(json!({
                        "id":if case=="duplicate-id" {"current"} else {"other"},
                        "provider":"codex","title":"Other","turnId":
                        if case=="duplicate-turn" {"turn"} else {"other-turn"},
                        "status":"completed","stopping":false,"messages":[]
                    })).unwrap();
                    s.threads.push(duplicate);
                }
                "profile" => first.profile = Some(json!({})),
                "cockpit" => first.cockpit_pin = Some(json!({})),
                "supervisor" => first.supervisor_for = Some("internal".into()),
                "claude" => first.provider = "claude".into(),
                "running" | "failed" | "interrupted" => first.status = case.into(),
                "stopping" => first.stopping = true,
                "approval" => first.approval = Some(Approval{id:"pending".into(),description:"fixture".into()}),
                "archived" => first.archived = true,
                "empty-turn" => first.turn_id.clear(),
                "invalid-mode" => first.mode = "unknown".into(),
                _ => unreachable!(),
            }
            assert!(!c.continuation_unavailable(&current), "{case}");
            assert!(!controls(&c,&current).into_string().contains("no saved verification for continuation."), "{case}");
        }
        let mut c = continuation_fixture(Some(true));
        c.selected = None;
        assert!(c.command(&w, "chat.send", "Explicit separate draft", "new-chat").is_some());
    }

    #[test]
    fn continuation_marker_follows_reused_prefix_without_rewriting_draft_or_retry() {
        let w = workspace();
        let frame = |reused: bool, marker: Option<bool>| -> Snapshot {
            let messages = if reused {
                json!([])
            } else {
                json!([{"role":"user","text":"old question"},{"role":"assistant","text":"old answer"}])
            };
            let mut raw = json!({
                "projectId":"p","providers":[{"provider":"codex","detail":"fixture","available":true}],
                "messagePrefix":{"id":format!("sha256:{}", "a".repeat(64)),"counts":[2],"reused":reused},
                "threads":[{"id":"current","provider":"codex","title":"Retained",
                    "turnId":"turn","status":"completed","stopping":false,"messages":messages}]
            });
            if let Some(marker) = marker {
                raw["threads"][0]["continuationUnavailableV1"] = json!(marker);
            }
            serde_json::from_value(raw).unwrap()
        };
        for has_retry in [false, true] {
            let mut c = continuation_fixture(None);
            let mut full = frame(false, None);
            assert!(full.restore_prefix(None));
            let _ = c.replace_snapshot(full);
            let original = c.thread().unwrap().messages.clone();
            let retained_retry = has_retry.then(|| {
                c.command(&w, "chat.send", "Unsent Việt β", "prior").unwrap()
            });
            let unchanged = |c: &Chat| {
                assert_eq!(c.selected.as_deref(), Some("current"));
                let t = c.thread().unwrap();
                assert_eq!((t.id.as_str(),t.turn_id.as_str(),t.status.as_str()),
                    ("current","turn","completed"));
                assert!(t.messages == original);
                assert!(t.messages.iter().zip(&original).all(|(a,b)|
                    Rc::ptr_eq(&a.text,&b.text)));
                assert_eq!(c.drafts[&c.selected], "Unsent Việt β");
                assert_eq!(c.draft_positions[&c.selected], (2,7,"backward".to_owned()));
                assert_eq!(c.retry, retained_retry);
            };
            unchanged(&c);
            assert!(!c.continuation_unavailable(&w));
            let mut blocked = frame(true, Some(true));
            assert!(blocked.restore_prefix(c.snapshot.as_ref()));
            let before = c.replace_snapshot(blocked).unwrap();
            assert!(!before.threads[0].continuation_unavailable_v1);
            unchanged(&c);
            assert!(c.continuation_unavailable(&w));
            if has_retry {
                assert_eq!(c.command(&w,"chat.send","Unsent Việt β","unused"), retained_retry);
                assert!(c.command(&w,"chat.send","Altered","prior").is_none());
                assert!(!c.can_recover(&w));
                assert!(controls(&c,&w).into_string().contains("Only the same earlier request can be checked here."));
            } else {
                assert!(c.prepare_send(&w,"Unsent Việt β","fresh").unwrap().is_none());
                assert!(!controls(&c,&w).into_string().contains("data-action=\"chat.send\""));
                assert!(controls(&c,&w).into_string().contains("no saved verification for continuation."));
            }
            unchanged(&c);
            for bad in ["project", "turn"] {
                let mut foreign = frame(true, None);
                if bad=="project" { foreign.project_id="foreign".into(); }
                else { foreign.threads[0].turn_id="other-turn".into(); }
                assert!(!foreign.restore_prefix(c.snapshot.as_ref()), "{bad}");
                unchanged(&c);
                assert!(c.continuation_unavailable(&w));
            }
            // Pending uncertainty remains local. A same-prefix inverse
            // update retires the negative-only marker, not delivery state.
            c.pending = true;
            assert!(c.command(&w,"chat.send","Unsent Việt β","unused").is_none());
            let mut legacy = frame(true, None);
            assert!(legacy.restore_prefix(c.snapshot.as_ref()));
            let previous = c.replace_snapshot(legacy).unwrap();
            assert!(previous.threads[0].continuation_unavailable_v1);
            assert!(c.pending);
            assert!(c.command(&w,"chat.send","Unsent Việt β","unused").is_none());
            unchanged(&c);
            assert!(!c.continuation_unavailable(&w));
            c.pending = false;
            let legacy = controls(&c,&w).into_string();
            assert!(legacy.contains("data-action=\"chat.send\""));
            assert!(!legacy.contains("no saved verification for continuation."));
            assert!(!legacy.contains("Only the same earlier request can be checked here."));
            // An absent marker restores the legacy form, never a new
            // provider receipt or a claim that native continuation is ready.
            unchanged(&c);
        }
    }

    #[test]
    fn send_budget_counts_utf8_and_preserves_the_unsent_draft_and_prior_retry() {
        let w = workspace();
        let mut c = active();
        c.drafts.insert(None, "Unsaved Việt β".into());
        c.draft_positions.insert(None, (2, 6, "backward".into()));
        c.error = Some("Earlier request unconfirmed".into());

        for (i, (accepted, rejected)) in [
            ("x".repeat(65_536), "x".repeat(65_537)),
            ("三".repeat(21_845), "三".repeat(21_846)),
            ("🦀".repeat(16_384), "🦀".repeat(16_385)),
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("accepted-{i}");
            let encoded = c.prepare_send(&w, &accepted, &id).unwrap().unwrap();
            assert!(encoded.len() <= 131_072);
            let body: Value = serde_json::from_str(&encoded).unwrap();
            assert_eq!(body, json!({
                "projectId":"p", "provider":"codex", "prompt":accepted.as_str(), "requestId":id.as_str()
            }));
            assert_eq!(c.retry.as_ref(), Some(&body));
            assert_eq!(
                c.prepare_send(&w, &rejected, "rejected"),
                Err(SendBudgetError::PromptBytes)
            );
            assert_eq!(c.retry.as_ref(), Some(&body));
            assert!(c.command(&w, "chat.send", &rejected, "rejected").is_none());
            assert_eq!(c.retry.as_ref(), Some(&body));
        }
        let retry = c.retry.clone();
        assert_eq!(c.prepare_send(&w, " \t\n", "blank"), Ok(None));
        assert_eq!(
            c.prepare_send(&w, "a\0b", "nul"),
            Err(SendBudgetError::NullCharacter)
        );
        assert_eq!(c.retry, retry);
        assert_eq!(c.drafts[&None], "Unsaved Việt β");
        assert_eq!(c.draft_positions[&None], (2, 6, "backward".to_owned()));
        assert_eq!(c.selected, None);
        assert_eq!(c.error.as_deref(), Some("Earlier request unconfirmed"));
        assert!(!c.pending);
        assert!(SendBudgetError::PromptBytes.message().contains("65,536 UTF-8 bytes"));
        assert!(SendBudgetError::NullCharacter.message().contains("NUL"));
    }

    #[test]
    fn send_budget_checks_exact_envelope_and_reused_id_with_current_preconditions() {
        let mut c = active();
        let w = workspace();
        let snapshot = c.snapshot.as_mut().unwrap();
        snapshot.local = true;
        snapshot.workspace_write_available = true;
        snapshot.thread_archive_v1 = true;
        snapshot.edit_scope_v1 = Some("epoch-one".into());
        let thread = &mut snapshot.threads[0];
        thread.mode = "workspace-write".into();
        thread.status = "completed".into();
        thread.approval = None;
        thread.archive_revision = 42;
        c.choose_mode("workspace-write");
        c.selected = Some("t%3Aβ".into());

        // Use actual serialized metadata, after all preconditions, not an
        // estimated JSON overhead or a second serialization of another body.
        let base = c.prepare_send(&w, "x", "base-000").unwrap().unwrap();
        let overhead = base.len() - 1;
        let room = 131_072 - overhead;
        let edge = "\\".repeat(room / 2) + &"x".repeat(room % 2);
        assert!(edge.len() < 65_536);
        let encoded = c.prepare_send(&w, &edge, "edge-000").unwrap().unwrap();
        assert_eq!(encoded.len(), 131_072);
        let body: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(body, json!({
            "projectId":"p", "provider":"codex", "prompt":edge.as_str(), "requestId":"edge-000",
            "threadId":"t%3Aβ", "mode":"workspace-write",
            "expectedEditV1":{"scope":"epoch-one","previousTurnId":"turn1"},
            "expectedArchiveRevision":42
        }));
        let oversized = format!("{edge}x");
        assert!(oversized.len() <= 65_536);
        assert_eq!(
            c.send_payload(&w, &oversized, "over-000").unwrap().to_string().len(),
            131_073
        );
        assert_eq!(
            c.prepare_send(&w, &oversized, "over-000"),
            Err(SendBudgetError::RequestBytes)
        );
        assert_eq!(c.retry.as_ref(), Some(&body));

        c.snapshot.as_mut().unwrap().edit_scope_v1 = Some("epoch-longer".into());
        assert_eq!(
            c.prepare_send(&w, &edge, "do-not-use"),
            Err(SendBudgetError::RequestBytes)
        );
        assert_eq!(c.retry.as_ref(), Some(&body));
        let snapshot = c.snapshot.as_mut().unwrap();
        snapshot.edit_scope_v1 = Some("epoch-two".into());
        snapshot.threads[0].turn_id = "turn2".into();
        snapshot.threads[0].archive_revision = 43;
        let resumed = c.prepare_send(&w, &edge, "still-do-not-use").unwrap().unwrap();
        assert_eq!(resumed.len(), 131_072);
        let resumed_body: Value = serde_json::from_str(&resumed).unwrap();
        assert_eq!(resumed_body["requestId"], "edge-000");
        assert_eq!(resumed_body["prompt"], json!(edge.as_str()));
        assert_eq!(resumed_body["expectedEditV1"], json!({
            "scope":"epoch-two","previousTurnId":"turn2"
        }));
        assert_eq!(resumed_body["expectedArchiveRevision"], 43);
        assert_eq!(c.retry.as_ref(), Some(&resumed_body));
        assert_eq!(c.selected.as_deref(), Some("t%3Aβ"));
        assert!(!c.pending);
        assert!(SendBudgetError::RequestBytes.message().contains("131,072 bytes"));
    }

    #[test]
    fn send_budget_accounts_for_escaped_controls_and_preserves_routed_and_profile_payloads() {
        let mut c = active();
        c.route = Some("pool".into());
        c.model = "model%3Aβ".into();
        c.effort = "high".into();
        let w = Workspace {
            project_id: "p".into(),
            router: Some(json!({
                "instanceId":"pool","execution":"native_codex",
                "catalog":{"stale":false,"data":[
                    {"id":"model%3Aβ","capabilities":["completion","tools"],"reasoningEfforts":["high"]}
                ]},
                "quota":{"stale":false}
            })),
            ..Default::default()
        };
        let prompt = "Việt β \\ \" \n \t \u{0001}";
        let encoded = c.prepare_send(&w, prompt, "route").unwrap().unwrap();
        let body: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(body, json!({
            "projectId":"p","provider":"codex","prompt":prompt,"requestId":"route",
            "routerInstanceId":"pool","model":"model%3Aβ","effort":"high"
        }));
        for over in ["\\".repeat(65_536), "\"".repeat(65_536), "\u{0001}".repeat(32_768)] {
            assert!(over.len() <= 65_536);
            assert_eq!(
                c.prepare_send(&w, &over, "overflow"),
                Err(SendBudgetError::RequestBytes)
            );
            assert_eq!(c.retry.as_ref(), Some(&body));
        }
        c.effort = "xhigh".into();
        assert_eq!(c.prepare_send(&w, &"x".repeat(65_537), "invalid-route"), Ok(None));
        assert_eq!(c.retry.as_ref(), Some(&body));

        let (mut profile, w) = profile_draft();
        profile.choose_profile(&w, "engineer");
        let encoded = profile.prepare_send(&w, prompt, "profile").unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap(), json!({
            "projectId":"p","provider":"codex","prompt":prompt,"requestId":"profile",
            "mode":"workspace-write","profile":{"id":"engineer","version":2}
        }));
    }

    #[test]
    fn send_budget_feedback_is_local_to_the_send_form_and_keeps_other_actions_eligible() {
        let w = workspace();
        let mut c = active();
        let new_composer = controls(&c, &w).into_string();
        let note = new_composer
            .split('<')
            .find(|tag| tag.contains("id=\"chat-send-budget-note\""))
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        assert!(note.contains("role=\"alert\"") && note.contains("hidden"));
        assert!(new_composer.contains("aria-describedby=\"chat-send-budget-note\""));
        assert!(!new_composer.contains(SendBudgetError::RequestBytes.message()));

        c.pending = true;
        assert_eq!(c.prepare_send(&w, &"x".repeat(65_537), "pending"), Ok(None));
        assert!(c.retry.is_none());
        c.pending = false;
        c.review_settings = true;
        assert_eq!(c.prepare_send(&w, &"x".repeat(65_537), "review"), Ok(None));
        assert!(c.retry.is_none());
        c.review_settings = false;
        c.selected = Some("t%3Aβ".into());
        assert!(!controls(&c, &w).into_string().contains("chat-send-budget-note"));
        assert_eq!(c.prepare_send(&w, &"x".repeat(65_537), "active"), Ok(None));
        let decline = c.command(&w, "chat.decline", "", "ignored").unwrap();
        assert_eq!(decline, json!({
            "projectId":"p","threadId":"t%3Aβ","turnId":"turn1","id":"exact","allow":false
        }));
        assert!(c.retry.is_none());
    }

    #[test]
    fn cockpit_pin_reports_catalog_identity_not_execution_identity() {
        let mut chat = active();
        chat.selected = Some("t%3Aβ".into());
        let pin = json!({"requested":"owner-choice","effective":"catalog<&λ",
            "observedAt":42,"servedModel":"not-a-receipt"});
        chat.snapshot.as_mut().unwrap().threads[0].cockpit_pin = Some(pin);
        let w = workspace();
        let markup = controls(&chat, &w).into_string();
        for expected in [
            "Requested <code>owner-choice</code>",
            "Catalog alias: <code>catalog&lt;&amp;λ</code>",
            "Actual model and provider used: Unknown.",
        ] {
            assert!(markup.contains(expected), "missing {expected}");
        }
        assert!(!markup.contains("Effective <code>"));
        assert!(!markup.contains("not-a-receipt"));

        chat.snapshot.as_mut().unwrap().threads[0].cockpit_pin = Some(json!({"requested":"x"}));
        assert!(controls(&chat, &w)
            .into_string()
            .contains("Catalog alias: <code>Unknown</code>"));
        chat.snapshot.as_mut().unwrap().threads[0].cockpit_pin = None;
        assert!(!controls(&chat, &w).into_string().contains("Catalog alias:"));
    }

    #[test]
    fn native_rule_draft_marker_is_limited_to_a_fresh_local_read_only_chat() {
        let mut c = active();
        let w = workspace();
        let mark = |c: &Chat| {
            controls(c, &w)
                .into_string()
                .contains("data-owner-direct-epoch=")
        };
        c.snapshot.as_mut().unwrap().fork_draft_epoch_v1 = Some("an-epoch".into());
        assert!(!mark(&c)); // network preview/browser
        c.snapshot.as_mut().unwrap().local = true;
        assert!(mark(&c));
        c.pending = true;
        assert!(!mark(&c));
        c.pending = false;
        c.choice = Choice::Edit;
        assert!(!mark(&c));
        c.choice = Choice::Read;
        c.confirm_provider = true;
        assert!(!mark(&c));
        c.confirm_provider = false;
        c.route = Some("pool".into());
        assert!(!mark(&c));
        c.route = None;
        c.selected = Some("t%3Aβ".into());
        assert!(!mark(&c));
        c.selected = None;
        c.snapshot.as_mut().unwrap().project_id = "other".into();
        assert!(!mark(&c));
    }

    #[test]
    fn focus_review_never_replaces_permission_approval_or_inflight_controls() {
        let mut c = active();
        c.selected = Some("t%3Aβ".into());
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.mode = "workspace-write".into();
        t.messages.push(Message {
            role: "tool".into(),
            text: "Diff\n+old".to_string().into(),
        });
        let view = |c: &Chat| controls(c, &workspace()).into_string();
        for status in ["approval", "running", "failed", "interrupted", "completed"] {
            c.snapshot.as_mut().unwrap().threads[0].status = status.into();
            assert!(!view(&c).contains("chat.review"));
        }
        c.snapshot.as_mut().unwrap().threads[0].approval = None;
        assert!(view(&c).contains("chat.review") && view(&c).contains("only in the desktop app"));
        c.pending = true;
        assert!(!view(&c).contains("chat.review"));
        c.pending = false;
        c.snapshot.as_mut().unwrap().local = true;
        assert!(view(&c).contains("chat.review") && view(&c).contains("No current edit grant"));
        c.snapshot.as_mut().unwrap().project_id = "another".into();
        assert!(!view(&c).contains("chat.review"));
        c.snapshot.as_mut().unwrap().project_id = "p".into();
        for status in ["running", "approval", "failed", "interrupted"] {
            c.snapshot.as_mut().unwrap().threads[0].status = status.into();
            assert!(!view(&c).contains("chat.review"));
        }
    }

    #[test]
    fn patch_jump_only_targets_the_last_report_in_this_settled_direct_thread() {
        let mut c = active();
        c.selected = Some("t%3Aβ".into());
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        let patch = Message {
            role: "tool".into(),
            text: "Diff\n+old".to_string().into(),
        };
        t.messages.push(patch.clone());
        t.messages.push(patch.clone());
        for role in ["user", "assistant", "peer"] {
            t.messages.push(Message {
                role: role.into(),
                text: "Diff\n+not-a-patch".to_string().into(),
            });
        }
        t.mode = "workspace-write".into();
        assert_eq!(t.latest_patch(), None);
        t.approval = None;
        t.status = "completed".into();
        assert_eq!(t.latest_patch(), Some(2));
        t.supervisor_for = Some("mission".into());
        assert_eq!(t.latest_patch(), None);
        t.supervisor_for = None;
        t.mode = "read-only".into();
        assert_eq!(t.latest_patch(), None);
        t.mode = "workspace-write".into();
        t.messages.resize(
            2_051,
            Message {
                role: "tool".into(),
                text: "Output\n...".to_string().into(),
            },
        );
        assert_eq!(t.latest_patch(), None);
        t.messages.push(patch);
        assert_eq!(t.latest_patch(), Some(2_051));
        assert!(controls(&c, &workspace())
            .into_string()
            .contains("chat.patch"));
        c.selected = None;
        assert!(!controls(&c, &workspace())
            .into_string()
            .contains("chat.patch"));
    }
    #[test]
    fn retries_keep_identity_and_only_completed_sessions_resume() {
        let mut c = active();
        let send = |c: &mut Chat, id: &str| c.command(&workspace(), "chat.send", "Hi", id).unwrap();
        assert_eq!(send(&mut c, "one"), send(&mut c, "two"));
        c.model = "other".into();
        assert_eq!(send(&mut c, "three")["requestId"], "three");
        c.selected = Some("t%3Aβ".into());
        assert!(c.command(&workspace(), "chat.send", "Hi", "four").is_none());
        let decision = c.command(&workspace(), "chat.decline", "", "").unwrap();
        assert_eq!(
            decision,
            json!({"projectId":"p","threadId":"t%3Aβ","turnId":"turn1","allow":false,"id":"exact"})
        );
        assert!(!history(&c).into_string().contains("<script>"));
        assert!(!controls(&c, &Workspace::default())
            .into_string()
            .contains("<img>"));
        c.snapshot.as_mut().unwrap().threads[0].stopping = true;
        assert!(c.command(&workspace(), "chat.allow", "", "").is_none());
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.stopping = false;
        t.status = "completed".into();
        assert_eq!(
            send(&mut c, "four"),
            json!({"projectId":"p","threadId":"t%3Aβ","provider":"codex","prompt":"Hi","requestId":"four"})
        );
    }

    #[test]
    fn signed_in_desktop_has_the_same_direct_entry_points_not_pairing_or_relay() {
        let mut session = Session {
            desktop: true,
            ..Default::default()
        };
        assert!(!session.render().contains("chat.new"));
        session.receive(Workspace {
            project_id: "p".into(),
            ..Default::default()
        });
        session.chat = active();
        let page = session.render();
        assert_eq!(page.matches("data-action=\"chat.new\"").count(), 2);
        assert!(page.contains("id=\"chat-list\"") && page.contains("chat.open"));
        assert!(!page.contains("id=\"token\"") && !page.contains("relay.configure"));
        session.deny_access("chat.refresh", 403);
        assert!(!session.render().contains("chat.new") && session.chat.snapshot.is_none());
    }
    #[test]
    fn tool_transcript_is_inert_distinct_and_readable_without_native_success_claims() {
        let mut c = active();
        c.selected = Some("t%3Aβ".into());
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        for text in [
            "Command\ncargo test",
            "Output\n<svg onload='bad'>",
            "Result\nfailed · exit 1\nFAIL",
            "Files\ninProgress\nsrc/lib.rs",
            "Diff\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-bad\n+<img>",
            "Policy\nBlocked",
            "Diff: pretend\nx",
        ] {
            t.messages.push(Message {
                role: "tool".into(),
                text: text.to_owned().into(),
            });
        }
        let page = history(&c).into_string();
        for kind in [
            "command", "output", "result", "files", "diff", "policy", "tool",
        ] {
            assert!(page.contains(&format!("data-kind=\"{kind}\"")), "{kind}");
        }
        for text in [
            "failed · exit 1",
            "src/lib.rs",
            "+&lt;img&gt;",
            "-bad",
            "Blocked",
            "Diff: pretend",
        ] {
            assert!(page.contains(text));
        }
        for text in ["<img>", "<svg", "Tests passed", "Changes applied"] {
            assert!(!page.contains(text));
        }
    }

    #[test]
    fn unconfirmed_or_delayed_sends_never_replace_new_drafts_or_bind_a_guessed_thread() {
        let mut c = active();
        let mut snapshot = active().snapshot.take().unwrap();
        c.drafts.insert(None, "first".into());
        let request = c.command(&workspace(), "chat.send", "first", "1").unwrap();
        assert!(!c.accept_send(&snapshot, &None, "first"));
        assert_eq!(c.retry.as_ref(), Some(&request));
        assert_eq!(c.selected, None);
        assert_eq!(c.drafts[&None], "first");
        c.error = None;
        snapshot.selected_thread_id = Some("t%3Aβ".into());
        c.drafts.insert(None, "separate draft".into());
        assert!(!c.accept_send(&snapshot, &None, "first"));
        assert_eq!(c.drafts[&None], "separate draft");
        assert!(c.retry.is_none() && c.selected.is_none());
        assert!(c.accept_send(&snapshot, &None, "separate draft"));
        assert_eq!(c.selected, snapshot.selected_thread_id);
        assert!(c.drafts.is_empty());
        snapshot.threads[0].supervisor_for = Some("private".into());
        assert!(!c.accept_send(&snapshot, &None, "first"));
        assert!(c.error.is_some());
    }

    #[test]
    fn executable_picker_advice_is_limited_to_unavailable_desktop_slots() {
        let mut c = active();
        c.snapshot=Some(serde_json::from_value(json!({
            "projectId":"p","providers":[{"provider":"codex","available":false,"detail":"Host guidance"}],"threads":[]
        })).unwrap());
        let w = workspace();
        assert!(controls(&c, &w).into_string().contains("Host guidance"));
        c.snapshot.as_mut().unwrap().local = true;
        assert!(controls(&c, &w)
            .into_string()
            .contains("Providers → Choose Codex executable"));
        c.snapshot.as_mut().unwrap().providers[0].provider = "claude".into();
        c.provider = "claude".into();
        assert!(controls(&c, &w)
            .into_string()
            .contains("Providers → Choose Claude Code executable"));
        c.snapshot.as_mut().unwrap().providers[0].available = true;
        assert!(controls(&c, &w).into_string().contains("Host guidance"));
    }
    #[test]
    fn direct_edit_guard_tracks_the_displayed_turn_without_duplicating_a_lost_send() {
        let mut c = active();
        let w = workspace();
        let snapshot = c.snapshot.as_mut().unwrap();
        snapshot.local = true;
        snapshot.workspace_write_available = true;
        snapshot.edit_scope_v1 = Some("epoch-one".into());
        let thread = &mut snapshot.threads[0];
        thread.mode = "workspace-write".into();
        thread.approval = None;
        thread.status = "completed".into();
        let send = |c: &mut Chat, id, prompt| c.command(&w, "chat.send", prompt, id).unwrap();
        assert!(send(&mut c, "read", "query")
            .get("expectedEditV1")
            .is_none());
        c.choose_mode("workspace-write");
        let new = send(&mut c, "new", "initial");
        assert_eq!(
            new["expectedEditV1"],
            json!({"scope":"epoch-one","previousTurnId":null})
        );
        c.selected = Some("t%3Aβ".into());
        let request = send(&mut c, "followup", "continue");
        assert_eq!(
            request["expectedEditV1"],
            json!({"scope":"epoch-one","previousTurnId":"turn1"})
        );
        let snapshot = c.snapshot.as_mut().unwrap();
        snapshot.edit_scope_v1 = Some("epoch-two".into());
        snapshot.threads[0].turn_id = "turn2".into();
        let retry = send(&mut c, "ignored", "continue");
        assert_eq!(
            retry["expectedEditV1"],
            json!({"scope":"epoch-two","previousTurnId":"turn2"})
        );
        assert_eq!(retry["requestId"], "followup");
        assert_eq!(send(&mut c, "fresh", "another")["requestId"], "fresh");
        assert!(!controls(&c, &w).into_string().contains("epoch-two"));
    }

    #[test]
    fn native_mode_needs_both_local_transport_and_current_grant() {
        let mut c = active();
        let w = workspace();
        let forged: Snapshot = serde_json::from_value(json!({
            "projectId":"p", "providers":[{"provider":"codex","available":true,"detail":"Configured"}],
            "threads":[], "workspaceWriteAvailable":true, "local":true
        })).unwrap();
        c.snapshot = Some(forged);
        assert!(!c.edits_available());
        c.choose_mode("workspace-write");
        let read = c.command(&w, "chat.send", "hi", "read").unwrap();
        assert!(read.get("mode").is_none());
        assert!(!controls(&c, &w).into_string().contains("Edit project"));
        c.snapshot.as_mut().unwrap().local = true;
        assert!(c.edits_available());
        assert!(!controls(&c, &w)
            .into_string()
            .contains("without further prompts"));
        c.choose_mode("workspace-write");
        let send = c.command(&w, "chat.send", "hi", "edit").unwrap();
        assert_eq!(send["mode"], "workspace-write");
        assert_eq!(send["requestId"], "edit");
        assert!(send.get("profile").is_none());
        let pane = controls(&c, &w).into_string();
        assert!(pane.contains("without further prompts") && pane.contains("read files accessible"));
        c.snapshot.as_mut().unwrap().workspace_write_available = false;
        assert!(c.command(&w, "chat.send", "hi", "edit2").is_none());
        c.snapshot.as_mut().unwrap().workspace_write_available = true;
        c.route = Some("pool".into());
        assert!(!c.access_valid(&w));
        c.route = None;
        c.snapshot.as_mut().unwrap().providers[0].provider = "claude".into();
        assert!(!c.access_valid(&w));
    }
    fn profile_draft() -> (Chat, Workspace) {
        let mut c = active();
        let mut w = workspace();
        w.profiles.push(ProfileRow {
            id: "engineer".into(),
            version: 2,
            name: "Test <engineer>".into(),
            model: "fixture".into(),
            chat_writable: true,
            ..Default::default()
        });
        let snapshot = c.snapshot.as_mut().unwrap();
        snapshot.local = true;
        snapshot.workspace_write_available = true;
        c.model = "loose".into();
        c.effort = "low".into();
        c.choose_mode("workspace-write");
        (c, w)
    }
    #[test]
    fn desktop_profile_toggle_keeps_only_the_direct_draft() {
        let (mut c, w) = profile_draft();
        c.drafts.insert(None, "unsent β".into());
        c.draft_positions.insert(None, (3, 5, "forward".into()));
        c.choose_profile(&w, "engineer");
        let pinned = c.command(&w, "chat.send", "example", "one").unwrap();
        assert!(pinned.get("model").is_none() && pinned.get("effort").is_none());
        c.choose_profile(&w, "");
        let direct = c.command(&w, "chat.send", "example", "two").unwrap();
        assert_eq!(direct["model"], "loose");
        assert_eq!(direct["effort"], "low");
        assert!(direct.get("profile").is_none());
        assert_eq!(c.drafts[&None], "unsent β");
        assert_eq!(c.draft_positions[&None].0, 3);
    }
    #[test]
    fn desktop_profile_roundtrip_never_converts_a_lookup_to_manual() {
        let (mut c, w) = profile_draft();
        let reply = json!({"projectId":"p","revision":0,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":1,
            "models":[{"id":"loose","displayName":"Loose","reasoning":["low"]}]
        }});
        c.local = Local::loading(1);
        assert!(c.accept_local(1, "p", 0, &reply));
        c.choose_profile(&w, "engineer");
        c.choose_profile(&w, "");
        assert!(c.can_send(&w));
        assert!(controls(&c, &w).into_string().contains("Loose"));
        c.choose_profile(&w, "engineer");
        c.invalidate_local();
        c.choose_profile(&w, "");
        assert!(!c.can_send(&w));
        c.local = Local::loading(2);
        c.choose_profile(&w, "engineer");
        c.choose_profile(&w, "");
        assert!(!c.accept_local(2, "p", 0, &reply));
        assert!(!c.can_send(&w));
    }
    #[test]
    fn desktop_profile_switch_is_bound_to_project_provider_and_grant() {
        let (mut c, mut w) = profile_draft();
        c.drafts.insert(None, "private draft".into());
        c.choose_profile(&w, "engineer");
        w.project_id = "other".into();
        assert!(c.command(&w, "chat.send", "sensitive", "one").is_none());
        for expired in ["grant", "provider"] {
            let (mut c, w) = profile_draft();
            c.choose_profile(&w, "engineer");
            let mut next = profile_draft().0.snapshot.unwrap();
            next.workspace_write_available = expired != "grant";
            next.providers[0].available = expired != "provider";
            next.providers.push(Provider {
                provider: "claude".into(),
                detail: "Ready".into(),
                available: true,
            });
            c.replace_snapshot(next);
            assert_eq!(c.provider, "codex");
            assert!(!c.can_send(&w));
            c.replace_snapshot(profile_draft().0.snapshot.unwrap());
            assert!(!c.can_send(&w));
            let picker_disabled = |c: &Chat| {
                let pane = controls(c, &w).into_string();
                let (_, picker) = pane.split_once("<select id=\"chat-profile\"").unwrap();
                picker.split_once('>').unwrap().0.contains("disabled")
            };
            assert!(picker_disabled(&c), "Confirming {expired} must come first");
            c.choose_profile(&w, "");
            assert!(c.profile.is_some(), "Reconfirm before dropping the pin");
            c.choose_mode("workspace-write");
            assert!(!picker_disabled(&c));
            c.choose_profile(&w, "");
            assert!(c.model.is_empty() && c.effort.is_empty());
            assert!(
                !c.can_send(&w),
                "No implicit provider defaults after {expired}"
            );
        }
        let mut session = Session {
            desktop: true,
            paired: true,
            chat: c,
            data: Some(workspace()),
            ..Default::default()
        };
        assert!(!session.receive(w));
        assert_eq!(session.data.as_ref().unwrap().project_id, "p");
        session.deny_access("chat", 403);
        assert!(session.chat.model.is_empty() && session.chat.profile.is_none());
        assert!(session.chat.drafts.is_empty() && session.chat.snapshot.is_none());
    }
    #[test]
    fn only_the_granted_desktop_draft_offers_help_for_unlisted_profiles() {
        let (mut c, mut w) = profile_draft();
        w.profiles[0].chat_writable = false;
        let pane = controls(&c, &w).into_string();
        assert!(
            pane.contains("No compatible profile") && pane.contains("data-action=\"profiles\"")
        );
        assert!(c.can_send(&w), "Profiles must remain optional");
        c.choose_mode("read-only");
        assert!(!controls(&c, &w)
            .into_string()
            .contains("No compatible profile"));
    }
    #[test]
    fn desktop_profile_pin_has_no_overrides_or_client_receipt_and_never_falls_back() {
        let (mut c, mut w) = profile_draft();
        c.choose_profile(&w, "engineer");
        let pane = controls(&c, &w).into_string();
        assert!(pane.contains("Test &lt;engineer&gt;") && !pane.contains("id=\"chat-model\""));
        let send = c.command(&w, "chat.send", "hi", "edit").unwrap();
        assert_eq!(
            send,
            json!({"projectId":"p","provider":"codex","prompt":"hi","requestId":"edit","mode":"workspace-write","profile":{"id":"engineer","version":2}})
        );
        w.profiles[0].version = 3;
        assert!(c.command(&w, "chat.send", "hi", "stale").is_none());
        assert!(controls(&c, &w).into_string().contains("Profile changed"));
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.mode = "workspace-write".into();
        t.status = "completed".into();
        t.approval = None;
        t.profile = Some(
            json!({"id":"engineer","version":2,"name":"Engineer","manifestDigest":"saved","sent":false}),
        );
        c.selected = Some(t.id.clone());
        c.reset_access();
        assert!(c.command(&w, "chat.send", "next", "resume").is_none());
        assert!(controls(&c, &w).into_string().contains("not confirmed"));
        c.choose_mode("workspace-write");
        let resume = c.command(&w, "chat.send", "next", "resume").unwrap();
        assert_eq!(resume["profile"], json!({"id":"engineer","version":2}));
        assert_eq!(resume["mode"], "workspace-write");
        assert_eq!(resume["threadId"], "t%3Aβ");
        assert!(!resume.to_string().contains("manifestDigest"));
        c.snapshot.as_mut().unwrap().local = false;
        assert!(c.command(&w, "chat.send", "next", "resume").is_none());
        assert!(controls(&c, &w).into_string().contains("desktop app"));
    }
    #[test]
    fn desktop_starts_in_direct_chat_without_stealing_a_mission_draft() {
        let mut s = Session {
            desktop: true,
            ..Default::default()
        };
        assert!(s.receive(workspace()));
        assert!(s.chat.open && s.render().contains("id=\"message\""));
        s.chat.open = false;
        s.drafting = true;
        assert!(s.receive(workspace()));
        assert!(!s.chat.open);
        let mut browser = Session::default();
        assert!(browser.receive(workspace()));
        assert!(!browser.chat.open);
    }

    #[test]
    fn a_terminal_turn_cannot_send_and_recovery_never_overwrites_another_draft() {
        let mut c = active();
        let w = workspace();
        c.selected = Some("t%3Aβ".into());
        c.drafts.insert(c.selected.clone(), "edited <draft>".into());
        c.draft_positions
            .insert(c.selected.clone(), (1, 5, "backward".into()));
        assert!(!c.copy_to_new(&w, Some("t%3Aβ")));
        assert!(controls(&c, &w).into_string().contains("Not queued"));
        c.snapshot.as_mut().unwrap().threads[0].approval = None;
        for status in ["interrupted", "failed"] {
            c.snapshot.as_mut().unwrap().threads[0].status = status.into();
            assert!(c.command(&w, "chat.send", "edited", "no").is_none());
            let pane = controls(&c, &w).into_string();
            assert!(pane.contains("edited &lt;draft&gt;") && pane.contains("Copy to new chat"));
            assert!(!pane.contains("data-action=\"chat.send\""));
            c.drafts.insert(None, "separate draft".into());
            assert!(!c.copy_to_new(&w, Some("t%3Aβ")));
            assert_eq!(c.drafts[&None], "separate draft");
            c.drafts.remove(&None);
            assert!(c.copy_to_new(&w, Some("t%3Aβ")));
            assert_eq!(c.drafts[&None], "edited <draft>");
            assert_eq!(c.draft_positions[&None], (1, 5, "backward".into()));
        }
    }

    #[test]
    fn direct_lookup_never_uses_cockpit_models_and_validates_the_selected_effort() {
        let mut c = active();
        let mut w = workspace();
        w.router = Some(
            json!({"schemaVersion":1,"source":"cockpit-tools","status":"available","catalog":{"stale":false,"error":null,"data":[{"id":"do-not-suggest","displayName":"Routed only"}]}}),
        );
        assert!(!controls(&c, &w).into_string().contains("do-not-suggest"));
        c.model = "existing-id".into();
        c.effort = "low".into();
        c.local = Local::loading(7);
        let reply = json!({"projectId":"p","revision":0,"localCodex":{"source":"codex-app-server","status":"available","observedAtMs":5,"models":[
            {"id":"alpha","displayName":"Alpha","reasoning":["medium","high"],"defaultReasoning":"medium"},
            {"id":"beta","displayName":"Beta","reasoning":[]}
        ]}});
        assert!(!c.accept_local(6, "p", 0, &reply));
        assert!(!c.can_send(&w));
        assert!(c.accept_local(7, "p", 0, &reply));
        assert!(!c.can_send(&w));
        assert_eq!(c.model, "existing-id");
        assert!(controls(&c, &w).into_string().contains("Not listed"));
        c.model = "alpha".into();
        assert!(c.command(&w, "chat.send", "query", "zero").is_none());
        c.effort = "high".into();
        let command = c.command(&w, "chat.send", "query", "one").unwrap();
        assert_eq!(command["model"], "alpha");
        assert_eq!(command["effort"], "high");
        assert!(command.get("routerInstanceId").is_none());
        c.model = "beta".into();
        assert!(c.command(&w, "chat.send", "query", "two").is_none());
        c.effort.clear();
        assert!(c.can_send(&w));
        w.revision += 1;
        assert!(!c.can_send(&w));
        assert!(c.invalidate_local());
        assert!(!controls(&c, &w).into_string().contains("value=\"alpha\""));
    }

    #[test]
    fn changing_provider_or_pinning_profile_rejects_late_local_lookup() {
        let mut c = active();
        c.local = Local::loading(2);
        let reply = json!({"projectId":"p","revision":0,"localCodex":{"source":"codex-app-server","status":"signed_out"}});
        c.route = Some("cockpit".into());
        assert!(!c.accept_local(2, "p", 0, &reply));
        c.route = None;
        c.profile = Some(("profile".into(), 3));
        assert!(!c.accept_local(2, "p", 0, &reply));
        c.profile = None;
        assert!(c.accept_local(2, "p", 0, &reply));
        assert!(!c.can_send(&workspace()));
        assert!(controls(&c, &workspace())
            .into_string()
            .contains("Sign in with your local Codex CLI"));
    }

    #[test]
    fn conflicting_destination_stays_blocked_across_provider_refresh() {
        let mut c = active();
        let w = workspace();
        c.selected = None;
        c.provider = "codex".into();
        c.confirm_provider = true;
        let snap = c.snapshot.take().unwrap();
        c.replace_snapshot(snap);
        assert!(c.command(&w, "chat.send", "private", "one").is_none());
        assert!(controls(&c, &w)
            .into_string()
            .contains("Choose the provider again"));
        c.confirm_provider = false;
        assert_eq!(
            c.command(&w, "chat.send", "private", "two").unwrap()["provider"],
            "codex"
        );
    }

    #[test]
    fn ordinary_tool_line_layout_option_keeps_the_body_and_diff_format() {
        for kind in ["Command", "Result", "Files", "Output"] {
            let markup = activity(&format!("{kind}\ncolumn\t<β> & tail\nnext")).into_string();
            assert_eq!(markup.matches("class=\"tool-line-layout\"").count(), 1);
            assert!(markup.contains("type=\"checkbox\""));
            assert!(markup.contains("No wrap</label>"));
            assert!(markup.contains("</label><code dir=\"ltr\" tabindex=\"0\""));
            assert!(markup.contains("column\t&lt;β&gt; &amp; tail\nnext</code>"));
            assert!(!markup.contains("checked"));
        }
        let diff = activity("Diff\n--- a/example\n+++ b/example\n@@ -1 +1 @@\n-old\n+new\n")
            .into_string();
        assert!(diff.contains("data-kind=\"diff\""));
        assert!(!diff.contains("tool-line-layout"));
        assert!(!activity("Generic text").into_string().contains("tool-line-layout"));
    }

    #[test]
    fn direct_draft_and_model_never_move_to_a_different_available_provider() {
        let mut c = active();
        let w = workspace();
        let initial = c.snapshot.take().unwrap();
        c.replace_snapshot(initial);
        c.local = Local::loading(2);
        let reply = json!({"projectId":"p","revision":0,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":1,
            "models":[{"id":"alpha","displayName":"Alpha","reasoning":["high"]}]
        }});
        assert!(c.accept_local(2, "p", 0, &reply));
        c.model = "alpha".into();
        c.effort = "high".into();
        assert!(c.can_send(&w));
        let mut unavailable = active().snapshot.take().unwrap();
        unavailable.providers[0].available = false;
        unavailable.providers.push(Provider {
            provider: "claude".into(),
            available: true,
            detail: "Ready".into(),
        });
        c.replace_snapshot(unavailable);
        assert!(!c.can_send(&w), "The draft cannot fall back to Claude");
        assert_eq!(c.provider, "codex");
        assert!(c.command(&w, "chat.send", "private", "one").is_none());
        let mut removed = active().snapshot.take().unwrap();
        removed.providers[0].provider = "claude".into();
        c.replace_snapshot(removed);
        assert!(c.command(&w, "chat.send", "private", "two").is_none());
        assert!(controls(&c, &w)
            .into_string()
            .contains("Codex · Unavailable"));
        c.replace_snapshot(active().snapshot.take().unwrap());
        assert!(
            !c.can_send(&w),
            "Restored provider still requires a fresh lookup or explicit manual choice"
        );
    }

    #[test]
    fn provider_selector_disables_unavailable_and_retains_saved_choice() {
        let mut c = active();
        let w = workspace();
        let initial = c.snapshot.take().unwrap();
        c.replace_snapshot(initial);
        c.snapshot.as_mut().unwrap().providers.push(Provider {
            provider: "claude".into(), available: false, detail: "Not configured".into(),
        });
        c.snapshot.as_mut().unwrap().providers.push(Provider {
            provider: "foreign".into(), available: true, detail: "Unknown".into(),
        });
        let markup = controls(&c, &w).into_string();
        let options = markup.split_once("id=\"chat-provider\"").unwrap().1.split_once("</select>").unwrap().0;
        assert!(options.contains("<option value=\"codex\" selected>Codex</option>"));
        assert!(options.contains("<option value=\"claude\" disabled>Claude · Unavailable</option>"));
        assert!(options.contains("<option value=\"foreign\" disabled>foreign · Unavailable</option>"));
        c.provider = "claude".into();
        c.model = "saved-model".into();
        c.effort = "high".into();
        c.drafts.insert(None, "Unsent Việt β".into());
        assert_eq!(c.displayed_provider(), "claude");
        assert!(!c.can_send(&w));
        assert!(c.command(&w, "chat.send", "Unsent Việt β", "blocked").is_none());
        let markup = controls(&c, &w).into_string();
        let options = markup.split_once("id=\"chat-provider\"").unwrap().1.split_once("</select>").unwrap().0;
        assert!(options.contains("<option value=\"claude\" selected disabled>Claude · Unavailable</option>"));
        let mut removed = active().snapshot.take().unwrap();
        c.replace_snapshot(removed);
        let markup = controls(&c, &w).into_string();
        let options = markup.split_once("id=\"chat-provider\"").unwrap().1.split_once("</select>").unwrap().0;
        assert!(options.contains("<option disabled selected value=\"claude\">Claude · Unavailable</option>"));
        assert!(!c.can_send(&w));
        removed = active().snapshot.take().unwrap();
        removed.providers.push(Provider {
            provider: "claude".into(), available: true, detail: "Configured".into(),
        });
        c.replace_snapshot(removed);
        let markup = controls(&c, &w).into_string();
        let options = markup.split_once("id=\"chat-provider\"").unwrap().1.split_once("</select>").unwrap().0;
        assert!(options.contains("<option value=\"claude\" selected>Claude</option>"));
        assert_eq!((c.provider.as_str(), c.model.as_str(), c.effort.as_str()), ("claude", "saved-model", "high"));
        assert_eq!(c.drafts[&None], "Unsent Việt β");
    }

    #[test]
    fn rejected_direct_provider_choice_preserves_catalog_access_and_draft() {
        let mut c = active();
        let w = workspace();
        let mut initial = c.snapshot.take().unwrap();
        initial.local = true;
        initial.workspace_write_available = true;
        initial.providers.push(Provider {
            provider: "claude".into(), available: false, detail: "Not configured".into(),
        });
        initial.providers.push(Provider {
            provider: "foreign".into(), available: true, detail: "Unknown".into(),
        });
        c.replace_snapshot(initial);
        c.local = Local::loading(7);
        let reply = json!({"projectId":"p","revision":0,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":1,
            "models":[{"id":"alpha","displayName":"Alpha","reasoning":["high"]}]
        }});
        assert!(c.accept_local(7, "p", 0, &reply));
        c.model = "alpha".into();
        c.effort = "high".into();
        c.choose_mode("workspace-write");
        c.drafts.insert(None, "Unsent Việt β 🧪".into());
        c.draft_positions.insert(None, (2, 9, "backward".into()));
        let draft = c.drafts.clone();
        let caret = c.draft_positions.clone();
        let unchanged = |c: &Chat| {
            assert_eq!((c.displayed_provider(), c.model.as_str(), c.effort.as_str()), ("codex", "alpha", "high"));
            assert!(c.choice == Choice::Edit && c.profile.is_none() && c.route.is_none() && !c.confirm_provider);
            assert_eq!(c.drafts, draft);
            assert_eq!(c.draft_positions, caret);
            let markup = controls(c, &w).into_string();
            assert!(markup.contains("aria-label=\"Local Codex model\""));
            assert!(markup.contains("<option value=\"alpha\" selected>Alpha · alpha</option>"));
            assert!(markup.contains("<option value=\"high\" selected>high</option>"));
        };
        unchanged(&c);
        for proposed in ["claude", "foreign", "", "CODEX", "codex", "cockpit"] {
            assert!(!c.choose_direct_provider(&w, proposed));
            unchanged(&c);
        }
        // Malformed duplicate rows cannot be interpreted as a positive
        // native choice even when both say they are available.
        c.snapshot.as_mut().unwrap().providers[1].available = true;
        c.snapshot.as_mut().unwrap().providers.push(Provider {
            provider: "claude".into(), available: true, detail: "Duplicate".into(),
        });
        assert!(!c.choose_direct_provider(&w, "claude"));
        unchanged(&c);
        assert!(c.snapshot.as_mut().unwrap().providers.pop().is_some());
        let foreign = Workspace { project_id: "other".into(), ..Default::default() };
        assert!(!c.choose_direct_provider(&foreign, "claude"));
        unchanged(&c);
        let epochs = DirectChoiceEpochs { pairing: 1, navigation: 2, workspace_sequence: 3, chat_sequence: 4, choice_sequence: 5 };
        let stamp = c.direct_choice_stamp(&w, "claude", epochs).unwrap();
        assert!(c.direct_choice_stamp(&w, "claude", epochs).as_ref() == Some(&stamp));
        for newer in [
            DirectChoiceEpochs { pairing: 9, ..epochs },
            DirectChoiceEpochs { navigation: 9, ..epochs },
            DirectChoiceEpochs { workspace_sequence: 9, ..epochs },
            DirectChoiceEpochs { chat_sequence: 9, ..epochs },
            DirectChoiceEpochs { choice_sequence: 9, ..epochs },
        ] {
            assert!(c.direct_choice_stamp(&w, "claude", newer).as_ref() != Some(&stamp));
        }
        assert!(c.direct_choice_stamp(&foreign, "claude", epochs).is_none());
        let newer_workspace = Workspace { project_id: "p".into(), revision: 1, ..Default::default() };
        assert!(c.direct_choice_stamp(&newer_workspace, "claude", epochs).as_ref() != Some(&stamp));
        c.model = "newer-model".into();
        assert!(c.direct_choice_stamp(&w, "claude", epochs).as_ref() != Some(&stamp));
        c.model = "alpha".into();
        c.choice = Choice::Read;
        assert!(c.direct_choice_stamp(&w, "claude", epochs).as_ref() != Some(&stamp));
        c.choice = Choice::Edit;
        c.profile = Some(("newer-pin".into(), 7));
        assert!(c.direct_choice_stamp(&w, "claude", epochs).as_ref() != Some(&stamp));
        c.profile = None;
        unchanged(&c);
        // A true accepted refresh may invalidate the old local model
        // observation, but a change from the old available option must
        // not additionally clear settings, access or draft.
        let mut refreshed = active().snapshot.take().unwrap();
        refreshed.local = true;
        refreshed.workspace_write_available = true;
        refreshed.providers.push(Provider {
            provider: "claude".into(), available: false, detail: "Not configured".into(),
        });
        refreshed.providers.push(Provider {
            provider: "foreign".into(), available: true, detail: "Unknown".into(),
        });
        c.replace_snapshot(refreshed);
        let after_refresh = controls(&c, &w).into_string();
        assert!(!c.can_send(&w));
        assert!(c.direct_choice_stamp(&w, "claude", epochs).is_none());
        assert!(!c.choose_direct_provider(&w, "claude"));
        assert_eq!(controls(&c, &w).into_string(), after_refresh);
        assert_eq!((c.displayed_provider(), c.model.as_str(), c.effort.as_str()), ("codex", "alpha", "high"));
        assert_eq!(c.drafts, draft);
        assert_eq!(c.draft_positions, caret);
        c.local = Local::loading(8);
        assert!(c.accept_local(8, "p", 0, &reply));
        c.profile = Some(("pin".into(), 3));
        assert!(!c.choose_direct_provider(&w, "claude"));
        assert_eq!(c.profile.as_ref(), Some(&("pin".into(), 3)));
        c.profile = None;
        unchanged(&c);
        c.snapshot.as_mut().unwrap().providers[1].available = true;
        c.pending = true;
        assert!(!c.choose_direct_provider(&w, "claude"));
        c.pending = false;
        unchanged(&c);
        c.selected = Some("t%3Aβ".into());
        assert!(!c.choose_direct_provider(&w, "claude"));
        c.selected = None;
        unchanged(&c);
        // A genuine different available choice keeps the old reset and
        // never changes the draft text/caret or sends a request itself.
        assert!(c.choose_direct_provider(&w, "claude"));
        assert_eq!((c.displayed_provider(), c.model.as_str(), c.effort.as_str()), ("claude", "", ""));
        assert!(c.choice == Choice::Read && c.profile.is_none() && c.route.is_none() && !c.confirm_provider);
        assert_eq!(c.drafts, draft);
        assert_eq!(c.draft_positions, caret);
        assert!(!controls(&c, &w).into_string().contains("Local Codex model"));
        c.confirm_provider = true;
        assert_eq!(c.displayed_provider(), "");
        assert!(c.choose_direct_provider(&w, "claude"));
        assert!(!c.confirm_provider);
        c.route = Some("pool".into());
        c.provider = "codex".into();
        c.model = "routed-model".into();
        c.effort = "medium".into();
        assert!(!c.choose_direct_provider(&w, "foreign"));
        assert_eq!((c.displayed_provider(), c.model.as_str(), c.effort.as_str()), ("cockpit", "routed-model", "medium"));
        assert_eq!(c.route.as_deref(), Some("pool"));
        assert!(c.choose_direct_provider(&w, "codex"));
        assert_eq!(c.displayed_provider(), "codex");
        assert!(c.route.is_none() && c.model.is_empty() && c.effort.is_empty());
        assert_eq!(c.drafts, draft);
        assert_eq!(c.draft_positions, caret);
    }
}
