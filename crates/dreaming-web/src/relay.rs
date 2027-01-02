//! Private conversations are keyed by source and generation, never by title.
use super::*;
use maud::{Html, html};

pub(crate) fn source(s: &Session) -> Option<&str> {
    if s.desktop {
        return None;
    }
    if s.chat.open {
        return s
            .chat
            .thread()
            .filter(|t| !t.archived)
            .map(|t| t.id.as_str());
    }
    let mission = s.mission()?;
    mission.execution.as_ref()?;
    mission.supervisor.as_ref()?.get("threadId")?.as_str()
}
pub(crate) fn attachment(s: &Session) -> Option<&Value> {
    let id = source(s)?;
    s.chat.snapshot.as_ref()?.supervisors.iter().find(|a| {
        a["threadId"] == id && a["missionId"].as_str() == s.mission().map(|m| m.id.as_str())
    })
}
pub(crate) fn private(s: &Session) -> Option<&chat::Thread> {
    let a = attachment(s)?;
    let source = source(s);
    s.chat
        .threads()
        .iter()
        .find(|t| t.supervisor_for.as_deref() == source && a["supervisorThreadId"] == t.id)
}
pub(crate) fn actors(m: &MissionRow) -> Vec<&str> {
    let mut roles = vec![m.lead.as_str()];
    for actor in m.tasks.iter().filter_map(|t| t.owner.as_deref()) {
        if !roles.contains(&actor) {
            roles.push(actor);
        }
    }
    roles
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn actor_name<'a>(s: &'a Session, id: &'a str) -> &'a str {
    s.chat
        .threads()
        .iter()
        .find(|t| t.id == id)
        .map_or(id, |t| &t.title)
}
// Only a host-marked peer message can be interpreted as a relay envelope.
pub(crate) fn peer_message(chat: &chat::Chat, raw: &str) -> Html {
    let envelope = serde_json::from_str::<Value>(raw).unwrap_or_default();
    let sender = text(&envelope["sender"]);
    let title = chat
        .threads()
        .iter()
        .find(|t| t.id == sender)
        .map_or(sender, |t| t.title.as_str());
    peer_body(&envelope, raw, title)
}

fn peer_body(envelope: &Value, raw: &str, sender: &str) -> Html {
    let (kind, body) = if let Some(question) = envelope["payload"]["question"].as_str() {
        ("Question", question)
    } else if let Some(reply) = envelope["payload"]["reply"].as_str() {
        ("Reply", reply)
    } else {
        ("Message", raw)
    };
    html! {
        div.answer.peer-message {
            strong { (kind) @if !sender.is_empty() { " from " (sender) } }
            p dir="auto" { (body) }
            @if envelope["messageId"].is_string(){
                details.identities { summary { "Message details" }
                    p { "Message " code { (text(&envelope["messageId"])) } }
                    p { "Conversation " code { (text(&envelope["conversation"])) } }
                    @if let Some(id)=envelope["replyTo"].as_str(){ p { "In reply to " code { (id) } } }
                }
            }
        }
    }
}
// This is the existing owner chat readback, not a recipient mailbox. An
// empty slice may also mean the host did not report receipts.
fn receipt_snapshot(s: &Session) -> Option<&[Value]> {
    if !s.paired || s.desktop || s.notice.is_some() || s.chat.error.is_some() {
        return None;
    }
    let project = &s.data.as_ref()?.project_id;
    let snapshot = s.chat.snapshot.as_ref()?;
    (snapshot.project_id == *project).then_some(snapshot.inbox.as_slice())
}

fn receipt(s: &Session, m: &Value) -> Html {
    let stage = text(&m["stage"]);
    let label = match stage {
        "persisted" => Some("Persisted · delivery not confirmed"),
        "sending" => Some("Delivery in progress"),
        "unknown" => Some("Delivery unknown"),
        "delivered" => Some("Delivered"),
        "consumed" => Some("Consumed"),
        "replied" => Some("Reply recorded"),
        "cancelled" => Some("Cancelled"),
        _ => None,
    };
    html! {
        article {
            div.title { strong { (actor_name(s,text(&m["senderThreadId"]))) " → " (actor_name(s,text(&m["recipientThreadId"]))) }
                small { (label.unwrap_or("Receipt status unavailable")) } }
            p dir="auto" { (text(&m["text"])) }
            details { summary { "Delivery receipt" }
                @if label.is_some() { p { "Stage reported by host · " code { (stage) } } }
                @if stage == "replied" { p { "The reply’s own receipt tracks its delivery." } }
                @for key in ["messageId","correlationId","replyTo"] {
                    @if let Some(value)=m[key].as_str(){p { (key) " " code { (value) } } }
                }
                @for key in ["createdAtMs","persistedAtMs","deliveredAtMs","consumedAtMs"] {
                    @if let Some(value)=m[key].as_u64(){p { (key) " · " (value) " UTC (ms)" } }
                }
            }
        }
    }
}

pub(crate) const INBOX_UNAVAILABLE: &str =
    "Inbox receipts are unavailable. Use Refresh activity to try again.";

pub(crate) fn inbox_body(s: &Session, thread: &chat::Thread) -> Html {
    let snapshot = receipt_snapshot(s)
        .filter(|_| s.chat.open && !thread.id.is_empty() && thread.cockpit_pin.is_none());
    html! {
        @if let Some(snapshot) = snapshot {
            p.meta { "Incoming receipts for this chat from the last confirmed chat snapshot. Opening this view does not acknowledge or consume messages." }
            @let mut incoming = snapshot.iter().filter(|m| m["recipientThreadId"]==thread.id).peekable();
            @if incoming.peek().is_none() {
                p.meta { "No incoming receipts available in this snapshot." }
            }
            @for message in incoming { (receipt(s,message)) }
        } @else {
            p.meta { (INBOX_UNAVAILABLE) }
        }
    }
}

fn inbox(s: &Session, thread: &chat::Thread) -> Html {
    html! {
        details #relay-inbox {
            summary #relay-inbox-toggle { "Inbox receipts (read-only)" }
            div #relay-inbox-body { (inbox_body(s,thread)) }
        }
    }
}

pub(crate) fn exchange_receipts(s: &Session, sender: &chat::Thread, supervisor: bool) -> Html {
    html! {
        @for m in receipt_snapshot(s).into_iter().flatten().filter(|m|
            if supervisor {
                m["senderThreadId"] == sender.id || m["recipientThreadId"] == sender.id
            } else {
                m["senderThreadId"] == sender.id && m["recipientThreadId"] != sender.id
            }
        ) {
            (receipt(s,m))
        }
    }
}

const RECIPIENT_PLACEHOLDER: &str = "Select a recipient";
const EXTERNAL_RECIPIENT: &str = "Connected external harness";

// Collapse whitespace and ignore only zero-width space and word joiner for
// comparison. Keep visible titles exactly as received (including shaping marks).
// Only the native peer chooser uses these display keys, not thread identity.
fn caption_key(title: &str) -> String {
    let mut key = String::with_capacity(title.len());
    let mut pending_space = false;
    for c in title.chars() {
        match c {
            '\u{200b}' | '\u{2060}' => {}
            c if c.is_whitespace() => pending_space = !key.is_empty(),
            c => {
                if pending_space {
                    key.push(' ');
                    pending_space = false;
                }
                key.push(c);
            }
        }
    }
    key
}

fn peer_recipient_options<'a>(
    peers: impl Iterator<Item = &'a chat::Thread>,
    external_available: bool,
) -> Vec<(&'a str, String)> {
    use std::collections::{HashMap, HashSet};

    let rows: Vec<_> = peers
        .map(|t| {
            let key = caption_key(&t.title);
            if key.is_empty() {
                let title = "Untitled conversation";
                (t, title, caption_key(title))
            } else {
                (t, t.title.as_str(), key)
            }
        })
        .collect();

    let mut counts = HashMap::new();
    counts.insert(caption_key(RECIPIENT_PLACEHOLDER), 1usize);
    if external_available {
        counts.insert(caption_key(EXTERNAL_RECIPIENT), 1);
    }
    for (_, _, key) in &rows {
        *counts.entry(key.clone()).or_default() += 1;
    }

    // Reserve every incoming caption before allocating any suffix, including
    // titles that already look like our generated captions.
    let mut occupied: HashSet<_> = counts.keys().cloned().collect();
    let mut ordinals = HashMap::new();
    let mut options = Vec::new();
    for (thread, title, key) in rows {
        let label = if counts[&key] == 1 {
            title.to_owned()
        } else {
            let provider = if thread.provider.trim().is_empty() {
                "Provider unknown"
            } else {
                thread.provider.as_str()
            };
            let ordinal = ordinals.entry(key).or_insert(1usize);
            loop {
                let label = format!("{title} · {provider} · {}", *ordinal);
                *ordinal += 1;
                if occupied.insert(caption_key(&label)) {
                    break label;
                }
            }
        };
        options.push((thread.id.as_str(), label));
    }
    if external_available {
        options.push(("external", EXTERNAL_RECIPIENT.to_owned()));
    }
    options
}

fn exchange(s: &Session, sender: &chat::Thread, supervisor: bool) -> Html {
    let a = attachment(s);
    let d = s.chat.snapshot.as_ref();
    let mut recipients: Vec<(&str, String)> = Vec::new();
    if supervisor {
        if let Some(a) = a.filter(|a| a["enabled"] == true && a["allowSend"] == true) {
            if let Some(m) = s.mission() {
                if m.execution.is_some()
                    && !matches!(m.status.as_str(), "stopped" | "stopping" | "completed")
                {
                    for actor in actors(m) {
                        if a["actors"]
                            .as_array()
                            .is_some_and(|v| v.iter().any(|id| id == actor))
                        {
                            recipients.push((actor, actor.to_owned()));
                        }
                    }
                }
            } else if let Some(t) = s
                .chat
                .thread()
                .filter(|t| t.cockpit_pin.is_none() && (t.active() || t.status == "completed"))
            {
                recipients.push((t.id.as_str(), t.title.clone()));
            }
        }
    } else if sender.cockpit_pin.is_none() && sender.mode == "read-only" {
        let peers = s.chat.threads().iter().filter(|t| {
            t.id != sender.id
                && !t.archived
                && t.supervisor_for.is_none()
                && t.cockpit_pin.is_none()
                && t.mode == "read-only"
                && !t.stopping
                && (t.active() || t.status == "completed")
        });
        recipients = peer_recipient_options(peers, d.is_some_and(|d| d.external_available));
    }
    let key = if supervisor { "advice" } else { "peer" };
    html! {
        @if !recipients.is_empty() && (supervisor || sender.status=="completed") {
            form data-action=(format!("relay.{key}")) {
                label { "Recipient"
                    select id=(format!("{key}-recipient")) required {
                        option value="" selected disabled { (RECIPIENT_PLACEHOLDER) }
                        @for (id,label) in recipients {option value=(id) { (label) }}
                    }
                }
                label { "Ask " (sender.title) " to compose a question"
                    textarea id=(format!("{key}-request")) required rows="2" maxlength="32768" placeholder="What should they ask?" {}
                }
                @if s.mission().is_some() { small { "Delivered at the selected role’s next authorized turn. A reply is optional." } }
                @else { small { "Shares one question and returns the reply. This can start up to three provider turns." } }
                button disabled[sender.active() || sender.stopping] { "Send one exchange" }
            }
        } @else if !supervisor {
            p.meta { @if sender.cockpit_pin.is_some() { "Peer exchanges require a direct CLI chat." }
                @else if sender.mode != "read-only" { "Peer exchanges require a read-only direct CLI chat." }
                @else { "Complete this chat and connect a second native session to exchange messages." } }
        }
        div id=(if supervisor { "relay-supervisor-receipts" } else { "relay-outgoing-receipts" }) {
            (exchange_receipts(s,sender,supervisor))
        }
    }
}


