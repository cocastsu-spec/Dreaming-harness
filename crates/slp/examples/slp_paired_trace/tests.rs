use super::*;
use serde_json::Value;

const FIXTURE: &[u8] = include_bytes!("fixture.json");

fn simulated_host_pair() -> Value {
    // Exercise host-record validation with synthetic data only.
    let mut pair: Value = serde_json::from_slice(FIXTURE).unwrap();
    for name in ["direct", "mission"] {
        pair[name]["fixture"] = json!(false);
        pair[name]["route"] = json!(format!("{name}_native"));
    }
    pair
}

fn inspect(pair: &Value) -> Result<(Value, u8), &'static str> {
    compare(&serde_json::to_vec(pair).unwrap())
}

fn blocked(pair: &Value) -> Value {
    let (report, code) = inspect(pair).unwrap();
    assert_eq!(code, 3);
    assert_eq!(report["status"], "not_comparable");
    report
}

#[test]
fn parallel_time_is_not_wall_time_and_fixture_is_never_native() {
    let (report, code) = compare(FIXTURE).unwrap();
    assert_eq!(code, 3);
    assert_eq!(report["status"], "fixture_only");
    let m = &report["mission"];
    assert_eq!(m["wall_ms"], 860);
    assert_eq!(m["sum_model_ms"], 1230);
    assert_eq!(m["sum_transport_ms"], 142);
    assert_eq!(m["sum_local_ms"], 33);
    assert_eq!(m["tokens"], 950);
    assert_eq!(m["micro_usd"], 420);
    assert_eq!(m["outcome"], "regression");
    let mut pair = simulated_host_pair();
    pair["mission"]["fixture"] = json!(true);
    assert_eq!(inspect(&pair).unwrap().1, 3);
}

#[test]
fn eligibility_never_depends_on_who_won() {
    let mut pair = simulated_host_pair();
    for (fix, regress, expected) in [
        (false, false, "unresolved_and_regression"),
        (false, true, "unresolved"),
        (true, false, "regression"),
        (true, true, "reported_resolved"),
    ] {
        pair["mission"]["run"]["check"]["fixes_pass"] = json!(fix);
        pair["mission"]["run"]["check"]["regressions_pass"] = json!(regress);
        let (report, code) = inspect(&pair).unwrap();
        assert_eq!(code, 0);
        assert_eq!(report["status"], "review_required");
        assert_eq!(report["mission"]["outcome"], expected);
    }
}

#[test]
fn scratch_unavailable_and_controlled_modes_never_qualify() {
    for route in [
        "json_scratch",
        "missing_runtime",
        "missing_tools",
        "missing_grant",
        "controlled",
        "direct_native",
    ] {
        let mut pair = simulated_host_pair();
        pair["mission"]["route"] = json!(route);
        assert_eq!(blocked(&pair)["mission"]["route"], route);
        pair["mission"]["run"] = Value::Null;
        let r = blocked(&pair);
        assert!(r["mission"]["issues"]
            .as_array()
            .unwrap()
            .contains(&json!("missing_run")));
    }
}

#[test]
fn each_parity_key_is_independent() {
    for field in [
        "build",
        "task",
        "seed",
        "environment",
        "tools_scope",
        "model_policy",
        "oracle",
        "budget",
    ] {
        let mut pair = simulated_host_pair();
        if field == "budget" {
            pair["direct"]["plan"][field]["turns"] = json!(7);
        } else {
            let changed = json!(dreaming_slp::sha256(b"changed"));
            pair["direct"]["plan"][field] = changed.clone();
            if field == "oracle" {
                pair["direct"]["run"]["check"][field] = changed;
            }
        }
        assert_eq!(blocked(&pair)["mismatches"], json!([field]));
    }
}

#[test]
fn caps_apply_across_all_turns_exactly_once() {
    let mut pair = simulated_host_pair();
    for side in ["direct", "mission"] {
        pair[side]["plan"]["budget"] =
            json!({"wall_ms":1000,"micro_usd":420,"tokens":950,"turns":3,"depth":1});
    }
    assert_eq!(inspect(&pair).unwrap().1, 0);
    for (field, limit, reason) in [
        ("wall_ms", 859, "over_wall"),
        ("micro_usd", 419, "over_cost"),
        ("tokens", 949, "over_tokens"),
        ("turns", 2, "over_turns"),
        ("depth", 0, "over_depth"),
    ] {
        let mut row = pair.clone();
        for side in ["direct", "mission"] {
            row[side]["plan"]["budget"][field] = json!(limit);
        }
        assert_eq!(blocked(&row)["mission"]["issues"], json!([reason]));
    }
}

#[test]
fn missing_usage_or_clock_does_not_become_zero() {
    for (field, output) in [
        ("tokens", "tokens"),
        ("micro_usd", "micro_usd"),
        ("model_ms", "sum_model_ms"),
        ("local_ms", "sum_local_ms"),
        ("transport_ms", "sum_transport_ms"),
    ] {
        let mut p = simulated_host_pair();
        p["mission"]["run"]["turns"][1][field] = Value::Null;
        assert_eq!(blocked(&p)["mission"][output], Value::Null);
    }
}

#[test]
fn candidate_must_be_the_one_actually_checked() {
    for field in ["candidate", "check"] {
        let mut p = simulated_host_pair();
        p["mission"]["run"][field] = Value::Null;
        assert_eq!(inspect(&p), Err("unpaired_artifact_and_check"));
    }
    for field in ["artifact", "oracle"] {
        let mut p = simulated_host_pair();
        p["mission"]["run"]["check"][field] = json!(dreaming_slp::sha256(b"before merge"));
        assert_eq!(inspect(&p), Err("stale_oracle"));
    }
}

