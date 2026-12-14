//! Outbound, one-shot T3 PeerMcpClient.call adapter (ec6317f6). The trusted
//! transport owns authentication, session negotiation and delivery; this code
//! cannot dial a peer or select a different tool. No authority comes from JSON.
use super::{Delivery, Grant, Mailbox, Outcome, Payload, Receipt, Stage};
use crate::{valid, ProviderError as Error};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Public T3 addresses resolved independently of private provider bindings.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    pub environment_id: String,
    pub thread_id: String,
}

fn identifier(value: &str) -> bool {
    // T3 contracts trim; do not silently alias distinct opaque local IDs.
    valid(value)
        && value.trim() == value
        && !value.starts_with('\u{feff}')
        && !value.ends_with('\u{feff}')
}

/// Authenticated host projection only. Rotate channel_ref on credential or
/// origin change. Never store a bearer token here. link_id is the paired origin.
/// Only expose an enabled, live local caller and its permitted linked target.
#[derive(Clone, PartialEq, Eq)]
pub struct Pair {
    pub owner_id: String,
    pub channel_ref: String,
    pub link_id: String,
    pub source: Address,
    pub target: Address,
}

/// Extracted from the resolved T3 ExecutionEnvironmentCapabilities. These
/// advertisements may narrow authorization, never create a pairing or grant.
#[derive(Clone, Copy, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub peer_links: bool,
    pub mcp_mode_limit_header: bool,
    pub link_fence: bool,
}

/// Fresh host authority on *every* operation. A T3 plan caller may not use this
/// to elevate its target, and a caller launched from a link may not forward.
#[derive(Clone)]
pub struct Access {
    pub pair: Pair,
    /// A current owner decision for this pair, route, body and attempt.
    pub approved_delivery: Option<Delivery>,
    pub enabled: bool,
    pub caller_is_local: bool,
    pub access: String,
    pub expires_at_ms: u64,
    pub capabilities: Capabilities,
}

impl Access {
    fn authorize(&self, d: &Delivery, now: u64) -> Result<(), Error> {
        let p = &self.pair;
        let r = &d.route;
        if self.approved_delivery.as_ref() != Some(d)
            || !self.enabled
            || !self.caller_is_local
            || self.access != "approval-required"
            || now >= self.expires_at_ms
            || r.sender.link_origin.is_some()
            || r.recipient.link_origin.as_ref() != Some(&p.link_id)
            || p.source.environment_id == p.target.environment_id
            || [
                &p.owner_id,
                &p.channel_ref,
                &p.link_id,
                &p.source.environment_id,
                &p.source.thread_id,
                &p.target.environment_id,
                &p.target.thread_id,
            ]
            .iter()
            .any(|s| !identifier(s))
        {
            return Err(Error::Denied);
        }
        let c = self.capabilities;
        if !c.peer_links
            || !c.mcp_mode_limit_header
            || !c.link_fence
            || d.expected_turn.is_some()
            || matches!(d.message.payload, Payload::Handoff { .. })
        {
            return Err(Error::Unsupported);
        }
        Ok(())
    }
}

/// Host-only capability for an exact, owner-approved effect. Do not construct
/// on the basis of a peer request, sender header, profile or read permission.
pub struct Approval {
    pair: Pair,
    expires: u64,
    delivery: Delivery,
}

/// Serializable projection of the exact T3 client call, except its fixed
/// OrchestratorMcpThreadSendResult decoder. Private text; do not log.
#[derive(Serialize)]
#[serde(transparent)]
pub struct Call(serde_json::Value);

pub struct Pending {
    approval: Approval,
    digest: String,
}

impl Approval {
    pub fn from_owner_decision(access: &Access, now: u64) -> Result<Self, Error> {
        let approved = access.approved_delivery.as_ref().ok_or(Error::Denied)?;
        access.authorize(approved, now)?;
        Ok(Self {
            pair: access.pair.clone(),
            expires: access.expires_at_ms,
            delivery: approved.clone(),
        })
    }

    fn check(
        &self,
        current: &Access,
        grant: &Grant<'_>,
        mailbox: &Mailbox,
        now: u64,
    ) -> Result<(), Error> {
        current.authorize(&self.delivery, now)?;
        if current.pair != self.pair || now >= self.expires || grant.route != &self.delivery.route {
            return Err(Error::Denied);
        }
        mailbox.authorize(grant, &self.delivery.message)?;
        mailbox.verify(&self.delivery)?;
        Ok(())
    }

