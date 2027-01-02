//! Closed V1 worker wire decoding. Frames and IDs are untrusted data, not
//! authorization. The caller owns bounded reads from the original private pipe.
use super::{Fault, Result, MAX_FRAME};
use serde::{de::{MapAccess, Visitor, value::MapAccessDeserializer}, Deserialize, Deserializer, Serialize};
use std::{fmt, marker::PhantomData};

pub(super) const PROTOCOL: &str = "dreaming-owned-responses/1";
pub(super) const HELLO: u8 = 1;
pub(super) const START: u8 = 4;
pub(super) const RESULTS: u8 = 5;
const READY: u8 = 0x81;
const CONFIGURED: u8 = 0x82;
const SECRET_ACCEPTED: u8 = 0x83;
const CALL_BATCH: u8 = 0x84;
const FINAL: u8 = 0x85;
const ERROR: u8 = 0xff;

// serde derived structs reject duplicate/unknown fields but also accept
// positional arrays. Wrap both the outer frame and every nested call in a
// map-only deserializer; no intermediate Value may erase duplicates.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct MapOnly<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapOnly<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("closed object")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(MapOnly(PhantomData))
    }
}
pub(super) fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice::<Object<T>>(bytes).map(|x| x.0).map_err(|_| Fault::Wire)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ready {
    pub(super) protocol: String,
    pub(super) lease_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ack {
    pub(super) lease_id: String,
    pub(super) generation: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Call {
    pub(super) call_id: String,
    pub(super) offset: u32,
    pub(super) length: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBatch {
    lease_id: String,
    generation: u64,
    round: u8,
    response_id: String,
    resource_id: String,
    calls: Vec<Object<Call>>,
}
pub(super) struct Batch {
    pub(super) lease_id: String,
    pub(super) generation: u64,
    pub(super) round: u8,
    pub(super) response_id: String,
    pub(super) resource_id: String,
    pub(super) calls: Vec<Call>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Final {
    pub(super) lease_id: String,
    pub(super) generation: u64,
    pub(super) round: u8,
    pub(super) response_id: String,
    pub(super) model: String,
    pub(super) resource_id: String,
    pub(super) read_bytes: u32,
    pub(super) text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rejection {
    code: String,
}
pub(super) enum Message {
    Ready(Ready),
    Configured(Ack),
    SecretAccepted(Ack),
    Batch(Batch),
    Final(Final),
    Rejected,
}

pub(super) fn decode(frame: &[u8]) -> Result<Message> {
    if frame.len() < 5 || frame.len() > MAX_FRAME + 5 { return Err(Fault::Wire); }
    let length = u32::from_be_bytes([frame[0],frame[1],frame[2],frame[3]]) as usize;
    if length != frame.len() - 4 || length == 0 { return Err(Fault::Wire); }
    let payload = &frame[5..];
    match frame[4] {
        READY => parse(payload).map(Message::Ready),
        CONFIGURED => parse(payload).map(Message::Configured),
        SECRET_ACCEPTED => parse(payload).map(Message::SecretAccepted),
        CALL_BATCH => {
            let raw: RawBatch = parse(payload)?;
            Ok(Message::Batch(Batch {
                lease_id: raw.lease_id, generation: raw.generation, round: raw.round,
                response_id: raw.response_id, resource_id: raw.resource_id,
                calls: raw.calls.into_iter().map(|x| x.0).collect(),
            }))
        }
        FINAL => parse(payload).map(Message::Final),
        ERROR => {
            let rejection: Rejection = parse(payload)?;
            if !matches!(rejection.code.as_str(),
                "FRAME_REJECTED" | "PIPE_CLOSED" | "PROTOCOL_REJECTED" | "ROUTE_REJECTED"
                | "HOST_INTEGRATION_REQUIRED" | "CREDENTIAL_REJECTED" | "DEADLINE"
                | "TRANSPORT_UNCONFIRMED" | "HTTP_REJECTED" | "PROVIDER_UNAUTHORIZED"
                | "PROVIDER_RATE_LIMITED" | "BODY_FRAMING_REJECTED" | "LIMIT_REJECTED"
                | "RESPONSE_REJECTED" | "TOOL_RESULTS_REJECTED")
            { return Err(Fault::Wire); }
            Ok(Message::Rejected)
        }
        _ => Err(Fault::Wire),
    }
}

pub(super) fn encode(tag: u8, value: &impl Serialize) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(value).map_err(|_| Fault::Wire)?;
    if body.len() > MAX_FRAME { return Err(Fault::Limit); }
    let mut frame = Vec::with_capacity(body.len() + 5);
    frame.extend_from_slice(&((body.len() + 1) as u32).to_be_bytes());
    frame.push(tag);
    frame.extend_from_slice(&body);
    Ok(frame)
}
