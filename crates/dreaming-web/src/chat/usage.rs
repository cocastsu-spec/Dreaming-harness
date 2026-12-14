//! Startup configuration and reported counts. Neither proves execution or cost.
//! Keep the answer, Stop, and the composer independent of this disclosure.
use super::*;

fn format_count(n: &Value) -> String {
    let Some(n) = n.as_u64() else {
        return "Unknown".into();
    };
    let digits = n.to_string();
    let mut s = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            s.push(',');
        }
        s.push(c);
    }
    s
}

pub(super) fn view(t: &Thread) -> Html {
    if t.provider != "codex"
        || t.status != "completed"
        || t.supervisor_for.is_some()
        || t.cockpit_pin.is_some()
    {
        return html! {};
    }
    let data = t.usage.as_ref().unwrap_or(&Value::Null);
    let last = &data["last"];
    let total = &data["total"];
    let rows = [
        ("Input", "inputTokens"),
        ("Cached input", "cachedInputTokens"),
        ("Cache writes", "cacheWriteInputTokens"),
        ("Output", "outputTokens"),
        ("Reasoning", "reasoningOutputTokens"),
        ("Total", "totalTokens"),
    ];
    let reported = last["totalTokens"].is_u64() && total["totalTokens"].is_u64();
    html! {
        details.identities.provider-usage {
            summary {
                @if reported {
                    "Model & usage · " (format_count(&last["totalTokens"])) " tokens last call"
                } @else {
                    "Model & usage · tokens unknown"
                }
            }
            p.model-receipt {
                "Requested: " bdi { (t.model.as_deref().unwrap_or("CLI default")) }
                " · At turn start: " bdi { (t.start_model.as_deref().unwrap_or("Unknown")) }
            }
            small { "Start settings do not confirm the final model used." }
            @if reported {
                table aria-label="Token usage reported by Codex" {
                    thead { tr {
                        th scope="col" { "Tokens" }
                        th scope="col" { "Latest call" }
                        th scope="col" { "Cumulative" }
                    } }
                    tbody {
                        @for (label,key) in rows {
                            tr {
                                th scope="row" { (label) }
                                td { (format_count(&last[key])) }
                                td { (format_count(&total[key])) }
                            }
                        }
                    }
                }
                p { "Model context window: " (format_count(&data["modelContextWindow"])) }
                small { "Reported by Codex, not an estimate or bill. Cached input and reasoning are not extra totals." }
            } @else {
                p { "No usable Codex usage report for this turn. Unknown does not mean zero." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usage_is_an_observation_for_completed_direct_codex_only() {
        let mut t: Thread = serde_json::from_value(
            json!({"provider":"codex","status":"completed","messages":[],
            "id":"thread","turnId":"turn","stopping":false,"title":"sample"}),
        )
        .unwrap();
        let legacy = view(&t).into_string();
        assert!(
            legacy.contains("tokens unknown")
                && legacy.contains("CLI default")
                && legacy.contains("Unknown")
        );
        t.model = Some("fixture".into());
        assert!(view(&t)
            .into_string()
            .contains("At turn start: <bdi>Unknown</bdi>"));
        t.start_model = Some("model-2.1".into());
        let named = view(&t).into_string();
        assert!(named.contains("Requested: <bdi>fixture</bdi>"));
        assert!(named.contains("At turn start: <bdi>model-2.1</bdi>"));
        t.usage = Some(
            json!({"last":{"totalTokens":1234,"cachedInputTokens":0},"total":{"totalTokens":80021},
            "modelContextWindow":null,"extra":"private"}),
        );
        let html = view(&t).into_string();
        assert!(html.contains("1,234 tokens") && html.contains("80,021") && html.contains(">0<"));
        assert!(html.contains("Unknown") && !html.contains("private"));
        t.status = "running".into();
        assert!(view(&t).into_string().is_empty());
        t.status = "completed".into();
        t.cockpit_pin = Some(json!({}));
        assert!(view(&t).into_string().is_empty());
        t.cockpit_pin = None;
        t.supervisor_for = Some("target".into());
        assert!(view(&t).into_string().is_empty());
        t.supervisor_for = None;
        t.provider = "claude".into();
        assert!(view(&t).into_string().is_empty());
    }
}
