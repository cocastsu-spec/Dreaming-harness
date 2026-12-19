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

#[derive(Default)]
pub struct Chat {
    pub(crate) local: Local,
    pub(crate) choice: Choice,
    pub(crate) profile: Option<(String, u64)>,
    pub open: bool,
    pub(crate) archive_open: bool,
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

impl Chat {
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

    fn destination_ready(&self, w: &Workspace) -> bool {
        (self.selected.is_some() || !self.confirm_provider)
            && self.access_valid(w)
            && self.valid_model(w)
            && !self.pending
            && self.provider().is_some_and(|p| p.available)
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
        let project = &w.project_id;
        let t = self.thread();
        if action == "chat.send" {
            if !self.can_send(w) || !route_valid(self, w) || prompt.trim().is_empty() {
                return None;
            }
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
            body["requestId"] = if old == body {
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
            self.retry = Some(body.clone());
            return Some(body);
        }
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

fn rail_row(chat: &Chat, index: usize, t: &Thread) -> Html {
    html! {
        button.row id=(format!("chat-row-{index}")) data-action="chat.open" data-id=(t.id)
            data-pinned[t.pinned && !t.archived] data-archived[t.archived] aria-current=(chat.open && chat.selected.as_deref()==Some(&t.id))
            aria-label=[t.archived.then(|| format!("Archived chat: {}", t.title))]
            aria-description=(format!("{} · {}{}",name(&t.provider),t.status,if t.archived {" · Archived"} else if t.pinned {" · Pinned"} else {""}))
            title=(t.title) {
            span dir="auto" { (t.title) }
            i data-state=(t.status) aria-hidden="true" {}
        }
    }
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
            @for (i, t) in current.filter(|(_,t)|!t.pinned) { (rail_row(chat,i,t)) }
        }
        @if chat.snapshot.is_some() && chat.error.is_none() && ordinary.clone().next().is_none() {
            p.meta { "No chats yet" }
        }
        @if chat.snapshot.as_ref().is_some_and(|s| s.thread_archive_v1) && ordinary.clone().next().is_some() {
            button.chat-archive-toggle #chat-archive-toggle type="button" data-action="chat.archive-list"
                aria-controls="chat-archived-list" aria-expanded=(chat.archive_open) {
                (icon("M3 4h18v5H3z M5 9v11h14V9 M9 13h6")) "Archived chats"
            }
            div #chat-archived-list role="group" aria-labelledby="chat-archive-toggle" hidden[!chat.archive_open] {
                @for (i, t) in ordinary.clone().filter(|(_, t)| t.archived) { (rail_row(chat,i,t)) }
                @if !ordinary.clone().any(|(_, t)| t.archived) { small.meta { "No archived chats" } }
            }
        }
    }
}

/// Render escaped observations, not inferred outcomes. A provider-reported
/// diff is neither a filesystem check nor a promise that a patch applied.
fn activity(raw: &str) -> Html {
    let (kind, label, body) = match raw.split_once('\n') {
        Some(("Command", body)) => ("command", "Command", body),
        Some(("Result", body)) => ("result", "Result", body),
        Some(("Files", body)) => ("files", "File activity", body),
        Some(("Output", body)) => ("output", "Output", body),
        Some(("Diff", body)) => return diff::render(body),
        Some(("Policy", body)) => ("policy", "Policy", body),
        _ => ("tool", "Tool activity", raw),
    };
    let preview = approval::summary(raw);
    let (label, excerpt) = preview
        .as_ref()
        .map_or((label, body), |(label, cmd)| (*label, cmd.as_str()));
    let excerpt = excerpt
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(96)
        .collect::<String>();
    html! {
        details.tool data-kind=(kind) {
            summary { strong { (label) } " " bdi { (excerpt) } }
            code dir="ltr" tabindex="0" aria-label=(label) {
                (body)
            }
        }
    }
}

pub fn history(chat: &Chat) -> Html {
    history_from(chat, 0)
}

/// Every message is exactly one root element so a stream can replace only
/// its changed suffix, retaining focus, open disclosures and code scroll.
pub(crate) fn history_from(chat: &Chat, skip: usize) -> Html {
    html! {
        @if let Some(t)=chat.thread() {
            @for m in t.messages.iter().skip(skip) {
                @match m.role.as_str() {
                    "user" => { p.objective dir="auto" { (m.text) } }
                    "assistant" => { div.answer { strong { (name(&t.provider)) } p dir="auto" { (m.text) } } }
                    "context" => { small.context-note role="note" dir="auto" { (m.text) } }
                    "peer" => { (relay::peer_message(chat,&m.text)) }
                    "tool" => { (activity(&m.text)) }
                    "system" => { (approval::decision(&m.text)) }
                    _ => { p.warning dir="auto" { (m.text) } }
                }
            }
        } @else if chat.selected.is_some() {
            p.warning { "This conversation is unavailable. Refresh chat history or start a new chat." }
        }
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
        } @else if chat.selected.is_none() || thread.is_some_and(|t|t.status=="completed") {
            @let owner_epoch = chat.snapshot.as_ref()
                .filter(|s| s.local && s.project_id == w.project_id && chat.selected.is_none()
                    && chat.choice == Choice::Read && chat.profile.is_none() && chat.route.is_none()
                    && !chat.pending && !chat.confirm_provider && provider.is_some_and(|p| p.available))
                .and_then(|s| s.fork_draft_epoch_v1.as_deref());
            form.composer.chat-composer data-action="chat.send" data-owner-direct-epoch=[owner_epoch] {
                textarea #message rows="3" required maxlength="65536" aria-label="Chat message"
                    placeholder="Ask a question or describe a change…" { "\n" (chat.drafts.get(&chat.selected).map_or("",String::as_str)) }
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
                                option value=(p.provider) selected[!chat.confirm_provider && chat.route.is_none() && provider==Some(p)] {
                                    (name(&p.provider)) @if !p.available { " · Unavailable" }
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
            (reuse::terminal(chat))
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
}