pub(crate) const ROLE_DIRECT_ACTION: &str = "relay.role-direct";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub(crate) struct RoleBinding {
    project: String,
    mission: String,
    mission_generation: u64,
    source: String,
    attachment_generation: u64,
    sender: String,
    turn: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct RoleChoice {
    key: String,
    actor: String,
    task: Option<String>,
    escalation: bool,
    caption: String,
}

pub(crate) struct RoleModel {
    pub(crate) binding: RoleBinding,
    workspace_revision: u64,
    mission_revision: u64,
    choices: Vec<RoleChoice>,
}

fn role_id(id: &str) -> bool {
    !id.trim().is_empty() && !id.chars().any(char::is_control)
}

// A visible role is a candidate for an explicit operator question, not a grant
// or a guarantee of a provider/session. The host alone verifies the native
// session, active reservation, current Mission and delivery on its own lock.
pub(crate) fn role_model(s: &Session) -> Option<RoleModel> {
    if !s.ready || !s.paired || s.desktop || !s.inspect || s.panel != Panel::Supervisor
        || s.chat.open || s.drafting || s.menu || s.nav
        || s.notice.is_some() || s.start_stale || s.pending_revision.is_some()
        || s.chat.error.is_some()
    {
        return None;
    }
    let w = s.data.as_ref()?;
    let m = s.mission()?;
    let snapshot = s.chat.snapshot.as_ref()?;
    if !role_id(&w.project_id) || snapshot.project_id != w.project_id
        || !role_id(&m.id) || m.generation == 0
        || w.missions.iter().filter(|row| row.id == m.id).count() != 1
        || !matches!(m.status.as_str(), "planning" | "running" | "integrating")
        || !m.execution.as_ref().is_some_and(|e| e.error.is_none() && matches!(
            e.phase.as_str(), "lead.plan" | "lead.decide" | "engineer.start" | "engineer.revise"
                | "review.start" | "integration.stage" | "integration.review"
                | "integration.revise" | "awaiting_approval" | "approved"
        ))
    {
        return None;
    }
    let panel = m.supervisor.as_ref()?;
    let source = panel["threadId"].as_str()?;
    if !role_id(source) || panel["missionId"].as_str() != Some(m.id.as_str())
        || panel["localOnly"] != true
        || w.supervisor.as_ref().is_some_and(|p| p["threadId"] == source)
        || w.missions.iter().any(|other| other.id != m.id
            && other.supervisor.as_ref().is_some_and(|p| p["threadId"] == source))
    {
        return None;
    }
    let mut attachments = snapshot.supervisors.iter().filter(|a| a["threadId"] == source);
    let attachment = attachments.next()?;
    let generation = attachment["generation"].as_u64()?;
    let sender = attachment["supervisorThreadId"].as_str()?;
    if attachments.next().is_some() || generation == 0 || !role_id(sender) || sender == source
        || attachment["projectId"] != w.project_id || attachment["missionId"] != m.id
        || attachment["enabled"] != true || attachment["allowSend"] != true
        || snapshot.supervisors.iter().filter(|a| a["missionId"] == m.id).count() != 1
        || snapshot.supervisors.iter().filter(|a| a["supervisorThreadId"] == sender).count() != 1
        || snapshot.supervisors.iter().any(|a| a["threadId"] == sender || a["supervisorThreadId"] == source)
    {
        return None;
    }
    let grants = attachment["actors"].as_array()?;
    let mut actor_set = std::collections::BTreeSet::new();
    if grants.len() > 64 || !grants.iter().all(|actor| {
        actor.as_str().is_some_and(|id| role_id(id) && actor_set.insert(id))
    }) {
        return None;
    }
    let mut threads = snapshot.threads.iter().filter(|t| t.id == sender);
    let thread = threads.next()?;
    if threads.next().is_some() || thread.supervisor_for.as_deref() != Some(source)
        || thread.mode != "read-only" || thread.cockpit_pin.is_some()
        || thread.provider.is_empty() || attachment["provider"] != thread.provider
        || thread.status != "completed" || thread.stopping || thread.archived
        || thread.approval.is_some() || !role_id(&thread.turn_id)
    {
        return None;
    }
    let admitted = |actor: &str| role_id(actor) && actor != sender && actor_set.contains(actor);
    let mut choices = Vec::new();
    if admitted(&m.lead) {
        for (key, escalation, caption) in [
            ("lead-help", false, "Help · Lead"),
            ("lead-escalation", true, "Escalation · Lead"),
        ] {
            choices.push(RoleChoice {
                key: key.into(), actor: m.lead.clone(), task: None,
                escalation, caption: caption.into(),
            });
        }
    }
    // Count in one pass rather than repeatedly scan the Mission per option.
    let mut task_counts = std::collections::BTreeMap::<&str, usize>::new();
    let mut active_owners = std::collections::BTreeMap::<&str, usize>::new();
    for task in &m.tasks {
        *task_counts.entry(&task.id).or_default() += 1;
        if let Some(actor) = task.owner.as_deref().filter(|_| task.status != "accepted") {
            *active_owners.entry(actor).or_default() += 1;
        }
    }
    for t in &m.tasks {
        let Some(actor) = t.owner.as_deref() else { continue };
        // Match the host's unique live worker/task selector. A role alias is
        // not used, and an accepted sibling does not make the actor ambiguous.
        if actor == m.lead || !admitted(actor) || !role_id(&t.id)
            || task_counts.get(t.id.as_str()) != Some(&1)
            || !matches!(t.status.as_str(), "running" | "waiting" | "handback" | "reviewing"
                | "review_paused" | "revision_required")
            || active_owners.get(actor) != Some(&1)
        {
            continue;
        }
        let title = if t.title.trim().is_empty() { "Untitled task" } else { &t.title };
        choices.push(RoleChoice {
            key: format!("peer-help:{}", t.id), actor: actor.into(), task: Some(t.id.clone()),
            escalation: false, caption: format!("Help · Peer · {title} · {}", t.id),
        });
    }
    if choices.is_empty() { return None; }
    Some(RoleModel {
        binding: RoleBinding {
            project: w.project_id.clone(), mission: m.id.clone(), mission_generation: m.generation,
            source: source.into(), attachment_generation: generation,
            sender: sender.into(), turn: thread.turn_id.clone(),
        },
        workspace_revision: w.revision, mission_revision: m.revision, choices,
    })
}

impl RoleModel {
    // Presentation witness only; no revision or display metadata is added to
    // the existing host request. A changed recipient set retires old controls.
    pub(crate) fn witness(&self) -> String {
        json!([self.binding, self.workspace_revision, self.mission_revision, self.choices]).to_string()
    }

    // One local veto used by the real trusted click and the final command
    // assembly. The mount is never an authority for the request identity.
    pub(crate) fn can_activate(&self, witness: Option<&str>, trusted: bool,
        visible: bool, pending: bool) -> bool
    {
        trusted && visible && !pending && witness == Some(self.witness().as_str())
    }

    pub(crate) fn body(&self, key: &str, prompt: &str, id: &str) -> Option<Value> {
        let choice = self.choices.iter().find(|c| c.key == key)?;
        let prefix = if choice.escalation { "[operator escalation] " } else { "[operator help] " };
        if prompt.trim().is_empty() || prompt.contains('\0') || prompt.len() > 4096 - prefix.len()
            || !role_id(id) || id.len() > 128
        {
            return None;
        }
        let target = match &choice.task {
            Some(task) if !choice.escalation => json!({"role":"peer","taskId":task}),
            Some(_) => return None,
            None => json!({"role":"lead"}),
        };
        let b = &self.binding;
        Some(json!({
            "projectId": b.project, "requestId": id, "threadId": b.source,
            "generation": b.attachment_generation, "missionGeneration": b.mission_generation,
            "senderTurnId": b.turn, "recipientThreadId": choice.actor, "target": target,
            "purpose": if choice.escalation { "escalate" } else { "help" }, "prompt": prompt
        }))
    }
}

pub(crate) fn role_controls(model: &RoleModel) -> Html {
    html! {
        div #relay-role-controls data-role-witness=(model.witness()) {
            h3 { "Direct role question" }
            p.meta { "Queue your own words for the next authorized role turn. No new turn is started. A reply is optional." }
            label { "Purpose and role"
                select #relay-role-choice disabled {
                    option value="" selected disabled { "Choose a role and purpose" }
                    @for choice in &model.choices { option value=(choice.key) { (choice.caption) } }
                }
            }
            label { "Your question"
                textarea #relay-role-prompt dir="auto" rows="3" maxlength="4080" disabled {}
            }
            small { "Use a short, non-sensitive question (up to 4,080 UTF-8 bytes; 4,074 for escalation). The host rechecks access." }
            button.primary #relay-role-submit type="button" data-action=(ROLE_DIRECT_ACTION) disabled { "Queue direct role question" }
            p #relay-role-status role="status" aria-live="polite" {}
        }
    }
}

fn role_panel() -> Html {
    // A pure render never exposes stale role choices from a cached Session.
    // Only the connected renderer may populate this after both fresh reads.
    html! { section #relay-role-direct hidden inert {} }
}

// Renderer lifetime only. An access-loss boundary erases all displayable
// state and leaves only opaque non-display binding blockers. No new request
// may substitute an unconfirmed operation after a re-pair.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RoleEpoch {
    pairing: u32,
    serial: u64,
}

#[cfg(any(target_arch = "wasm32", test))]
impl RoleEpoch {
    pub(crate) fn dom_token(self) -> String { format!("{}:{}", self.pairing, self.serial) }
}

// This token, not the private prompt/body/actor IDs, crosses an asynchronous
// boundary. It is not an API credential or host request ID.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RoleAttempt {
    epoch: RoleEpoch,
    token: u64,
    attempt: u32,
}