#[test]
fn interrupted_or_failed_attempts_are_not_silently_dropped() {
    for terminal in ["timed_out", "no_candidate", "cancelled", "provider_error"] {
        let mut p = simulated_host_pair();
        let run = &mut p["mission"]["run"];
        run["terminal"] = json!(terminal);
        run["check"] = Value::Null;
        run["candidate"] = Value::Null;
        let (report, code) = inspect(&p).unwrap();
        assert_eq!(report["mission"]["outcome"], terminal);
        assert_eq!(report["mission"]["micro_usd"], 420);
        assert_eq!(
            code,
            if matches!(terminal, "cancelled" | "provider_error") {
                3
            } else {
                0
            }
        );
    }
}

#[test]
fn no_truncation_or_duplicate_evidence_across_arms() {
    let mut p = simulated_host_pair();
    p["mission"]["run"]["turns"].as_array_mut().unwrap().pop();
    assert_eq!(inspect(&p), Err("incomplete_turn_ledger"));
    for path in [
        "/host_receipt",
        "/grant_receipt",
        "/turns/0/receipt",
        "/check/receipt",
    ] {
        let mut p = simulated_host_pair();
        *p["mission"]["run"].pointer_mut(path).unwrap() =
            p["direct"]["run"].pointer(path).unwrap().clone();
        assert_eq!(inspect(&p), Err("duplicate_receipt"));
    }
}

#[test]
fn invalid_intervals_and_overflow_fail_closed() {
    for (field, value, reason) in [
        ("end_ms", 99, "negative_span"),
        ("end_ms", 861, "impossible_timing"),
        ("local_ms", 99, "impossible_timing"),
        ("model_ms", u64::MAX, "timing_overflow"),
        ("tokens", u64::MAX, "total_overflow"),
        ("micro_usd", u64::MAX, "total_overflow"),
    ] {
        let mut p = simulated_host_pair();
        p["mission"]["run"]["turns"][1][field] = json!(value);
        assert_eq!(inspect(&p), Err(reason));
    }
}

#[test]
fn a_direct_turn_cannot_be_nested_or_a_mission_just_one_root() {
    let mut p = simulated_host_pair();
    p["direct"]["run"]["turns"][0]["depth"] = json!(1);
    assert_eq!(inspect(&p), Err("invalid_root_depth"));
    let mut p = simulated_host_pair();
    for turn in p["mission"]["run"]["turns"].as_array_mut().unwrap() {
        turn["depth"] = json!(0);
        turn["parent"] = Value::Null;
    }
    assert_eq!(
        blocked(&p)["mission"]["issues"],
        json!(["no_delegated_turn"])
    );
}

#[test]
fn reject_unknown_fields_versions_raw_metadata_and_oversize_input() {
    assert_eq!(compare(&vec![0; LIMIT + 1]), Err("input_limit"));
    let mut p = simulated_host_pair();
    p["direct"]["run"]["turns"][0]["prompt"] = json!("not allowed");
    assert_eq!(inspect(&p), Err("invalid_schema"));
    let mut p = simulated_host_pair();
    p["version"] = json!(2);
    assert_eq!(inspect(&p), Err("unsupported_version"));
    for bad in [
        "",
        "sha256:",
        "provider-session-id",
        &format!("sha256:{}", "0".repeat(64)),
    ] {
        let mut p = simulated_host_pair();
        p["direct"]["plan"]["seed"] = json!(bad);
        assert_eq!(inspect(&p), Err("invalid_schema"));
    }
}

#[test]
fn children_need_a_preceding_parent_in_the_same_arm() {
    let mut p = simulated_host_pair();
    p["mission"]["run"]["turns"][1]["depth"] = json!(2);
    assert_eq!(inspect(&p), Err("invalid_lineage"));
    let mut p = simulated_host_pair();
    p["mission"]["run"]["turns"][1]["parent"] = p["direct"]["run"]["turns"][0]["receipt"].clone();
    assert_eq!(inspect(&p), Err("missing_parent"));
    let mut p = simulated_host_pair();
    p["mission"]["run"]["turns"][0]["start_ms"] = json!(1);
    p["mission"]["run"]["turns"][1]["start_ms"] = json!(0);
    assert_eq!(inspect(&p), Err("invalid_lineage"));
}

#[test]
fn gateway_preflight_is_not_a_dreaming_turn_or_a_terminal_outcome() {
    // Synthetic, redacted gateway-only observation; no Dreaming dispatch receipt.
    let preflight = json!({"responses_http":200, "upstream_calls":1, "marker_seen":true});
    for absent in [&["direct"][..], &["mission"][..], &["direct", "mission"][..]] {
        let mut pair: Value = serde_json::from_slice(FIXTURE).unwrap();
        for &arm in absent {
            pair[arm]["route"] = json!("missing_runtime");
            pair[arm]["run"] = Value::Null;
        }
        let (report, code) = inspect(&pair).unwrap();
        assert_eq!((code, &report["status"]), (3, &json!("fixture_only")));
        for arm in ["direct", "mission"] {
            if absent.contains(&arm) {
                assert!(report[arm]["issues"].as_array().unwrap().contains(&json!("missing_run")));
                for field in ["turns", "outcome", "wall_ms", "tokens"] {
                    assert!(report[arm].get(field).is_none(), "{arm}.{field}");
                }
                // Substituting the gateway response itself, even for one missing arm,
                // must not produce either a valid run or a comparable pair.
                let mut substituted = pair.clone();
                substituted[arm]["run"] = preflight.clone();
                assert_eq!(inspect(&substituted), Err("invalid_schema"));
            } else {
                // Preserve this arm's own fixture ledger; never borrow its turns.
                assert_eq!(report[arm]["turns"], pair[arm]["run"]["observed_turn_count"]);
            }
        }
    }
}
