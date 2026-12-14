//! Consume an admitted SLP intent and a freshly resolved launch payload. The
//! owner resolves policy and body digests; this adapter checks the selected
//! scope a second time before handing bytes to the host's transport.
use super::{Phase, ProviderSession};
use crate::{protocol, valid, Dispatch, ProviderError as Error, SendPermit};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;

/// Construct only in the host from a single approved LaunchPayload. Pass the
/// exact JSON projections of its scope and pin and the additional_context bytes.
/// The epoch and worktree are independently resolved from current host state.
pub struct LaunchInput<'a> {
    pub scope: &'a Value,
    pub pin: &'a Value,
    pub context_epoch: u64,
    pub worktree: &'a str,
    pub additional_context: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct LaunchPin {
    kind: String,
    profile_id: String,
    profile_version: u64,
    digest: String,
    worktree: String,
    context_epoch: u64,
    actor: String,
    mission_id: String,
    model: String,
}

/// Single-use. Never store frame contents in a transcript, retry queue or log.
/// The separately persisted session contains only the launch identity and pins.
pub struct PreparedTurn {
    permit: SendPermit,
    pin: LaunchPin,
    frame: Dispatch,
}

fn field<'a>(object: &'a Value, key: &str) -> Result<&'a str, Error> {
    object[key]
        .as_str()
        .filter(|v| valid(v))
        .ok_or(Error::Invalid)
}