#[cfg(any(target_arch = "wasm32", test))]
struct RoleTicket {
    token: u64,
    witness: String,
    key: String,
    body: Value,
    attempt: u32,
    before: Option<std::collections::BTreeSet<String>>,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
pub(crate) struct RoleBook {
    pairing: u32,
    serial: u64,
    denied: bool,
    poisoned: bool,
    workspace_read: bool,
    chat_read: bool,
    next_token: u64,
    // A per-renderer keyed, non-display hash is a conservative blocker only.
    // A collision can only disable an additional binding, never grant one.
    hash: std::collections::hash_map::RandomState,
    blocked: std::collections::BTreeSet<u64>,
    tickets: std::collections::BTreeMap<RoleBinding, RoleTicket>,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoleResult {
    Queued,
    Recorded,
    Rejected,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct RoleOutcome {
    pub(crate) witness: String,
    pub(crate) result: RoleResult,
    pub(crate) edit: Option<(String, String)>,
}

#[cfg(any(target_arch = "wasm32", test))]
fn role_receipt_matches(row: &Value, body: &Value, binding: &RoleBinding) -> bool {
    let prefix = if body["purpose"] == "escalate" { "[operator escalation] " } else { "[operator help] " };
    row["senderThreadId"] == binding.sender
        && row["recipientThreadId"] == body["recipientThreadId"]
        && body["prompt"].as_str().is_some_and(|prompt|
            row["text"].as_str().is_some_and(|text| text.strip_prefix(prefix) == Some(prompt)))
}

#[cfg(any(target_arch = "wasm32", test))]
fn role_receipt_ids(snapshot: &chat::Snapshot, body: &Value, binding: &RoleBinding)
    -> Option<std::collections::BTreeSet<String>>
{
    if snapshot.project_id != binding.project { return None; }
    let mut ids = std::collections::BTreeSet::new();
    for row in snapshot.inbox.iter().filter(|r| role_receipt_matches(r, body, binding)) {
        let id = row["messageId"].as_str().filter(|id| role_id(id))?;
        if ids.len() >= 256 || !ids.insert(id.to_owned()) { return None; }
    }
    Some(ids)
}

#[cfg(any(target_arch = "wasm32", test))]
fn role_new_queue(snapshot: &chat::Snapshot, body: &Value, binding: &RoleBinding,
    before: &std::collections::BTreeSet<String>) -> bool
{
    let Some(after) = role_receipt_ids(snapshot, body, binding) else { return false; };
    let mut new = after.difference(before);
    let Some(id) = new.next() else { return false; };
    if new.next().is_some() { return false; }
    let mut rows = snapshot.inbox.iter().filter(|r| r["messageId"].as_str() == Some(id.as_str()));
    let Some(row) = rows.next() else { return false; };
    rows.next().is_none() && role_receipt_matches(row, body, binding)
        && row["stage"] == "persisted" && row["correlationId"] == row["messageId"]
        && row["replyTo"].is_null()
        && row["createdAtMs"].as_u64().is_some_and(|at| row["persistedAtMs"].as_u64() == Some(at))
}

#[cfg(any(target_arch = "wasm32", test))]
impl RoleBook {
    pub(crate) fn stamp(&self, pairing: u32) -> Option<RoleEpoch> {
        (!self.poisoned && self.pairing == pairing).then_some(RoleEpoch { pairing, serial: self.serial })
    }

    fn current(&self, stamp: RoleEpoch) -> bool {
        !self.denied && self.stamp(stamp.pairing) == Some(stamp)
    }

    pub(crate) fn mark_workspace(&mut self, stamp: RoleEpoch) {
        if self.current(stamp) { self.workspace_read = true; }
    }

    pub(crate) fn mark_chat(&mut self, stamp: RoleEpoch) {
        if self.current(stamp) { self.chat_read = true; }
    }

    pub(crate) fn ready(&self, stamp: RoleEpoch) -> bool {
        self.current(stamp) && self.workspace_read && self.chat_read
    }

    // The existing activity Refresh can arm a missing current-chat read, but
    // never suggest that it will resolve a denied pairing or an uncertainty
    // blocker. No new fetch or change of admission follows this hint.
    pub(crate) fn needs_activity_refresh(&self, stamp: RoleEpoch, model: &RoleModel) -> bool {
        self.current(stamp) && self.workspace_read && !self.chat_read
            && !self.blocked(model) && !self.full()
    }

    fn digest(&self, binding: &RoleBinding) -> u64 {
        use std::hash::BuildHasher;
        self.hash.hash_one(binding)
    }

    pub(crate) fn blocked(&self, model: &RoleModel) -> bool {
        self.blocked.contains(&self.digest(&model.binding))
    }

    // Same-pairing denial remains latched even if legacy callbacks or a
    // subsequent workspace GET leave Session.paired true. A genuine unpaired
    // draw may advance the pairing, but still needs two fresh accepted reads.
    pub(crate) fn retire(&mut self, next_pairing: u32) {
        let blocked: Vec<_> = self.tickets.keys().map(|binding| self.digest(binding)).collect();
        self.blocked.extend(blocked);
        self.tickets.clear();
        self.workspace_read = false;
        self.chat_read = false;
        self.denied = self.pairing == next_pairing;
        self.pairing = next_pairing;
        if let Some(serial) = self.serial.checked_add(1) {
            self.serial = serial;
        } else {
            self.poisoned = true; // never wrap an epoch into an old callback
        }
    }

    pub(crate) fn retained(&self, stamp: RoleEpoch, model: &RoleModel) -> Option<(&str, &Value)> {
        if !self.ready(stamp) || self.blocked(model) { return None; }
        self.tickets.get(&model.binding).map(|t| (t.key.as_str(), &t.body))
    }

    pub(crate) fn full(&self) -> bool {
        self.tickets.len() + self.blocked.len() >= 64 || self.poisoned
    }

    fn ticket(&self, attempt: RoleAttempt) -> Option<(&RoleBinding, &RoleTicket)> {
        if !self.ready(attempt.epoch) { return None; }
        self.tickets.iter().find(|(_, t)| t.token == attempt.token && t.attempt == attempt.attempt)
    }

    pub(crate) fn live(&self, attempt: RoleAttempt) -> bool { self.ticket(attempt).is_some() }

    pub(crate) fn matches(&self, attempt: RoleAttempt, model: &RoleModel) -> bool {
        self.ticket(attempt).is_some_and(|(binding,t)| *binding == model.binding
            && t.witness == model.witness())
    }

    // Access-checked immediately before dispatch; the queued future carries
    // only an opaque token. There is no persisted body or auto resend.
    pub(crate) fn request_body(&self, attempt: RoleAttempt, model: &RoleModel) -> Option<String> {
        self.matches(attempt, model).then(|| self.ticket(attempt).map(|(_,t)| t.body.to_string())).flatten()
    }

    pub(crate) fn reply_scope(&self, attempt: RoleAttempt) -> Option<(String, String)> {
        let (binding, _) = self.ticket(attempt)?;
        Some((binding.project.clone(), binding.source.clone()))
    }

    pub(crate) fn begin(&mut self, stamp: RoleEpoch, model: &RoleModel, key: &str, prompt: &str,
        fresh_id: &str, snapshot: &chat::Snapshot) -> Option<RoleAttempt>
    {
        if !self.ready(stamp) || self.blocked(model) { return None; }
        let binding = &model.binding;
        if !self.tickets.contains_key(binding) {
            if self.full() { return None; }
            let body = model.body(key, prompt, fresh_id)?;
            let before = role_receipt_ids(snapshot, &body, binding);
            // Never recycle a token; if exhausted fail closed for new tickets.
            self.next_token = self.next_token.checked_add(1)?;
            self.tickets.insert(binding.clone(), RoleTicket {
                token: self.next_token, witness: model.witness(), key: key.into(), body, before, attempt: 0
            });
        }
        let t = self.tickets.get_mut(binding)?;
        if t.key != key || model.body(key, prompt, t.body["requestId"].as_str()?)? != t.body {
            return None;
        }
        t.attempt = t.attempt.checked_add(1)?;
        t.witness = model.witness();
        Some(RoleAttempt { epoch: stamp, token: t.token, attempt: t.attempt })
    }

    pub(crate) fn finish(&mut self, attempt: RoleAttempt, accepted: Option<&chat::Snapshot>,
        first_definitive_rejection: bool) -> Option<RoleOutcome>
    {
        let (binding,t) = self.ticket(attempt)?;
        let result = if let Some(snapshot) = accepted.filter(|s| s.project_id == binding.project) {
            // An idempotent retry can return an old or clipped receipt. Even
            // with matching text only report that the exact ID was recorded.
            if t.attempt == 1 && t.before.as_ref().is_some_and(|before|
                role_new_queue(snapshot, &t.body, binding, before))
            { RoleResult::Queued } else { RoleResult::Recorded }
        } else if first_definitive_rejection && t.attempt == 1 {
            RoleResult::Rejected
        } else {
            return None;
        };
        let binding = binding.clone();
        let outcome = RoleOutcome {
            witness: t.witness.clone(),
            result,
            edit: (result == RoleResult::Rejected).then(|| (
                t.key.clone(), t.body["prompt"].as_str().unwrap_or_default().to_owned()
            )),
        };
        self.tickets.remove(&binding);
        Some(outcome)
    }
}

fn private_message(m: &chat::Message) -> Html {
    // Mission peer reports may be plain text. Only the existing host-marked
    // question/reply envelope needs the conversation renderer. Private
    // history does not enrich this envelope from other project threads.
    let envelope = if m.role == "peer" {
        serde_json::from_str::<Value>(&m.text).ok().filter(|v| {
            v["type"] == "untrusted_peer_message"
                && (v["payload"]["question"].is_string() || v["payload"]["reply"].is_string())
        })
    } else {
        None
    };
    html! {
        div data-role=(m.role) {
            @if let Some(v)=&envelope { (peer_body(v,&m.text,text(&v["sender"]))) }
            @else { strong { (m.role) } p { (m.text) } }
        }
    }
}

pub(crate) fn panel(s: &Session) -> Html {
    if s.chat.open && s.chat.thread().is_some_and(|t| t.archived) {
        return html! {p.meta { "Restore this chat before exchanging messages." }};
    }
    let Some(id) = source(s) else {
        return html! {p.meta { "Send a first message or select a mission to attach a private Supervisor." }};
    };
    let a = attachment(s).unwrap_or(&Value::Null);
    let t = private(s);
    let enabled = a["enabled"] == true;
    let generation = a["generation"].as_u64().unwrap_or_default();
    let stopped = s
        .mission()
        .is_some_and(|m| matches!(m.status.as_str(), "stopped" | "stopping"));
    let providers = s.chat.snapshot.iter().flat_map(|d| &d.providers);
    html! {
        section.relay #relay data-source=(id) data-generation=(generation) {
            div.title { h2 { "Private Supervisor" }
                button data-action="relay.expand" type="button" aria-label="Resize Supervisor panel" title="Resize Supervisor panel" {
                    (view::icon("M4 10V4h6M4 4l7 7m9 3v6h-6m6 0-7-7"))
                }
            }
            p.meta { @if let Some(m)=s.mission(){ (m.objective) } @else { (s.chat.title()) } }
            p.warning #relay-error role="alert" { @if let Some(reason)=&s.chat.error { (reason) } }
            @if !a.is_null() {
                div.title {
                    small { @if enabled { "On" } @else { "Off" } " · " (text(&a["provider"])) " · v" (generation) }
                    @if enabled { button.stop data-action="relay.disable" { "Turn off" } }
                }
                details.identities { summary { "Conversation details" }
                    p { "Source " code { (id) } }
                    p { "Private conversation " code { (text(&a["supervisorThreadId"])) } }
                }
            }
            details #relay-grants open[!enabled] {
                summary { "Instructions and permissions" }
                form data-action="relay.configure" {
                    label { "Provider" select #relay-provider required {
                        @for p in providers.clone() {
                            option value=(p.provider) selected[a["provider"]==p.provider] disabled[!p.available] {
                                (p.provider) @if !p.available { " · Unavailable" }
                            }
                        }
                    } }
                    label { "Model ID" input #relay-model maxlength="256" placeholder="CLI default" value=(text(&a["model"])); }
                    label { "Supervisor instructions"
                        textarea #relay-prompt required rows="3" maxlength="8192" { (a["systemPrompt"].as_str().unwrap_or("Advise me on progress, risks and next steps. Ask before sharing anything.")) }
                    }
                    @for (key,label) in [("observeTranscript","Read conversation and task status"),("observeTools","Observe tool activity"),("observeFiles","Observe file events and tool output"),("allowSend","Allow directed questions")] {
                        label.check { input type="checkbox" id=(key) checked[a[key]==true]; (label) }
                    }
                    @if let Some(m)=s.mission() {
                        strong { "Mission roles" }
                        @for actor in actors(m) {
                            label.check { input type="checkbox" name="relay-actor" value=(actor) checked[a["actors"].as_array().is_some_and(|arr|arr.iter().any(|v| v==actor))]; (actor) }
                        }
                    }
                    small { "Advisory only. Changes end the current Supervisor turn and start a fresh context. Turning off revokes all grants and preserves history." }
                    button.primary disabled[!providers.clone().any(|p|p.available)] { @if enabled { "Apply changes" } @else { "Turn on Supervisor" } }
                }
            }
            @if let Some(t)=t {
                @if enabled {
                    details #relay-observations { summary { "Observations · " (a["observations"].as_array().map_or(0,Vec::len)) }
                        @for obs in a["observations"].as_array().into_iter().flatten().rev() {
                            details { summary { (text(&obs["kind"])) " · " (obs["atMs"].as_u64().unwrap_or_default()) " UTC (ms)" }
                                code { (text(&obs["sourceId"])) }
                                p { (text(&obs["text"])) }
                            }
                        }
                    }
                }
                div #private-history role="log" aria-label="Private conversation" {
                    @for m in &t.messages {
                        (private_message(m))
                    }
                }
                @if t.active() { small role="status" { @if t.stopping { "Stopping…" } @else { "Supervisor is working…" } } }
                @else if enabled && !stopped {
                    form data-action="relay.ask" {
                        textarea #relay-question rows="3" required aria-label="Private question" placeholder="Ask privately…" {}
                        button.primary { "Ask Supervisor" }
                    }
                }
                @if enabled && a["allowSend"]==true { (exchange(s,t,true)) }
            }
            @if s.mission().is_some() { (role_panel()) }
            @if let Some(chat)=s.chat.thread().filter(|_| s.chat.open) {
                details #relay-peers {
                    summary { "Agent messages" }
                    (inbox(s,chat))
                    (exchange(s,chat,false))
                }
            }
            button.link data-action="chat.refresh" { "Refresh activity" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker_thread(id: &str, title: &str, provider: &str, status: &str) -> Value {
        json!({"id":id,"turnId":"fixture-turn","title":title,"provider":provider,
            "status":status,"stopping":false,"messages":[]})
    }


    fn role_session() -> Session {
        let mut s = picker_session(vec![json!({
            "id":"private","turnId":"settled-turn","title":"Supervisor","provider":"codex",
            "status":"completed","stopping":false,"supervisorFor":"source","mode":"read-only","messages":[]
        })], false);
        s.ready = true;
        s.paired = true;
        s.inspect = true;
        s.panel = Panel::Supervisor;
        s.selected = Some("mission".into());
        s.data = Some(serde_json::from_value(json!({
            "projectId":"fixture-project","projectPath":"fixture","revision":23,"profiles":[],
            "capabilities":[],"missions":[{
                "id":"mission","objective":"objective","lead":"lead-actor","status":"running",
                "generation":3,"revision":11,
                "execution":{"phase":"engineer.start"},
                "supervisor":{"threadId":"source","missionId":"mission","localOnly":true},
                "tasks":[
                    {"id":"task-a","title":"<same>","status":"running","owner":"peer-a"},
                    {"id":"task-b","title":"<same>","status":"reviewing","owner":"peer-b"},
                    {"id":"old","title":"old","status":"accepted","owner":"peer-a"},
                    {"id":"waiting","title":"ungranted","status":"waiting","owner":"not-granted"}
                ]
            }]
        })).unwrap());
        s.chat.snapshot.as_mut().unwrap().supervisors = vec![json!({
            "projectId":"fixture-project","missionId":"mission","threadId":"source",
            "supervisorThreadId":"private","generation":5,"provider":"codex",
            "enabled":true,"allowSend":true,"actors":["lead-actor","peer-a","peer-b"],
            "roleAliasesV1":[{"name":"helper","target":{"role":"lead"}}]
        })];
        s
    }

    #[test]
    fn direct_role_choices_and_wire_are_exact_worker_only() {
        let s = role_session();
        let m = role_model(&s).unwrap();
        let keys: Vec<_> = m.choices.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["lead-help","lead-escalation","peer-help:task-a","peer-help:task-b"]);
        let raw = "  việc 🧪\n ";
        assert_eq!(m.body("peer-help:task-a", raw, "request-1").unwrap(), json!({
            "projectId":"fixture-project","requestId":"request-1","threadId":"source",
            "generation":5,"missionGeneration":3,"senderTurnId":"settled-turn",
            "recipientThreadId":"peer-a","target":{"role":"peer","taskId":"task-a"},
            "purpose":"help","prompt":raw
        }));
        let lead = m.body("lead-escalation", raw, "request-2").unwrap();
        assert_eq!(lead["target"], json!({"role":"lead"}));
        assert_eq!(lead["purpose"], "escalate");
        for key in ["supervisor","helper","peer-escalation:task-a","peer-help:old","peer-help:waiting"] {
            assert!(m.body(key, raw, "r").is_none(), "{key}");
        }
        let markup = role_controls(&m).into_string();
        assert!(markup.contains("type=\"button\" data-action=\"relay.role-direct\""));
        assert!(!markup.contains("<form"));
        assert!(markup.contains("Help · Peer · &lt;same&gt; · task-a"));
        assert!(markup.contains("Help · Peer · &lt;same&gt; · task-b"));
        assert!(!markup.contains("roleAliasesV1"));
        assert!(!markup.contains("provider session"));
    }

