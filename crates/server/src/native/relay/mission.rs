//! Role sessions are ephemeral. Keep an addressed question pending until the
//! worker has negotiated the session. No independent role turn is launched.
use super::*;
use crate::orchestration::Mail;
use dreaming_slp::Mission;
use std::sync::Weak;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Pending {
    pub mission: String,
    pub generation: u64,
    pub task: Option<String>,
    pub question: Option<dreaming_providers::Message>,
    #[serde(default)]
    pub sender: Option<Endpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_turn_id: Option<String>,
}

pub(super) fn receive(
    history: &Weak<Mutex<History>>,
    service: &Weak<Mutex<Service>>,
    m: &Mission,
    actor: &str,
    event: Mail<'_>,
) -> Option<String> {
    let history = history.upgrade()?;
    let mut h = history.lock().ok()?;
    let i = h.relay.exchanges.iter().position(|e| {
        e.recipient == actor
            && e.authorized(&h)
            && e.mission.as_ref().is_some_and(|p| {
                p.mission == m.id() && p.generation == m.generation() && p.question.is_some()
            })
    })?;
    let service = service.upgrade()?;
    let mut owner = service.lock().ok()?;
    let current = owner
        .view()
        .ok()?
        .missions
        .into_iter()
        .find(|row| row.id == m.id())?;
    let pending = h.relay.exchanges[i].mission.as_ref()?;
    let current_task = pending.task.as_deref();
    if pending.operator_turn_id.is_some()
        && !roles::current_recipient(&current, current_task, actor)
    {
        return None;
    }
    if current_task.is_some_and(|id| {
        !current
            .tasks
            .iter()
            .any(|t| t.id == id && t.owner.as_deref() == Some(actor))
    }) || current_task.is_none() && current.lead != actor
        || current.generation != m.generation()
        || matches!(
            current.status.as_str(),
            "stopping" | "stopped" | "completed"
        )
    {
        return None;
    }
    let (next, output) = transition(&h, i, event)?;
    owner.store.chat_write(&next).ok()?;
    *h = next;
    output
}

