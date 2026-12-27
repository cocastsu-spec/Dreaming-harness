//! Private, closed decoding boundary for the typed fixture-only batch kernel.
//! A trusted owner supplies the observed complete-tool-calls boundary outside
//! the wire. No scope, grant, batch key, provider or dispatch is parsed here.
//! This decoder is not a provider adapter or an authorization decision. The
//! existing ledger separately checks the entire typed candidate and live grant
//! before any claim, and the owner must independently fence Stop/revocation.
#![allow(dead_code)]

use crate::tool_batch::{Call, CallId, Error, Finish, Request};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeSet;
use std::fmt;

const MAX_RAW_BYTES: usize = 32 * 1024;
const MAX_WIRE_CALLS: usize = 16;
const MAX_WIRE_ID_BYTES: usize = 128;

fn set_once<'de, V: Deserialize<'de>, A: MapAccess<'de>>(
    slot: &mut Option<V>,
    map: &mut A,
    field: &'static str,
) -> Result<(), A::Error> {
    if slot.is_some() {
        return Err(de::Error::duplicate_field(field));
    }
    *slot = Some(map.next_value()?);
    Ok(())
}

fn required<T, E: de::Error>(slot: Option<T>, field: &'static str) -> Result<T, E> {
    slot.ok_or_else(|| de::Error::missing_field(field))
}

struct WireId(CallId);

impl<'de> Deserialize<'de> for WireId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct IdVisitor;
        impl<'de> Visitor<'de> for IdVisitor {
            type Value = WireId;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an exact signed integer or nonblank opaque string ID")
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<WireId, E> {
                Ok(WireId(CallId::Number(value)))
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<WireId, E> {
                i64::try_from(value)
                    .map(|n| WireId(CallId::Number(n)))
                    .map_err(|_| E::custom("integer ID out of range"))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<WireId, E> {
                if value.is_empty()
                    || value.len() > MAX_WIRE_ID_BYTES
                    || value.trim() != value
                    || value.chars().any(char::is_control)
                {
                    return Err(E::custom("invalid opaque ID"));
                }
                Ok(WireId(CallId::Text(value.to_owned())))
            }
            fn visit_string<E: de::Error>(self, value: String) -> Result<WireId, E> {
                self.visit_str(&value)
            }
        }
        // Only the scalar visits above are implemented; arrays, objects,
        // null, booleans, floats and exponents cannot become call IDs.
        d.deserialize_any(IdVisitor)
    }
}

struct WireArguments {
    resource: String,
    offset: u64,
    length: u64,
}

impl<'de> Deserialize<'de> for WireArguments {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ArgumentVisitor;
        impl<'de> Visitor<'de> for ArgumentVisitor {
            type Value = WireArguments;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a closed fixture-read argument object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<WireArguments, A::Error> {
                let (mut resource, mut offset, mut length) = (None, None, None);
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "resource" => set_once(&mut resource, &mut map, "resource")?,
                        "offset" => set_once(&mut offset, &mut map, "offset")?,
                        "length" => set_once(&mut length, &mut map, "length")?,
                        _ => return Err(de::Error::unknown_field(&key, &["resource", "offset", "length"])),
                    }
                }
                let resource: String = required::<_, A::Error>(resource, "resource")?;
                let offset: u64 = required::<_, A::Error>(offset, "offset")?;
                let length: u64 = required::<_, A::Error>(length, "length")?;
                // This is only the finite wire shape. The ledger is still
                // responsible for resource membership, range/aggregate caps
                // and the original exact live grant, with no partial admission.
                if resource.is_empty()
                    || resource.len() > MAX_WIRE_ID_BYTES
                    || !resource.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    || length == 0
                    || offset.checked_add(length).is_none()
                {
                    return Err(de::Error::custom("invalid fixture read shape"));
                }
                Ok(WireArguments { resource, offset, length })
            }
        }
        // Derived struct decoding is not sufficient: positional arrays must
        // never be alternative spellings of this security boundary.
        d.deserialize_map(ArgumentVisitor)
    }
}

