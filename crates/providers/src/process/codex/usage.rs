//! Direct Codex telemetry, not a billing or cache model. Preserve the
//! provider's distinction between the latest sample and cumulative totals.
//! Ignore extra fields without retaining any identity or prompt metadata.
use serde::{Deserialize, Serialize};
use serde_json::Value;

const SAFE: u64 = (1_u64 << 53) - 1;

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
    pub(super) fn read(value: &Value) -> Option<Self> {
        let sample = Self::deserialize(value).ok()?;
        (sample.last.valid()
            && sample.total.valid()
            && sample
                .model_context_window
                .is_none_or(|n| (1..=SAFE).contains(&n)))
        .then_some(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
}