fn authorized_intent(
    kind: &str,
    payload: &Value,
    permit: &SendPermit,
    launch: &LaunchInput<'_>,
) -> Result<(LaunchPin, Value), Error> {
    let (role, recipient) = match kind {
        "lead.plan" => ("lead", payload),
        "engineer.start" | "engineer.continue" | "engineer.revise"
            if payload["role"] == "engineer" =>
        {
            ("engineer", payload)
        }
        "review.start" | "integration.review" => ("reviewer", &payload["reviewer"]),
        "integration.stage" | "integration.revise" => ("engineer", &payload["writer"]),
        _ => return Err(Error::Unsupported),
    };
    let actor = if role == "lead" {
        &payload["lead"]
    } else {
        &recipient["actor"]
    };
    if actor != &permit.actor
        || payload["mission_id"] != permit.mission_id
        || recipient["manifest"] != *launch.pin
        || launch.pin["manifest_digest"] != permit.manifest_digest
        || !valid(launch.worktree)
        || (role != "lead" && recipient["worktree"] != launch.worktree)
    {
        return Err(Error::Denied);
    }
    if launch.scope["injection"] != "additional_context" || permit.model == "unavailable" {
        return Err(Error::Unsupported);
    }
    let binding = &permit.binding;
    let expected = json!({"actor":permit.actor,"role":role,"mission_id":permit.mission_id,
        "provider":binding.provider,"instance_id":binding.instance_id,"thread_id":binding.thread_id,
        "session_id":binding.session_id,"generation":permit.generation,"context_epoch":launch.context_epoch,
        "model":permit.model,"injection":"additional_context"});
    if launch.scope != &expected {
        return Err(Error::Stale);
    }
    let pin = LaunchPin {
        kind: kind.into(),
        profile_id: field(launch.pin, "profile_id")?.into(),
        profile_version: launch.pin["profile_version"]
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or(Error::Invalid)?,
        digest: permit.manifest_digest.clone(),
        worktree: launch.worktree.into(),
        context_epoch: launch.context_epoch,
        actor: permit.actor.clone(),
        mission_id: permit.mission_id.clone(),
        model: permit.model.clone(),
    };
    // Project only task material. In particular, prior reviewer's profile and
    // worktree and any incidental host metadata are not instructions to the next actor.
    let mut data =
        json!({"kind":kind,"mission_id":permit.mission_id,"generation":permit.generation});
    if !kind.starts_with("integration.") && role != "lead" {
        for key in ["task_id", "assignment_id", "attempt_id"] {
            data[key] = json!(field(payload, key)?);
        }
    }
    if role != "lead" {
        if !payload["criteria"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
        {
            return Err(Error::Invalid);
        }
        data["criteria"] = payload["criteria"].clone();
        let key = if kind.starts_with("integration.") {
            "inputs"
        } else {
            "dependencies"
        };
        if !payload[key].is_object() {
            return Err(Error::Invalid);
        }
        data[key] = payload[key].clone();
    }
    if role == "lead" || kind.starts_with("engineer.") {
        let key = if role == "lead" { "objective" } else { "text" };
        data["objective"] = json!(payload[key]
            .as_str()
            .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
            .ok_or(Error::Invalid)?);
    }
    if role == "reviewer" {
        let artifact = &payload["candidate"];
        let sha = field(artifact, "commit")?;
        if !matches!(sha.len(), 40 | 64)
            || !sha
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || !protocol::pinned_digest(field(artifact, "digest")?)
        {
            return Err(Error::Invalid);
        }
        data["candidate"] = json!({"commit":sha,"digest":artifact["digest"]});
    }
    if kind.ends_with(".revise")
        || (kind == "engineer.continue" && !payload["prior_review"].is_null())
    {
        let decision = &payload["prior_review"]["decision"];
        if decision["verdict"] != "request_changes" {
            return Err(Error::Invalid);
        }
        data["finding"] = json!(decision["finding"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
            .ok_or(Error::Invalid)?);
    }
    Ok((pin, data))
}

impl ProviderSession {
    /// Host validates active provider capabilities, enforced tool policy, quota,
    /// working directory and all content digests before creating LaunchInput.
    /// Send the pinned context on every continuation rather than assuming the
    /// provider retained its previous instructions across reset or reconnect.
    pub fn begin_with_context(
        kind: &str,
        intent_id: &str,
        generation: u64,
        payload: &Value,
        permit: &SendPermit,
        launch: &LaunchInput<'_>,
    ) -> Result<(Self, PreparedTurn), Error> {
        protocol::validate(intent_id, generation, payload, permit)?;
        let (pin, data) = authorized_intent(kind, payload, permit, launch)?;
        let context = launch.additional_context;
        if context.len() > 1_048_576 || context.contains(['\n', '\r', '\0']) {
            return Err(Error::Invalid);
        }
        let parsed: Value = serde_json::from_str(context).map_err(|_| Error::Invalid)?;
        if !parsed["prompt"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
            || !parsed["skills"].as_array().is_some_and(|skills| {
                skills.iter().all(|s| {
                    field(s, "id").is_ok()
                        && field(s, "version").is_ok()
                        && s["content"]
                            .as_str()
                            .is_some_and(|body| !body.trim().is_empty())
                })
            })
        {
            return Err(Error::Invalid);
        }
        let message = format!("{context}\n\n{data}");
        if message.len() > 2_097_152 {
            return Err(Error::Invalid);
        }
        let frame =
            protocol::continuation(&permit.binding, intent_id, &message, &permit.model, None)?;
        let mut session = Self::starting(permit);
        session.launch = Some(pin.clone());
        Ok((
            session,
            PreparedTurn {
                permit: permit.clone(),
                pin,
                frame,
            },
        ))
    }
}

impl PreparedTurn {
    /// Only Claude's fixed continuation argv. The owner selects the executable.
    pub fn argv(&self) -> Option<&[String]> {
        match &self.frame {
            Dispatch::Codex { .. } => None,
            Dispatch::Claude { argv, .. } => Some(argv),
        }
    }

    fn matches(&self, session: &ProviderSession) -> bool {
        session.binding == self.permit.binding
            && session.intent_id == self.permit.intent_id
            && session.launch.as_ref() == Some(&self.pin)
            && session.turn_id.is_none()
            && !session.handoff_attempted
    }

    /// For use inside the serialized owner's durable dispatch callback only.
    /// The writer must be the admitted binding's immediate, bounded transport,
    /// not a deferred queue. On any I/O error reconcile; never retry blindly.
    /// Success means bytes written and flushed, not model consumption.
    pub fn handoff(
        self,
        session: &mut ProviderSession,
        current: &SendPermit,
        current_epoch: u64,
        writer: &mut impl Write,
    ) -> Result<(), Error> {
        if !self.matches(session)
            || self.permit != *current
            || current.generation != session.generation
            || current_epoch != self.pin.context_epoch
            || session.phase != Phase::Starting
        {
            return Err(Error::Stale);
        }
        let data = match self.frame {
            Dispatch::Codex { request } => request,
            Dispatch::Claude { stdin, .. } => stdin,
        };
        let mut bytes = serde_json::to_vec(&data).map_err(|_| Error::Invalid)?;
        bytes.push(b'\n');
        // Reject a duplicate in-memory builder as well as consuming this one.
        // The store claim, not this volatile bit, fences a crash during the write.
        session.handoff_attempted = true;
        writer
            .write_all(&bytes)
            .and_then(|_| writer.flush())
            .map_err(|_| Error::Unknown)
    }

    /// Only a still-owned, unused handoff plus the matching durable cancellation
    /// can prove no send. A lost token, failed write, or missing turn can't.
    pub fn cancelled_before_write(
        self,
        session: &mut ProviderSession,
        cancelled_intent: &str,
    ) -> Result<(), Error> {
        if !self.matches(session)
            || session.phase != Phase::Fenced
            || self.permit.intent_id != cancelled_intent
            || self.permit.generation.checked_add(1) != Some(session.generation)
        {
            return Err(Error::Stale);
        }
        session.phase = Phase::Stopped;
        Ok(())
    }
}