struct WireCall(Call);

impl<'de> Deserialize<'de> for WireCall {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct CallVisitor;
        impl<'de> Visitor<'de> for CallVisitor {
            type Value = WireCall;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("one closed fixture-read call object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<WireCall, A::Error> {
                let (mut id, mut tool, mut arguments) = (None, None, None);
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "id" => set_once(&mut id, &mut map, "id")?,
                        "tool" => set_once(&mut tool, &mut map, "tool")?,
                        "arguments" => set_once(&mut arguments, &mut map, "arguments")?,
                        _ => return Err(de::Error::unknown_field(&key, &["id", "tool", "arguments"])),
                    }
                }
                let WireId(id) = required::<_, A::Error>(id, "id")?;
                let tool: String = required::<_, A::Error>(tool, "tool")?;
                if tool != "read_fixture" {
                    return Err(de::Error::custom("unsupported tool"));
                }
                let WireArguments { resource, offset, length } = required::<_, A::Error>(arguments, "arguments")?;
                Ok(WireCall(Call {
                    id,
                    request: Request::ReadFixture { resource, offset, length },
                }))
            }
        }
        d.deserialize_map(CallVisitor)
    }
}

struct WireCalls(Vec<Call>);

impl<'de> Deserialize<'de> for WireCalls {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct CallsVisitor;
        impl<'de> Visitor<'de> for CallsVisitor {
            type Value = WireCalls;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("one to sixteen complete fixture-read calls")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<WireCalls, A::Error> {
                let mut calls = Vec::with_capacity(MAX_WIRE_CALLS);
                let mut ids = BTreeSet::new();
                for _ in 0..MAX_WIRE_CALLS {
                    let Some(WireCall(call)) = seq.next_element()? else {
                        if calls.is_empty() {
                            return Err(de::Error::custom("empty tool batch"));
                        }
                        return Ok(WireCalls(calls));
                    };
                    if !ids.insert(call.id.clone()) {
                        return Err(de::Error::custom("duplicate call ID"));
                    }
                    calls.push(call);
                }
                // Even malformed trailing rows fail the entire candidate.
                // No seventeenth call is constructed or retained.
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("too many calls"));
                }
                Ok(WireCalls(calls))
            }
        }
        d.deserialize_seq(CallsVisitor)
    }
}

struct WireBatch(Vec<Call>);

impl<'de> Deserialize<'de> for WireBatch {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct BatchVisitor;
        impl<'de> Visitor<'de> for BatchVisitor {
            type Value = WireBatch;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a closed complete tool-calls object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<WireBatch, A::Error> {
                let mut calls = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "calls" => set_once(&mut calls, &mut map, "calls")?,
                        _ => return Err(de::Error::unknown_field(&key, &["calls"])),
                    }
                }
                let WireCalls(calls) = required::<_, A::Error>(calls, "calls")?;
                Ok(WireBatch(calls))
            }
        }
        d.deserialize_map(BatchVisitor)
    }
}

