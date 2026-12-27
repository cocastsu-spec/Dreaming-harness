//! Direct Codex telemetry, not a billing or cache model. Preserve the
//! provider's distinction between the latest sample and cumulative totals.
//! Ignore extra fields without retaining any identity or prompt metadata.
use serde::{Deserialize, Serialize};
use serde_json::Value;

const SAFE: u64 = (1_u64 << 53) - 1;

// The thread response supplies the model carried on turn/start. Limit the
// receipt to a plain launch slug: a path, URL or opaque object isn't a name.
pub(super) fn start_model(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| codex_model_label(s))
        .map(str::to_owned)
}

/// True for a displayable Codex startup slug, not a claim of availability.
/// Apply this to restored history as well as current reports.
pub fn codex_model_label(name: &str) -> bool {
    name.len() <= 128
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        && !["default", "unavailable", "unknown"]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
}

// These are notifications, not replies or server requests. In particular,
// an explicit null request ID does not make a hybrid envelope authoritative.
fn clean_notification(frame: &Value) -> bool {
    frame.get("id").is_none()
        && frame.get("error").is_none()
        && frame.get("result").is_none()
        && frame["params"]["error"].is_null()
}

// The adapter matches the active thread and turn before calling this. A
// malformed matching sample retires any earlier sample, not a foreign one.
pub(super) fn notification(frame: &Value) -> Option<TokenUsage> {
    if !clean_notification(frame) {
        return None;
    }
    TokenUsage::read(&frame["params"]["tokenUsage"])
}

// A notification can establish a usage-only receipt without a start RPC
// reply. Check redundant IDs rather than accepting contradictory evidence.
pub(super) fn started(frame: &Value, thread: &str, turn: &str) -> bool {
    let params = &frame["params"];
    let notice = &params["turn"];
    clean_notification(frame)
        && notice["error"].is_null()
        && notice.get("items").is_none_or(Value::is_array)
        && notice.get("status").is_none_or(|v| v == "inProgress")
        && params.get("turnId").is_none_or(|v| v == turn)
        && notice.get("threadId").is_none_or(|v| v == thread)
}