    #[test]
    fn direct_role_admission_rejects_stale_or_ambiguous_owner_scope() {
        for deny in 0..22 {
            let mut s = role_session();
            match deny {
                0 => s.ready = false, 1 => s.paired = false, 2 => s.desktop = true,
                3 => s.start_stale = true, 4 => s.pending_revision = Some(24),
                5 => s.notice = Some("denied".into()), 6 => s.chat.error = Some("readback".into()),
                7 => s.chat.open = true, 8 => s.drafting = true,
                9 => s.inspect = false, 10 => s.panel = Panel::Tasks,
                11 => s.chat.snapshot.as_mut().unwrap().project_id = "other".into(),
                12 => {
                    let w = s.data.as_mut().unwrap();
                    w.missions.push(w.missions[0].clone());
                }
                13 => s.data.as_mut().unwrap().missions[0].supervisor.as_mut().unwrap()["missionId"] = json!("other"),
                14 => s.data.as_mut().unwrap().missions[0].execution.as_mut().unwrap().phase = "unknown".into(),
                15 => s.data.as_mut().unwrap().missions[0].execution.as_mut().unwrap().phase = "blocked.review_limit".into(),
                16 => {
                    let rows = &mut s.chat.snapshot.as_mut().unwrap().supervisors;
                    rows.push(rows[0].clone());
                }
                17 => s.chat.snapshot.as_mut().unwrap().supervisors[0]["allowSend"] = json!(false),
                18 => s.chat.snapshot.as_mut().unwrap().supervisors[0]["generation"] = json!(0),
                19 => s.chat.snapshot.as_mut().unwrap().threads[0].turn_id.clear(),
                20 => s.chat.snapshot.as_mut().unwrap().threads[0].status = "running".into(),
                21 => s.chat.snapshot.as_mut().unwrap().supervisors[0]["actors"] = json!(["lead-actor","lead-actor"]),
                _ => unreachable!(),
            }
            assert!(role_model(&s).is_none(), "unexpected eligibility {deny}");
            assert!(!role_panel().into_string().contains("relay.role-direct"));
        }
        let mut s = role_session();
        let m = &mut s.data.as_mut().unwrap().missions[0];
        m.tasks.push(m.tasks[0].clone());
        assert!(role_model(&s).unwrap().body("peer-help:task-a","q","r").is_none());
        let mut s = role_session();
        s.data.as_mut().unwrap().missions[0].tasks[1].owner = Some("peer-a".into());
        let m = role_model(&s).unwrap();
        assert!(m.body("peer-help:task-a","q","r").is_none());
        assert!(m.body("peer-help:task-b","q","r").is_none());
        assert!(m.body("lead-help","q","r").is_some());
    }

    #[test]
    fn direct_role_prompt_preserves_raw_utf8_with_exact_prefix_cap() {
        let s = role_session();
        let m = role_model(&s).unwrap();
        let raw = "é".repeat(2040);
        assert_eq!(m.body("lead-help", &raw, "r").unwrap()["prompt"], raw);
        assert!(m.body("lead-help", &(raw + "x"), "r").is_none());
        let raw = "é".repeat(2037);
        assert!(m.body("lead-escalation", &raw, "r").is_some());
        assert!(m.body("lead-escalation", &(raw + "x"), "r").is_none());
        for raw in ["", " \t\n ", "x\0y"] { assert!(m.body("lead-help", raw, "r").is_none()); }
    }

    fn admitted_role_book() -> (RoleBook, RoleEpoch) {
        let mut b = RoleBook::default();
        let epoch = b.stamp(0).unwrap();
        b.mark_workspace(epoch);
        b.mark_chat(epoch);
        (b,epoch)
    }
    fn role_test_body(book: &RoleBook, attempt: RoleAttempt, model: &RoleModel) -> Value {
        serde_json::from_str(&book.request_body(attempt,model).unwrap()).unwrap()
    }

    #[test]
    fn direct_role_unknown_retry_keeps_exact_id_and_body_despite_new_reads() {
        let mut s = role_session();
        let (mut book, epoch) = admitted_role_book();
        let m = role_model(&s).unwrap();
        let first = book.begin(epoch,&m, "lead-help", "question", "original", s.chat.snapshot.as_ref().unwrap()).unwrap();
        let body = role_test_body(&book,first,&m);
        let witness = m.witness();
        assert!(book.finish(first,None,false).is_none());
        s.data.as_mut().unwrap().revision += 1;
        s.data.as_mut().unwrap().missions[0].revision += 1;
        let m = role_model(&s).unwrap();
        assert_ne!(witness,m.witness());
        assert!(book.request_body(first,&m).is_none());
        assert!(book.begin(epoch,&m, "lead-help","edited","new",s.chat.snapshot.as_ref().unwrap()).is_none());
        assert!(book.begin(epoch,&m, "peer-help:task-a","question","new",s.chat.snapshot.as_ref().unwrap()).is_none());
        let retry = book.begin(epoch,&m,"lead-help","question","new",s.chat.snapshot.as_ref().unwrap()).unwrap();
        let retried = role_test_body(&book,retry,&m);
        assert_eq!(body,retried);
        assert_eq!(retried["requestId"],"original");
        assert!(book.finish(retry,None,true).is_none()); // previous uncertainty survives later rejection
        assert!(book.retained(epoch,&m).is_some());
        assert!(book.finish(first,Some(s.chat.snapshot.as_ref().unwrap()),false).is_none());
        let retry = book.begin(epoch,&m,"lead-help","question","another",s.chat.snapshot.as_ref().unwrap()).unwrap();
        assert_eq!(book.finish(retry,Some(s.chat.snapshot.as_ref().unwrap()),false).unwrap().result,RoleResult::Recorded);
        assert!(book.retained(epoch,&m).is_none());
        let next = book.begin(epoch,&m,"lead-help","edited","new",s.chat.snapshot.as_ref().unwrap()).unwrap();
        assert_eq!(role_test_body(&book,next,&m)["requestId"],"new");
        assert_eq!(book.finish(next,None,true).unwrap().result,RoleResult::Rejected);
        assert!(book.retained(epoch,&m).is_none());
    }

