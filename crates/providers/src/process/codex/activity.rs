//! A command observation is not an approval request. Retain the legacy
//! read-only renderer's JSON envelope, not the CLI's native metadata.
use super::*;

// Count a safe upper bound on the escaped JSON bytes and keep the resulting
// envelope valid even when a single output is larger than the activity row.
// Reserve space for all field names, numbers, separators and clipping labels.
fn excerpt(s: &str, room: &mut usize) -> String {
    for (i, c) in s.char_indices() {
        let bytes = match c {
            '"' | '\\' => 2,
            '\0'..='\u{1f}' => 6,
            _ => c.len_utf8(),
        };
        if bytes > *room {
            *room = 0;
            return format!("{}\n[truncated]", &s[..i]);
        }
        *room -= bytes;
    }
    s.to_owned()
}

pub(super) fn command(project: &Path, method: &str, item: &Value) -> String {
    let mut visible = json!({"type":"commandExecution"});
    let mut room = 16_000;
    if let Some(cmd) = item["command"].as_str() {
        visible["command"] = excerpt(cmd, &mut room).into();
    }
    if let Some(path) = workspace::directory(project, &item["cwd"]) {
        visible["cwd"] = excerpt(path, &mut room).into();
    }
    if let Some(status) = item["status"]
        .as_str()
        .filter(|s| matches!(*s, "inProgress" | "completed" | "failed" | "declined"))
    {
        visible["status"] = status.into();
    }
    if let Some(code) = item["exitCode"]
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
    {
        visible["exitCode"] = code.into();
    }
    if let Some(ms) = item["durationMs"].as_i64().filter(|ms| *ms >= 0) {
        visible["durationMs"] = ms.into();
    }
    if let Some(output) = item["aggregatedOutput"].as_str() {
        visible["aggregatedOutput"] = excerpt(output, &mut room).into();
    }
    format!("{method} {visible}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_native_fields_or_wrongly_typed_values_in_read_only_activity() {
        let project = std::env::current_dir().unwrap().canonicalize().unwrap();
        let visible = command(
            &project,
            "item/started",
            &json!({
                "id":"PRIVATE-ID", "command":{"value":"PRIVATE-CMD"}, "status":"PRIVATE-STATE",
                "environment":{"key":"PRIVATE-ENV"}, "aggregatedOutput":["PRIVATE-OUTPUT"],
                "durationMs":-1,"exitCode":i64::MAX,"cwd":project.parent(),
                "commandActions":[{"command":"PRIVATE-SOURCE"}]
            }),
        );
        assert_eq!(visible, r#"item/started {"type":"commandExecution"}"#);
    }

    #[test]
    fn escaped_unicode_output_stays_bounded_and_parseable() {
        let project = std::env::current_dir().unwrap().canonicalize().unwrap();
        let visible = command(
            &project,
            "item/completed",
            &json!({
                "command":"test β", "status":"completed", "cwd":project,
                "durationMs":i64::MAX,"exitCode":0,
                "aggregatedOutput":"🧪\n\\\"\u{1}".repeat(16_384)
            }),
        );
        assert!(visible.len() <= 16_384);
        let item: Value =
            serde_json::from_str(visible.strip_prefix("item/completed ").unwrap()).unwrap();
        assert_eq!(item["command"], "test β");
        assert_eq!(item["cwd"], ".");
        assert!(item["aggregatedOutput"]
            .as_str()
            .unwrap()
            .ends_with("[truncated]"));
    }
}