// The adapter has matched the method, both IDs, and the completed status.
// This is evidence about that receipt, not the model that served the turn.
pub(super) fn completion(frame: &Value, thread: &str, turn: &str) -> bool {
    let params = &frame["params"];
    let terminal = &params["turn"];
    clean_notification(frame)
        && terminal["items"].is_array()
        && params.get("turnId").is_none_or(|v| v == turn)
        && terminal.get("threadId").is_none_or(|v| v == thread)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    last: Breakdown,
    total: Breakdown,
    model_context_window: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Breakdown {
    input_tokens: u64,
    cached_input_tokens: u64,
    output_tokens: u64,
    reasoning_output_tokens: u64,
    total_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_write_input_tokens: Option<u64>,
}

impl Breakdown {
    fn valid(&self) -> bool {
        self.input_tokens <= SAFE
            && self.cached_input_tokens <= self.input_tokens
            && self.output_tokens <= SAFE
            && self.reasoning_output_tokens <= self.output_tokens
            && self.total_tokens <= SAFE
            && self.cache_write_input_tokens.is_none_or(|n| n <= SAFE)
    }
}

impl TokenUsage {
    /// A complete displayable sample, not billing or a statement of context fit.
    /// Also check restored reports before projecting them; leave storage intact.
    pub fn is_valid(&self) -> bool {
        self.last.valid()
            && self.total.valid()
            && self.model_context_window.is_none_or(|n| (1..=SAFE).contains(&n))
    }

    pub(super) fn read(value: &Value) -> Option<Self> {
        let sample = Self::deserialize(value).ok()?;
        sample.is_valid().then_some(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_only_named_start_models() {
        assert_eq!(
            start_model(&json!("example-3.1_dev")).as_deref(),
            Some("example-3.1_dev")
        );
        for value in [
            Value::Null,
            json!(""),
            json!("DEFAULT"),
            json!("Unavailable"),
            json!("unknown"),
            json!("--private"),
            json!("one two"),
            json!("../path"),
            json!("file:///example"),
            json!("<unknown>"),
            json!("a".repeat(129)),
            json!({"model":"private"}),
        ] {
            assert!(start_model(&value).is_none());
        }
    }

    #[test]
    fn missing_invalid_or_ambiguous_is_unknown_never_inferred_from_another_field() {
        let counts = json!({"inputTokens":100,"cachedInputTokens":80,"outputTokens":27,
            "reasoningOutputTokens":2,"totalTokens":127,"raw":"PRIVATE"});
        let source = json!({"last":counts,"total":counts,"private":"PRIVATE"});
        let parsed = serde_json::to_value(TokenUsage::read(&source).unwrap()).unwrap();
        assert_eq!(parsed["last"]["cachedInputTokens"], 80);
        assert!(parsed["last"].get("cacheWriteInputTokens").is_none());
        assert!(parsed["modelContextWindow"].is_null() && !parsed.to_string().contains("PRIVATE"));
        for (key, value) in [
            ("inputTokens", json!(-1)),
            ("cachedInputTokens", json!(101)),
            ("outputTokens", json!("27")),
            ("totalTokens", json!(1.25)),
            ("reasoningOutputTokens", json!(28)),
            ("cacheWriteInputTokens", json!(SAFE + 1)),
            ("totalTokens", Value::Null),
        ] {
            for row in ["total", "last"] {
                let mut other = source.clone();
                other[row][key] = value.clone();
                assert!(TokenUsage::read(&other).is_none());
            }
        }
    }

    fn check_typed_and_live(source: &Value, valid: bool) {
        // A structurally valid stored sample must still deserialize, including
        // the semantic negatives. No validation/mutation in private serde.
        let typed: TokenUsage = serde_json::from_value(source.clone()).unwrap();
        assert_eq!(typed.is_valid(), valid);
        assert_eq!(TokenUsage::read(source).as_ref(), valid.then_some(&typed));

        // Only existing optional serde normalization is expected on roundtrip.
        let mut expected = source.clone();
        if expected.get("modelContextWindow").is_none() {
            expected["modelContextWindow"] = Value::Null;
        }
        for row in ["last", "total"] {
            if expected[row].get("cacheWriteInputTokens") == Some(&Value::Null) {
                expected[row].as_object_mut().unwrap().remove("cacheWriteInputTokens");
            }
        }
        assert_eq!(serde_json::to_value(&typed).unwrap(), expected);
    }

    #[test]
    fn semantic_usage_bounds_match_typed_history_and_live_read_for_both_rows() {
        let counts = json!({"inputTokens":100,"cachedInputTokens":80,"outputTokens":27,
            "reasoningOutputTokens":2,"totalTokens":127});
        let source = json!({"last":counts,"total":counts});
        check_typed_and_live(&source, true);
        for row in ["last", "total"] {
            for key in ["inputTokens", "outputTokens", "totalTokens", "cacheWriteInputTokens"] {
                for (n, valid) in [(0, true), (SAFE, true), (SAFE + 1, false), (u64::MAX, false)] {
                    let mut other = source.clone();
                    other[row][key] = json!(n);
                    // Zero inputs/outputs are valid only with their subset at zero.
                    if n == 0 && key == "inputTokens" {
                        other[row]["cachedInputTokens"] = json!(0);
                    }
                    if n == 0 && key == "outputTokens" {
                        other[row]["reasoningOutputTokens"] = json!(0);
                    }
                    check_typed_and_live(&other, valid);
                }
            }
            for (key, bound, equal) in [
                ("cachedInputTokens", "inputTokens", 100_u64),
                ("reasoningOutputTokens", "outputTokens", 27_u64),
            ] {
                for (n, valid) in [(0, true), (equal - 1, true), (equal, true), (equal + 1, false)] {
                    let mut other = source.clone();
                    other[row][key] = json!(n);
                    check_typed_and_live(&other, valid);
                }
                for (n, valid) in [(SAFE, true), (SAFE + 1, false), (u64::MAX, false)] {
                    let mut other = source.clone();
                    other[row][bound] = json!(SAFE);
                    other[row][key] = json!(n);
                    check_typed_and_live(&other, valid);
                }
            }
            let mut optional = source.clone();
            optional[row]["cacheWriteInputTokens"] = Value::Null;
            check_typed_and_live(&optional, true);
        }
        for (window, valid) in [
            (Value::Null, true), (json!(1), true), (json!(SAFE), true),
            (json!(0), false), (json!(SAFE + 1), false), (json!(u64::MAX), false),
        ] {
            let mut other = source.clone();
            other["modelContextWindow"] = window;
            check_typed_and_live(&other, valid);
        }
        // Existing structural rejection remains distinct from the predicate.
        for row in ["last", "total"] {
            for key in ["inputTokens", "cachedInputTokens", "outputTokens", "reasoningOutputTokens", "totalTokens"] {
                let mut missing = source.clone();
                missing[row].as_object_mut().unwrap().remove(key);
                assert!(serde_json::from_value::<TokenUsage>(missing.clone()).is_err());
                assert!(TokenUsage::read(&missing).is_none());
                for value in [Value::Null, json!(-1), json!("3"), json!(1.25)] {
                    let mut malformed = source.clone();
                    malformed[row][key] = value;
                    assert!(serde_json::from_value::<TokenUsage>(malformed.clone()).is_err());
                    assert!(TokenUsage::read(&malformed).is_none());
                }
            }
            for value in [json!(-1), json!("3"), json!(1.25)] {
                let mut malformed = source.clone();
                malformed[row]["cacheWriteInputTokens"] = value;
                assert!(serde_json::from_value::<TokenUsage>(malformed.clone()).is_err());
                assert!(TokenUsage::read(&malformed).is_none());
            }
        }
        for value in [json!(-1), json!("3"), json!(1.25)] {
            let mut malformed = source.clone();
            malformed["modelContextWindow"] = value;
            assert!(serde_json::from_value::<TokenUsage>(malformed.clone()).is_err());
            assert!(TokenUsage::read(&malformed).is_none());
        }
    }

    #[test]
    fn valid_usage_preserves_independent_counts_and_optional_zero_or_safe_values() {
        let zero = json!({"inputTokens":0,"cachedInputTokens":0,"outputTokens":0,
            "reasoningOutputTokens":0,"totalTokens":0});
        check_typed_and_live(&json!({"last":zero,"total":zero}), true);
        let mut zero_with_optional = zero.clone();
        zero_with_optional["cacheWriteInputTokens"] = json!(0);
        check_typed_and_live(&json!({"last":zero_with_optional,"total":zero,"modelContextWindow":null}), true);
        let safe = json!({"inputTokens":SAFE,"cachedInputTokens":SAFE,"outputTokens":SAFE,
            "reasoningOutputTokens":SAFE,"totalTokens":SAFE,"cacheWriteInputTokens":SAFE});
        check_typed_and_live(&json!({"last":safe,"total":safe,"modelContextWindow":SAFE}), true);
        // No inferred sums, last-versus-total relationship, cache-write/input
        // constraint or context-window-fit check may be added to this contract.
        let unrelated = json!({
            "last":{"inputTokens":3,"cachedInputTokens":3,"outputTokens":4,
                "reasoningOutputTokens":4,"totalTokens":1,"cacheWriteInputTokens":8},
            "total":{"inputTokens":1,"cachedInputTokens":1,"outputTokens":1,
                "reasoningOutputTokens":1,"totalTokens":0,"cacheWriteInputTokens":9},
            "modelContextWindow":1
        });
        check_typed_and_live(&unrelated, true);
    }
}