    #[test]
    fn direct_role_queue_wording_requires_new_unique_exact_host_receipt() {
        let mut s = role_session();
        let (mut book,epoch) = admitted_role_book();
        for variant in 0..6 {
            s.chat.snapshot.as_mut().unwrap().inbox.clear();
            let receipt = json!({"senderThreadId":"private","recipientThreadId":"lead-actor",
                "messageId":"new-mail","correlationId":"new-mail","text":"[operator help] question",
                "stage":"persisted","createdAtMs":12,"persistedAtMs":12});
            if variant == 1 { s.chat.snapshot.as_mut().unwrap().inbox.push(receipt.clone()); }
            let m = role_model(&s).unwrap();
            let attempt = book.begin(epoch,&m,"lead-help","question",&format!("r{variant}"),
                s.chat.snapshot.as_ref().unwrap()).unwrap();
            let snap = s.chat.snapshot.as_mut().unwrap();
            match variant {
                0 => snap.inbox.push(receipt.clone()),
                1 => (),
                2 => { let mut x=receipt.clone();x["stage"]=json!("delivered");snap.inbox.push(x); }
                3 => { snap.inbox.push(receipt.clone());let mut x=receipt.clone();x["messageId"]=json!("other");snap.inbox.push(x); }
                4 => { let mut x=receipt.clone();x["recipientThreadId"]=json!("other");snap.inbox.push(x); }
                5 => { let mut x=receipt.clone();x["correlationId"]=json!("other");snap.inbox.push(x); }
                _ => unreachable!(),
            }
            assert_eq!(book.finish(attempt,Some(snap),false).unwrap().result,
                if variant == 0 { RoleResult::Queued } else { RoleResult::Recorded });
        }
    }

    #[test]
    fn direct_role_ticket_does_not_replace_other_bindings_or_accept_a_stale_body() {
        let mut s = role_session();
        let (mut book,epoch) = admitted_role_book();
        let mut m = role_model(&s).unwrap();
        let a = book.begin(epoch,&m,"lead-help","question","a",s.chat.snapshot.as_ref().unwrap()).unwrap();
        s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "other-turn".into();
        m = role_model(&s).unwrap();
        assert!(book.retained(epoch,&m).is_none());
        assert!(book.request_body(a,&m).is_none());
        let b = book.begin(epoch,&m,"lead-help","different","b",s.chat.snapshot.as_ref().unwrap()).unwrap();
        assert_ne!(a,b);
        assert_eq!(book.finish(b,None,true).unwrap().result,RoleResult::Rejected);
        s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "settled-turn".into();
        m=role_model(&s).unwrap();
        assert_eq!(book.retained(epoch,&m).unwrap().1["requestId"],"a");
        s.chat.snapshot.as_mut().unwrap().supervisors[0]["actors"] = json!(["peer-a","peer-b"]);
        m=role_model(&s).unwrap();
        assert!(book.begin(epoch,&m,"lead-help","question","x",s.chat.snapshot.as_ref().unwrap()).is_none());
        assert!(book.begin(epoch,&m,"peer-help:task-a","different","x",s.chat.snapshot.as_ref().unwrap()).is_none());
        assert!(book.retained(epoch,&m).is_some());
    }

    #[test]
    fn direct_role_activation_needs_trusted_visible_current_unblocked_witness() {
        let mut s = role_session();
        let m = role_model(&s).unwrap();
        let witness = m.witness();
        assert!(m.can_activate(Some(&witness),true,true,false));
        assert!(!m.can_activate(Some(&witness),false,true,false));
        assert!(!m.can_activate(Some(&witness),true,false,false));
        assert!(!m.can_activate(Some(&witness),true,true,true));
        assert!(!m.can_activate(None,true,true,false));
        s.data.as_mut().unwrap().revision += 1;
        let m = role_model(&s).unwrap();
        assert!(!m.can_activate(Some(&witness),true,true,false));
        assert!(m.can_activate(Some(&m.witness()),true,true,false));
        s.pending_revision = Some(25);
        assert!(role_model(&s).is_none());
    }

    #[test]
    fn direct_role_uncertainty_book_is_bounded_without_eviction() {
        let mut s = role_session();
        let (mut book,epoch) = admitted_role_book();
        for i in 0..64 {
            s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = format!("turn-{i}");
            let m = role_model(&s).unwrap();
            book.begin(epoch,&m,"lead-help","question",&format!("r-{i}"),s.chat.snapshot.as_ref().unwrap()).unwrap();
        }
        assert!(book.full());
        s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "turn-new".into();
        let m = role_model(&s).unwrap();
        assert!(book.begin(epoch,&m,"lead-help","question","new",s.chat.snapshot.as_ref().unwrap()).is_none());
        s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "turn-0".into();
        let m = role_model(&s).unwrap();
        let retry = book.begin(epoch,&m,"lead-help","question","new",s.chat.snapshot.as_ref().unwrap()).unwrap();
        assert_eq!(role_test_body(&book,retry,&m)["requestId"],"r-0");
        book.retire(1);
        assert!(book.tickets.is_empty());
        assert!(book.full());
        let next = book.stamp(1).unwrap();
        book.mark_workspace(next); book.mark_chat(next);
        s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "turn-new".into();
        let m = role_model(&s).unwrap();
        assert!(book.begin(next,&m,"lead-help","question","r-new",s.chat.snapshot.as_ref().unwrap()).is_none());
    }

    #[test]
    fn direct_role_access_loss_erases_raw_and_blocks_same_binding_after_real_repair() {
        let mut s = role_session();
        let (mut book,epoch) = admitted_role_book();
        let m = role_model(&s).unwrap();
        let a = book.begin(epoch,&m,"lead-help","PRIVATE ORIGINAL","old-request",s.chat.snapshot.as_ref().unwrap()).unwrap();
        assert!(book.request_body(a,&m).is_some());
        book.retire(1); // genuine unpaired draw advances pairing
        assert!(book.tickets.is_empty());
        assert_eq!(book.blocked.len(),1);
        assert!(book.request_body(a,&m).is_none());
        assert!(book.reply_scope(a).is_none());
        assert!(book.finish(a,Some(s.chat.snapshot.as_ref().unwrap()),true).is_none());
        let next = book.stamp(1).unwrap();
        book.mark_workspace(epoch); book.mark_chat(epoch); // old readbacks cannot arm
        assert!(!book.ready(next));
        book.mark_workspace(next);
        assert!(!book.ready(next));
        book.mark_chat(next);
        assert!(book.ready(next));
        assert!(book.blocked(&m));
        assert!(book.retained(next,&m).is_none());
        assert!(book.begin(next,&m,"lead-help","PRIVATE ORIGINAL","new-request",s.chat.snapshot.as_ref().unwrap()).is_none());
        assert!(book.begin(next,&m,"peer-help:task-a","different","new-request",s.chat.snapshot.as_ref().unwrap()).is_none());
        s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "distinct-current-turn".into();
        let other = role_model(&s).unwrap();
        assert!(!book.blocked(&other));
        let b = book.begin(next,&other,"lead-help","fresh question","fresh-request",s.chat.snapshot.as_ref().unwrap()).unwrap();
        assert_eq!(role_test_body(&book,b,&other)["prompt"],"fresh question");
        assert!(book.finish(a,Some(s.chat.snapshot.as_ref().unwrap()),true).is_none());
        assert!(book.live(b));
        assert!(book.blocked(&m));
    }

    #[test]
    fn direct_role_retained_pairing_denial_latches_until_genuine_new_pairing() {
        let mut s = role_session();
        let (mut book,epoch) = admitted_role_book();
        let m = role_model(&s).unwrap();
        let old = book.begin(epoch,&m,"lead-help","old private","old-id",s.chat.snapshot.as_ref().unwrap()).unwrap();
        book.retire(0); // retained Session.paired after non-refresh 403
        assert!(book.tickets.is_empty());
        let denied = book.stamp(0).unwrap();
        assert_ne!(denied,epoch);
        book.mark_workspace(denied);book.mark_chat(denied);
        assert!(!book.ready(denied));
        s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "distinct".into();
        let other = role_model(&s).unwrap();
        assert!(book.begin(denied,&other,"lead-help","fresh","new-id",s.chat.snapshot.as_ref().unwrap()).is_none());
        book.retire(1); // actual unpair + different pairing
        let next = book.stamp(1).unwrap();
        book.mark_workspace(next);book.mark_chat(next);
        let current = book.begin(next,&other,"lead-help","fresh","new-id",s.chat.snapshot.as_ref().unwrap()).unwrap();
        assert!(book.finish(old,None,true).is_none());
        assert!(!book.live(old));
        assert!(book.live(current));
        assert!(book.blocked(&m));
    }

    #[test]
    fn direct_role_quiet_inspector_scaffold_requires_both_current_readbacks() {
        let s = role_session();
        let markup = role_panel().into_string();
        assert!(markup.contains("id=\"relay-role-direct\"") && markup.contains("hidden") && markup.contains("inert"));
        assert!(!markup.contains("relay.role-direct") && !markup.contains("settled-turn"));
        let m = role_model(&s).unwrap();
        let mut book = RoleBook::default();
        let epoch = book.stamp(0).unwrap();
        book.mark_chat(epoch);
        assert!(!book.ready(epoch));
        assert!(book.begin(epoch,&m,"lead-help","q","r",s.chat.snapshot.as_ref().unwrap()).is_none());
        book.mark_workspace(epoch);
        assert!(book.ready(epoch));
        let markup = role_controls(&m).into_string();
        assert!(markup.contains("relay.role-direct") && markup.contains("disabled"));
        book.retire(0);
        assert!(!book.ready(epoch));
        book.serial = u64::MAX;
        book.retire(1);
        assert!(book.stamp(1).is_none()); // epoch never wraps
    }

