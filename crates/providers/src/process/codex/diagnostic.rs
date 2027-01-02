//! Only app-owned messages reach the transcript: app-server error text,
//! additionalDetails and metadata may include credentials or private paths.
use serde_json::Value;

pub(super) fn setup(method: &str, error: &Value) -> String {
    // app-server 0.177.4 reports Linux filesystem sandbox setup via RPC,
    // before a turn exists. Never instruct users to weaken host permissions.
    if matches!(method, "thread/start" | "thread/resume")
        && error["code"] == -32603
        && error["message"].as_str().is_some_and(|m| {
            m.contains("fs sandbox helper failed")
                || m.contains("error building bubblewrap command")
        })
    {
        return "Codex could not open the project in its local sandbox. No turn was sent. Check that this host supports the Codex sandbox.".into();
    }
    format!("Codex rejected {method}. Check native login, model and permissions.")
}

// Classify only structured CodexErrorInfo on the matching terminal event.
// Retrying notifications do not decide a turn's outcome.
pub(super) fn failure(error: &Value) -> &'static str {
    let info = &error["codexErrorInfo"];
    // CodexAdapterV2.ts (T3 baseline ec6317f6) distinguishes exhausted
    // HTTP 429 retries from a dropped stream. Never replay a failed turn.
    if let Some(fields) = info.as_object().filter(|m| m.len() == 1) {
        for key in [
            "httpConnectionFailed",
            "responseStreamConnectionFailed",
            "responseStreamDisconnected",
            "responseTooManyFailedAttempts",
        ] {
            if let Some(detail) = fields.get(key).filter(|v| v.is_object()) {
                return match detail["httpStatusCode"].as_u64() {
                    Some(429) => "Codex reported a rate or usage limit. Check provider availability before trying again.",
                    Some(401) => "Codex authentication failed. Check the selected provider's sign-in.",
                    Some(500..=599) => "The Codex provider returned a server error. Review any changes before trying again later.",
                    _ => "Codex reported a connection problem. Review any changes before sending again.",
                };
            }
        }
    }
    match info.as_str() {
        Some("unauthorized") =>
            "Codex authentication failed. Check the selected provider's sign-in.",
        Some("modelNotFound") =>
            "Codex could not find the selected model. Refresh the model list and check the selection.",
        Some("usageLimitExceeded" | "sessionBudgetExceeded" | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded" | "organizationSpendLimitExceeded") =>
            "Codex reported a usage limit. Check the provider's available quota or budget.",
        Some("contextWindowExceeded") =>
            "Codex ran out of context. Start a new chat with a shorter handoff.",
        Some("rateLimitExceeded" | "serverOverloaded" | "flexUnavailable" | "policyCapacityUnavailable") =>
            "Codex reported a capacity or rate limit. Review any changes before trying again later.",
        Some("sandboxError") =>
            "The Codex sandbox failed. Review any changes and check the project environment.",
        _ => "Codex turn failed. Review the project before sending again.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn classify_only_known_terminal_codes_and_never_forward_provider_text() {
        for (code, hint) in [
            (json!("contextWindowExceeded"), "shorter handoff"),
            (json!("rateLimitExceeded"), "rate limit"),
            (json!("sandboxError"), "sandbox"),
            (json!("sessionBudgetExceeded"), "usage limit"),
            (json!("organizationSpendLimitExceeded"), "usage limit"),
            (
                json!({"responseStreamConnectionFailed":{"httpStatusCode":502}}),
                "server error",
            ),
            (
                json!({"responseTooManyFailedAttempts":{"httpStatusCode":429}}),
                "usage limit",
            ),
            (
                json!({"httpConnectionFailed":{"httpStatusCode":401}}),
                "authentication",
            ),
            (json!({"responseStreamDisconnected":null}), "turn failed"),
            (
                json!({"httpConnectionFailed":{},"unknown":{}}),
                "turn failed",
            ),
            (json!("PRIVATE-FIXTURE"), "turn failed"),
        ] {
            let message = failure(
                &json!({"codexErrorInfo":code, "message":"PRIVATE-FIXTURE", "additionalDetails":"PRIVATE-FIXTURE"}),
            );
            assert!(message.contains(hint) && !message.contains("PRIVATE-FIXTURE"));
        }
        let error = json!({"code":-32603,"message":"PRIVATE-FIXTURE: fs sandbox helper failed"});
        assert!(setup("thread/resume", &error).contains("local sandbox"));
        assert!(!setup("model/list", &error).contains("local sandbox"));
        assert!(!setup(
            "thread/start",
            &json!({"code":-1,"message":error["message"]})
        )
        .contains("local sandbox"));
    }

    #[test]
    fn unknown_http_status_does_not_promote_provider_text_to_diagnosis() {
        let error = json!({
            "codexErrorInfo": {"httpConnectionFailed": {"httpStatusCode": 418}},
            "message": "PRIVATE-FIXTURE-401: HTTP 401 authentication failed",
            "additionalDetails": "PRIVATE-FIXTURE-429: HTTP 429 usage limit"
        });
        assert_eq!(
            failure(&error),
            "Codex reported a connection problem. Review any changes before sending again."
        );
    }
}
