use crate::{valid, Binding, Provider, ProviderError as Error};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// A selection taken from an already claimed, server-owned launch. Not a request DTO.
#[derive(Clone, Eq, PartialEq)]
pub struct SendPermit {
    pub intent_id: String,
    pub generation: u64,
    pub mission_id: String,
    pub actor: String,
    pub manifest_digest: String,
    pub binding: Binding,
    pub model: String,
}

/// Application-owned commands. The executable, worktree, permissions and sanitized
/// environment are resolved by the host, never by the provider or the prompt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum Dispatch {
    Codex { request: Value },
    Claude { argv: Vec<String>, stdin: Value },
}

fn frame(id: &str, method: &str, params: Value) -> Dispatch {
    Dispatch::Codex {
        request: json!({"id":id,"method":method,"params":params}),
    }
}

pub(crate) fn interrupt(binding: &Binding, turn_id: &str, id: &str) -> Result<Dispatch, Error> {
    if binding.provider != Provider::Codex {
        return Err(Error::Unsupported);
    }
    Ok(frame(
        id,
        "turn/interrupt",
        json!({"threadId":binding.thread_id,"turnId":turn_id}),
    ))
}

pub fn inspect_thread(binding: &Binding, request_id: &str) -> Result<Dispatch, Error> {
    if !binding.valid() || !valid(request_id) {
        return Err(Error::Invalid);
    }
    if binding.provider != Provider::Codex {
        return Err(Error::Unsupported);
    }
    Ok(frame(
        request_id,
        "thread/read",
        json!({"threadId":binding.thread_id,"includeTurns":true}),
    ))
}

pub(crate) fn pinned_digest(s: &str) -> bool {
    let raw = s.strip_prefix("sha256:").unwrap_or(s);
    raw.len() == 64
        && raw
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(crate) fn validate(
    intent_id: &str,
    generation: u64,
    payload: &Value,
    permit: &SendPermit,
) -> Result<(), Error> {
    if !valid(intent_id)
        || !valid(&permit.actor)
        || !valid(&permit.mission_id)
        || !permit.binding.valid()
        || !pinned_digest(&permit.manifest_digest)
    {
        return Err(Error::Invalid);
    }
    if generation == 0
        || permit.intent_id != intent_id
        || permit.generation != generation
        || payload["generation"] != generation
    {
        return Err(Error::Stale);
    }
    Ok(())
}

/// Low-level projection for an already populated context; never a replacement
/// for begin_with_context on a new, resumed or reset native session.
/// Translate an admitted lead intent to a native continuation on its bound thread.
/// Caller MUST take `payload` unchanged from the authoritative outbox, not from a client.
/// No command string is parsed, and absent/unknown provider capabilities are not emulated.
pub fn dispatch(
    kind: &str,
    intent_id: &str,
    generation: u64,
    payload: &Value,
    permit: &SendPermit,
) -> Result<Dispatch, Error> {
    validate(intent_id, generation, payload, permit)?;
    if kind != "lead.plan" {
        return Err(Error::Unsupported);
    }
    if payload["mission_id"] != permit.mission_id
        || payload["lead"] != permit.actor
        || payload["manifest"]["manifest_digest"] != permit.manifest_digest
        || !payload["manifest"]["profile_id"]
            .as_str()
            .is_some_and(valid)
        || !matches!(payload["manifest"]["profile_version"].as_u64(), Some(1..))
    {
        return Err(Error::Denied);
    }
    let text = payload["objective"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0') && s.len() <= 1_048_576)
        .ok_or(Error::Invalid)?;
    continuation(&permit.binding, intent_id, text, &permit.model, None)
}

pub(crate) fn continuable(binding: &Binding) -> bool {
    let s = &binding.session_id;
    binding.provider == Provider::Codex
        || (s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            }))
}

pub(crate) fn continuation(
    binding: &Binding,
    intent_id: &str,
    text: &str,
    model: &str,
    expected_turn: Option<&str>,
) -> Result<Dispatch, Error> {
    if !valid(model)
        || model.trim() != model
        || model.starts_with('-')
        || model.eq_ignore_ascii_case("default")
        || !valid(intent_id)
        || !binding.valid()
    {
        return Err(Error::Invalid);
    }
    if let Some(turn) = expected_turn {
        if binding.provider != Provider::Codex || !valid(turn) {
            return Err(Error::Unsupported);
        }
        return Ok(frame(
            intent_id,
            "turn/steer",
            json!({
                "threadId":binding.thread_id,"expectedTurnId":turn,"input":[{"type":"text","text":text}]
            }),
        ));
    }
    match binding.provider {
        Provider::Codex => Ok(frame(
            intent_id,
            "turn/start",
            json!({
                "threadId":binding.thread_id,
                "input":[{"type":"text","text":text}],
                "model":model,
            }),
        )),
        Provider::Claude => {
            // --resume also accepts a transcript path or a session name. An unverified
            // arbitrary identifier must never silently select a different conversation.
            let s = &binding.session_id;
            if !continuable(binding) {
                return Err(Error::Unsupported);
            }
            Ok(Dispatch::Claude {
                argv: [
                    "--print",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--resume",
                    s,
                    "--model",
                    model,
                ]
                .map(str::to_owned)
                .into(),
                stdin: json!({"type":"user","session_id":s,"parent_tool_use_id":null,
                    "message":{"role":"user","content":text}}),
            })
        }
    }
}

/// Evidence matching only. Compare an observed display against the trusted argv
/// rendered by Codex; never parse or execute a display string.
pub fn matches_powershell_display(observed: &str, shell: &str, expected: &str) -> bool {
    if !valid(shell) || expected.is_empty() || expected.contains('\0') {
        return false;
    }
    let rendered = format!(
        "{} -Command {}",
        display_argument(shell),
        display_argument(expected)
    );
    observed == rendered || observed == format!("\"{shell}\" -Command \"{expected}\"")
}

fn display_argument(value: &str) -> String {
    let mut quote = None;
    let mut result = String::new();
    for c in value.chars() {
        let next = match c {
            '$' | '`' | '!' => '\'',
            '\'' => '"',
            _ => quote.unwrap_or('"'),
        };
        if quote != Some(next) {
            if let Some(q) = quote {
                result.push(q);
            }
            result.push(next);
            quote = Some(next);
        }
        if next == '"' && (c == '"' || c == '\\') {
            result.push('\\');
        }
        result.push(c);
    }
    if let Some(q) = quote {
        result.push(q);
    }
    result
}