    #[test]
    fn direct_role_refresh_hint_only_for_unarmed_current_non_denied_connection() {
        let s = role_session();
        let m = role_model(&s).unwrap();
        let mut book = RoleBook::default();
        let epoch = book.stamp(0).unwrap();
        assert!(!book.needs_activity_refresh(epoch,&m));
        book.mark_workspace(epoch);
        assert!(book.needs_activity_refresh(epoch,&m));
        assert!(!book.ready(epoch)); // guidance never grants admission
        book.mark_chat(epoch);
        assert!(book.ready(epoch));
        assert!(!book.needs_activity_refresh(epoch,&m));
        let a = book.begin(epoch,&m,"lead-help","private","r",s.chat.snapshot.as_ref().unwrap()).unwrap();
        book.retire(0);
        assert!(!book.live(a));
        let denied=book.stamp(0).unwrap();
        book.mark_workspace(denied);
        assert!(!book.needs_activity_refresh(denied,&m));
        book.retire(1);
        let next=book.stamp(1).unwrap();
        book.mark_workspace(next);
        assert!(book.blocked(&m));
        assert!(!book.needs_activity_refresh(next,&m));
        let mut distinct=role_model(&s).unwrap();
        distinct.binding.turn = "different-current-turn".into();
        assert!(book.needs_activity_refresh(next,&distinct));
        assert!(!book.ready(next));
    }

    fn picker_session(threads: Vec<Value>, external: bool) -> Session {
        let mut s = Session::default();
        s.chat.snapshot = Some(
            serde_json::from_value(json!({
                "projectId":"fixture-project","providers":[],"threads":threads,
                "externalAvailable":external
            }))
            .unwrap(),
        );
        s
    }

    fn rendered_options(markup: &str) -> Vec<&str> {
        let (_, select) = markup.split_once("<select").unwrap();
        let (_, body) = select.split_once('>').unwrap();
        body.split_once("</select>")
            .unwrap()
            .0
            .split_inclusive("</option>")
            .collect()
    }

    #[test]
    fn peer_caption_choices_preserve_values_order_and_existing_eligibility() {
        let mut archived = picker_thread("archived", "Solo", "codex", "completed");
        archived["archived"] = json!(true);
        let mut private = picker_thread("private", "Solo", "codex", "completed");
        private["supervisorFor"] = json!("sender");
        let mut cockpit = picker_thread("cockpit", "Solo", "codex", "completed");
        cockpit["cockpitPin"] = json!({"fixture":true});
        let mut stopping = picker_thread("stopping", "Solo", "codex", "running");
        stopping["stopping"] = json!(true);

        let s = picker_session(
            vec![
                picker_thread("sender", "Solo", "codex", "completed"),
                picker_thread("opaque-z", "Review", "codex", "completed"),
                picker_thread("literal", "Review · codex · 1", "codex", "completed"),
                picker_thread("opaque-a", "Review", "claude", "running"),
                picker_thread("opaque-b", "Review", "codex", "approval"),
                picker_thread("solo", "Solo", "codex", "completed"),
                archived,
                private,
                cockpit,
                stopping,
                picker_thread("failed", "Solo", "codex", "failed"),
                picker_thread("native-external", EXTERNAL_RECIPIENT, "codex", "completed"),
                picker_thread(
                    "native-placeholder",
                    RECIPIENT_PLACEHOLDER,
                    "codex",
                    "completed",
                ),
            ],
            true,
        );
        let sender = &s.chat.threads()[0];
        let markup = exchange(&s, sender, false).into_string();
        assert!(markup.contains("data-action=\"relay.peer\""));
        assert!(markup.contains("id=\"peer-recipient\""));
        let options = rendered_options(&markup);
        assert!(
            options[0].contains("value=\"\"")
                && options[0].contains("selected")
                && options[0].contains("disabled")
                && options[0].ends_with(">Select a recipient</option>")
        );
        assert_eq!(
            &options[1..],
            &[
                r#"<option value="opaque-z">Review · codex · 2</option>"#,
                r#"<option value="literal">Review · codex · 1</option>"#,
                r#"<option value="opaque-a">Review · claude · 3</option>"#,
                r#"<option value="opaque-b">Review · codex · 4</option>"#,
                r#"<option value="solo">Solo</option>"#,
                r#"<option value="native-external">Connected external harness · codex · 1</option>"#,
                r#"<option value="native-placeholder">Select a recipient · codex · 1</option>"#,
                r#"<option value="external">Connected external harness</option>"#,
            ]
        );
        assert_eq!(exchange(&s, sender, false).into_string(), markup);
        for excluded in ["sender", "archived", "private", "cockpit", "stopping", "failed"] {
            assert!(!markup.contains(&format!("<option value=\"{excluded}\"")));
        }
        let busy = s.chat.threads().iter().find(|t| t.id == "opaque-a").unwrap();
        assert!(!exchange(&s, busy, false).into_string().contains("<select"));
        let cockpit = s.chat.threads().iter().find(|t| t.id == "cockpit").unwrap();
        assert!(!exchange(&s, cockpit, false).into_string().contains("<select"));
    }

    #[test]
    fn peer_choices_require_read_only_native_recipients_without_changing_valid_order() {
        let mut completed = picker_thread("ready", "Review", "codex", "completed");
        completed["mode"] = json!("read-only");
        let mut running = picker_thread("running", "Review", "claude", "running");
        running["mode"] = json!("read-only");
        let mut write = picker_thread("write", "Review", "codex", "completed");
        write["mode"] = json!("workspace-write");
        let mut write_active = picker_thread("active-write", "Review", "codex", "approval");
        write_active["mode"] = json!("workspace-write");
        let mut unknown = picker_thread("unknown", "Review", "codex", "running");
        unknown["mode"] = json!("future-mode");
        // The existing deserializer defaults a missing mode to read-only.
        let s = picker_session(
            vec![
                picker_thread("sender", "Sender", "codex", "completed"),
                completed,
                write,
                running,
                write_active,
                unknown,
                picker_thread("legacy", "Legacy read-only", "codex", "approval"),
            ],
            true,
        );
        assert_eq!(s.chat.threads()[0].mode, "read-only");
        assert_eq!(s.chat.threads()[6].mode, "read-only");
        let markup = exchange(&s, &s.chat.threads()[0], false).into_string();
        assert!(markup.contains("data-action=\"relay.peer\""));
        assert_eq!(
            &rendered_options(&markup)[1..],
            &[
                r#"<option value="ready">Review · codex · 1</option>"#,
                r#"<option value="running">Review · claude · 2</option>"#,
                r#"<option value="legacy">Legacy read-only</option>"#,
                r#"<option value="external">Connected external harness</option>"#,
            ]
        );
    }

    #[test]
    fn unsupported_peer_sender_has_no_form_and_keeps_historical_receipts() {
        for mode in ["workspace-write", "future-mode"] {
            let mut sender = picker_thread("sender", "Sender", "codex", "completed");
            sender["mode"] = json!(mode);
            let mut s = picker_session(
                vec![sender, picker_thread("peer", "Peer", "claude", "completed")],
                true,
            );
            s.paired = true;
            s.chat.open = true;
            s.chat.selected = Some("sender".into());
            s.data = Some(Workspace {
                project_id: "fixture-project".into(),
                ..Default::default()
            });
            s.chat.snapshot.as_mut().unwrap().inbox = vec![
                json!({"senderThreadId":"sender", "recipientThreadId":"peer",
                    "messageId":"outgoing", "stage":"unknown", "text":"Historic outgoing"}),
                json!({"senderThreadId":"peer", "recipientThreadId":"sender",
                    "messageId":"incoming", "stage":"consumed", "text":"Historic incoming"}),
            ];
            let sender = &s.chat.threads()[0];
            let markup = exchange(&s, sender, false).into_string();
            assert!(!markup.contains("data-action=\"relay.peer\""));
            assert!(!markup.contains("<select"));
            assert!(!markup.contains("peer-request"));
            assert!(markup.contains("Peer exchanges require a read-only direct CLI chat."));
            assert!(markup.contains("Historic outgoing"));
            assert!(markup.contains("Delivery unknown"));
            let incoming = inbox_body(&s, sender).into_string();
            assert!(incoming.contains("Historic incoming"));
            assert!(incoming.contains("<small>Consumed</small>"));
            assert!(!incoming.contains("Historic outgoing"));
        }
    }

    #[test]
    fn generated_captions_handle_whitespace_unicode_blank_and_fake_suffix_collisions() {
        let s = picker_session(
            vec![
                picker_thread("u1", "  Kiểm thử", "codex", "completed"),
                picker_thread("u2", "Kiểm thử", "codex", "completed"),
                picker_thread("u3", "Kiểm thử · codex · 1", "codex", "completed"),
                picker_thread("b1", "\u{2003}", "", "completed"),
                picker_thread("b2", "Untitled conversation", "", "completed"),
                picker_thread(
                    "b3",
                    "Untitled conversation · Provider unknown · 1",
                    "codex",
                    "completed",
                ),
                picker_thread("a1", "A", "x · y", "completed"),
                picker_thread("a2", "A", "x · y", "completed"),
                picker_thread("a3", "A · x", "y", "completed"),
                picker_thread("a4", "A · x", "y", "completed"),
            ],
            false,
        );
        let options = peer_recipient_options(s.chat.threads().iter(), false);
        let labels: Vec<_> = options.iter().map(|(_, label)| caption_key(label)).collect();
        assert_eq!(
            labels,
            [
                "Kiểm thử · codex · 2",
                "Kiểm thử · codex · 3",
                "Kiểm thử · codex · 1",
                "Untitled conversation · Provider unknown · 2",
                "Untitled conversation · Provider unknown · 3",
                "Untitled conversation · Provider unknown · 1",
                "A · x · y · 1",
                "A · x · y · 2",
                "A · x · y · 3",
                "A · x · y · 4",
            ]
        );
        let distinct: std::collections::HashSet<_> = labels.iter().collect();
        assert_eq!(labels.len(), distinct.len());
        assert!(options[0].1.starts_with("  Kiểm thử"));
        assert_eq!(options[2].1, "Kiểm thử · codex · 1");
    }

    #[test]
    fn peer_ordinary_and_external_titles_stay_unchanged_without_collisions_and_escape() {
        let s = picker_session(
            vec![
                picker_thread("sender", "Sender", "codex", "completed"),
                picker_thread("native-external", EXTERNAL_RECIPIENT, "codex", "completed"),
                picker_thread("plain", "  Ordinary  title  ", "codex", "completed"),
                picker_thread("opaque<&>", "<&>", "codex<&>", "completed"),
                picker_thread("other", "<&>", "codex<&>", "completed"),
                picker_thread("blank", "", "", "completed"),
            ],
            false,
        );
        let markup = exchange(&s, &s.chat.threads()[0], false).into_string();
        assert_eq!(
            &rendered_options(&markup)[1..],
            &[
                r#"<option value="native-external">Connected external harness</option>"#,
                r#"<option value="plain">  Ordinary  title  </option>"#,
                r#"<option value="opaque&lt;&amp;&gt;">&lt;&amp;&gt; · codex&lt;&amp;&gt; · 1</option>"#,
                r#"<option value="other">&lt;&amp;&gt; · codex&lt;&amp;&gt; · 2</option>"#,
                r#"<option value="blank">Untitled conversation</option>"#,
            ]
        );
        assert!(!markup.contains("<option value=\"external\""));
    }

