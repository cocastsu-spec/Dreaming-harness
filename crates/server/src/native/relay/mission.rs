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
    if current.generation != m.generation()
        || matches!(
            current.status.as_str(),
            "stopping" | "stopped" | "completed"
        )
    {
        return None;
    }
    let mut next = h.clone();
    let mut e = next.relay.exchanges[i].clone();
    let pending = e.mission.as_ref()?;
    let mut output = None;
    if let Mail::Delivered(session) | Mail::Completed(session, _) | Mail::Failed(session) = &event {
        if e.delivery.as_ref()?.route.recipient.binding.session_id != *session {
            return None;
        }
    }
    match event {
        Mail::Claim(session) if e.delivery.is_none() => {
            let question = pending.question.clone()?;
            let sender = endpoint(thread(&next, &e.sender).ok()?, e.generation).ok()?;
            let route = Route {
                sender,
                recipient: Endpoint {
                    actor: actor.into(),
                    generation: m.generation(),
                    link_origin: None,
                    binding: Binding {
                        provider: Provider::Codex,
                        instance_id: "codex".into(),
                        session_id: session.into(),
                        thread_id: session.into(),
                    },
                },
                conversation: question.message_id.clone(),
                mission: Some(m.id().into()),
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
    owner.store.chat_write(&next).ok()?;
    *h = next;
    output
}