/// Return one complete typed candidate or no calls at all. The adapter, not
/// the candidate, establishes the actual completion and scope/grant witnesses.
/// This function never calls the ledger or hands off a tool.
pub(crate) fn decode(finish: Finish, raw: &[u8]) -> Result<Vec<Call>, Error> {
    if finish != Finish::CompleteToolCalls || raw.is_empty() || raw.len() > MAX_RAW_BYTES {
        return Err(Error::Invalid);
    }
    let mut d = serde_json::Deserializer::from_slice(raw);
    let WireBatch(calls) = WireBatch::deserialize(&mut d).map_err(|_| Error::Invalid)?;
    d.end().map_err(|_| Error::Invalid)?;
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARGS: &str = r#"{"resource":"fixture_a","offset":0,"length":1}"#;

    fn call(id: &str, args: &str) -> String {
        format!(r#"{{"id":{id},"tool":"read_fixture","arguments":{args}}}"#)
    }
    fn batch(calls: &[String]) -> String {
        format!(r#"{{"calls":[{}]}}"#, calls.join(","))
    }
    fn complete(raw: &str) -> Result<Vec<Call>, Error> {
        decode(Finish::CompleteToolCalls, raw.as_bytes())
    }
    fn reject(raw: &str) {
        assert_eq!(complete(raw), Err(Error::Invalid), "{raw}");
    }

    #[test]
    fn wire_decoder_preserves_exact_order_and_numeric_text_id_domains() {
        let raw = batch(&[
            call("1", ARGS),
            call(r#""1""#, ARGS),
            call("-9223372036854775808", ARGS),
            call("9223372036854775807", r#"{"length":8,"resource":"fixture_B-2","offset":42}"#),
            call(r#""\u00e9""#, ARGS),
        ]);
        let calls = complete(&raw).unwrap();
        assert_eq!(
            calls.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
            vec![CallId::Number(1), CallId::Text("1".into()), CallId::Number(i64::MIN),
                CallId::Number(i64::MAX), CallId::Text("é".into())],
        );
        assert_eq!(calls[3].request, Request::ReadFixture {
            resource: "fixture_B-2".into(), offset: 42, length: 8,
        });
        assert_eq!(complete(&format!(" \n{raw}\t")).unwrap(), calls);
    }

    #[test]
    fn wire_decoder_refuses_positional_arrays_missing_and_authority_fields() {
        let good_call = call("1", ARGS);
        for raw in ["[]", "[[]]", "{}", r#"{"calls":null}"#, r#"{"calls":{}}"#,
            r#"{"calls":[]}"#, r#"{"calls":[null]}"#, r#"{"calls":[{}]}"#,
            r#"{"calls":[[1,"read_fixture",{"resource":"r","offset":0,"length":1}]]}"#,
            r#"{"calls":[{"id":1,"tool":"read_fixture","arguments":["r",0,1]}]}"#,
            r#"{"calls":[{"id":1,"tool":"read_fixture","arguments":{"resource":"r","offset":0}}]}"#,
            r#"{"calls":[{"id":1,"tool":"read_fixture","arguments":"{}"}]}"#,
            r#"{"calls":[{"id":1,"tool":"write_fixture","arguments":{"resource":"r","offset":0,"length":1}}]}"#,
        ] {
            reject(raw);
        }
        for field in ["scope", "grant", "batchId", "finish", "owner", "permission"] {
            reject(&format!(r#"{{"calls":[{good_call}],"{field}":"model-claim"}}"#));
        }
        reject(&batch(&[format!(r#"{{"id":1,"tool":"read_fixture","arguments":{ARGS},"scope":"other"}}"#)]));
        reject(&batch(&[call("1", r#"{"resource":"r","offset":0,"length":1,"path":"elsewhere"}"#)]));
    }

    #[test]
    fn wire_decoder_refuses_duplicate_decoded_members_and_duplicate_call_ids() {
        let good_call = call("1", ARGS);
        reject(&format!(r#"{{"calls":[{good_call}],"calls":[{good_call}]}}"#));
        reject(&format!(r#"{{"calls":[{good_call}],"\u0063alls":[{good_call}]}}"#));
        for raw in [
            format!(r#"{{"id":1,"id":2,"tool":"read_fixture","arguments":{ARGS}}}"#),
            format!(r#"{{"id":1,"\u0069d":2,"tool":"read_fixture","arguments":{ARGS}}}"#),
            format!(r#"{{"id":1,"tool":"read_fixture","tool":"read_fixture","arguments":{ARGS}}}"#),
            format!(r#"{{"id":1,"tool":"read_fixture","arguments":{ARGS},"arguments":{ARGS}}}"#),
        ] {
            reject(&batch(&[raw]));
        }
        for args in [
            r#"{"resource":"r","resource":"r","offset":0,"length":1}"#,
            r#"{"resource":"r","offset":0,"\u006fffset":0,"length":1}"#,
            r#"{"resource":"r","offset":0,"length":1,"length":1}"#,
        ] {
            reject(&batch(&[call("1", args)]));
        }
        reject(&batch(&[good_call.clone(), good_call]));
        reject(&batch(&[call(r#""x""#, ARGS), call(r#""\u0078""#, ARGS)]));
    }

    #[test]
    fn wire_decoder_rejects_coerced_numeric_fields_and_invalid_scalar_shapes() {
        for id in ["1.0", "1e0", "9223372036854775808", "-9223372036854775809",
            "null", "true", "[]", "{}", r#""""#, r#"" ""#, r#"" x""#, r#""a\u0000b""#] {
            reject(&batch(&[call(id, ARGS)]));
        }
        reject(&batch(&[call(&format!(r#""{}""#, "x".repeat(MAX_WIRE_ID_BYTES + 1)), ARGS)]));
        for args in [
            r#"{"resource":"r","offset":-1,"length":1}"#,
            r#"{"resource":"r","offset":1.0,"length":1}"#,
            r#"{"resource":"r","offset":1e0,"length":1}"#,
            r#"{"resource":"r","offset":"0","length":1}"#,
            r#"{"resource":"r","offset":18446744073709551616,"length":1}"#,
            r#"{"resource":"r","offset":18446744073709551615,"length":1}"#,
            r#"{"resource":"r","offset":0,"length":0}"#,
            r#"{"resource":"r","offset":0,"length":-1}"#,
            r#"{"resource":"r","offset":0,"length":1.0}"#,
            r#"{"resource":"r","offset":0,"length":"1"}"#,
            r#"{"resource":"../r","offset":0,"length":1}"#,
            r#"{"resource":"r/a","offset":0,"length":1}"#,
            r#"{"resource":"","offset":0,"length":1}"#,
        ] {
            reject(&batch(&[call("1", args)]));
        }
    }

    #[test]
    fn wire_decoder_requires_host_complete_boundary_and_whole_valid_json() {
        let raw = batch(&[call("1", ARGS), call("2", ARGS)]);
        for finish in [Finish::Truncated, Finish::Cancelled, Finish::Other] {
            assert_eq!(decode(finish, raw.as_bytes()), Err(Error::Invalid));
        }
        reject("");
        reject(&raw[..raw.len() - 1]);
        reject(&format!("{raw} null"));
        reject(&format!("{raw}{{}}"));
        reject(&format!(r#"{{"calls":[{},{{"id":2"#, call("1", ARGS)));
        let mut malformed = raw.into_bytes();
        malformed.push(0xff);
        assert_eq!(decode(Finish::CompleteToolCalls, &malformed), Err(Error::Invalid));
        let bytes = b"{\"calls\":[{\"id\":\"\xff\",\"tool\":\"read_fixture\",\"arguments\":{\"resource\":\"a\",\"offset\":0,\"length\":1}}]}";
        assert_eq!(decode(Finish::CompleteToolCalls, bytes), Err(Error::Invalid));
    }

    #[test]
    fn wire_decoder_checks_raw_bytes_and_batch_count_without_partial_prefix() {
        let rows = (0..MAX_WIRE_CALLS).map(|n| call(&n.to_string(), ARGS)).collect::<Vec<_>>();
        let raw = batch(&rows);
        assert_eq!(complete(&raw).unwrap().len(), MAX_WIRE_CALLS);
        let exact = format!("{raw}{}", " ".repeat(MAX_RAW_BYTES - raw.len()));
        assert_eq!(exact.len(), MAX_RAW_BYTES);
        assert_eq!(complete(&exact).unwrap().len(), MAX_WIRE_CALLS);
        reject(&format!("{exact} "));
        let mut overflow = rows.clone();
        overflow.push(call("99", ARGS));
        reject(&batch(&overflow));
        overflow[MAX_WIRE_CALLS] = r#"{"id":99"#.into();
        reject(&batch(&overflow));
        let mut bad_last = rows;
        bad_last[MAX_WIRE_CALLS - 1] = call("99", r#"{"resource":"r","offset":0}"#);
        reject(&batch(&bad_last));
    }
}
