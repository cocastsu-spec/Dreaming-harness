//! Offline, one-shot context pack preview. Read exactly one JSON request to EOF
//! and write one JSON reply. Input grants and source bytes are fixture inputs,
//! not host authority. No paths are opened and no provider is contacted.
#[allow(dead_code)]
#[path = "../src/context/mod.rs"]
mod context;

use context::{offline_preview, PreviewError, PreviewScope};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    process::ExitCode,
};

const SCHEMA_VERSION: u16 = 1;
const MAX_INPUT_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema_version: u16,
    expected: Grant,
    live: Grant,
    sources: Vec<Source>,
    query: String,
    hit_limit: usize,
    byte_limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    workspace: String,
    grant_epoch: u64,
    revision: u64,
    paths: Vec<String>,
}

impl Grant {
    fn fixture_scope<'a>(&'a self, paths: &'a [&'a str]) -> PreviewScope<'a> {
        PreviewScope {
            workspace: &self.workspace,
            epoch: self.grant_epoch,
            revision: self.revision,
            paths,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    path: String,
    text: String,
}

#[derive(Clone, Copy)]
struct Refusal(&'static str, &'static str);

fn object_shape(bytes: &[u8]) -> bool {
    let Ok(Value::Object(root)) = serde_json::from_slice(bytes) else {
        return false;
    };
    root.get("expected").is_some_and(Value::is_object)
        && root.get("live").is_some_and(Value::is_object)
        && root
            .get("sources")
            .and_then(Value::as_array)
            .is_some_and(|sources| sources.iter().all(Value::is_object))
}

fn preview(input: impl Read) -> Result<Value, Refusal> {
    let mut bytes = Vec::new();
    input
        .take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refusal("input", "read_failed"))?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(Refusal("input", "limit_exceeded"));
    }
    // Derived struct visitors also accept positional arrays. Check the container
    // shape first, then reparse the original bytes: a Value alone would collapse
    // duplicate keys. Never echo parser errors that can contain private content.
    if !object_shape(&bytes) {
        return Err(Refusal("input", "malformed"));
    }
    let req: Request = serde_json::from_slice(&bytes).map_err(|_| Refusal("input", "malformed"))?;
    if req.schema_version != SCHEMA_VERSION {
        return Err(Refusal("input", "unsupported_version"));
    }
    if req.query.trim().is_empty() || req.query.len() > 4096 || req.query.contains('\0') {
        return Err(Refusal("input", "malformed"));
    }
    let mut seen = BTreeSet::new();
    let mut inputs = Vec::new();
    for source in &req.sources {
        if !seen.insert(source.path.as_str()) {
            return Err(Refusal("snapshot", "duplicate_source"));
        }
        inputs.push((source.path.as_str(), source.text.as_str()));
    }
    let expected_paths: Vec<_> = req.expected.paths.iter().map(String::as_str).collect();
    let live_paths: Vec<_> = req.live.paths.iter().map(String::as_str).collect();
    let (pack, elapsed_ns) = offline_preview(
        req.expected.fixture_scope(&expected_paths),
        req.live.fixture_scope(&live_paths),
        &inputs,
        &req.query,
        req.hit_limit,
        req.byte_limit,
    )
    .map_err(|err| match err {
        PreviewError::InvalidScope => Refusal("grant", "invalid_scope"),
        PreviewError::StaleScope => Refusal("grant", "stale_scope"),
        PreviewError::InvalidSource => Refusal("snapshot", "invalid_source"),
        PreviewError::Refused => Refusal("retrieval", "refused"),
        PreviewError::Unmeasured => Refusal("evidence", "unavailable"),
    })?;
    let result_bytes = pack
        .entries
        .iter()
        .try_fold(0usize, |sum, entry| {
            sum.checked_add(entry.path.len())?
                .checked_add(entry.body.len())
        })
        .ok_or(Refusal("evidence", "unavailable"))?;
    let entries: Vec<_> = pack
        .entries
        .iter()
        .map(|entry| {
            json!({
                "path": entry.path,
                "first_line": entry.first_line,
                "last_line": entry.last_line,
                "reason": entry.reason_label(),
                "body": entry.body,
            })
        })
        .collect();
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "status": "ok",
        "pack": {
            "version": pack.version,
            "revision": pack.revision,
            "entries": entries,
            "omitted_for_budget": pack.omitted_for_budget,
        },
        "evidence": {
            "source": "local_retrieval",
            "cache": "bypassed",
            "elapsed_ns": elapsed_ns,
            "result_count": pack.entries.len(),
            "result_bytes": result_bytes,
            "provider_usage": null,
        },
    }))
}

fn main() -> ExitCode {
    let (reply, code) = match preview(io::stdin().lock()) {
        Ok(reply) => (reply, ExitCode::SUCCESS),
        Err(Refusal(stage, reason)) => (
            json!({
                "schema_version": SCHEMA_VERSION,
                "status": "refused",
                "stage": stage,
                "reason": reason,
            }),
            ExitCode::from(2),
        ),
    };
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &reply).is_err()
        || out.write_all(b"\n").is_err()
        || out.flush().is_err()
    {
        return ExitCode::FAILURE;
    }
    code
}