    #[test]
    fn peer_invisible_caption_collisions_keep_raw_values_and_reserve_visible_ordinals() {
        let s = picker_session(
            vec![
                picker_thread("sender", "Sender", "codex", "completed"),
                picker_thread("first", "Review", "codex", "completed"),
                picker_thread("literal", "Review · codex · 1\u{2060}", "codex", "completed"),
                picker_thread("second", "Review\u{200b}", "codex", "completed"),
                picker_thread("third", "Re\u{2060}view", "codex", "running"),
            ],
            false,
        );
        let markup = exchange(&s, &s.chat.threads()[0], false).into_string();
        let options = rendered_options(&markup);
        assert_eq!(
            &options[1..],
            &[
                "<option value=\"first\">Review · codex · 2</option>",
                "<option value=\"literal\">Review · codex · 1\u{2060}</option>",
                "<option value=\"second\">Review\u{200b} · codex · 3</option>",
                "<option value=\"third\">Re\u{2060}view · codex · 4</option>",
            ]
        );
        assert_eq!(exchange(&s, &s.chat.threads()[0], false).into_string(), markup);
    }

    #[test]
    fn peer_invisible_only_caption_and_reserved_aliases_remain_distinct() {
        let s = picker_session(
            vec![
                picker_thread("sender", "Sender", "codex", "completed"),
                picker_thread("blank", "\u{200b} \t\u{2060}", "codex", "completed"),
                picker_thread("untitled", "Untitled conversation", "codex", "completed"),
                picker_thread("choose", "Select a\u{200b} recipient", "codex", "completed"),
                picker_thread("connected", "Connected external\u{2060} harness", "codex", "completed"),
            ],
            true,
        );
        let markup = exchange(&s, &s.chat.threads()[0], false).into_string();
        let options = rendered_options(&markup);
        assert!(options[0].ends_with(">Select a recipient</option>"));
        assert_eq!(
            &options[1..],
            &[
                "<option value=\"blank\">Untitled conversation · codex · 1</option>",
                "<option value=\"untitled\">Untitled conversation · codex · 2</option>",
                "<option value=\"choose\">Select a\u{200b} recipient · codex · 1</option>",
                "<option value=\"connected\">Connected external\u{2060} harness · codex · 1</option>",
                "<option value=\"external\">Connected external harness</option>",
            ]
        );
        let peer_only = peer_recipient_options(s.chat.threads().iter().skip(1), false);
        assert_eq!(peer_only.last().unwrap().1, "Connected external\u{2060} harness");
    }

    #[test]
    fn peer_comparison_only_preserves_vietnamese_emoji_and_shaping_marks() {
        let s = picker_session(
            vec![
                picker_thread("vn", "  Kiểm\u{200b} thử  ", "codex", "completed"),
                picker_thread("emoji", "👩\u{200d}💻", "codex", "completed"),
                picker_thread("plain-emoji", "👩💻", "codex", "completed"),
            ],
            false,
        );
        assert_eq!(
            peer_recipient_options(s.chat.threads().iter(), false),
            [
                ("vn", "  Kiểm\u{200b} thử  ".to_owned()),
                ("emoji", "👩\u{200d}💻".to_owned()),
                ("plain-emoji", "👩💻".to_owned()),
            ]
        );
        assert_eq!(caption_key("\u{200b} A \u{2060}\u{2003} B \u{200b}"), "A B");
        assert_eq!(caption_key("A\u{200c}B A\u{00ad}B"), "A\u{200c}B A\u{00ad}B");
        assert_eq!(caption_key("👩\u{200d}💻"), "👩\u{200d}💻");
    }

