use crate::{hex_id, model_id, session::Session, text_valid, Failure, Result, MAX_FRAME,
    MAX_SNAPSHOT, PROTOCOL};
use crate::route::{Route, Secret};
use serde::{de::{self, MapAccess, SeqAccess, Visitor}, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::fmt;
use std::io::{Read, Write};
use zeroize::Zeroizing;

// u32 BE total frame length including one tag byte. No allocation before cap.
// Only these message tags exist. Secret has a raw payload, not JSON.
pub(crate) const HELLO: u8 = 1;
pub(crate) const CONFIGURE: u8 = 2;
pub(crate) const SECRET: u8 = 3;
pub(crate) const START: u8 = 4;
pub(crate) const RESULTS: u8 = 5;
pub(crate) const READY: u8 = 0x81;
pub(crate) const CONFIGURED: u8 = 0x82;
pub(crate) const SECRET_ACCEPTED: u8 = 0x83;
pub(crate) const CALL_BATCH: u8 = 0x84;
pub(crate) const FINAL: u8 = 0x85;
pub(crate) const ERROR: u8 = 0xff;

pub(crate) const MAX_SECRET: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: String,
    lease_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Configure {
    pub(crate) lease_id: String,
    pub(crate) generation: u64,
    pub(crate) origin: String,
    pub(crate) addresses: Vec<String>,
    pub(crate) model: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Start {
    pub(crate) lease_id: String,
    pub(crate) generation: u64,
    pub(crate) resource_id: String,
    pub(crate) byte_len: u32,
    pub(crate) question: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultEnvelope {
    lease_id: String,
    generation: u64,
    round: u8,
    entries: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadResult {
    pub(crate) call_id: String,
    pub(crate) text: String,
}

#[derive(Serialize)]
struct Ready<'a> {
    protocol: &'static str,
    lease_id: &'a str,
}
#[derive(Serialize)]
struct Ack<'a> {
    lease_id: &'a str,
    generation: u64,
}
#[derive(Serialize)]
struct Rejection {
    code: &'static str,
}

// No positive native authority type in a shipping build. A matching caller
// lease is merely correlation, not proof that the caller is the Dreaming host.
pub(crate) enum Authority {
    Missing,
    #[cfg(test)]
    Synthetic(Route),
}

pub(crate) fn serve(
    mut input: impl Read,
    mut output: impl Write,
    authority: Authority,
) -> Result<()> {
    let result = serve_inner(&mut input, &mut output, authority);
    if let Err(error) = result {
        if error != Failure::Io {
            // No provider/serde/IO error strings, headers, URLs or user content.
            let _ = send(&mut output, ERROR, &Rejection { code: error.code() });
        }
    }
    result
}

fn serve_inner(input: &mut impl Read, output: &mut impl Write, authority: Authority) -> Result<()> {
    let hello: Hello = decode(read_frame(input, HELLO, MAX_FRAME)?.as_slice())?;
    if hello.protocol != PROTOCOL || !hex_id(&hello.lease_id) {
        return Err(Failure::Protocol);
    }
    send(output, READY, &Ready { protocol: PROTOCOL, lease_id: &hello.lease_id })?;
    let cfg: Configure = decode(read_frame(input, CONFIGURE, MAX_FRAME)?.as_slice())?;
    if cfg.lease_id != hello.lease_id || cfg.generation == 0 || !model_id(&cfg.model) {
        return Err(Failure::Protocol);
    }
    // Validate the wire contract even while production activation is held.
    // The synthetic authority binds to the exact test route and cannot be
    // constructed outside cfg(test). A production route never dials here.
    match authority {
        Authority::Missing => {
            Route::approved(&cfg.origin, &cfg.addresses)?;
            Err(Failure::HostIntegrationRequired)
        }
        #[cfg(test)]
        Authority::Synthetic(route) => {
            if !route.matches_fixture(&cfg.origin, &cfg.addresses) {
                return Err(Failure::Route);
            }
            serve_approved(input, output, cfg, route)
        }
    }
}

// Ordinary engine, but no shipping caller can reach it today. Keep the
// private approval boundary at the unique call site above.
fn serve_approved(
    input: &mut impl Read,
    output: &mut impl Write,
    cfg: Configure,
    route: Route,
) -> Result<()> {
    let ack = Ack { lease_id: &cfg.lease_id, generation: cfg.generation };
    send(output, CONFIGURED, &ack)?;
    let secret = Secret::new(read_frame(input, SECRET, MAX_SECRET)?)?;
    send(output, SECRET_ACCEPTED, &ack)?;
    let start: Start = decode(read_frame(input, START, MAX_FRAME)?.as_slice())?;
    if start.lease_id != cfg.lease_id || start.generation != cfg.generation
        || !hex_id(&start.resource_id) || start.byte_len == 0 || start.byte_len > MAX_SNAPSHOT
        || start.question.trim().is_empty() || !text_valid(&start.question, 8192)
        || secret.contains(start.question.as_bytes())
    {
        return Err(Failure::Protocol);
    }
    let mut session = Session::new(&cfg, start, route, secret);
    loop {
        match session.next_round()? {
            crate::session::Progress::Batch(batch) => {
                send(output, CALL_BATCH, &batch)?;
                let result: ResultEnvelope = decode(read_frame(input, RESULTS, MAX_FRAME)?.as_slice())?;
                if result.lease_id != cfg.lease_id || result.generation != cfg.generation
                    || result.round != batch.round || result.entries.len() != batch.calls.len()
                {
                    return Err(Failure::Results);
                }
                let entries = result.entries.into_iter()
                    .map(|entry| decode_value::<ReadResult>(entry).map_err(|_| Failure::Results))
                    .collect::<Result<Vec<_>>>()?;
                session.accept_results(result.round, entries)?;
            }
            crate::session::Progress::Finished(final_text) => {
                send(output, FINAL, &final_text)?;
                return Ok(());
            }
        }
    }
}

pub(crate) fn read_frame(input: &mut impl Read, expected: u8, max_payload: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut len = [0u8; 4];
    input.read_exact(&mut len).map_err(|_| Failure::Frame)?;
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > MAX_FRAME + 1 || len - 1 > max_payload {
        return Err(Failure::Frame);
    }
    let mut tag = [0u8; 1];
    input.read_exact(&mut tag).map_err(|_| Failure::Frame)?;
    if tag[0] != expected {
        return Err(Failure::Protocol);
    }
    let mut payload = Zeroizing::new(vec![0; len - 1]);
    input.read_exact(&mut payload).map_err(|_| Failure::Frame)?;
    Ok(payload)
}

pub(crate) fn send(output: &mut impl Write, tag: u8, value: &impl Serialize) -> Result<()> {
    let payload = Zeroizing::new(serde_json::to_vec(value).map_err(|_| Failure::Protocol)?);
    if payload.len() > MAX_FRAME {
        return Err(Failure::Limit);
    }
    output.write_all(&((payload.len() + 1) as u32).to_be_bytes()).map_err(|_| Failure::Io)?;
    output.write_all(&[tag]).map_err(|_| Failure::Io)?;
    output.write_all(&payload).map_err(|_| Failure::Io)?;
    output.flush().map_err(|_| Failure::Io)
}

// serde_json::Value alone accepts duplicate object members. Reject duplicates
// recursively, including provider output and nested tool arguments. JSON's
// default recursion limit stays enabled; outer byte cap is enforced by callers.
struct ClosedValue(Value);

impl<'de> Deserialize<'de> for ClosedValue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct ClosedVisitor;
        impl<'de> Visitor<'de> for ClosedVisitor {
            type Value = ClosedValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON with unique object members")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Self::Value, E> {
                Ok(ClosedValue(Value::Bool(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(ClosedValue(Value::from(v)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(ClosedValue(Value::from(v)))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                let n = serde_json::Number::from_f64(v).ok_or_else(|| E::custom("number rejected"))?;
                Ok(ClosedValue(Value::Number(n)))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
                Ok(ClosedValue(Value::String(v.to_owned())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Self::Value, E> {
                Ok(ClosedValue(Value::String(v)))
            }
            fn visit_none<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(ClosedValue(Value::Null))
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(ClosedValue(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(ClosedValue(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(ClosedValue(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom("duplicate object member"));
                    }
                    let ClosedValue(value) = map.next_value()?;
                    values.insert(key, value);
                }
                Ok(ClosedValue(Value::Object(values)))
            }
        }
        d.deserialize_any(ClosedVisitor)
    }
}

pub(crate) fn closed_json(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice::<ClosedValue>(bytes).map(|v| v.0).map_err(|_| Failure::Protocol)
}

fn decode_value<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    if !value.is_object() {
        return Err(Failure::Protocol);
    }
    serde_json::from_value(value).map_err(|_| Failure::Protocol)
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    decode_value(closed_json(bytes)?)
}
