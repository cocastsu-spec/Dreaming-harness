//! Presentation only. The command, path and explanation are provider text.
//! An operator decision is not an assertion that a command ran or succeeded.
use super::*;

const COMMAND: &str = "item/commandExecution/requestApproval";
const FILES: &str = "item/fileChange/requestApproval";

fn operation(raw: &str) -> Option<(&str, Value)> {
    let (kind, payload) = raw.split_once('\n')?;
    if !matches!(kind, COMMAND | FILES) {
        return None;
    }
    let data: Value = serde_json::from_str(payload).ok()?;
    data.is_object().then_some((kind, data))
}

// Avoid inserting actual bidirectional control characters into the consent
// text. Whitespace stays intact, and the original structured request is
// available for inspection without making the terminal editable.
pub(super) fn visible(text: &str) -> String {
    let mut s = String::new();
    for c in text.chars() {
        match c {
            '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => s.extend(c.escape_unicode()),
            _ => s.push(c),
        }
    }
    s
}

pub(super) fn prompt(raw: &str) -> Html {
    let Some((kind, data)) = operation(raw) else {
        return html! { strong { "Waiting for approval" } pre { (visible(raw)) } };
    };
    if kind == COMMAND && (!data["command"].is_string() || !data["cwd"].is_string()) {
        return html! { strong { "Review the complete command request" } pre { (visible(raw)) } };
    }
    let known = [
        "command",
        "cwd",
        "reason",
        "threadId",
        "turnId",
        "itemId",
        "approvalId",
        "availableDecisions",
    ];
    let extras = data.as_object().is_some_and(|obj| {
        obj.iter()
            .any(|(key, value)| !value.is_null() && !known.contains(&key.as_str()))
    });
    html! {
        @if let (COMMAND,Some(cmd),Some(cwd))=(kind,data["command"].as_str(),data["cwd"].as_str()) {
            strong { "Run this command once?" }
            pre.approval-command dir="ltr" { code { (visible(cmd)) } }
            p { "Working folder: " code dir="ltr" { (visible(cwd)) } }
        } @else {
            strong { "Review this file change" }
        }
        @if let Some(reason)=data["reason"].as_str().filter(|s|!s.is_empty()) {
            p { "Provider reason: " bdi { (visible(reason)) } }
        }
        details.approval-details open[extras || kind==FILES] {
            summary { @if extras || kind==FILES { "Check the complete request before approving" } @else { "Request details" } }
            pre dir="ltr" { (visible(raw)) }
        }
    }
}

pub(super) fn summary(raw: &str) -> Option<(&'static str, String)> {
    if let Some((kind, data)) = operation(raw) {
        return match kind {
            COMMAND => Some(("Approval requested", visible(data["command"].as_str()?))),
            FILES => Some(("Approval requested", "File change".into())),
            _ => None,
        };
    }
    let (event, payload) = raw.split_once(' ')?;
    if !matches!(event, "item/started" | "item/completed") {
        return None;
    }
    let data: Value = serde_json::from_str(payload).ok()?;
    match data["type"].as_str()? {
        "commandExecution" => Some(("Command", visible(data["command"].as_str()?))),
        "fileChange" => Some((
            "File activity",
            visible(data["changes"].as_array()?.first()?["path"].as_str()?),
        )),
        _ => None,
    }
}

pub(super) fn decision(raw: &str) -> Html {
    let (kind, label) = if raw.starts_with("Approved request ") {
        ("approved", "Approved once")
    } else if raw.starts_with("Declined request ") {
        ("declined", "Declined")
    } else {
        return html! { p.warning dir="auto" { (raw) } };
    };
    html! {
        details.decision data-decision=(kind) {
            summary { (label) }
            small { "Decision for this request only. Execution is reported separately." }
            code { (raw) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_context_preserves_text_is_inert_and_extra_scope_is_visible() {
        let raw = format!(
            "{COMMAND}\n{}",
            json!({"command":"cargo test -- <tag>\u{202e}","cwd":"β", "reason":"Check <input>", "extraScope":"more"})
        );
        let html = prompt(&raw).into_string();
        assert!(html.contains("Run this command once?") && html.contains("Working folder: "));
        assert!(html.contains("cargo test -- &lt;tag&gt;\\u{202e}") && !html.contains('\u{202e}'));
        assert!(html.contains("Check &lt;input&gt;") && html.contains(" open>"));
        assert!(html.contains("extraScope") && !html.contains("<tag>"));
        let file = prompt(&format!(
            "{FILES}\n{}",
            json!({"changes":[{"path":"lib.rs"}]})
        ))
        .into_string();
        assert!(
            file.contains("Review this file change")
                && file.contains("lib.rs")
                && file.contains(" open>")
        );
        let partial = prompt(&format!("{COMMAND}\n{{}}")).into_string();
        assert!(partial.contains("complete command request") && !partial.contains("file change"));
        let malformed = prompt("invalid\n<svg>").into_string();
        assert!(malformed.contains("&lt;svg&gt;") && !malformed.contains("<svg>"));
    }

    #[test]
    fn decisions_never_claim_execution_and_unrecognized_events_remain_readable() {
        let event = "item/started {\"type\":\"commandExecution\",\"command\":\"cargo test\"}";
        assert_eq!(summary(event), Some(("Command", "cargo test".into())));
        assert!(summary("item/started {bad").is_none());
        for (status, label) in [("Approved", "Approved once"), ("Declined", "Declined")] {
            let html = decision(&format!("{status} request example")).into_string();
            assert!(html.contains(label) && html.contains("example"));
            assert!(!html.contains("Command completed") && !html.contains("Tests passed"));
        }
    }
}