    #[test]
    fn supervisor_advice_keeps_its_existing_caption() {
        let mut s = picker_session(
            vec![
                picker_thread("source", EXTERNAL_RECIPIENT, "codex", "completed"),
                picker_thread("supervisor", "Supervisor", "claude", "completed"),
            ],
            true,
        );
        s.chat.open = true;
        s.chat.selected = Some("source".into());
        s.chat.snapshot.as_mut().unwrap().supervisors.push(json!({
            "threadId":"source","enabled":true,"allowSend":true
        }));
        let markup = exchange(&s, &s.chat.threads()[1], true).into_string();
        assert!(markup.contains("data-action=\"relay.advice\""));
        assert_eq!(
            &rendered_options(&markup)[1..],
            &[r#"<option value="source">Connected external harness</option>"#]
        );
    }

    #[test]
    fn mission_actor_advice_keeps_its_existing_caption() {
        let mut s = picker_session(
            vec![picker_thread("supervisor", "Supervisor", "codex", "completed")],
            true,
        );
        let mission = MissionRow {
            id: "fixture-mission".into(),
            lead: EXTERNAL_RECIPIENT.into(),
            status: "running".into(),
            execution: Some(Default::default()),
            supervisor: Some(json!({"threadId":"mission:fixture"})),
            ..Default::default()
        };
        s.receive(Workspace {
            missions: vec![mission],
            ..Default::default()
        });
        s.chat.snapshot.as_mut().unwrap().supervisors.push(json!({
            "threadId":"mission:fixture","missionId":"fixture-mission",
            "enabled":true,"allowSend":true,"actors":[EXTERNAL_RECIPIENT]
        }));
        let markup = exchange(&s, &s.chat.threads()[0], true).into_string();
        assert_eq!(
            &rendered_options(&markup)[1..],
            &[r#"<option value="Connected external harness">Connected external harness</option>"#]
        );
    }

    #[test]
    fn recorded_reply_is_distinct_from_the_replys_delivery() {
        let session = Session::default();
        let question = json!({"senderThreadId":"left", "recipientThreadId":"right",
            "messageId":"question", "correlationId":"question", "stage":"replied"});
        let parent = receipt(&session, &question).into_string();
        assert!(parent.contains("<small>Reply recorded</small>"));
        assert!(parent.contains("<code>replied</code>"));
        assert!(parent.contains("The reply’s own receipt tracks its delivery."));

        let mut reply = json!({"senderThreadId":"right", "recipientThreadId":"left",
            "messageId":"answer", "correlationId":"question", "replyTo":"question"});
        for (stage, label) in [
            ("persisted", "Persisted · delivery not confirmed"),
            ("delivered", "Delivered"),
            ("consumed", "Consumed"),
            ("unrecognized", "Receipt status unavailable"),
        ] {
            reply["stage"] = json!(stage);
            let own = receipt(&session, &reply).into_string();
            assert!(own.contains(&format!("<small>{label}</small>")));
            assert!(!own.contains("Reply recorded"));
            assert!(!own.contains("own receipt tracks its delivery"));
        }
    }

    #[test]
    fn paired_exchange_readback_distinguishes_recorded_reply_from_unknown_delivery() {
        let mut s = Session::default();
        s.paired = true;
        s.data = Some(Workspace {
            project_id: "fixture-project".into(),
            ..Default::default()
        });
        s.chat.snapshot = Some(
            serde_json::from_value(json!({
                "projectId":"fixture-project","providers":[],
                "threads":[{"id":"supervisor","turnId":"fixture-turn","title":"Supervisor",
                    "provider":"codex","status":"completed","stopping":false,
                    "supervisorFor":"source","messages":[]}],
                "inbox":[
                    {"senderThreadId":"supervisor","recipientThreadId":"worker",
                        "messageId":"question","correlationId":"question","stage":"replied",
                        "text":"Question","deliveredAtMs":10,"consumedAtMs":11},
                    {"senderThreadId":"worker","recipientThreadId":"supervisor",
                        "messageId":"answer","correlationId":"question","replyTo":"question",
                        "stage":"unknown","text":"Answer"}
                ]
            }))
            .unwrap(),
        );
        let sender = &s.chat.threads()[0];
        let markup = exchange_receipts(&s, sender, true).into_string();
        let rows: Vec<_> = markup.split("<article>").skip(1).collect();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains("messageId <code>question</code>"));
        assert!(rows[0].contains("<small>Reply recorded</small>"));
        assert!(rows[0].contains("<code>replied</code>"));
        assert!(rows[0].contains("The reply’s own receipt tracks its delivery."));
        assert!(rows[1].contains("messageId <code>answer</code>"));
        assert!(rows[1].contains("replyTo <code>question</code>"));
        assert!(rows[1].contains("<small>Delivery unknown</small>"));
        assert!(rows[1].contains("<code>unknown</code>"));
        assert_eq!(markup.matches("<small>Reply recorded</small>").count(), 1);
        assert_eq!(markup.matches("<small>Delivery unknown</small>").count(), 1);
        assert_eq!(
            markup.matches("The reply’s own receipt tracks its delivery.").count(),
            1
        );
        assert!(!markup.contains("Receipt status unavailable"));
        assert!(!markup.contains("<small>Delivered</small>"));
        assert!(!markup.contains("data-action"));
    }

    #[test]
    fn peer_text_is_escaped_and_control_metadata_stays_out_of_the_transcript() {
        let raw = json!({"type":"untrusted_peer_message","sender":"Claude","conversation":"c%3A",
            "messageId":"message","payload":{"reply":"<img> & approved"},"responsePolicy":"private framing"});
        let rendered = peer_message(&chat::Chat::default(), &raw.to_string()).into_string();
        assert!(
            rendered.contains("Reply from Claude")
                && rendered.contains("&lt;img&gt; &amp; approved")
        );
        assert!(rendered.contains("c%3A") && !rendered.contains("private framing"));
    }

    #[test]
    fn private_history_formats_host_peer_envelopes_and_preserves_plain_messages() {
        let render = |role: &str, text: &str| {
            let message: chat::Message =
                serde_json::from_value(json!({"role":role,"text":text})).unwrap();
            private_message(&message).into_string()
        };
        let question = json!({"type":"untrusted_peer_message","sender":"Reviewer",
            "messageId":"q","conversation":"c","payload":{"question":"Check <parts>"},
            "responsePolicy":"host framing"}).to_string();
        let rendered = render("peer", &question);
        assert!(rendered.starts_with("<div data-role=\"peer\">"));
        assert!(
            rendered.contains("Question from Reviewer") && rendered.contains("Check &lt;parts&gt;")
        );
        assert!(rendered.contains("<code>q</code>") && rendered.contains("<code>c</code>"));
        assert!(!rendered.contains("responsePolicy") && !rendered.contains("host framing"));
        assert!(!rendered.contains("data-action"));

        let reply = json!({"type":"untrusted_peer_message","sender":"Reviewer",
            "messageId":"r","conversation":"c","replyTo":"q","payload":{"reply":"Ready & checked"},
            "responsePolicy":"host framing"}).to_string();
        let rendered = render("peer", &reply);
        assert!(
            rendered.contains("Reply from Reviewer") && rendered.contains("Ready &amp; checked")
        );
        assert!(rendered.contains("In reply to <code>q</code>"));
        assert!(!rendered.contains("host framing"));

        assert_eq!(
            render("peer", "worker · <done>"),
            "<div data-role=\"peer\"><strong>peer</strong><p>worker · &lt;done&gt;</p></div>"
        );
        assert_eq!(
            render("assistant", "Normal answer"),
            "<div data-role=\"assistant\"><strong>assistant</strong><p>Normal answer</p></div>"
        );
        let user = render("user", &question);
        assert!(user.starts_with("<div data-role=\"user\"><strong>user</strong>"));
        assert!(user.contains("responsePolicy") && !user.contains("Question from Reviewer"));
        assert!(!user.contains("peer-message"));
    }

    #[test]
    fn private_peer_history_uses_only_sender_from_the_envelope() {
        let raw = json!({"type":"untrusted_peer_message","sender":"reviewer-id",
            "messageId":"q","conversation":"c","payload":{"question":"Check this"}})
            .to_string();
        let mut s = Session::default();
        s.chat.open = true;
        s.chat.selected = Some("source-chat".into());
        s.chat.snapshot = Some(
            serde_json::from_value(json!({
                "projectId":"p","providers":[],
                "threads":[
                    {"id":"source-chat","turnId":"source-turn","title":"Original chat",
                        "provider":"codex","status":"completed","stopping":false,"messages":[]},
                    {"id":"reviewer-id","turnId":"other-turn","title":"Title outside envelope",
                        "provider":"codex","status":"completed","stopping":false,"messages":[]},
                    {"id":"supervisor-chat","turnId":"supervisor-turn","title":"Supervisor",
                        "supervisorFor":"source-chat","provider":"codex","status":"completed",
                        "stopping":false,"messages":[{"role":"peer","text":raw.clone()}]}
                ],
                "supervisors":[{"threadId":"source-chat","supervisorThreadId":"supervisor-chat",
                    "enabled":false}]
            }))
            .unwrap(),
        );
        let ordinary = peer_message(&s.chat, &raw).into_string();
        assert!(ordinary.contains("Question from Title outside envelope"));
        let private = panel(&s).into_string();
        assert!(private.contains("id=\"private-history\""));
        assert!(private.contains("Question from reviewer-id"));
        assert!(!private.contains("Question from Title outside envelope"));
    }

    #[test]
    fn private_history_keeps_unsupported_and_non_host_peer_envelopes_as_text() {
        for (marker, payload) in [
            (
                "untrusted_peer_message",
                json!({"information":"Note <ready> & checked"}),
            ),
            (
                "untrusted_peer_message",
                json!({"handoff":{"note":"Review <part> & confirm","artifact_ref":"fixture-ref"}}),
            ),
            (
                "different_marker",
                json!({"question":"Unrecognized <question> & context"}),
            ),
        ] {
            let raw = json!({"type":marker,"sender":"worker","conversation":"fixture",
                "messageId":"m","payload":payload})
            .to_string();
            let message: chat::Message =
                serde_json::from_value(json!({"role":"peer","text":raw})).unwrap();
            let m = &message;
            let previous = html! {
                div data-role=(m.role) { strong { (m.role) } p { (m.text) } }
            }
            .into_string();
            let actual = private_message(m).into_string();
            assert_eq!(actual, previous);
            assert!(!actual.contains("peer-message") && !actual.contains("data-action"));
        }
    }

    #[test]
    fn only_native_missions_expose_a_relay_source() {
        let mut s = Session::default();
        let mission = MissionRow {
            id: "m".into(),
            supervisor: Some(json!({"threadId":"mission:exact"})),
            ..Default::default()
        };
        s.receive(Workspace {
            missions: vec![mission],
            ..Default::default()
        });
        assert_eq!(source(&s), None);
        s.data.as_mut().unwrap().missions[0].execution = Some(Default::default());
        assert_eq!(source(&s), Some("mission:exact"));
        s.desktop = true;
        assert_eq!(source(&s), None);
    }


    // Exact previous implementation, kept only as the borrowed-identity oracle.
    fn private_before_source_hoist(s: &Session) -> Option<&chat::Thread> {
        let a = attachment(s)?;
        s.chat
            .threads()
            .iter()
            .find(|t| t.supervisor_for.as_deref() == source(s) && a["supervisorThreadId"] == t.id)
    }

    fn same_private_identity(left: Option<&chat::Thread>, right: Option<&chat::Thread>) -> bool {
        match (left, right) {
            (Some(left), Some(right)) => std::ptr::eq(left, right),
            (None, None) => true,
            _ => false,
        }
    }

    fn assert_private_source_hoist(s: &Session, index: Option<usize>) {
        let expected = index.map(|i| &s.chat.threads()[i]);
        assert!(same_private_identity(private_before_source_hoist(s), expected));
        assert!(same_private_identity(private(s), expected));
    }

    fn private_hoist_thread(id: &str, title: &str, parent: &str) -> Value {
        let mut t = picker_thread(id, title, "codex", "completed");
        t["supervisorFor"] = json!(parent);
        t
    }

    #[test]
    fn private_source_hoist_keeps_chat_first_match_and_attachment_refusals() {
        for variant in 0..15 {
            let mut s = picker_session(vec![
                private_hoist_thread("source", "Private shadow", "unrelated"),
                picker_thread("source", "First ordinary", "codex", "completed"),
                picker_thread("source", "Duplicate ordinary", "claude", "completed"),
                private_hoist_thread("private", "Wrong parent", "unrelated"),
                private_hoist_thread("private", "First private", "source"),
                private_hoist_thread("private", "Duplicate private", "source"),
            ], false);
            s.chat.open = true;
            s.chat.selected = Some("source".into());
            s.chat.snapshot.as_mut().unwrap().supervisors = vec![
                json!({"threadId":7,"supervisorThreadId":"private"}),
                json!({"threadId":"source","missionId":"other","supervisorThreadId":"private"}),
                json!({"threadId":"source","supervisorThreadId":"private"}),
                json!({"threadId":"source","supervisorThreadId":"private"}),
            ];
            let expected = match variant {
                0 => Some(4),
                1 => { s.chat.selected = None; None },
                2 => { s.chat.selected = Some("absent".into()); None },
                3 => { s.desktop = true; None },
                // The selected ordinary first match is archived; do not fall
                // through to the later same-ID unarchived source.
                4 => { s.chat.snapshot.as_mut().unwrap().threads[1].archived = true; None },
                5 => { s.chat.snapshot.as_mut().unwrap().threads[1].id = "other".into(); Some(4) },
                6 => {
                    s.chat.snapshot.as_mut().unwrap().supervisors[2]["supervisorThreadId"] = json!(7);
                    None // the first selected attachment still wins, with no fallback
                },
                7 => {
                    let a = &mut s.chat.snapshot.as_mut().unwrap().supervisors;
                    a[2]["missionId"] = json!("wrong");
                    a[3]["missionId"] = json!("wrong");
                    None
                },
                8 => {
                    s.chat.snapshot.as_mut().unwrap().threads[4].supervisor_for = Some("wrong".into());
                    Some(5)
                },
                9 => {
                    let rows = &mut s.chat.snapshot.as_mut().unwrap().threads;
                    rows[4].supervisor_for = Some("wrong".into());
                    rows[5].supervisor_for = Some("wrong".into());
                    None
                },
                10 => { s.chat.snapshot = None; None },
                11 => { s.chat.snapshot.as_mut().unwrap().supervisors.clear(); None },
                12 => { s.chat.snapshot.as_mut().unwrap().supervisors[2]["threadId"] = json!(7); Some(4) },
                // Retain historical Option-as_str semantics, not a new
                // validation/authentication rule for this presentation lookup.
                13 => { s.chat.snapshot.as_mut().unwrap().supervisors[2]["missionId"] = json!(7); Some(4) },
                14 => { s.chat.snapshot.as_mut().unwrap().threads[1].supervisor_for = Some("other".into()); Some(4) },
                _ => unreachable!(),
            };
            assert_private_source_hoist(&s, expected);
        }
    }

    #[test]
    fn private_source_hoist_keeps_native_mission_identity_and_missing_paths() {
        for variant in 0..10 {
            let mut s = role_session();
            let expected = match variant {
                0 => Some(0),
                1 => { s.data.as_mut().unwrap().missions[0].execution = None; None },
                2 => { s.selected = Some("missing".into()); None },
                3 => { s.data.as_mut().unwrap().missions[0].supervisor = Some(json!({"threadId":7})); None },
                4 => { s.chat.snapshot.as_mut().unwrap().supervisors[0]["missionId"] = json!("other"); None },
                5 => {
                    let a = &mut s.chat.snapshot.as_mut().unwrap().supervisors;
                    let valid = a[0].clone();
                    a.push(valid);
                    a[0]["supervisorThreadId"] = json!("missing");
                    None
                },
                6 => { s.desktop = true; None },
                7 => { s.chat.snapshot.as_mut().unwrap().threads.clear(); None },
                // Mission lookup historically uses its first matching ID.
                8 => {
                    let m = &mut s.data.as_mut().unwrap().missions;
                    let mut first = m[0].clone();
                    first.execution = None;
                    m.insert(0, first);
                    None
                },
                9 => { s.data = None; None },
                _ => unreachable!(),
            };
            assert_private_source_hoist(&s, expected);
        }
    }

    #[test]
    fn private_source_hoist_modeled_lookup_visits_are_linear_and_ordered() {
        for distractors in [0usize, 1, 32, 1000] {
            for target_present in [true, false] {
                let mut rows: Vec<_> = (0..distractors).map(|n| {
                    picker_thread(&format!("other-{n}"), "Other", "codex", "completed")
                }).collect();
                rows.push(picker_thread("source", "Source", "codex", "completed"));
                rows.push(private_hoist_thread("private", "Private", if target_present {"source"} else {"wrong"}));
                let mut s = picker_session(rows, false);
                s.chat.open = true;
                s.chat.selected = Some("source".into());
                s.chat.snapshot.as_mut().unwrap().supervisors.push(json!({
                    "threadId":"source", "supervisorThreadId":"private"
                }));
                assert_private_source_hoist(&s, target_present.then_some(distractors + 1));
                let a = attachment(&s).unwrap();
                // Deterministic operation census for the exact before/after
                // predicate structures, excluding the common attachment lookup.
                // This is a structural model, not timed or allocator telemetry.
                let mut before_rows = 0;
                let mut before_source_calls = 0;
                let before = s.chat.threads().iter().find(|t| {
                    before_rows += 1;
                    before_source_calls += 1;
                    t.supervisor_for.as_deref() == source(&s) && a["supervisorThreadId"] == t.id
                });
                let mut after_rows = 0;
                let mut after_source_calls = 0;
                let source = { after_source_calls += 1; source(&s) };
                let after = s.chat.threads().iter().find(|t| {
                    after_rows += 1;
                    t.supervisor_for.as_deref() == source && a["supervisorThreadId"] == t.id
                });
                assert!(same_private_identity(before, after));
                assert!(same_private_identity(private(&s), after));
                let selected_ordinal = s.chat.threads().iter().position(|t|
                    t.supervisor_for.is_none() && Some(&t.id) == s.chat.selected.as_ref()
                ).unwrap() + 1;
                assert_eq!(selected_ordinal, distractors + 1);
                assert_eq!(before_rows, distractors + 2);
                assert_eq!(after_rows, before_rows);
                assert_eq!(before_source_calls, before_rows);
                assert_eq!(after_source_calls, 1);
                let before_nested_visits = before_source_calls * selected_ordinal;
                let after_nested_visits = after_source_calls * selected_ordinal;
                assert_eq!(before_nested_visits, (distractors + 2) * (distractors + 1));
                assert_eq!(after_nested_visits, distractors + 1);
            }
        }
        // A mission can have a matching attachment but no thread rows. The
        // old predicate has no inner calls here; hoisting adds at most one
        // immutable lookup and still returns None. No universal speed claim.
        let mut s = role_session();
        s.chat.snapshot.as_mut().unwrap().threads.clear();
        assert!(attachment(&s).is_some());
        assert_private_source_hoist(&s, None);
    }
}
