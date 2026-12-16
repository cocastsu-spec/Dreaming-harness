//! Operator-only role routing. An alias is a selector, never an authority or
//! a new execution role. Mission mail remains advisory at the next legal turn.
use super::*;
use dreaming_ui_contract::MissionRow;
use std::collections::BTreeSet;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Lead {},
    Peer {
        #[serde(rename = "taskId")]
        task_id: String,
    },
    Supervisor {},
    Alias {
        name: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Alias {
    name: String,
    target: Target,
}

// Compare exact, unnormalized names. No reserved-role shadowing, ambiguous
// mappings or chains that could resolve differently after a grant change.
pub(super) fn validate_aliases(c: &Config, m: Option<&MissionRow>) -> Result<(), Error> {
    let invalid = || Error::Rejected("Use unique lowercase aliases for selected roles.");
    if c.role_aliases_v1.len() > 64 {
        return Err(invalid());
    }
    let mut names = BTreeSet::new();
    for a in &c.role_aliases_v1 {
        if a.name.len() > 48
            || !a.name.starts_with(|b: char| b.is_ascii_lowercase())
            || !a
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            || matches!(
                a.name.as_str(),
                "lead" | "peer" | "supervisor" | "reviewer" | "external"
            )
            || !names.insert(&a.name)
        {
            return Err(invalid());
        }
        if !matches!(a.target, Target::Supervisor {}) {
            a.target
                .worker(c, m.ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
        }
    }
    Ok(())
}

impl Target {
    fn resolve<'a>(&'a self, c: &'a Config) -> Result<&'a Self, Error> {
        let Self::Alias { name } = self else {
            return Ok(self);
        };
        let mut matches = c.role_aliases_v1.iter().filter(|a| a.name == *name);
        let found = matches.next().ok_or(Error::Conflict)?;
        if matches.next().is_some() || matches!(found.target, Self::Alias { .. }) {
            return Err(Error::Conflict);
        }
        Ok(&found.target)
    }

    fn worker<'a>(
        &'a self,
        c: &Config,
        m: &'a MissionRow,
    ) -> Result<(&'a str, Option<&'a str>), Error> {
        let (actor, task) = match self {
            Self::Lead {} => (m.lead.as_str(), None),
            Self::Peer { task_id } => {
                let t = peer(m, task_id).ok_or(Error::Conflict)?;
                (t, Some(task_id.as_str()))
            }
            _ => return Err(Error::Conflict),
        };
        if actor.is_empty() || !c.actors.iter().any(|a| a == actor) {
            return Err(Error::Conflict);
        }
        Ok((actor, task))
    }
}

fn peer<'a>(m: &'a MissionRow, id: &str) -> Option<&'a str> {
    let mut rows = m.tasks.iter().filter(|t| t.id == id);
    let t = rows.next()?;
    let actor = t.owner.as_deref()?;
    if rows.next().is_some()
        || actor == m.lead
        || !matches!(
            t.status.as_str(),
            "running"
                | "waiting"
                | "handback"
                | "reviewing"
                | "review_paused"
                | "revision_required"
        )
        || m.tasks.iter().any(|other| {
            other.id != id && other.owner.as_deref() == Some(actor) && other.status != "accepted"
        })
    {
        return None;
    }
    Some(actor)
}

fn live(m: &MissionRow) -> bool {
    matches!(m.status.as_str(), "planning" | "running" | "integrating")
        && m.execution.as_ref().is_some_and(|e| {
            e.error.is_none()
                && !e.phase.is_empty()
                && !e.phase.starts_with("blocked")
                && !matches!(
                    e.phase.as_str(),
                    "stopped" | "stopping" | "completed" | "declined" | "recovery"
                )
        })
}

pub(super) fn current_recipient(m: &MissionRow, task: Option<&str>, actor: &str) -> bool {
    live(m)
        && match task {
            Some(id) => peer(m, id) == Some(actor),
            None => m.lead == actor,
        }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Purpose {
    Help,
    Escalate,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    project_id: String,
    request_id: String,
    thread_id: String,
    generation: u64,
    mission_generation: Option<u64>,
    sender_turn_id: Option<String>,
    recipient_thread_id: String,
    target: Target,
    purpose: Purpose,
    prompt: String,
}

fn attachment<'a>(h: &'a History, q: &Request) -> Result<&'a Attachment, Error> {
    let mut found = h
        .relay
        .supervisors
        .iter()
        .filter(|a| a.config.thread_id == q.thread_id);
    let a = found.next().ok_or(Error::Conflict)?;
    if found.next().is_some()
        || !a.config.enabled
        || q.generation == 0
        || a.config.generation != q.generation
        || a.config.project_id != q.project_id
    {
        return Err(Error::Conflict);
    }
    if h.relay
        .supervisors
        .iter()
        .filter(|other| other.supervisor_thread_id == a.supervisor_thread_id)
        .count()
        != 1
    {
        return Err(Error::Conflict);
    }
    Ok(a)
}

pub(super) fn reserved(h: &History, id: &str) -> bool {
    h.relay.exchanges.iter().any(|e| {
        !e.done
            && e.sender == id
            && e.mission
                .as_ref()
                .is_some_and(|p| p.operator_turn_id.is_some())
    })
}