pub(super) fn transition(
    h: &History,
    i: usize,
    event: Mail<'_>,
) -> Option<(History, Option<String>)> {
    let mut next = h.clone();
    let mut e = next.relay.exchanges[i].clone();
    if !e.authorized(h) {
        return None;
    }
    let actor = e.recipient.clone();
    let pending = e.mission.as_ref()?;
    if !roles::still_bound(h, &e, pending) {
        return None;
    }
    let mut output = None;
    if let Mail::Delivered(session) | Mail::Completed(session, _) | Mail::Failed(session) = &event {
        if e.delivery.as_ref()?.route.recipient.binding.session_id != *session {
            return None;
        }
    }
    match event {
        Mail::Claim(session) if e.delivery.is_none() => {
            let question = pending.question.clone()?;
            let sender = pending.sender.clone()?;
            let route = Route {
                sender,
                recipient: Endpoint {
                    actor: actor.clone(),
                    generation: pending.generation,
                    link_origin: None,
                    binding: Binding {
                        provider: Provider::Codex,
                        instance_id: "codex".into(),
                        session_id: session.into(),
                        thread_id: session.into(),
                    },
                },
                conversation: question.message_id.clone(),
                mission: Some(pending.mission.clone()),
                task: pending.task.clone(),
            };
            let receipt = next
                .relay
                .mailbox
                .enqueue(&grant(&route), question.clone(), question.created_at_ms)
                .ok()?;
            let delivery = next
                .relay
                .mailbox
                .claim(&grant(&route), receipt.seq, Activity::Idle)
                .ok()??;
            output=Some(json!({"type":"untrusted_peer_message","sender":e.sender,"messageId":question.message_id,"payload":question.payload}).to_string());
            e.delivery = Some(delivery);
            e.route = Some(route);
            e.seq = Some(receipt.seq);
        }
        Mail::Delivered(_) => {
            next.relay
                .mailbox
                .acknowledge(e.delivery.as_ref()?, Outcome::Delivered, now())
                .ok()?;
        }
        Mail::Failed(_) if e.delivery.is_some() => e.cancel(&mut next.relay.mailbox),
        Mail::Completed(_, answer) => {
            let d = e.delivery.as_ref()?;
            next.relay
                .mailbox
                .acknowledge(d, Outcome::Consumed, now())
                .ok()?;
            let to = next.threads.iter_mut().find(|t| t.id == e.sender)?;
            if let Some(text) =
                answer.filter(|t| !t.trim().is_empty() && safe(t) == *t && t.len() <= 4096)
            {
                let mut route = d.route.clone();
                std::mem::swap(&mut route.sender, &mut route.recipient);
                let id = crate::key().ok()?;
                let reply = dreaming_providers::Message {
                    message_id: id.clone(),
                    idempotency_key: id,
                    correlation_id: d.message.correlation_id.clone(),
                    causation_id: Some(d.message.message_id.clone()),
                    reply_to: Some(d.message.message_id.clone()),
                    payload: Payload::Reply(text.into()),
                    created_at_ms: now(),
                };
                let receipt = next
                    .relay
                    .mailbox
                    .enqueue(&grant(&route), reply, now())
                    .ok()?;
                let delivered = next
                    .relay
                    .mailbox
                    .claim(&grant(&route), receipt.seq, Activity::Idle)
                    .ok()??;
                to.message("peer", format!("{actor} · {text}"));
                next.relay
                    .mailbox
                    .acknowledge(&delivered, Outcome::Delivered, now())
                    .ok()?;
            } else {
                to.message(
                    "system",
                    format!("{actor} completed the role turn without a shareable answer."),
                );
            }
            e.done = true;
        }
        _ => return None,
    }
    next.relay.exchanges[i] = e;
    Some((next, output))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_claim_and_one_session_bound_reply_with_no_cross_scope_or_replay() {
        let config:Config=serde_json::from_value(json!({
            "projectId":"p","requestId":"test","threadId":"mission:m","missionId":"m","provider":"codex",
            "systemPrompt":"supervise","enabled":true,"observeTranscript":false,"observeFiles":false,
            "observeTools":false,"allowSend":true,"generation":7,"actors":["engineer"]
        })).unwrap();
        let sender:Thread=serde_json::from_value(json!({"id":"supervisor","provider":"codex","title":"Private",
            "status":"completed","turnId":"s","session":"source","messages":[],"stopping":false,"supervisorFor":"mission:m"})).unwrap();
        let question = dreaming_providers::Message {
            message_id: "q".into(),
            correlation_id: "q".into(),
            idempotency_key: "key".into(),
            reply_to: None,
            causation_id: None,
            created_at_ms: now(),
            payload: Payload::Question("What is ready?".into()),
        };
        let mut h = History::default();
        h.relay.supervisors.push(Attachment {
            config,
            supervisor_thread_id: sender.id.clone(),
            history_start: 0,
            observations: vec![],
        });
        h.relay.exchanges.push(Exchange {
            sender: sender.id.clone(),
            recipient: "engineer".into(),
            generation: 7,
            mission: Some(Pending {
                mission: "m".into(),
                generation: 2,
                task: Some("task".into()),
                question: Some(question),
                sender: Some(endpoint(&sender, 7).unwrap()),
                operator_turn_id: None,
            }),
            turn: None,
            offset: 0,
            route: None,
            seq: None,
            delivery: None,
            done: false,
        });
        h.threads.push(sender);
        let mut denied = h.clone();
        denied.relay.supervisors[0].config.actors.clear();
        assert!(transition(&denied, 0, Mail::Claim("role")).is_none());
        let (claimed, body) = transition(&h, 0, Mail::Claim("role")).unwrap();
        assert!(body.unwrap().contains("What is ready?"));
        assert!(transition(&claimed, 0, Mail::Claim("duplicate")).is_none());
        assert!(transition(&claimed, 0, Mail::Delivered("other")).is_none());
        let (delivered, _) = transition(&claimed, 0, Mail::Delivered("role")).unwrap();
        let mut revoked = delivered.clone();
        revoked.relay.supervisors[0].config.enabled = false;
        assert!(transition(&revoked, 0, Mail::Completed("role", Some("late"))).is_none());
        assert!(transition(
            &delivered,
            0,
            Mail::Completed("other", Some("other answer"))
        )
        .is_none());
        let (reply, _) = transition(
            &delivered,
            0,
            Mail::Completed("role", Some("Ready for review.")),
        )
        .unwrap();
        assert_eq!(reply.relay.inbox()[0]["stage"], "replied");
        assert_eq!(reply.relay.inbox()[1]["replyTo"], "q");
        assert_eq!(reply.threads[0].messages[0].role, "peer");
        assert!(transition(&reply, 0, Mail::Completed("role", Some("again"))).is_none());
        let mut restored: History =
            serde_json::from_slice(&serde_json::to_vec(&claimed).unwrap()).unwrap();
        restored.relay.recover();
        assert_eq!(restored.relay.inbox()[0]["stage"], "unknown");
        assert!(transition(&restored, 0, Mail::Claim("role")).is_none());
    }
}
