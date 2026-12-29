use crate::{ipc::closed_json, response_id, text_valid, Failure, Result, MAX_CALLS, MAX_READ};
use crate::route::Secret;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const MAX_TEXT: usize = 32 * 1024;
const MAX_ITEMS: usize = 12;
const MAX_CONTENT: usize = 8;

#[derive(Clone, Serialize)]
pub(crate) struct ReadCall {
    pub(crate) call_id: String,
    pub(crate) offset: u32,
    pub(crate) length: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    resource_id: String,
    offset: u32,
    length: u32,
}

pub(crate) struct Parsed {
    pub(crate) response_id: String,
    pub(crate) item_ids: Vec<String>,
    pub(crate) items: Vec<Value>,
    pub(crate) calls: Vec<ReadCall>,
    pub(crate) text: String,
}

fn object(value: &Value) -> Result<&Map<String, Value>> {
    value.as_object().ok_or(Failure::Response)
}
fn string<'a>(obj: &'a Map<String, Value>, field: &str) -> Result<&'a str> {
    obj.get(field).and_then(Value::as_str).ok_or(Failure::Response)
}
fn exact(obj: &Map<String, Value>, field: &str, value: &str) -> Result<()> {
    if string(obj, field)? != value { return Err(Failure::Response); }
    Ok(())
}
fn optional_null(obj: &Map<String, Value>, field: &str) -> Result<()> {
    if obj.get(field).is_some_and(|v| !v.is_null()) { return Err(Failure::Response); }
    Ok(())
}
fn ident(obj: &Map<String, Value>, field: &str) -> Result<String> {
    let value = string(obj, field)?;
    if !response_id(value) { return Err(Failure::Response); }
    Ok(value.to_owned())
}

pub(crate) fn contains_secret(value: &Value, secret: &Secret) -> bool {
    match value {
        Value::String(s) => secret.contains(s.as_bytes()),
        Value::Array(a) => a.iter().any(|v| contains_secret(v, secret)),
        Value::Object(o) => o.iter().any(|(k,v)| secret.contains(k.as_bytes()) || contains_secret(v, secret)),
        _ => false,
    }
}

pub(crate) fn parse(bytes: &[u8], model: &str, resource: &str, resource_len: u32, secret: &Secret) -> Result<Parsed> {
    let value = closed_json(bytes).map_err(|_| Failure::Response)?;
    // No raw errors or direct credential reflection, including simple JSON
    // escapes. Not a claim about arbitrary provider-encoded exfiltration.
    if contains_secret(&value, secret) { return Err(Failure::Response); }
    let root = object(&value)?;
    exact(root, "object", "response")?;
    exact(root, "status", "completed")?;
    exact(root, "model", model)?;
    optional_null(root, "error")?;
    optional_null(root, "incomplete_details")?;
    let response_id = ident(root, "id")?;
    let output = root.get("output").and_then(Value::as_array).ok_or(Failure::Response)?;
    if output.is_empty() || output.len() > MAX_ITEMS { return Err(Failure::Response); }
    let mut items = Vec::with_capacity(output.len());
    let mut ids = BTreeSet::new();
    let mut call_ids = BTreeSet::new();
    let mut calls = Vec::new();
    let mut text = String::new();
    for item in output {
        let item = object(item)?;
        let id = ident(item, "id")?;
        if !ids.insert(id.clone()) { return Err(Failure::Response); }
        exact(item, "status", "completed")?;
        match string(item, "type")? {
            "message" => {
                exact(item, "role", "assistant")?;
                let parts = item.get("content").and_then(Value::as_array).ok_or(Failure::Response)?;
                if parts.is_empty() || parts.len() > MAX_CONTENT { return Err(Failure::Response); }
                let mut content = Vec::with_capacity(parts.len());
                for part in parts {
                    let part = object(part)?;
                    exact(part, "type", "output_text")?;
                    if part.get("annotations").is_some_and(|a| !a.as_array().is_some_and(Vec::is_empty)) {
                        return Err(Failure::Response);
                    }
                    let fragment = string(part, "text")?;
                    if !text_valid(fragment, MAX_TEXT) { return Err(Failure::Response); }
                    if !text.is_empty() { text.push('\n'); }
                    if text.len().saturating_add(fragment.len()) > MAX_TEXT { return Err(Failure::Limit); }
                    text.push_str(fragment);
                    content.push(json!({"type":"output_text","text":fragment,"annotations":[]}));
                }
                // Retain typed continuation identity/order, not arbitrary
                // provider extras or a top-level output_text guess.
                items.push(json!({"type":"message","id":id,"role":"assistant","status":"completed","content":content}));
            }
            "function_call" => {
                exact(item, "name", "read_snapshot")?;
                let call_id = ident(item, "call_id")?;
                if !call_ids.insert(call_id.clone()) || calls.len() >= MAX_CALLS { return Err(Failure::Response); }
                let raw = string(item, "arguments")?;
                if raw.len() > 2048 { return Err(Failure::Response); }
                let args = closed_json(raw.as_bytes()).map_err(|_| Failure::Response)?;
                if !args.is_object() || contains_secret(&args, secret) { return Err(Failure::Response); }
                let args: Args = serde_json::from_value(args).map_err(|_| Failure::Response)?;
                if args.resource_id != resource || args.length == 0 || args.length > MAX_READ
                    || args.offset.checked_add(args.length).is_none_or(|end| end > resource_len)
                {
                    return Err(Failure::Response);
                }
                calls.push(ReadCall { call_id: call_id.clone(), offset: args.offset, length: args.length });
                let canonical = serde_json::to_string(&json!({
                    "resource_id":args.resource_id,"offset":args.offset,"length":args.length
                })).map_err(|_| Failure::Response)?;
                items.push(json!({"type":"function_call","id":id,"call_id":call_id,
                    "name":"read_snapshot","arguments":canonical,"status":"completed"}));
            }
            // No provider-owned execution, reasoning item interpretation,
            // arbitrary built-in tools, refusals as success, or unknown types.
            _ => return Err(Failure::Response),
        }
    }
    if calls.is_empty() && text.trim().is_empty() { return Err(Failure::Response); }
    Ok(Parsed { response_id, item_ids: ids.into_iter().collect(), items, calls, text })
}

pub(crate) fn request(model: &str, resource: &str, len: u32, history: &[Value]) -> Value {
    // Stateless full typed continuation; store:false is a request hint only.
    // No previous_response_id, arbitrary provider-tool descriptor, or replay.
    json!({
        "model":model,
        "instructions":format!("Answer the user using only the approved read_snapshot resource if needed. Resource {} contains {} UTF-8 bytes. Request byte offsets and exact lengths. Do not request any other resource.",resource,len),
        "input":history,
        "stream":false,
        "store":false,
        "parallel_tool_calls":false,
        "max_output_tokens":2048,
        "tool_choice":"auto",
        "tools":[{
            "type":"function",
            "name":"read_snapshot",
            "description":"Request a bounded UTF-8 byte range of the one approved snapshot. The owner host, not the model or this worker, decides whether to read it.",
            "strict":true,
            "parameters":{
                "type":"object",
                "properties":{
                    "resource_id":{"type":"string","enum":[resource]},
                    "offset":{"type":"integer","minimum":0,"maximum":len},
                    "length":{"type":"integer","minimum":1,"maximum":MAX_READ}
                },
                "required":["resource_id","offset","length"],
                "additionalProperties":false
            }
        }]
    })
}
