//! A single authenticated, fixed-route peer over inherited, private stdio.
//!
//! The host binds the other end before negotiation, owns deadlines and closes
//! the connection on malformed frames. Hello cannot select identity or target.
//! No listener, shell, credential, command dispatch, or arbitrary tool forwarding.
//! This is dreaming-peer/1, not a claim of general MCP compatibility.
use super::{inverse, Delivery, Grant, Mailbox, Message, Outcome, Receipt, Route, Stage};
use crate::{valid, ProviderError as Error};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{BufRead, Read};

const PROTOCOL: &str = "dreaming-peer/1";
pub(crate) const MAX_FRAME: u64 = 524288;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Direction is from the peer's perspective.
    pub publish: bool,
    pub receive: bool,
    pub report_consumption: bool,
}

impl Capabilities {
    fn intersect(self, other: Self) -> Self {
        let receive = self.receive && other.receive;
        Self {
            publish: self.publish && other.publish,
            receive,
            report_consumption: receive && self.report_consumption && other.report_consumption,
        }
    }
}

/// Current authority, refreshed by the host under the same fence as delivery.
/// Each private channel has one owner and one inbound route, never a wildcard.
/// The origin is the stable paired-link ID, not a label supplied by the peer.
#[derive(Clone)]
pub struct PeerAccess {
    pub owner_id: String,
    pub channel_id: String,
    pub origin: String,
    pub inbound: Route,
    pub expires_at_ms: u64,
    pub allowed: Capabilities,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: String,
    capabilities: Capabilities,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    message: Message,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    message_id: String,
    attempt: u64,
    stage: Stage,
}

