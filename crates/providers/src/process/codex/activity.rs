//! An activity observation is not an approval request. Retain the legacy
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

fn observation(kind: &str, item: &Value) -> Value {
    let mut visible = json!({"type":kind});
    if let Some(status) = item["status"]
        .as_str()
        .filter(|s| matches!(*s, "inProgress" | "completed" | "failed" | "declined"))
    {
        visible["status"] = status.into();
    }
    visible
}

// Unconfigured external capabilities may still appear in provider history.
// Never persist arguments, results, queries, peer prompts or native IDs.
// Use only the v2 enum for the given kind. Web search has no status field.
pub(super) fn external(method: &str, kind: &str, item: &Value) -> String {
    let reported = item["status"].as_str().unwrap_or_default();
    let (kind, status) = match kind {
        "mcpToolCall" | "dynamicToolCall" | "collabAgentToolCall" => {
            let status = match reported {
                "inProgress" | "completed" | "failed" => reported,
                "interrupted" if kind == "collabAgentToolCall" => reported,
                _ => "unknown",
            };
            (kind, status)
        }
        "webSearch" => ("webSearch", "unknown"),
        _ => ("unknown", "unknown"),
    };
    format!("{method} {}", json!({"type":kind,"status":status}))
}

// Keep proposal details in the separate consent channel. These display
// rows must never supply the changes used to authorize a file operation.
fn change(project: &Path, source: &Value, room: &mut usize) -> Option<Value> {
    let path = workspace::file(project, &source["path"])?;
    let kind = &source["kind"];
    let action = kind["type"]
        .as_str()
        .filter(|s| matches!(*s, "add" | "delete" | "update"))?;
    let mut row = json!({"path":path,"kind":{"type":action}});
    if !kind["move_path"].is_null() {
        if action != "update" {
            return None;
        }
        row["kind"]["move_path"] = workspace::file(project, &kind["move_path"])?.into();
    }
    // Reserve framing, commas and the excerpt's optional clipping marker.
    *room = room.checked_sub(row.to_string().len() + 32)?;
    if let Some(diff) = source["diff"].as_str() {
        row["diff"] = excerpt(diff, room).into();
    }
    Some(row)
}

pub(super) fn files(project: &Path, method: &str, item: &Value) -> String {
    let mut visible = observation("fileChange", item);
    let mut room = 16_000;
    let mut rows = Vec::new();
    if let Some(changes) = item["changes"].as_array() {
        for source in changes.iter().take(16) {
            if room == 0 {
                break;
            }
            if let Some(row) = change(project, source, &mut room) {
                rows.push(row);
            }
        }
        if rows.len() != changes.len() {
            visible["omitted"] = true.into();
        }
    } else {
        visible["omitted"] = true.into();
    }
    visible["changes"] = Value::Array(rows);
    format!("{method} {visible}")
}

pub(super) fn command(project: &Path, method: &str, item: &Value) -> String {
    let mut visible = observation("commandExecution", item);
    let mut room = 16_000;
    if let Some(cmd) = item["command"].as_str() {
        visible["command"] = excerpt(cmd, &mut room).into();
    }
    if let Some(path) = workspace::directory(project, &item["cwd"]) {
        visible["cwd"] = excerpt(path, &mut room).into();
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
    fn external_status_is_never_inferred_from_completion_or_unrecognized_values() {
        for (kind, state) in [
            ("webSearch", json!("completed")),
            ("mcpToolCall", json!("interrupted")),
            ("dynamicToolCall", json!({"nested":"PRIVATE"})),
            ("collabAgentToolCall", json!("PRIVATE")),
            ("PRIVATE", json!("completed")),
        ] {
            let raw = external(
                "item/completed",
                kind,
                &json!({"status":state,"query":"PRIVATE"}),
            );
            let row: Value =
                serde_json::from_str(raw.strip_prefix("item/completed ").unwrap()).unwrap();
            assert!(!raw.contains("PRIVATE"));
            assert_eq!(row["status"], "unknown");
        }
    }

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

    #[test]
    fn file_observation_is_typed_bounded_and_contains_no_aliases_or_native_fields() {
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let item = json!({"id":"PRIVATE-ID","status":"PRIVATE-STATE","metadata":"PRIVATE",
        "changes":[
            {"path": root.join("Cargo.toml"),"kind":{"type":"update","future":"PRIVATE","move_path":"new/config.toml"},
             "diff":"-old\n+new","metadata":"PRIVATE"},
            {"path":"../PRIVATE","kind":{"type":"add"},"diff":"PRIVATE"},
            {"path":"new/file.rs","kind":{"type":"update","move_path":"../PRIVATE"},"diff":"PRIVATE"},
            {"path":"new/../PRIVATE","kind":{"type":"delete"},"diff":"PRIVATE"},
            {"path":"new/b\u{202e}PRIVATE","kind":{"type":"delete"},"diff":"PRIVATE"},
            {"path":"C:\\PRIVATE","kind":{"type":"add"},"diff":"PRIVATE"},
            {"path":"src","kind":{"type":"delete"},"diff":"PRIVATE"},
            {"path":"new/valid.rs","kind":{"type":"PRIVATE"},"diff":"PRIVATE"},
            {"path":root.parent(),"kind":{"type":"update"},"diff":"PRIVATE"},
            {"path":"new/β.rs","kind":{"type":"add"},"diff":"β\\\"\0".repeat(18000)}
        ]});
        let text = files(&root, "item/completed", &item);
        assert!(text.len() <= 16_384 && !text.contains("PRIVATE"));
        let row: Value = serde_json::from_str(text.split_once(' ').unwrap().1).unwrap();
        assert_eq!(row["omitted"], true);
        let rows = row["changes"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            json!({"path":"Cargo.toml","kind":{"type":"update","move_path":"new/config.toml"},"diff":"-old\n+new"})
        );
        assert!(rows[1]["diff"].as_str().unwrap().ends_with("[truncated]"));
        let changes =
            vec![json!({"path":"new/removed.rs","kind":{"type":"delete"},"diff":"-old"}); 25];
        let text = files(&root, "item/started", &json!({"changes":changes}));
        let row: Value = serde_json::from_str(text.split_once(' ').unwrap().1).unwrap();
        assert_eq!(row["omitted"], true);
        assert_eq!(row["changes"].as_array().unwrap().len(), 16);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_a_display_breadcrumb_even_for_a_missing_file() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("dreaming-display-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let alias = root.join("PRIVATE-LINK");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let text = files(
            &root,
            "item/completed",
            &json!({"changes":[
            {"path":"PRIVATE-LINK/new.rs","kind":{"type":"add"},"diff":"PRIVATE"},
            {"path":"old.rs","kind":{"type":"update","move_path":alias},"diff":"PRIVATE"}]}),
        );
        fs::remove_file(alias).unwrap();
        fs::remove_dir(root).unwrap();
        assert!(!text.contains("PRIVATE") && text.contains("omitted"));
    }
}
