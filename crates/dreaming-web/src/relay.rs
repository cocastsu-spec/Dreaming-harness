//! Private conversations are keyed by source and generation, never by title.
use super::*;
use maud::{html, Html};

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
    s.chat
        .threads()
        .iter()
        .find(|t| t.supervisor_for.as_deref() == source(s) && a["supervisorThreadId"] == t.id)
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
    let (kind, body) = if let Some(question) = envelope["payload"]["question"].as_str() {
        ("Question", question)
    } else if let Some(reply) = envelope["payload"]["reply"].as_str() {
        ("Reply", reply)
    } else {
        ("Message", raw)
    };
    html! {
        div.answer.peer-message {
            strong { (kind) @if !title.is_empty() { " from " (title) } }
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
fn inbox(s: &Session, id: &str) -> Html {
    let messages = s
        .chat
        .snapshot
        .iter()
        .flat_map(|d| &d.inbox)
        .filter(|v| v["recipientThreadId"] == id || v["senderThreadId"] == id);
    html! {
        @for m in messages {
            article {
                div.title { strong { (actor_name(s,text(&m["senderThreadId"]))) " → " (actor_name(s,text(&m["recipientThreadId"]))) }
                    small { (text(&m["stage"])) } }
                p { (text(&m["text"])) }
                details { summary { "Delivery receipt" }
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
}
fn exchange(s: &Session, sender: &chat::Thread, supervisor: bool) -> Html {
    let a = attachment(s);
    let d = s.chat.snapshot.as_ref();
    let mut recipients = Vec::new();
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
                            recipients.push((actor, actor));
                        }
                    }
                }
            } else if let Some(t) = s
                .chat
                .thread()
                .filter(|t| t.cockpit_pin.is_none() && (t.active() || t.status == "completed"))
            {
                recipients.push((&t.id, &t.title));
            }
        }
    } else if sender.cockpit_pin.is_none() {
        for t in s.chat.threads().iter().filter(|t| {
            t.id != sender.id
                && !t.archived
                && t.supervisor_for.is_none()
                && t.cockpit_pin.is_none()
                && !t.stopping
                && (t.active() || t.status == "completed")
        }) {
            recipients.push((&t.id, &t.title));
        }
        if d.is_some_and(|d| d.external_available) {
            recipients.push(("external", "Connected external harness"));
        }
    }
    let key = if supervisor { "advice" } else { "peer" };
    html! {
        @if !recipients.is_empty() && (supervisor || sender.status=="completed") {
            form data-action=(format!("relay.{key}")) {
                label { "Recipient"
                    select id=(format!("{key}-recipient")) required {
                        option value="" selected disabled { "Select a recipient" }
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
                @else { "Complete this chat and connect a second native session to exchange messages." } }
        }
        (inbox(s,&sender.id))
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
                        div data-role=(m.role) { strong { (m.role) } p { (m.text) } }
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
            @if let Some(chat)=s.chat.thread() {
                details #relay-peers {
                    summary { "Agent messages" }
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
}