fn sender<'a>(h: &'a History, a: &Attachment, turn: &str) -> Result<&'a Thread, Error> {
    let mut threads = h.threads.iter().filter(|t| t.id == a.supervisor_thread_id);
    let t = threads.next().ok_or(Error::Conflict)?;
    if threads.next().is_some() {
        return Err(Error::Conflict);
    }
    if t.supervisor_for.as_ref() != Some(&a.config.thread_id)
        || t.mode != Mode::ReadOnly
        || t.cockpit_pin.is_some()
        || t.provider != a.config.provider
        || t.status != "completed"
        || t.stopping
        || t.approval.is_some()
        || h.active.contains_key(&t.turn_id)
        || turn.is_empty()
        || t.turn_id != turn
        || t.session.as_deref().is_none_or(str::is_empty)
    {
        return Err(Error::Conflict);
    }
    Ok(t)
}

// A newer session or attachment must not inherit an earlier operator request.
pub(super) fn still_bound(h: &History, e: &Exchange, p: &mission::Pending) -> bool {
    let Some(turn) = &p.operator_turn_id else {
        return true;
    };
    let mut found = h
        .relay
        .supervisors
        .iter()
        .filter(|a| a.supervisor_thread_id == e.sender);
    let Some(a) = found.next() else { return false };
    found.next().is_none()
        && a.config.enabled
        && a.config.allow_send
        && a.config.generation == e.generation
        && a.config.mission_id.as_ref() == Some(&p.mission)
        && a.config.actors.contains(&e.recipient)
        && sender(h, a, turn)
            .and_then(|t| endpoint(t, e.generation))
            .is_ok_and(|s| Some(&s) == p.sender.as_ref())
}

enum RequestEffect {
    Advice(String),
    Queue(Box<Exchange>),
}

fn resolve(
    h: &History,
    q: &Request,
    a: &Attachment,
    row: Option<&MissionRow>,
) -> Result<RequestEffect, Error> {
    let c = &a.config;
    if c.mission_id.as_deref() != row.map(|m| m.id.as_str())
        || q.mission_generation != row.map(|m| m.generation)
        || row.is_some_and(|m| matches!(m.status.as_str(), "stopping" | "stopped" | "completed"))
    {
        return Err(Error::Conflict);
    }
    let target = q.target.resolve(c)?;
    let label = match q.purpose {
        Purpose::Help => "help",
        Purpose::Escalate if !matches!(target, Target::Peer { .. }) => "escalation",
        Purpose::Escalate => return Err(Error::Rejected("Escalate to the Lead or Supervisor.")),
    };
    let text = format!("[operator {label}] {}", q.prompt);
    if q.prompt.trim().is_empty() || text.len() > 4096 || text.contains('\0') || safe(&text) != text
    {
        return Err(Error::Rejected(
            "Enter one short, non-sensitive role question.",
        ));
    }
    if matches!(target, Target::Supervisor {}) {
        if q.sender_turn_id.is_some()
            || q.recipient_thread_id != a.supervisor_thread_id
            || thread(h, &a.supervisor_thread_id)?.supervisor_for.as_ref() != Some(&c.thread_id)
        {
            return Err(Error::Conflict);
        }
        return Ok(RequestEffect::Advice(text));
    }
    let m = row.ok_or(Error::Conflict)?;
    if !c.allow_send || !live(m) {
        return Err(Error::Conflict);
    }
    let (actor, task) = target.worker(c, m)?;
    let source = sender(h, a, q.sender_turn_id.as_deref().ok_or(Error::Conflict)?)?;
    if actor != q.recipient_thread_id
        || source.id == actor
        || h.relay
            .exchanges
            .iter()
            .any(|e| !e.done && e.sender == source.id)
    {
        return Err(Error::Conflict);
    }
    let id = crate::key()?;
    let e = Exchange {
        sender: source.id.clone(),
        recipient: actor.into(),
        generation: c.generation,
        mission: Some(mission::Pending {
            mission: m.id.clone(),
            generation: m.generation,
            task: task.map(str::to_owned),
            sender: Some(endpoint(source, c.generation)?),
            operator_turn_id: Some(source.turn_id.clone()),
            question: Some(dreaming_providers::Message {
                message_id: id.clone(),
                correlation_id: id.clone(),
                idempotency_key: id,
                causation_id: None,
                reply_to: None,
                created_at_ms: now(),
                payload: Payload::Question(text),
            }),
        }),
        turn: None,
        offset: 0,
        route: None,
        seq: None,
        delivery: None,
        done: false,
    };
    if !e.authorized(h) {
        return Err(Error::Conflict);
    }
    Ok(RequestEffect::Queue(Box::new(e)))
}

pub(super) async fn send(State(host): State<Host>, Json(q): Json<Request>) -> Response {
    run(host, move |host, h| {
        let Some(digest) = validate(h, host, &q.project_id, &q.request_id, "role-v1", &q)? else {
            return Ok(host.native.snapshot(h));
        };
        let a = attachment(h, &q)?;
        // Use the same lock order as mission::receive. Keep the Mission fence
        // through the queue write so Stop cannot race admission.
        let mut owner = host.service.lock().map_err(|_| Error::Invalid)?;
        let row = a
            .config
            .mission_id
            .as_ref()
            .map(|_| mission_row(&owner, &a.config))
            .transpose()?;
        let effect = resolve(h, &q, a, row.as_ref())?;
        let mut next = h.clone();
        next.receipts.insert(q.request_id, digest);
        match effect {
            RequestEffect::Advice(text) => {
                // prepare rechecks the Supervisor and reads the live Mission.
                drop(owner);
                let job = prepare(host, &mut next, &a.supervisor_thread_id, text, "user")?;
                persist(host, &next)?;
                *h = next;
                job.launch(host, h);
            }
            RequestEffect::Queue(e) => {
                next.relay.exchanges.push(*e);
                owner.store.chat_write(&next)?;
                *h = next;
                host.native.changes.send_replace(());
            }
        }
        Ok(host.native.snapshot(h))
    })
    .await
}

#[cfg(test)]
mod tests;
