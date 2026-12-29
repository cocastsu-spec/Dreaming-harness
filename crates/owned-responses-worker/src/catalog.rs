//! Separate closed model catalog operation. This is a single bounded list
//! of returned model IDs, not exhaustive availability, reasoning support,
//! capability, a model launch, or native consent. Shipping remains gated.
use crate::{hex_id, model_id, Failure, Result, MAX_BODY, MAX_FRAME};
use crate::ipc::{decode, read_frame, send, closed_json, HELLO, CONFIGURE, SECRET,
    READY, CONFIGURED, SECRET_ACCEPTED, ERROR, MAX_SECRET};
use crate::responses::contains_secret;
use crate::route::{Route, Secret};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, io::{Read, Write}, time::{Duration, Instant}};

pub(crate) const PROTOCOL: &str = "dreaming-owned-model-catalog/1";
pub(crate) const MODELS: u8 = 0x86;
const MAX_MODELS: usize = 256;
const BUDGET: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: String,
    lease_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configure {
    lease_id: String,
    generation: u64,
    origin: String,
    addresses: Vec<String>,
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
struct Models<'a> {
    lease_id: &'a str,
    generation: u64,
    models: Vec<String>,
}
#[derive(Serialize)]
struct Rejection {
    code: &'static str,
}

// Purpose-specific and deliberately no positive production caller variant.
// A caller-supplied lease/route string is correlation, not authorization.
pub(crate) enum Authority {
    Missing,
    #[cfg(test)]
    Synthetic(Route),
}

pub(crate) fn serve(mut input: impl Read, mut output: impl Write, authority: Authority) -> Result<()> {
    let result = serve_inner(&mut input, &mut output, authority);
    if let Err(error) = result {
        if error != Failure::Io {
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
    if cfg.lease_id != hello.lease_id || cfg.generation == 0 {
        return Err(Failure::Protocol);
    }
    match authority {
        Authority::Missing => {
            // Check canonical route shape, but no Secret read, DNS/dial
            // or GET is allowed in a shipping worker before host integration.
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

fn remaining(began: Instant) -> Result<Duration> {
    BUDGET.checked_sub(began.elapsed()).filter(|d| !d.is_zero()).ok_or(Failure::Deadline)
}

// Ordinary fixed-purpose engine with no reachable shipping authority.
// The future native actor must additionally bound blocked pipe reads/writes
// and late publication; this local budget bounds the GET and parsed result.
fn serve_approved(input: &mut impl Read, output: &mut impl Write, cfg: Configure, route: Route) -> Result<()> {
    let began = Instant::now();
    let ack = Ack { lease_id: &cfg.lease_id, generation: cfg.generation };
    send(output, CONFIGURED, &ack)?;
    let secret = Secret::new(read_frame(input, SECRET, MAX_SECRET)?)?;
    remaining(began)?;
    send(output, SECRET_ACCEPTED, &ack)?;
    // Exactly one GET. There is no continuation, Start, Results, retry, or
    // fallback POST. Trailing pipe bytes are not consumed or acted upon.
    let raw = route.get_models(&secret, remaining(began)?)?;
    let models = parse(&raw, &secret)?;
    remaining(began)?;
    send(output, MODELS, &Models { lease_id: &cfg.lease_id, generation: cfg.generation, models })
}

pub(crate) fn parse(bytes: &[u8], secret: &Secret) -> Result<Vec<String>> {
    if bytes.is_empty() { return Err(Failure::Response); }
    if bytes.len() > MAX_BODY { return Err(Failure::Limit); }
    let value = closed_json(bytes).map_err(|_| Failure::Response)?;
    // Check decoded values and keys recursively before ignoring metadata.
    // This is direct reflection refusal, not arbitrary encoded exfiltration proof.
    if contains_secret(&value, secret) { return Err(Failure::Response); }
    let root = value.as_object().ok_or(Failure::Response)?;
    if root.get("object").and_then(Value::as_str) != Some("list")
        || root.get("has_more").is_some_and(|v| v != &Value::Bool(false))
        || root.get("hasMore").is_some_and(|v| v != &Value::Bool(false))
        || root.get("partial").is_some_and(|v| v != &Value::Bool(false))
        || root.get("complete").is_some_and(|v| v != &Value::Bool(true))
    {
        return Err(Failure::Response);
    }
    // Known explicit continuation/incomplete markers are unsupported. An
    // unknown provider metadata field never implies exhaustive catalog.
    for field in ["next", "next_page", "next_cursor", "next_token", "next_page_token",
        "nextPage", "nextCursor", "nextPageToken", "next_link", "nextLink",
        "@odata.nextLink", "continuation", "pagination", "error", "incomplete_details"] {
        if root.get(field).is_some_and(|v| !v.is_null()) { return Err(Failure::Response); }
    }
    // This recognized container is closed: only absence, null, an empty
    // object or explicit next:null describes no continuation. Other shapes
    // (including arrays of rel=next links) are not a complete-list witness.
    match root.get("links") {
        None | Some(Value::Null) => (),
        Some(Value::Object(links)) if links.iter().all(|(key, value)|
            key == "next" && value.is_null()) => (),
        _ => return Err(Failure::Response),
    }
    let data = root.get("data").and_then(Value::as_array).ok_or(Failure::Response)?;
    if data.len() > MAX_MODELS { return Err(Failure::Limit); }
    let mut ids = BTreeSet::new();
    let mut models = Vec::with_capacity(data.len());
    for item in data {
        let item = item.as_object().ok_or(Failure::Response)?;
        if item.get("object").and_then(Value::as_str) != Some("model") {
            return Err(Failure::Response);
        }
        let id = item.get("id").and_then(Value::as_str).ok_or(Failure::Response)?;
        if !model_id(id) || !ids.insert(id) { return Err(Failure::Response); }
        // Preserve exact case/ordering, no metadata, alias selection,
        // capability inference or default model. Empty is explicit.
        models.push(id.to_owned());
    }
    Ok(models)
}
