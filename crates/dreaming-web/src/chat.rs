//! Owner-only projections. A chat can resume only its own completed provider session.
use super::*;
use crate::view::icon;
use maud::{html, Html};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub project_id: String,
    pub selected_thread_id: Option<String>,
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
    pub id: String,
    pub provider: String,
    pub title: String,
    pub cockpit_pin: Option<Value>,
    pub supervisor_for: Option<String>,
    pub turn_id: String,
    pub status: String,
    pub stopping: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub messages: Vec<Message>,
    pub approval: Option<Approval>,
}

#[derive(Deserialize, PartialEq)]
pub struct Message {
    pub role: String,
    pub text: String,
}

#[derive(Deserialize, PartialEq)]
pub struct Approval {
    pub id: String,
    description: String,
}

impl Thread {
    pub fn active(&self) -> bool {
        matches!(self.status.as_str(), "running" | "approval")
    }
}

#[derive(Default)]
pub struct Chat {
    pub open: bool,
    pub selected: Option<String>,
    pub snapshot: Option<Snapshot>,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub route: Option<String>,
    pub drafts: BTreeMap<Option<String>, String>,
    pub pending: bool,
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
    pub fn title(&self) -> &str {
        self.thread().map_or("New chat", |t| &t.title)
    }
    pub fn can_send(&self) -> bool {
        !self.pending
            && self.provider().is_some_and(|p| p.available)
            && (self.selected.is_none() || self.thread().is_some_and(|t| t.status == "completed"))
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn command(
        &mut self,
        project: &str,
        action: &str,
        prompt: &str,
        request_id: &str,
    ) -> Option<Value> {
        if !self.open || self.pending {
            return None;
        }
        let t = self.thread();
        if action == "chat.send" {
            if !self.can_send() || prompt.trim().is_empty() {
                return None;
            }
            let mut body =
                json!({"projectId":project,"provider":self.provider()?.provider,"prompt":prompt});
            if let Some(t) = t {
                body["threadId"] = json!(t.id);
            } else {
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
            body["requestId"] = if old == body {
                previous_id?
            } else {
                json!(request_id)
            };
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
            "chat.interrupt" => {}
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

pub fn rail(chat: &Chat) -> Html {
    html! {
        @if chat.threads().iter().any(|t|t.supervisor_for.is_none()) {
            h3 { "Chats" }
            @for t in chat.threads().iter().filter(|t|t.supervisor_for.is_none()) {
                button.row data-action="chat.open" data-id=(t.id) aria-current=(chat.open && chat.selected.as_deref()==Some(&t.id))
                    aria-description=(format!("{} · {}",name(&t.provider),t.status)) title=(t.title) {
                    span dir="auto" { (t.title) }
                    i data-state=(t.status) aria-hidden="true" {}
                }
            }
            h3 { "Missions" }
        }
    }
}

pub fn history(chat: &Chat) -> Html {
    html! {
        @if let Some(t)=chat.thread() {
            @for m in &t.messages {
                @match m.role.as_str() {
                    "user" => { p.objective dir="auto" { (m.text) } }
                    "assistant" => { div.answer { strong { (name(&t.provider)) } p dir="auto" { (m.text) } } }
                    "peer" => { (relay::peer_message(chat,&m.text)) }
                    "tool" => { details.tool { summary { "Tool activity" } code { (m.text) } } }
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
pub fn controls(chat: &Chat, w: &Workspace) -> Html {
    let thread = chat.thread();
    let provider = chat.provider();
    html! {
        @if let Some(t)=thread {
            div.chat-state {
                strong { (name(&t.provider)) }
                @if let Some(model)=&t.model { span { (model) } }
                @if let Some(effort)=&t.effort { span { (effort) } }
                span.status data-state=(t.status) role="status" { @if t.stopping {"Stopping…"} @else { (t.status) } }
                @if t.active() {
                    button.stop data-action="chat.interrupt" disabled[t.stopping || chat.pending] { (icon("M6 6h12v12H6z")) "Stop turn" }
                }
            }
            @if let Some(pin)=&t.cockpit_pin {
                details.identities {
                    summary { "Cockpit · Native Codex" }
                    p { "Requested " code { (pin["requested"].as_str().unwrap_or("Unknown")) } }
                    p { "Effective " code { (pin["effective"].as_str().unwrap_or("Unknown")) } }
                    @if let Some(at)=pin["observedAt"].as_u64() { small { "Pinned " (at) " UTC (s)" } }
                }
            }
            @if let Some(a)=t.approval.as_ref().filter(|_| t.status=="approval" && !t.stopping) {
                section.approval aria-label="Provider approval" {
                    strong { "Waiting for approval" }
                    pre { (a.description) }
                    div { button data-action="chat.decline" disabled[chat.pending] { "Decline" }
                          button.primary data-action="chat.allow" disabled[chat.pending] { "Approve once" } }
                }
            }
        }
        @if chat.selected.is_none() || thread.is_some_and(|t|t.status=="completed") {
            form.composer.chat-composer data-action="chat.send" {
                textarea #message rows="3" required maxlength="65536" aria-label="Chat message"
                    placeholder="Ask a question or describe a change…" { (chat.drafts.get(&chat.selected).map_or("",String::as_str)) }
                div.chat-options {
                    @if thread.is_none() {
                        select #chat-provider aria-label="Provider" {
                            @for p in chat.snapshot.iter().flat_map(|d| &d.providers) {
                                option value=(p.provider) selected[chat.route.is_none() && provider==Some(p)] {
                                    (name(&p.provider)) @if !p.available { " · Unavailable" }
                                }
                            }
                            @if chat.route.is_some() || route_models(w).next().is_some() {
                                option value="cockpit" selected[chat.route.is_some()] { "Codex via Cockpit" }
                            }
                        }
                        @if chat.route.is_some() {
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
                            select #chat-effort aria-label="Reasoning effort" {
                                option value="" { "Default effort" }
                                @for level in route_models(w).filter(|m|m["id"]==chat.model).flat_map(efforts) {
                                    option value=(level) selected[level==chat.effort] { (level) }
                                }
                            }
                        } @else {
                        input #chat-model list="chat-models" maxlength="256" aria-label="Model ID" title="Specify a native model ID or leave blank to use the CLI default" value=(chat.model) placeholder="CLI default" autocomplete="off" spellcheck="false";
                        datalist #chat-models {
                            @for (id, label) in crate::choices::catalog(w.router.as_ref()) {
                                option value=(id) { (label) }
                            }
                        }
                        select #chat-effort aria-label="Reasoning effort" {
                            option value="" { "Default effort" }
                            @for level in ["low","medium","high"] { option value=(level) selected[chat.effort==level] { (level) } }
                        }
                        }
                    }
                    kbd aria-hidden="true" { "Ctrl + Enter" }
                    button.primary aria-label="Send message" title="Send message (Ctrl or ⌘ + Enter)" disabled[!chat.can_send() || !route_valid(chat,w)] {
                        (icon("M12 20V4 M5 11l7-7 7 7"))
                    }
                }
            }
            @if !route_valid(chat,w) {
                small.warning { "Choose a current Cockpit model and supported effort. Existing sessions keep their pinned route." }
                button data-action="router" { "Check Cockpit" }
            } @else if let Some(p)=provider {
                small #provider-note { (p.detail) }
            } @else if chat.error.is_none() {
                small role="status" { "Checking providers…" }
            }
        } @else if !thread.is_some_and(Thread::active) {
            div.title.run-controls { small { "This session cannot continue." } button data-action="chat.new" { "New chat" } }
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
                @if let Some(n)=&s.notice { p.warning role="alert" { (n) } }
                div #chat-history { (history(chat)) }
            }
        }
        div.dock.chat-dock data-new=(new) {
            div #updates role="status" {}
            p #busy role="status" {}
            div #chat-error role="alert" {
                @if let Some(m)=&chat.error { (m) " " button data-action="chat.refresh" { "Refresh chats" } }
            }
            div #chat-controls { (controls(chat,w)) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routed_chat_never_falls_back_to_a_direct_or_removed_model() {
        let mut c = active();
        c.route = Some("pool".into());
        c.model = "model%3Aβ".into();
        c.effort = "high".into();
        let mut w = Workspace {
            router: Some(
                json!({"instanceId":"pool","execution":"native_codex","catalog":{"stale":false,"data":[
            {"id":"model%3Aβ","capabilities":["completion","tools"],"reasoningEfforts":["high"]}]},"quota":{"stale":false}}),
            ),
            ..Default::default()
        };
        assert!(route_valid(&c, &w));
        assert_eq!(
            c.command("p", "chat.send", "Hi", "1").unwrap()["routerInstanceId"],
            "pool"
        );
        c.effort = "xhigh".into();
        assert!(!route_valid(&c, &w));
        c.effort.clear();
        w.router.as_mut().unwrap()["catalog"]["data"] = json!([]);
        assert!(!route_valid(&c, &w));
        assert!(controls(&c, &w).into_string().contains("Unavailable"));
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
    fn retries_keep_identity_and_only_completed_sessions_resume() {
        let mut c = active();
        let send = |c: &mut Chat, id: &str| c.command("p", "chat.send", "Hi", id).unwrap();
        assert_eq!(send(&mut c, "one"), send(&mut c, "two"));
        c.model = "other".into();
        assert_eq!(send(&mut c, "three")["requestId"], "three");
        c.selected = Some("t%3Aβ".into());
        assert!(c.command("p", "chat.send", "Hi", "four").is_none());
        let decision = c.command("p", "chat.decline", "", "").unwrap();
        assert_eq!(
            decision,
            json!({"projectId":"p","threadId":"t%3Aβ","turnId":"turn1","allow":false,"id":"exact"})
        );
        assert!(!history(&c).into_string().contains("<script>"));
        assert!(!controls(&c, &Workspace::default())
            .into_string()
            .contains("<img>"));
        c.snapshot.as_mut().unwrap().threads[0].stopping = true;
        assert!(c.command("p", "chat.allow", "", "").is_none());
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.stopping = false;
        t.status = "completed".into();
        assert_eq!(
            send(&mut c, "four"),
            json!({"projectId":"p","threadId":"t%3Aβ","provider":"codex","prompt":"Hi","requestId":"four"})
        );
    }
}