    /// Under the host's unique, durable dispatch fence. Hand to the *same*
    /// authenticated client immediately; do not retain/replay a Call. A lost
    /// response remains Unknown. No frame can be minted from an Unknown claim.
    pub fn forward(
        self,
        current: &Access,
        grant: &Grant<'_>,
        mailbox: &mut Mailbox,
        now: u64,
    ) -> Result<(Call, Pending), Error> {
        self.check(current, grant, mailbox, now)?;
        let d = &self.delivery;
        if mailbox.receipt(grant.route, d.seq)?.stage != Stage::Sending {
            return Err(Error::Stale);
        }
        let p = &self.pair;
        // PeerForwarding.scopedRequestId; namespace is a canonical versioned
        // tuple for this owner and direction. Neither the provider session nor
        // the local idempotency key crosses the link. Stable across reconnect.
        let namespace =
            serde_json::to_vec(&("dreaming-t3/1", &p.owner_id, &p.source, &p.target, &d.route))
                .map_err(|_| Error::Invalid)?;
        let digest = format!(
            "{:x}",
            Sha256::new()
                .chain_update(namespace)
                .chain_update(b"\n")
                .chain_update(d.message.idempotency_key.as_bytes())
                .finalize()
        );
        let m = &d.message;
        let text = json!({
            "causation_id":m.causation_id,"conversation":d.route.conversation,
            "correlation_id":m.correlation_id,"created_at_ms":m.created_at_ms,
            "message_id":m.message_id,"mission":d.route.mission,"payload":m.payload,
            "reply_to":m.reply_to,"task":d.route.task,"type":"untrusted_peer_message"
        })
        .to_string();
        if text.encode_utf16().count() > 120_000 {
            return Err(Error::Invalid);
        }
        let call = Call(json!({
            "environmentId":p.target.environment_id,
            "tool":"t3_thread_send",
            "arguments":{
                "threadId":p.target.thread_id,"mode":"queue","message":text,
                "clientRequestId":format!("fwd:{digest}")
            },
            "limits":{"runtimeMode":"approval-required","interactionMode":"plan"},
            "sender":{"environmentId":p.source.environment_id,"threadId":p.source.thread_id,"title":"Dreaming"}
        }));
        mailbox.acknowledge(d, Outcome::Unknown, now)?;
        Ok((
            call,
            Pending {
                approval: self,
                digest,
            },
        ))
    }
}

/// Endpoint intake only. Neither "started" nor "queued" is proof of model
/// consumption, successful execution or a reply. No remote link is exposed.
pub struct Intake {
    pub receipt: Receipt,
    pub run_id: String,
    pub queued: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendResult {
    thread_id: String,
    message_id: String,
    run_id: String,
    status: String,
    delivery: String,
    #[serde(rename = "link")]
    _link: Option<String>,
    #[serde(rename = "taskId")]
    _task_id: Option<String>,
}

impl Pending {
    /// Accept only the decoded success from this call on the pinned client.
    /// T3's message ID encodes its OAuth request namespace and the forwarded
    /// key. Validate the latter even for simultaneous calls to the same thread.
    pub fn observe(
        self,
        current: &Access,
        grant: &Grant<'_>,
        mailbox: &mut Mailbox,
        success: &[u8],
        now: u64,
    ) -> Result<Intake, Error> {
        self.approval.check(current, grant, mailbox, now)?;
        let d = &self.approval.delivery;
        if mailbox.receipt(grant.route, d.seq)?.stage != Stage::Unknown {
            return Err(Error::Stale);
        }
        if success.len() > 65536 {
            return Err(Error::Invalid);
        }
        let result: SendResult = serde_json::from_slice(success).map_err(|_| Error::Invalid)?;
        let suffix = format!(":thread-send:fwd%3A{}", self.digest);
        let client = result
            .message_id
            .strip_prefix("message:mcp:client%3A")
            .and_then(|id| id.strip_suffix(&suffix))
            .filter(|id| identifier(id) && !id.contains(':'));
        if client.is_none()
            || result.thread_id != current.pair.target.thread_id
            || !identifier(&result.run_id)
        {
            return Err(Error::Stale);
        }
        if !matches!(result.delivery.as_str(), "queued" | "started")
            || !matches!(
                result.status.as_str(),
                "queued" | "preparing" | "starting" | "running" | "waiting"
            )
        {
            return Err(Error::Unsupported);
        }
        Ok(Intake {
            receipt: mailbox.acknowledge(d, Outcome::Delivered, now)?,
            run_id: result.run_id,
            queued: result.delivery == "queued",
        })
    }
}