/// Read exactly one bounded line; an unterminated tail is not a frame. Never
/// wait on a peer inside a host transaction. This helper is for its I/O worker.
pub fn read_peer_frame(input: &mut impl BufRead) -> std::io::Result<Vec<u8>> {
    use std::io::{Error as IoError, ErrorKind};
    let mut frame = Vec::new();
    input.take(MAX_FRAME + 1).read_until(b'\n', &mut frame)?;
    if frame.is_empty() {
        return Err(IoError::new(ErrorKind::UnexpectedEof, "peer closed"));
    }
    if frame.len() as u64 > MAX_FRAME || frame.pop() != Some(b'\n') {
        return Err(IoError::new(ErrorKind::InvalidData, "invalid peer frame"));
    }
    Ok(frame)
}
fn decode<T: DeserializeOwned>(frame: &[u8]) -> Result<T, Error> {
    if frame.len() as u64 >= MAX_FRAME || frame.contains(&b'\n') {
        return Err(Error::Invalid);
    }
    serde_json::from_slice(frame).map_err(|_| Error::Invalid)
}
fn encode(value: impl Serialize) -> Result<Vec<u8>, Error> {
    let mut bytes = serde_json::to_vec(&value).map_err(|_| Error::Invalid)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_FRAME {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

/// Request identity and model pin from the local worker, never the peer.
pub struct LocalTarget<'a> {
    pub request_id: &'a str,
    pub model: &'a str,
}

/// Immutable handshake. Persist only mailbox/claim state. After restart the
/// channel must be reauthenticated and negotiated before any frame is used.
pub struct PeerBridge {
    bound: PeerAccess,
    negotiated: Capabilities,
}
impl PeerBridge {
    pub fn open(access: &PeerAccess, hello: &[u8], now_ms: u64) -> Result<(Self, Vec<u8>), Error> {
        let route = &access.inbound;
        if !valid(&access.owner_id)
            || !valid(&access.channel_id)
            || !valid(&access.origin)
            || now_ms >= access.expires_at_ms
            || !route.sender.valid()
            || !route.recipient.valid()
            || !valid(&route.conversation)
            || route.sender.link_origin.as_deref() != Some(&access.origin)
            || route.recipient.link_origin.is_some()
        {
            return Err(Error::Denied);
        }
        let hello: Hello = decode(hello)?;
        if hello.protocol != PROTOCOL {
            return Err(Error::Unsupported);
        }
        let negotiated = access.allowed.intersect(hello.capabilities);
        if !negotiated.publish && !negotiated.receive {
            return Err(Error::Denied);
        }
        let response = encode(Hello {
            protocol: PROTOCOL.into(),
            capabilities: negotiated,
        })?;
        Ok((
            Self {
                bound: access.clone(),
                negotiated,
            },
            response,
        ))
    }

    fn check(&self, current: &PeerAccess, now_ms: u64) -> Result<Capabilities, Error> {
        let b = &self.bound;
        if current.owner_id != b.owner_id
            || current.channel_id != b.channel_id
            || current.origin != b.origin
            || current.inbound != b.inbound
            || now_ms >= current.expires_at_ms.min(b.expires_at_ms)
        {
            return Err(Error::Denied);
        }
        Ok(self.negotiated.intersect(current.allowed))
    }

    /// Store inside the authority transaction. Write the returned response
    /// only *after* commit. No receipt discloses other streams' offsets.
    pub fn submit(
        &self,
        current: &PeerAccess,
        grant: &Grant<'_>,
        mailbox: &mut Mailbox,
        frame: &[u8],
        now_ms: u64,
    ) -> Result<(Receipt, Vec<u8>), Error> {
        if !self.check(current, now_ms)?.publish || grant.route != &self.bound.inbound {
            return Err(Error::Denied);
        }
        let Submission { message } = decode(frame)?;
        let id = message.message_id.clone();
        let receipt = mailbox.enqueue(grant, message, now_ms)?;
        let response = encode(serde_json::json!({"message_id":id,"stage":receipt.stage}))?;
        Ok((receipt, response))
    }

    /// Recheck the peer relationship and both grants immediately before
    /// constructing the input for a claimed local delivery.
    pub fn prepare_local(
        &self,
        current: &PeerAccess,
        grant: &Grant<'_>,
        mailbox: &Mailbox,
        delivery: &Delivery,
        target: LocalTarget<'_>,
        now_ms: u64,
    ) -> Result<crate::Dispatch, Error> {
        if !self.check(current, now_ms)?.publish || grant.route != &self.bound.inbound {
            return Err(Error::Denied);
        }
        mailbox.prepare_verified(grant, delivery, target.request_id, target.model)
    }

    fn outbound(
        &self,
        current: &PeerAccess,
        grant: &Grant<'_>,
        mailbox: &Mailbox,
        delivery: &Delivery,
        now_ms: u64,
    ) -> Result<Capabilities, Error> {
        let caps = self.check(current, now_ms)?;
        if !caps.receive
            || !inverse(&self.bound.inbound, grant.route)
            || &delivery.route != grant.route
            || delivery.expected_turn.is_some()
        {
            return Err(Error::Denied);
        }
        mailbox.authorize(grant, &delivery.message)?;
        mailbox.verify(delivery)?;
        Ok(caps)
    }

    /// Only an admitted outbound message. No native IDs or grants cross the pipe.
    pub fn offer(
        &self,
        current: &PeerAccess,
        grant: &Grant<'_>,
        mailbox: &Mailbox,
        delivery: &Delivery,
        now_ms: u64,
    ) -> Result<Vec<u8>, Error> {
        self.outbound(current, grant, mailbox, delivery, now_ms)?;
        if mailbox.receipt(grant.route, delivery.seq)?.stage != Stage::Sending {
            return Err(Error::Stale);
        }
        encode(serde_json::json!({"message":delivery.message,"attempt":delivery.epoch}))
    }

    /// These are remote endpoint *reports*, not proof that a particular model
    /// read the content. A peer cannot attest a local delivery or permit replay.
    pub fn observe(
        &self,
        current: &PeerAccess,
        grant: &Grant<'_>,
        mailbox: &mut Mailbox,
        delivery: &Delivery,
        frame: &[u8],
        now_ms: u64,
    ) -> Result<Receipt, Error> {
        let caps = self.outbound(current, grant, mailbox, delivery, now_ms)?;
        let event: Observation = decode(frame)?;
        if event.message_id != delivery.message.message_id || event.attempt != delivery.epoch {
            return Err(Error::Stale);
        }
        let outcome = match event.stage {
            Stage::Delivered => Outcome::Delivered,
            Stage::Consumed if caps.report_consumption => Outcome::Consumed,
            _ => return Err(Error::Unsupported),
        };
        mailbox.acknowledge(delivery, outcome, now_ms)
    }
}
