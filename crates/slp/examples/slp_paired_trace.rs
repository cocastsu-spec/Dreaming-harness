//! Offline audit of a redacted pair, not a launcher, authority or benchmark verdict.
//! See docs/core/slp-paired-trace.md for capture requirements and exit codes.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
    process::ExitCode,
};

const LIMIT: usize = 512 * 1024;

#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(try_from = "String")]
struct Digest(String);

impl TryFrom<String> for Digest {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let raw = value.strip_prefix("sha256:").unwrap_or("");
        if raw.len() == 64
            && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && raw.bytes().any(|b| b != b'0')
        {
            Ok(Self(value))
        } else {
            Err("invalid digest")
        }
    }
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Budget {
    wall_ms: u64,
    tokens: u64,
    micro_usd: u64,
    turns: u32,
    depth: u16,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Plan {
    task: Digest,
    seed: Digest,
    build: Digest,
    model_policy: Digest,
    environment: Digest,
    tools_scope: Digest,
    oracle: Digest,
    budget: Budget,
}

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Route {
    DirectNative,
    MissionNative,
    JsonScratch,
    Controlled,
    MissingRuntime,
    MissingTools,
    MissingGrant,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    receipt: Digest,
    parent: Option<Digest>,
    start_ms: u64,
    end_ms: u64,
    depth: u16,
    tokens: Option<u64>,
    micro_usd: Option<u64>,
    model_ms: Option<u64>,
    transport_ms: Option<u64>,
    local_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    receipt: Digest,
    artifact: Digest,
    oracle: Digest,
    fixes_pass: bool,
    regressions_pass: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Terminal {
    Submitted,
    NoCandidate,
    TimedOut,
    Cancelled,
    ProviderError,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    terminal: Terminal,
    host_receipt: Digest,
    grant_receipt: Digest,
    wall_ms: u64,
    observed_turn_count: u32,
    turns: Vec<Turn>,
    candidate: Option<Digest>,
    check: Option<Check>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arm {
    fixture: bool,
    route: Route,
    plan: Plan,
    run: Option<Run>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    version: u8,
    direct: Arm,
    mission: Arm,
}

fn audit<'a>(
    arm: &'a Arm,
    wanted: Route,
    receipts: &mut HashSet<&'a Digest>,
) -> Result<(Value, bool), &'static str> {
    let b = &arm.plan.budget;
    if b.wall_ms == 0 || b.turns == 0 || b.tokens == 0 {
        return Err("invalid_budget");
    }
    let mut issues = vec![];
    if arm.route != wanted {
        issues.push("route_unavailable_or_mismatched");
    }
    if arm.fixture {
        issues.push("fixture");
    }
    let Some(run) = &arm.run else {
        issues.push("missing_run");
        return Ok((json!({"route":arm.route,"issues":issues}), false));
    };
    if !receipts.insert(&run.host_receipt) || !receipts.insert(&run.grant_receipt) {
        return Err("duplicate_receipt");
    }
    if run.turns.is_empty() || run.turns.len() != run.observed_turn_count as usize {
        return Err("incomplete_turn_ledger");
    }
    if run.wall_ms == 0 {
        return Err("invalid_wall_clock");
    }
    let mut depth = 0;
    let mut dispatches = HashMap::new();
    for t in &run.turns {
        if !receipts.insert(&t.receipt) {
            return Err("duplicate_receipt");
        }
        let span = t.end_ms.checked_sub(t.start_ms).ok_or("negative_span")?;
        // Per-turn clock buckets are disjoint. Distinct turns may overlap.
        let known = [t.model_ms, t.transport_ms, t.local_ms]
            .into_iter()
            .flatten()
            .try_fold(0u64, u64::checked_add)
            .ok_or("timing_overflow")?;
        if t.end_ms > run.wall_ms || known > span {
            return Err("impossible_timing");
        }
        // Input is in dispatch order. A parent may already have completed when
        // an asynchronous child starts, but cannot start later than the child.
        if let Some(id) = &t.parent {
            let Some(&(level, start)) = dispatches.get(id) else {
                return Err("missing_parent");
            };
            if t.depth.checked_sub(1) != Some(level) || t.start_ms < start {
                return Err("invalid_lineage");
            }
        } else if t.depth != 0 {
            return Err("invalid_root_depth");
        }
        dispatches.insert(&t.receipt, (t.depth, t.start_ms));
        depth = depth.max(t.depth);
    }
    if wanted == Route::DirectNative && depth != 0 {
        return Err("invalid_root_depth");
    }
    if wanted == Route::MissionNative && depth == 0 {
        issues.push("no_delegated_turn");
    }

    let total = |field: fn(&Turn) -> Option<u64>| {
        let mut n = 0u64;
        let mut known = true;
        for t in &run.turns {
            match field(t) {
                Some(v) => n = n.checked_add(v).ok_or("total_overflow")?,
                None => known = false,
            }
        }
        Ok::<_, &'static str>(known.then_some(n))
    };
    let tokens = total(|t| t.tokens)?;
    let cost = total(|t| t.micro_usd)?;
    let model = total(|t| t.model_ms)?;
    let transport = total(|t| t.transport_ms)?;
    let local = total(|t| t.local_ms)?;
    if tokens.is_none() || cost.is_none() {
        issues.push("unknown_usage");
    }
    if model.is_none() || transport.is_none() || local.is_none() {
        issues.push("unknown_timing");
    }
    if run.wall_ms > b.wall_ms {
        issues.push("over_wall");
    }
    if run.observed_turn_count > b.turns {
        issues.push("over_turns");
    }
    if depth > b.depth {
        issues.push("over_depth");
    }
    if tokens.is_some_and(|n| n > b.tokens) {
        issues.push("over_tokens");
    }
    if cost.is_some_and(|n| n > b.micro_usd) {
        issues.push("over_cost");
    }

    let outcome = match (&run.terminal, &run.candidate, &run.check) {
        (Terminal::NoCandidate, None, None) => "no_candidate",
        (Terminal::TimedOut, None, None) => "timed_out",
        (Terminal::Cancelled, None, None) => {
            issues.push("cancelled");
            "cancelled"
        }
        (Terminal::ProviderError, None, None) => {
            issues.push("provider_error");
            "provider_error"
        }
        (Terminal::Submitted, Some(artifact), Some(check)) => {
            if !receipts.insert(&check.receipt) {
                return Err("duplicate_receipt");
            }
            if artifact != &check.artifact || arm.plan.oracle != check.oracle {
                return Err("stale_oracle");
            }
            match (check.fixes_pass, check.regressions_pass) {
                (true, true) => "reported_resolved",
                (true, false) => "regression",
                (false, true) => "unresolved",
                (false, false) => "unresolved_and_regression",
            }
        }
        _ => return Err("unpaired_artifact_and_check"),
    };
    Ok((
        json!({
            "route":arm.route, "issues":issues, "outcome":outcome,
            "wall_ms":run.wall_ms, "turns":run.observed_turn_count, "depth":depth,
            "tokens":tokens, "micro_usd":cost,
            "sum_model_ms":model, "sum_transport_ms":transport, "sum_local_ms":local,
        }),
        issues.is_empty(),
    ))
}

fn compare(input: &[u8]) -> Result<(Value, u8), &'static str> {
    if input.len() > LIMIT {
        return Err("input_limit");
    }
    let p: Pair = serde_json::from_slice(input).map_err(|_| "invalid_schema")?;
    if p.version != 1 {
        return Err("unsupported_version");
    }
    let mut receipts = HashSet::new();
    let (direct, direct_ok) = audit(&p.direct, Route::DirectNative, &mut receipts)?;
    let (mission, mission_ok) = audit(&p.mission, Route::MissionNative, &mut receipts)?;
    let a = &p.direct.plan;
    let b = &p.mission.plan;
    let mismatches: Vec<_> = [
        (a.task != b.task, "task"),
        (a.seed != b.seed, "seed"),
        (a.build != b.build, "build"),
        (a.model_policy != b.model_policy, "model_policy"),
        (a.environment != b.environment, "environment"),
        (a.tools_scope != b.tools_scope, "tools_scope"),
        (a.oracle != b.oracle, "oracle"),
        (a.budget != b.budget, "budget"),
    ]
    .into_iter()
    .filter_map(|(changed, key)| changed.then_some(key))
    .collect();
    let (status, code) = if p.direct.fixture || p.mission.fixture {
        ("fixture_only", 3)
    } else if !direct_ok || !mission_ok || !mismatches.is_empty() {
        ("not_comparable", 3)
    } else {
        ("review_required", 0)
    };
    Ok((
        json!({"status":status,"mismatches":mismatches,"direct":direct,"mission":mission}),
        code,
    ))
}

fn main() -> ExitCode {
    let mut bytes = vec![];
    let result = io::stdin()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "input_error")
        .and_then(|_| compare(&bytes));
    let (report, code) =
        result.unwrap_or_else(|reason| (json!({"status":"invalid","reason":reason}), 2));
    println!("{report}");
    ExitCode::from(code)
}

#[cfg(test)]
#[path = "slp_paired_trace/tests.rs"]
mod tests;
