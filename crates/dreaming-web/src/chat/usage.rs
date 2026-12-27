//! Startup configuration and reported counts. Neither identifies the execution model.
//! Keep the answer, Stop, and the composer independent of this disclosure.
use super::*;

// Keep the persisted startup label to the exact display grammar accepted by
// dreaming-providers' codex_model_label. Restored rows are not fresh reports.
fn valid_start_model(name: &str) -> bool {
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
    let start_model = t
        .start_model
        .as_deref()
        .filter(|name| valid_start_model(name))
        .unwrap_or("Unknown");
    // Keep the same historical request interpretation as Session info.
    // A plain Codex history may not record the request; neither the CLI
    // default nor this turn's reported startup model proves what was chosen.
    // Profile-bound presentation is deliberately unchanged here.
    let requested_model = match t.model.as_deref() {
        None | Some("") if t.profile.is_none() => "Not recorded",
        Some(model) => model,
        None => "CLI default",
    };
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
                "Requested: " bdi { (requested_model) }
                " · At turn start: " bdi { (start_model) }
            }
            small { "Actual model and provider used: Unknown." }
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
            p { "Usage by actual model: Unknown. Codex does not report a per-model breakdown here." }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restored_startup_label_is_rendered_only_with_the_native_slug_grammar() {
        let mut t: Thread = serde_json::from_value(json!({
            "provider":"codex","status":"completed","messages":[],
            "id":"thread","turnId":"turn","stopping":false,"title":"sample",
            "usage":{"last":{"totalTokens":1234},"total":{"totalTokens":80021}}
        }))
        .unwrap();
        let check = |t: &Thread, expected: &str| {
            let markup = view(t).into_string();
            assert!(markup.contains(&format!(
                "Requested: <bdi>Not recorded</bdi> · At turn start: <bdi>{expected}</bdi>"
            )));
            assert!(markup.contains("Actual model and provider used: Unknown."));
            assert!(markup.contains("Usage by actual model: Unknown."));
            assert!(markup.contains("1,234 tokens") && markup.contains("80,021"));
            assert!(!markup.contains("PRIVATE"));
        };
        check(&t, "Unknown");
        for valid in ["A9._-beta".to_owned(), "a".repeat(128)] {
            t.start_model = Some(valid.clone());
            check(&t, &valid);
        }
        for invalid in [
            "".into(),
            "DEFAULT".into(),
            "Unavailable".into(),
            "uNkNoWn".into(),
            "-PRIVATE".into(),
            ".PRIVATE".into(),
            "https://example.invalid/PRIVATE".into(),
            "file:///PRIVATE".into(),
            "../PRIVATE".into(),
            r"C:\PRIVATE".into(),
            "a PRIVATE".into(),
            "a\nPRIVATE".into(),
            "a\u{202e}PRIVATE".into(),
            "aλPRIVATE".into(),
            "a".repeat(129),
        ] {
            t.start_model = Some(invalid);
            check(&t, "Unknown");
        }
    }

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
                && legacy.contains("Not recorded")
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
        assert!(named.contains("<summary>"));
        assert!(named.contains("Actual model and provider used: Unknown."));
        assert!(named.contains("Usage by actual model: Unknown."));
        t.usage = Some(
            json!({"last":{"totalTokens":1234,"cachedInputTokens":0},"total":{"totalTokens":80021},
            "modelContextWindow":null,"extra":"private"}),
        );
        let html = view(&t).into_string();
        assert!(html.contains("1,234 tokens") && html.contains("80,021") && html.contains(">0<"));
        assert!(html.contains("Usage by actual model: Unknown.") && !html.contains("private"));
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


    #[test]
    fn ordinary_requested_model_absence_matches_session_info_without_inferring_startup() {
        let source = json!({
            "provider":"codex","status":"completed","messages":[],
            "id":"thread","turnId":"turn","stopping":false,"title":"sample",
            "mode":"read-only","startModel":"observed-start-model",
            "usage":{"last":{"totalTokens":1234},"total":{"totalTokens":80021}}
        });
        for requested in [None, Some(Value::Null), Some(json!(""))] {
            let mut raw = source.clone();
            if let Some(requested) = requested {
                raw["model"] = requested;
            }
            let t: Thread = serde_json::from_value(raw.clone()).unwrap();
            let markup = view(&t).into_string();
            assert!(markup.contains("Requested: <bdi>Not recorded</bdi> · At turn start: <bdi>observed-start-model</bdi>"));
            assert!(!markup.contains("CLI default"));
            assert!(markup.contains("Actual model and provider used: Unknown."));
            assert!(markup.contains("1,234 tokens") && markup.contains("80,021"));
            let mut snapshot: Snapshot = serde_json::from_value(json!({
                "projectId":"project","providers":[],"threads":[raw]
            })).unwrap();
            snapshot.local = true;
            let c = Chat { open: true, selected: Some("thread".into()), snapshot: Some(snapshot), ..Chat::default() };
            let session = super::super::session_info::fields(&c, "project").unwrap().into_string();
            assert!(session.contains("<dt>Requested model</dt><dd>Not recorded</dd>"));
            assert!(!session.contains("observed-start-model"));
        }

        let mut t: Thread = serde_json::from_value(source.clone()).unwrap();
        t.model = Some("selected-model".into());
        let named = view(&t).into_string();
        assert!(named.contains("Requested: <bdi>selected-model</bdi> · At turn start: <bdi>observed-start-model</bdi>"));
        assert!(!named.contains("Not recorded"));
        t.model = Some("<recorded>".into());
        assert!(view(&t).into_string().contains("Requested: <bdi>&lt;recorded&gt;</bdi>"));

        // Do not alter the separately profile-bound historical display.
        t.profile = Some(json!({"id":"profile","version":1}));
        t.model = None;
        let profile_default = view(&t).into_string();
        assert!(profile_default.contains("Requested: <bdi>CLI default</bdi> · At turn start: <bdi>observed-start-model</bdi>"));
        assert!(!profile_default.contains("Not recorded"));
        t.model = Some(String::new());
        assert!(view(&t).into_string().contains("Requested: <bdi></bdi> · At turn start: <bdi>observed-start-model</bdi>"));
    }
}
