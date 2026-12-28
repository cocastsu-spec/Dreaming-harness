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

// Match only the complete, ordinary native file proposal shape. Display is
// not a new proof of consent or a filesystem interpretation. The old raw
// disclosure remains the authoritative request text for every shape.
const FILE_PROPOSAL_FRAME: usize = 32_768;
const FILE_PROPOSAL_DISPLAY: usize = 64 * 1024;

fn file_proposal(raw: &str, data: &Value) -> Option<String> {
    use std::fmt::Write as _;

    if raw.len() > FILE_PROPOSAL_FRAME || !data.is_object() {
        return None;
    }
    let payload = raw.strip_prefix(FILES)?.strip_prefix('\n')?;
    let rows = data["changes"].as_array()?;
    if rows.is_empty()
        || rows.iter().any(|row| {
            !row.is_object()
                || !row["kind"].is_object()
                || (matches!(row["kind"]["type"].as_str(), Some("add" | "delete"))
                    && row["kind"].get("move_path").is_some())
        })
    {
        return None;
    }

    // Some native optional members explicitly allow null (reason,
    // grantRoot, and update's move_path); startedAtMs does not.
    fn present<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
    where
        D: serde::Deserializer<'de>,
        T: serde::Deserialize<'de>,
    {
        T::deserialize(deserializer).map(Some)
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Action {
        Add,
        Delete,
        Update,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Kind {
        #[serde(rename = "type")]
        action: Action,
        move_path: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Change {
        kind: Kind,
        path: String,
        diff: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Proposal {
        #[serde(rename = "itemId")]
        item_id: String,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        #[serde(rename = "startedAtMs", default, deserialize_with = "present")]
        _started_at_ms: Option<i64>,
        #[serde(rename = "reason")]
        _reason: Option<String>,
        #[serde(rename = "grantRoot")]
        _grant_root: Option<()>,
        changes: Vec<Change>,
    }

    // Check the producer's path/identity text constraint without resolving,
    // normalizing or showing the provider's internal identities.
    fn valid(value: &str) -> bool {
        !value.trim().is_empty()
            && value.len() <= 4096
            && !value.chars().any(char::is_control)
    }

    // Quote path boundaries and indent each diff line so reported multiline
    // text cannot impersonate a different row header. Escape literal
    // backslashes as well as controls to keep these representations distinct.
    fn append(out: &mut String, text: &str, path: bool) -> Option<()> {
        for c in text.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' if path => out.push_str("\\\""),
                '\n' if !path => out.push_str("\n  | "),
                '\t' if !path => out.push('\t'),
                // Fixed display policy: Unicode 15.1 union of general
                // category Cf and Default_Ignorable_Code_Point, plus line
                // and paragraph separators. This is not a homograph check.
                '\u{00ad}'
                | '\u{034f}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061c}'
                | '\u{06dd}'
                | '\u{070f}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08e2}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{110bd}'
                | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}' => out.extend(c.escape_unicode()),
                _ if c.is_control() => out.extend(c.escape_unicode()),
                _ => out.push(c),
            }
            if out.len() > FILE_PROPOSAL_DISPLAY {
                return None;
            }
        }
        Some(())
    }

    // Reparse the original JSON rather than the possibly duplicate-collapsed
    // Value. The checks above also exclude positional struct sequences.
    let proposal: Proposal = serde_json::from_str(payload).ok()?;
    if !valid(&proposal.item_id)
        || !valid(&proposal.thread_id)
        || !valid(&proposal.turn_id)
        || proposal.changes.iter().any(|row| {
            !valid(&row.path)
                || row
                    .kind
                    .move_path
                    .as_deref()
                    .is_some_and(|path| !valid(path))
        })
    {
        return None;
    }

    let mut out = String::new();
    for (index, row) in proposal.changes.iter().enumerate() {
        if index != 0 {
            out.push_str("\n\n");
        }
        let action = match (&row.kind.action, &row.kind.move_path) {
            (Action::Add, None) => "Add",
            (Action::Delete, None) => "Delete",
            (Action::Update, None) => "Update",
            (Action::Update, Some(_)) => "Rename (update)",
            _ => return None,
        };
        write!(out, "{}. {action}\nPath: \"", index + 1).ok()?;
        append(&mut out, &row.path, true)?;
        out.push('"');
        if let Some(destination) = &row.kind.move_path {
            out.push_str("\nMove to: \"");
            append(&mut out, destination, true)?;
            out.push('"');
        }
        if row.diff.is_empty() {
            out.push_str("\nProposed diff: (empty as reported)");
        } else {
            out.push_str("\nProposed diff:\n  | ");
            append(&mut out, &row.diff, false)?;
        }
        if out.len() > FILE_PROPOSAL_DISPLAY {
            return None;
        }
    }
    Some(out)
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
        @if kind == FILES {
            @if let Some(proposal) = file_proposal(raw, &data) {
                p { "Proposed changes (not applied by this preview)." }
                pre.approval-file-proposal dir="ltr" tabindex="0" aria-label="Proposed file changes" { (proposal) }
                small { "Diff lines have a | prefix. Literal backslashes, Unicode 15.1 format and default-ignorable code points, line and paragraph separators, and control characters are escaped. Diff newline and tab are retained; paths are quoted. Check the complete raw request below." }
            }
        }
        details.approval-details open[extras || kind==FILES] {
            summary { @if extras || kind==FILES { "Check the complete request before approving" } @else { "Request details" } }
            pre dir="ltr" { (visible(raw)) }
        }
    }
}

// Only the bounded read-only fileChange projection is eligible for a count
// or an omission warning. This shape check is not proof of provenance or
// filesystem changes; it describes only the retained reported rows.
fn projected_file_activity(
    raw: &str,
    payload: &str,
    data: &Value,
) -> Option<(&'static str, String)> {
    if raw.len() > 16 * 1024 || !data.is_object() {
        return None;
    }
    let changes = data["changes"].as_array()?;
    // Check JSON objects as well as array size: a derived struct can also
    // accept positional sequences. Uniqueness is checked on the raw JSON
    // below, not on this Value, which may already have collapsed duplicates.
    if changes.len() > 16
        || changes
            .iter()
            .any(|row| !row.is_object() || !row["kind"].is_object())
    {
        return None;
    }

    // Optional fields may be absent, but not explicitly null.
    fn present<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
    where
        D: serde::Deserializer<'de>,
        T: serde::Deserialize<'de>,
    {
        T::deserialize(deserializer).map(Some)
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Kind {
        #[serde(rename = "type")]
        action: String,
        #[serde(default, deserialize_with = "present")]
        move_path: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Change {
        path: String,
        kind: Kind,
        #[serde(rename = "diff", default, deserialize_with = "present")]
        _diff: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Report {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default, deserialize_with = "present")]
        status: Option<String>,
        changes: Vec<Change>,
        #[serde(default, deserialize_with = "present")]
        omitted: Option<bool>,
    }

    // Match the producer's text shape without resolving any filesystem path.
    fn displayable_path(path: &str) -> bool {
        !path.trim().is_empty() && path.len() <= 4096 && !path.chars().any(char::is_control)
    }

    let report: Report = serde_json::from_str(payload).ok()?;
    if report.kind != "fileChange"
        || !matches!(
            report.status.as_deref(),
            None | Some("inProgress" | "completed" | "failed" | "declined")
        )
        || report.omitted == Some(false)
        || report.changes.iter().any(|row| {
            !displayable_path(&row.path)
                || !matches!(row.kind.action.as_str(), "add" | "delete" | "update")
                || row.kind.move_path.as_deref().is_some_and(|path| {
                    row.kind.action != "update" || !displayable_path(path)
                })
        })
    {
        return None;
    }

    let label = if report.omitted == Some(true) {
        "File activity · Some paths omitted"
    } else {
        "File activity"
    };
    let count = report.changes.len();
    let path = report
        .changes
        .first()
        .map(|row| row.path.as_str())
        .map(visible)
        .unwrap_or_else(|| "No displayable paths".into());
    let rows = if count == 1 { "row" } else { "rows" };
    Some((label, format!("{count} reported {rows} · {path}")))
}

// Only the bounded read-only command activity projection may contribute a
// reported outcome or a readable view of the retained fields. A terminal
// event or exit zero is not a success verdict.
const COMMAND_ACTIVITY_FRAME: usize = 16 * 1024;
const COMMAND_ACTIVITY_DISPLAY: usize = 64 * 1024;

fn present_command_field<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum CommandStatus {
    InProgress,
    Completed,
    Failed,
    Declined,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommandReport {
    #[serde(rename = "type")]
    kind: String,
    command: String,
    #[serde(default, deserialize_with = "present_command_field")]
    status: Option<CommandStatus>,
    #[serde(default, deserialize_with = "present_command_field")]
    cwd: Option<String>,
    #[serde(default, deserialize_with = "present_command_field")]
    exit_code: Option<i32>,
    #[serde(default, deserialize_with = "present_command_field")]
    duration_ms: Option<i64>,
    #[serde(rename = "aggregatedOutput", default, deserialize_with = "present_command_field")]
    output: Option<String>,
}

fn read_command_activity(
    raw: &str,
    event: &str,
    payload: &str,
    data: &Value,
) -> Option<CommandReport> {
    if event != "item/completed" || raw.len() > COMMAND_ACTIVITY_FRAME || !data.is_object() {
        return None;
    }

    // The producer emits only a bounded project-relative directory label
    // (possibly clipped). Never interpret it as a path or inspect the disk.
    fn display_directory(value: &str) -> bool {
        let clipped = value.strip_suffix("\n[truncated]");
        let label = clipped.unwrap_or(value);
        if label.is_empty() {
            return clipped.is_some();
        }
        !label.trim().is_empty()
            && label.len() <= 4096
            && !label.chars().any(char::is_control)
            && !label.starts_with(['/', '\\'])
            && label.as_bytes().get(1) != Some(&b':')
            && !label.split(['/', '\\']).any(|part| part == "..")
    }

    // Reparse the original JSON to reject duplicate (including decoded
    // duplicate) members, unknown fields, nulls and invalid numeric types.
    // The root object check excludes positional serde struct sequences.
    // This is shape validation, not provenance or execution authority.
    let report: CommandReport = serde_json::from_str(payload).ok()?;
    if report.kind != "commandExecution"
        || report.command.trim().is_empty()
        || report.command.contains('\0')
        || report.duration_ms.is_some_and(|ms| ms < 0)
        || report.cwd.as_deref().is_some_and(|cwd| !display_directory(cwd))
    {
        return None;
    }
    Some(report)
}

// Bounded visible representation, not byte-for-byte decoded terminal
// rendering. Use the same fixed Unicode 15.1 Cf + Default_Ignorable_Code_Point
// policy as file proposals, plus Cc and line/paragraph separators. A literal
// backslash remains distinguishable from an escaped control. Only the output
// preserves LF and tab. This is not a homograph or terminal emulator check.
fn command_report_text(text: &str, lines: bool, room: &mut usize) -> Option<String> {
    let mut out = String::with_capacity(text.len().min(*room));
    for c in text.chars() {
        let before = out.len();
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' | '\t' if lines => out.push(c),
            '\u{00ad}'
            | '\u{034f}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}' => out.extend(c.escape_unicode()),
            _ if c.is_control() => out.extend(c.escape_unicode()),
            _ => out.push(c),
        }
        *room = room.checked_sub(out.len() - before)?;
    }
    Some(out)
}

impl CommandReport {
    fn summary(&self) -> Option<(&'static str, String)> {
        let outcome = match (self.status, self.exit_code) {
            (Some(CommandStatus::Failed), None) => "Reported failed".into(),
            (Some(CommandStatus::Failed), Some(code)) if code != 0 =>
                format!("Reported failed · exit code {code}"),
            (Some(CommandStatus::Declined), None) => "Reported declined".into(),
            (None | Some(CommandStatus::Completed), Some(code)) if code != 0 =>
                format!("Reported exit code {code}"),
            // In-progress terminal rows, conflicting failure/zero or
            // decline/exit fields, and zero or absent outcome stay generic.
            _ => return None,
        };
        Some(("Command", format!("{outcome} · {}", visible(&self.command))))
    }

    // A historical report, never correlation with a start, a rerun control,
    // provider admission or a claim that all output was retained. Preserve
    // the old raw-only presentation for contradictory terminal fields.
    fn details(&self) -> Option<Html> {
        if matches!(self.status, Some(CommandStatus::InProgress))
            || matches!((self.status, self.exit_code), (Some(CommandStatus::Failed), Some(0)))
            || (matches!(self.status, Some(CommandStatus::Declined))
                && (self.exit_code.is_some() || self.duration_ms.is_some() || self.output.is_some()))
            || (self.status.is_none() && self.cwd.is_none() && self.exit_code.is_none()
                && self.duration_ms.is_none() && self.output.is_none())
        {
            return None;
        }
        let mut room = COMMAND_ACTIVITY_DISPLAY;
        let command = command_report_text(&self.command, false, &mut room)?;
        let cwd = match self.cwd.as_deref() {
            Some(text) => Some(command_report_text(text, false, &mut room)?),
            None => None,
        };
        let output = match self.output.as_deref() {
            Some(text) => Some(command_report_text(text, true, &mut room)?),
            None => None,
        };
        let status = match self.status {
            Some(CommandStatus::Completed) => "Completed",
            Some(CommandStatus::Failed) => "Failed",
            Some(CommandStatus::Declined) => "Declined",
            _ => "Not reported",
        };
        Some(html! {
            div.reported-command-details role="group" aria-label="Retained command observation" {
                p.context-note { "Provider-reported fields, not verified execution or a complete terminal transcript." }
                p.context-note { strong { "Reported command: " } bdi { (command) } }
                p.context-note { strong { "Reported status: " } (status) }
                p.context-note { strong { "Reported working folder: " } bdi { (cwd.as_deref().unwrap_or("Not reported")) } }
                p.context-note { strong { "Reported exit code: " }
                    @if let Some(code)=self.exit_code { (code) } @else { "Not reported" }
                }
                p.context-note { strong { "Reported duration: " }
                    @if let Some(ms)=self.duration_ms { (ms) " ms" } @else { "Not reported" }
                }
                @match output.as_deref() {
                    None => { p.context-note { "Output not reported." } }
                    Some("") => { p.context-note { "Output empty as reported." } }
                    Some(text) => {
                        p.context-note { "Retained reported output (may be incomplete)." }
                        // HTML removes the first LF after a PRE opening tag.
                        // Supply one so the original leading LF is retained.
                        // This view-local choice changes only how the retained
                        // output is drawn. The raw activity record stays fixed.
                        label.reported-output-line-layout {
                            input type="checkbox";
                            "No wrap reported output"
                        }
                        pre.reported-command-output dir="ltr" tabindex="0" aria-label="Retained reported command output" {
                            ("\n") (text)
                        }
                    }
                }
                small.context-note { "Backslashes and control/format characters are escaped; output line feeds and tabs are retained." }
            }
        })
    }
}

#[cfg(test)]
pub(super) fn summary(raw: &str) -> Option<(&'static str, String)> {
    summarize(raw, None)
}

pub(super) fn summarize(
    raw: &str,
    details: Option<&mut Option<Html>>,
) -> Option<(&'static str, String)> {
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
        "commandExecution" => {
            let report = read_command_activity(raw, event, payload, &data);
            if let (Some(slot), Some(report)) = (details, report.as_ref()) {
                *slot = report.details();
            }
            report.as_ref().and_then(CommandReport::summary)
                .or_else(|| Some(("Command", visible(data["command"].as_str()?))))
        }
        "fileChange" => projected_file_activity(raw, payload, &data).or_else(|| {
            // Unsupported, ambiguous, legacy and over-bound records retain
            // the previous summary (or generic activity/raw fallback).
            Some((
                "File activity",
                visible(data["changes"].as_array()?.first()?["path"].as_str()?),
            ))
        }),
        "mcpToolCall" | "dynamicToolCall" | "collabAgentToolCall" | "webSearch" => {
            // Match the provider's read-only external observation projection.
            // Unlike Value, the strict struct rejects duplicate or extra fields.
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Observation<'a> {
                #[serde(rename = "type")]
                kind: &'a str,
                status: &'a str,
            }
            let report: Observation<'_> = serde_json::from_str(payload).ok()?;
            let label = match report.kind {
                "mcpToolCall" => "MCP tool",
                "dynamicToolCall" => "Dynamic tool",
                "collabAgentToolCall" => "Collaborative agent tool",
                "webSearch" => "Web search",
                _ => return None,
            };
            // The event name is not evidence of completion or success.
            let status = match (report.kind, report.status) {
                ("webSearch", "unknown") => "Unknown",
                ("webSearch", _) => return None,
                (_, "inProgress") => "In progress",
                (_, "completed") => "Completed",
                (_, "failed") => "Failed",
                ("collabAgentToolCall", "interrupted") => "Interrupted",
                (_, "unknown") => "Unknown",
                _ => return None,
            };
            if let Some(slot) = details {
                *slot = Some(html! {
                    p.context-note { "This record retains only reported kind/status. It does not contain tool arguments or results, or prove execution." }
                });
            }
            Some((label, format!("Reported status: {status}")))
        }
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

    fn file_request(changes: Value) -> String {
        format!(
            "{FILES}\n{}",
            json!({"itemId":"change","threadId":"thread","turnId":"turn",
                "reason":"Controlled file proposal","changes":changes})
        )
    }

    fn file_preview(raw: &str) -> Option<String> {
        let (kind, data) = operation(raw)?;
        assert_eq!(kind, FILES);
        file_proposal(raw, &data)
    }

    #[test]
    fn file_approval_retains_exact_proposed_rename_and_raw_consent() {
        let raw = file_request(json!([{"path":"src/before β.rs",
            "kind":{"type":"update","move_path":"src/after.rs"},"diff":"-old text\n+new text"}]));
        let expected = "1. Rename (update)\nPath: \"src/before β.rs\"\nMove to: \"src/after.rs\"\nProposed diff:\n  | -old text\n  | +new text";
        assert_eq!(file_preview(&raw).as_deref(), Some(expected));
        let rendered = prompt(&raw).into_string();
        assert!(rendered.contains("Proposed changes (not applied by this preview)."));
        assert!(rendered.contains("aria-label=\"Proposed file changes\""));
        assert!(rendered.contains("tabindex=\"0\""));
        let (preview, disclosure) = rendered.split_once("<details class=\"approval-details\"").unwrap();
        assert!(preview.contains("src/before β.rs") && preview.contains("src/after.rs"));
        assert!(preview.contains("  | -old text\n  | +new text"));
        assert!(disclosure.contains("Check the complete request before approving"));
        assert!(disclosure.contains(&html! { pre dir="ltr" { (visible(&raw)) } }.into_string()));
        assert!(rendered.contains("Controlled file proposal") && !rendered.contains("data-action"));
    }

    #[test]
    fn file_approval_retains_all_reported_add_delete_update_and_move_rows() {
        let raw = file_request(json!([
            {"path":"new.rs","kind":{"type":"add"},"diff":"+new\n"},
            {"path":"gone.rs","kind":{"type":"delete"},"diff":"-gone"},
            {"path":"same.rs","kind":{"type":"update","move_path":null},"diff":""},
            {"path":"other.rs","kind":{"type":"update"},"diff":"-a\n+b"},
            {"path":"before.rs","kind":{"type":"update","move_path":"after.rs"},"diff":"line"}
        ]));
        let text = file_preview(&raw).unwrap();
        assert_eq!(
            text,
            concat!(
                "1. Add\nPath: \"new.rs\"\nProposed diff:\n  | +new\n  | ",
                "\n\n2. Delete\nPath: \"gone.rs\"\nProposed diff:\n  | -gone",
                "\n\n3. Update\nPath: \"same.rs\"\nProposed diff: (empty as reported)",
                "\n\n4. Update\nPath: \"other.rs\"\nProposed diff:\n  | -a\n  | +b",
                "\n\n5. Rename (update)\nPath: \"before.rs\"\nMove to: \"after.rs\"\nProposed diff:\n  | line"
            )
        );
        let nullable = raw.replacen("\"reason\":\"Controlled file proposal\"",
            "\"reason\":null,\"grantRoot\":null,\"startedAtMs\":-1", 1);
        assert_ne!(nullable, raw);
        assert_eq!(file_preview(&nullable), Some(text));
    }

    #[test]
    fn file_approval_incomplete_invalid_or_duplicate_shapes_keep_raw_only() {
        let row = r#"{"path":"a","kind":{"type":"add"},"diff":"+"}"#;
        let frame = |extra: &str, changes: &str| {
            format!("{FILES}\n{{\"itemId\":\"change\",\"threadId\":\"thread\",\"turnId\":\"turn\",\"changes\":{changes}{extra}}}")
        };
        let good = format!("[{row}]");
        assert!(file_preview(&frame("", &good)).is_some());
        let mut invalid = vec![
            frame("", "[]"),
            frame("", "null"),
            frame(",\"grantRoot\":\"project\"", &good),
            frame(",\"grantRoot\":false", &good),
            frame(",\"reason\":42", &good),
            frame(",\"startedAtMs\":null", &good),
            frame(",\"startedAtMs\":1.25", &good),
            frame(",\"futureField\":null", &good),
            frame(",\"changes\":[]", &good),
            frame(",\"\\u0069temId\":\"another\"", &good),
            frame("", r#"[["a",{"type":"add"},"+"]]"#),
            frame("", r#"[{"path":"a","kind":["add",null],"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"add","move_path":null},"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"delete","move_path":"b"},"diff":"-"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"update","move_path":42},"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"copy"},"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"add","extra":null},"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"add","\u0074ype":"add"},"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"add"},"diff":"+", "extra":null}]"#),
            frame("", r#"[{"path":"a","\u0070ath":"b","kind":{"type":"add"},"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"add"},"diff":null}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"add"}}]"#),
            frame("", r#"[{"path":"a\nb","kind":{"type":"add"},"diff":"+"}]"#),
            frame("", r#"[{"path":"a","kind":{"type":"update","move_path":""},"diff":"+"}]"#),
        ];
        invalid.push(frame("", &format!("[{row},{{\"path\":\"incomplete\"}}]")));
        invalid.push(frame("", &good).replace("\"threadId\":\"thread\",", ""));
        invalid.push(frame("", &good).replace("\"turnId\":\"turn\"", "\"turnId\":null"));
        invalid.push(frame("", &good).replace("\"path\":\"a\"", &format!("\"path\":\"{}\"", "a".repeat(4097))));
        for raw in invalid {
            assert!(file_preview(&raw).is_none(), "{raw}");
            let markup = prompt(&raw).into_string();
            assert!(!markup.contains("aria-label=\"Proposed file changes\""), "{raw}");
            assert!(markup.contains(&html! { pre dir="ltr" { (visible(&raw)) } }.into_string()));
            assert!(markup.contains("Review this file change"));
        }
        let positional_root = format!("{FILES}\n[\"change\",\"thread\",\"turn\",null,null,null,{good}]");
        assert!(file_preview(&positional_root).is_none());
        // Unrecognized malformed JSON keeps the original generic raw display.
        let broken = format!("{FILES}\n{{");
        assert!(!prompt(&broken).into_string().contains("Proposed file changes"));
    }

    #[test]
    fn file_approval_bounds_raw_frame_and_full_escaped_display_without_clipping() {
        let request = |diff: String| {
            file_request(json!([{"path":"a","kind":{"type":"add"},"diff":diff}]))
        };
        let overhead = request(String::new()).len();
        let exact = request("x".repeat(FILE_PROPOSAL_FRAME - overhead));
        assert_eq!(exact.len(), FILE_PROPOSAL_FRAME);
        assert!(file_preview(&exact).unwrap().ends_with(&"x".repeat(FILE_PROPOSAL_FRAME - overhead)));
        let oversize = request("x".repeat(FILE_PROPOSAL_FRAME - overhead + 1));
        assert_eq!(oversize.len(), FILE_PROPOSAL_FRAME + 1);
        assert!(file_preview(&oversize).is_none());
        // Each newline is retained and adds precisely one prefix (five
        // output bytes total), so this also exercises the exact display cap
        // independently of the raw-frame cap.
        let display_overhead = file_preview(&request("x".into())).unwrap().len() - 1;
        let remaining = FILE_PROPOSAL_DISPLAY - display_overhead;
        let diff = format!("{}{}", "\n".repeat(remaining / 5), "x".repeat(remaining % 5));
        let display_exact = request(diff.clone());
        assert!(display_exact.len() < FILE_PROPOSAL_FRAME);
        assert_eq!(file_preview(&display_exact).unwrap().len(), FILE_PROPOSAL_DISPLAY);
        let display_oversize = request(diff + "x");
        assert!(display_oversize.len() < FILE_PROPOSAL_FRAME);
        assert!(file_preview(&display_oversize).is_none());
        let expanded = request("\u{202e}".repeat(9000));
        assert!(expanded.len() < FILE_PROPOSAL_FRAME);
        assert!(file_preview(&expanded).is_none());
        for raw in [&oversize, &display_oversize, &expanded] {
            let markup = prompt(raw).into_string();
            assert!(!markup.contains("aria-label=\"Proposed file changes\""));
            assert!(markup.contains(&html! { pre dir="ltr" { (visible(raw)) } }.into_string()));
        }
    }

    #[test]
    fn file_approval_display_escapes_markup_and_controls_without_fake_row_headers() {
        let raw = file_request(json!([{"path":"src/<a>\\u{202e}\"\u{202e}.rs",
            "kind":{"type":"update","move_path":"<script>.rs"},
            "diff":"-<img>\u{0}\u{7f}\u{85}\u{202e}\u{2067}\u{2028}\r\n+real\t\\u{0}\n2. Delete"}]));
        let text = file_preview(&raw).unwrap();
        assert!(text.contains("Path: \"src/<a>\\\\u{202e}\\\"\\u{202e}.rs\""));
        assert!(text.contains("Move to: \"<script>.rs\""));
        assert!(text.contains("  | -<img>\\u{0}\\u{7f}\\u{85}\\u{202e}\\u{2067}\\u{2028}\\u{d}\n  | +real\t\\\\u{0}\n  | 2. Delete"));
        assert!(!text.contains("\n2. Delete"));
        assert!(!text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')));
        for c in ['\u{202e}', '\u{2067}', '\u{2028}'] {
            assert!(!text.contains(c));
        }
        let rendered = prompt(&raw).into_string();
        assert!(rendered.contains("&lt;img&gt;") && rendered.contains("&lt;script&gt;.rs"));
        assert!(!rendered.contains("<img>") && !rendered.contains("<script>"));
        assert!(rendered.contains(&html! { pre dir="ltr" { (visible(&raw)) } }.into_string()));
    }

    #[test]
    fn file_approval_escapes_fixed_unicode_format_and_ignorable_policy() {
        // Exercise the endpoints of every finite policy range, including
        // supplementary format, tag and variation-selector code points.
        let ranges = [
            ('\u{00ad}', '\u{00ad}'), ('\u{034f}', '\u{034f}'),
            ('\u{0600}', '\u{0605}'), ('\u{061c}', '\u{061c}'),
            ('\u{06dd}', '\u{06dd}'), ('\u{070f}', '\u{070f}'),
            ('\u{0890}', '\u{0891}'), ('\u{08e2}', '\u{08e2}'),
            ('\u{115f}', '\u{1160}'), ('\u{17b4}', '\u{17b5}'),
            ('\u{180b}', '\u{180f}'), ('\u{200b}', '\u{200f}'),
            ('\u{2028}', '\u{202e}'), ('\u{2060}', '\u{206f}'),
            ('\u{3164}', '\u{3164}'), ('\u{fe00}', '\u{fe0f}'),
            ('\u{feff}', '\u{feff}'), ('\u{ffa0}', '\u{ffa0}'),
            ('\u{fff0}', '\u{fffb}'), ('\u{110bd}', '\u{110bd}'),
            ('\u{110cd}', '\u{110cd}'), ('\u{13430}', '\u{1343f}'),
            ('\u{1bca0}', '\u{1bca3}'), ('\u{1d173}', '\u{1d17a}'),
            ('\u{e0000}', '\u{e0fff}'),
        ];
        let mut hidden = String::new();
        for (start, end) in ranges {
            hidden.push(start);
            if start != end {
                hidden.push(end);
            }
        }
        hidden.push_str("\u{e0061}\u{e0100}\u{e01ef}\u{13438}");
        let escapes: String = hidden.chars().flat_map(char::escape_unicode).collect();
        let raw = file_request(json!([{
            "path":format!("ordinary β{hidden} literal\\u{{e0061}}.rs"),
            "kind":{"type":"update","move_path":format!("after{hidden}.rs")},
            "diff":format!("+ordinary β{hidden} literal\\u{{e0061}}\n+\u{1f680}")
        }]));
        let text = file_preview(&raw).unwrap();
        assert!(text.contains(&format!("Path: \"ordinary β{escapes} literal\\\\u{{e0061}}.rs\"")));
        assert!(text.contains(&format!("Move to: \"after{escapes}.rs\"")));
        assert!(text.contains(&format!("  | +ordinary β{escapes} literal\\\\u{{e0061}}\n  | +\u{1f680}")));
        for c in hidden.chars() {
            assert!(!text.contains(c), "unescaped U+{:X}", u32::from(c));
        }
        assert!(text.contains("\\u{e0061}") && text.contains("\\\\u{e0061}"));
        let rendered = prompt(&raw).into_string();
        assert!(rendered.contains("Unicode 15.1 format and default-ignorable code points"));
        // The original raw disclosure remains unchanged by the new policy.
        assert!(rendered.contains(&html! { pre dir="ltr" { (visible(&raw)) } }.into_string()));
    }

    #[test]
    fn external_observations_show_reported_status_not_event_outcome() {
        let check = |kind: &str, label: &'static str, status: &str, display: &str| {
            for event in ["item/started", "item/completed"] {
                let raw = format!("{event} {}", json!({"type":kind,"status":status}));
                let expected = format!("Reported status: {display}");
                assert_eq!(summary(&raw), Some((label, expected.clone())));
                let markup = super::super::activity(&raw).into_string();
                // Out of scope, preserve the old disclosure. In scope, only the
                // static note and existing raw caption follow the unchanged summary.
                let extra = html! {
                    p.context-note { "This record retains only reported kind/status. It does not contain tool arguments or results, or prove execution." }
                    small.context-note { "Raw activity record (unchanged)" }
                }.into_string();
                assert!(!markup.contains("This record retains only"));
                let scoped = super::super::activity_in_context(&raw, true).into_string();
                assert_eq!(scoped, markup.replacen("</summary>", &format!("</summary>{extra}"), 1));
                assert!(markup.contains(&expected));
                assert!(markup.contains("data-kind=\"tool\""));
                let escaped = html! { (&raw) }.into_string();
                assert!(markup.contains(&format!(">{escaped}</code>")));
                assert!(!markup.contains("data-action="));
            }
        };
        for (kind, label) in [
            ("mcpToolCall", "MCP tool"),
            ("dynamicToolCall", "Dynamic tool"),
            ("collabAgentToolCall", "Collaborative agent tool"),
        ] {
            for (status, display) in [
                ("inProgress", "In progress"),
                ("completed", "Completed"),
                ("failed", "Failed"),
                ("unknown", "Unknown"),
            ] {
                check(kind, label, status, display);
            }
        }
        check(
            "collabAgentToolCall",
            "Collaborative agent tool",
            "interrupted",
            "Interrupted",
        );
        check("webSearch", "Web search", "unknown", "Unknown");
    }

    #[test]
    fn external_observations_refuse_unprojected_records_and_keep_raw_fallback() {
        for raw in [
            r#"item/completed {"type":"webSearch","status":"completed"}"#,
            r#"item/completed {"type":"webSearch","status":"failed"}"#,
            r#"item/started {"type":"mcpToolCall","status":"interrupted"}"#,
            r#"item/completed {"type":"dynamicToolCall","status":"interrupted"}"#,
            r#"item/completed {"type":"mcpToolCall","status":"success"}"#,
            r#"item/completed {"type":"unknown","status":"unknown"}"#,
            r#"item/completed {"type":"mcpToolCall","status":null}"#,
            r#"item/completed {"type":"mcpToolCall"}"#,
            r#"item/completed {"type":"mcpToolCall","status":"failed","extra":"<tag>"}"#,
            r#"item/completed {"type":"mcpToolCall","status":"unknown","status":"failed"}"#,
            r#"item/completed {"type":"mcpToolCall","type":"dynamicToolCall","status":"failed"}"#,
            r#"item/completed {"type":"mcpToolCall","status":"unknown""#,
            r#"item/other {"type":"mcpToolCall","status":"failed"}"#,
        ] {
            assert!(summary(raw).is_none(), "{raw}");
            let markup = super::super::activity(raw).into_string();
            assert!(!markup.contains("This record retains only"));
            assert_eq!(super::super::activity_in_context(raw, true).into_string(), markup, "{raw}");
            let escaped = html! { (raw) }.into_string();
            assert!(markup.contains("<strong>Tool activity</strong>"));
            assert!(markup.contains(&format!(">{escaped}</code>")));
            assert!(!markup.contains("data-action="));
        }
    }

    #[test]
    fn external_observation_formatter_keeps_legacy_summary_branches() {
        assert_eq!(
            summary(&format!("{COMMAND}\n{}", json!({"command":"check"}))),
            Some(("Approval requested", "check".into()))
        );
        assert_eq!(
            summary(&format!("{FILES}\n{{}}")),
            Some(("Approval requested", "File change".into()))
        );
        assert_eq!(
            summary(r#"item/completed {"type":"commandExecution","command":"check"}"#),
            Some(("Command", "check".into()))
        );
        assert_eq!(
            summary(r#"item/started {"type":"fileChange","changes":[{"path":"src/lib.rs"}]}"#),
            Some(("File activity", "src/lib.rs".into()))
        );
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

    fn assert_file_activity_render(raw: &str, label: &str, text: &str) {
        let markup = super::super::activity(raw).into_string();
        // The existing renderer clips only the first line at 96 Unicode
        // scalars, not the following lines or the line terminator.
        let mut first_line = text.lines().next().unwrap_or("").chars();
        let mut excerpt: String = first_line.by_ref().take(96).collect();
        if first_line.next().is_some() {
            excerpt.push('…');
        }
        let title = html! { strong { (label) } }.into_string();
        let path = html! { bdi { (&excerpt) } }.into_string();
        let collapsed = markup.split_once("</summary>").unwrap().0;
        assert!(collapsed.contains(&title) && collapsed.contains(&path), "{raw}");
        let escaped = html! { (raw) }.into_string();
        assert!(markup.contains(&format!(">{escaped}</code>")), "{raw}");
        assert!(markup.contains("data-kind=\"tool\""));
        assert!(!markup.contains("data-action="));
    }

    fn assert_file_activity_summary(raw: &str, label: &'static str, text: &str) {
        assert_eq!(summary(raw), Some((label, text.into())), "{raw}");
        assert_file_activity_render(raw, label, text);
    }

    fn assert_file_activity_fallback(raw: &str, first: Option<&str>) {
        match first {
            Some(first) => assert_file_activity_summary(raw, "File activity", first),
            None => {
                assert!(summary(raw).is_none(), "{raw}");
                assert_file_activity_render(raw, "Tool activity", raw);
            }
        }
    }

    #[test]
    fn file_activity_counts_retained_reported_rows_not_distinct_paths() {
        for event in ["item/started", "item/completed"] {
            for (count, text) in [
                (0, "0 reported rows · No displayable paths"),
                (1, "1 reported row · same.rs"),
                (16, "16 reported rows · same.rs"),
            ] {
                let raw = format!(
                    "{event} {}",
                    json!({
                        "type":"fileChange",
                        "omitted":true,
                        "changes":vec![json!({"path":"same.rs","kind":{"type":"delete"}});count],
                    })
                );
                assert_file_activity_summary(
                    &raw,
                    "File activity · Some paths omitted",
                    text,
                );
            }
            for status in [
                None,
                Some("inProgress"),
                Some("completed"),
                Some("failed"),
                Some("declined"),
            ] {
                let mut report = json!({"type":"fileChange","changes":[]});
                if let Some(status) = status {
                    report["status"] = json!(status);
                }
                let raw = format!("{event} {report}");
                assert_file_activity_summary(
                    &raw,
                    "File activity",
                    "0 reported rows · No displayable paths",
                );
            }
        }
        let raw = r#"item/started {"type":"fileChange","changes":[{"path":"  src/β.rs  ","kind":{"type":"add"}}]}"#;
        assert_file_activity_summary(raw, "File activity", "1 reported row ·   src/β.rs  ");
    }

    #[test]
    fn file_activity_omission_warning_survives_clipped_first_path_and_preserves_raw() {
        let path = format!("<first>&β\u{202e}{}", "x".repeat(128));
        let report = json!({
            "type":"fileChange",
            "status":"declined",
            "omitted":true,
            "changes":[
                {"path":path.clone(),"kind":{"type":"update","move_path":"target.rs"},"diff":"<hunk>\n+new"},
                {"path":"second.rs","kind":{"type":"add"}}
            ],
        });
        let raw = format!("item/completed {report}");
        let text = format!("2 reported rows · {}", visible(&path));
        assert_file_activity_summary(&raw, "File activity · Some paths omitted", &text);
        let markup = super::super::activity(&raw).into_string();
        let collapsed = markup.split_once("</summary>").unwrap().0;
        for hidden in ["target.rs", "second.rs", "&lt;hunk&gt;", "<first>"] {
            assert!(!collapsed.contains(hidden), "{collapsed}");
        }
        assert!(!collapsed.contains('\u{202e}'));

        // JSON escapes in names and strings are decoded before validation;
        // a supplied diff without omitted:true is not an omission claim.
        let escaped = r#"item/completed {"type":"file\u0043hange","status":"in\u0050rogress","changes":[{"p\u0061th":"src\/\u03b2.rs","kind":{"type":"up\u0064ate","move_path":"new.rs"},"diff":"new\ntext"}]}"#;
        assert_file_activity_summary(escaped, "File activity", "1 reported row · src/β.rs");

        // Exact collapsed boundaries: 96 scalars fit (even when more than
        // 96 UTF-8 bytes); the 97th gets one ellipsis inside the bdi.
        let prefix = "1 reported row · ";
        let fit = "β".repeat(96 - prefix.chars().count());
        let exact = format!("{prefix}{fit}");
        assert_eq!(exact.chars().count(), 96);
        assert!(exact.len() > 96);
        // U+2028/U+2029 are ordinary scalars, not LF/CRLF separators.
        for suffix in ["", "β", "x", "🧪", "\u{2028}", "\u{2029}"] {
            let path = format!("{fit}{suffix}");
            let raw = format!(
                "item/started {}",
                json!({"type":"fileChange","changes":[{"path":path.clone(),"kind":{"type":"add"}}],"omitted":true})
            );
            assert_file_activity_summary(
                &raw,
                "File activity · Some paths omitted",
                &format!("{prefix}{path}"),
            );
            let markup = super::super::activity(&raw).into_string();
            let excerpt = if suffix.is_empty() { exact.clone() } else { format!("{exact}…") };
            let expected_bdi = html! { bdi { (&excerpt) } }.into_string();
            assert!(markup.split_once("</summary>").unwrap().0.contains(&expected_bdi));
        }

        // A control-bearing path returns to the historical first-path
        // excerpt. LF and CRLF at the cutoff do not clip that first line;
        // a lone CR is a 97th scalar and does clip it.
        let line = "β".repeat(96);
        for (suffix, clipped) in [
            ("\n", false),
            ("\r\n", false),
            ("\nnext", false),
            ("\r\nnext", false),
            ("\r", true),
        ] {
            let path = format!("{line}{suffix}");
            let raw = format!(
                "item/started {}",
                json!({"type":"fileChange","changes":[{"path":path.clone(),"kind":{"type":"add"}}],"omitted":true})
            );
            assert_file_activity_fallback(&raw, Some(&path));
            let markup = super::super::activity(&raw).into_string();
            let excerpt = if clipped { format!("{line}…") } else { line.clone() };
            let expected_bdi = html! { bdi { (&excerpt) } }.into_string();
            assert!(markup.split_once("</summary>").unwrap().0.contains(&expected_bdi));
        }
        let raw = r#"item/started {"type":"fileChange","omitted":true,"changes":[{"path":"before\r\nafter","kind":{"type":"add"}}]}"#;
        assert_file_activity_fallback(raw, Some("before\r\nafter"));
        let markup = super::super::activity(raw).into_string();
        assert!(markup.split_once("</summary>").unwrap().0.contains("<bdi>before</bdi>"));
    }

    #[test]
    fn file_activity_unsupported_shapes_keep_historical_fallback() {
        for payload in [
            // Legacy, unknown fields at each level, unsupported types and status.
            r#"{"type":"fileChange","changes":[{"path":"first"}]}"#,
            r#"{"type":"fileChange","omitted":true,"extra":null,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"},"extra":null}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add","extra":null}}]}"#,
            r#"{"type":"fileChange","omitted":true,"status":"unknown","changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"status":null,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"status":1,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":["add"]}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"rename"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":false}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add","move_path":"move"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"delete","move_path":"move"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"update","move_path":null}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"update","move_path":42}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"update","move_path":""}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"update","move_path":"  "}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"update","move_path":"a\u0000b"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"update"},"move_path":"wrong-level"}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"},"diff":null}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"},"diff":42}]}"#,
            // Duplicate keys in the original JSON must not be erased by Value.
            r#"{"type":"fileChange","type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","status":"completed","status":"completed","omitted":true,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","changes":[],"omitted":true,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add","type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"update","move_path":"a","move_path":"b"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"},"diff":"a","diff":"b"}]}"#,
            // An invalid later row retires the stricter summary for the whole event.
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"}},{"path":1,"kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"}},{"path":"","kind":{"type":"delete"}}]}"#,
            r#"{"type":"fileChange","omitted":true,"changes":[{"path":"first","kind":{"type":"add"}},{"path":"second","kind":{"type":"update","move_path":"  "}}]}"#,
            r#"{"type":"fileChange","omitted":false,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":null,"changes":[{"path":"first","kind":{"type":"add"}}]}"#,
            r#"{"type":"fileChange","omitted":"true","changes":[{"path":"first","kind":{"type":"add"}}]}"#,
        ] {
            assert_file_activity_fallback(&format!("item/started {payload}"), Some("first"));
        }
        // Even when a later row has a valid path, an empty first path
        // invalidates the whole strict projection. The legacy excerpt is
        // the existing first path, not a counted or replacement path.
        for (raw, first) in [
            (r#"item/started {"type":"fileChange","omitted":true,"changes":[{"path":"","kind":{"type":"add"}},{"path":"later","kind":{"type":"delete"}}]}"#, ""),
            (r#"item/started {"type":"fileChange","omitted":true,"changes":[{"path":"  ","kind":{"type":"add"}}]}"#, "  "),
            (r#"item/started {"type":"fileChange","omitted":true,"changes":[{"path":"a\u0000b","kind":{"type":"add"}}]}"#, "a\u{0000}b"),
        ] {
            assert_file_activity_fallback(raw, Some(first));
        }
        for raw in [
            r#"item/completed {"type":"fileChange","omitted":false,"changes":[]}"#,
            r#"item/completed {"type":"fileChange","omitted":null,"changes":[]}"#,
            r#"item/completed {"type":"fileChange","omitted":1,"changes":[]}"#,
            r#"item/completed {"type":"fileChange","omitted":true}"#,
            r#"item/completed {"type":"fileChange","omitted":true,"changes":{}}"#,
            r#"item/completed {"type":"fileChange","omitted":true,"changes":[["first",{"type":"add"}]]}"#,
            r#"item/completed {"type":"fileChange","omitted":true,"changes":[{"kind":{"type":"add"}}]}"#,
            r#"item/completed {"type":"fileChange","omitted":true,"changes":[{"path":null,"kind":{"type":"add"}}]}"#,
            r#"item/completed ["fileChange",null,[],true]"#,
            r#"item/completed {"type":"fileChange","omitted":true,"changes":[]"#,
            r#"item/other {"type":"fileChange","omitted":true,"changes":[]}"#,
        ] {
            assert_file_activity_fallback(raw, None);
        }
    }

    #[test]
    fn file_activity_omission_requires_unique_decoded_json_keys() {
        let twin = r#"item/completed {"type":"fileChange","changes":[],"omitted":true}"#;
        assert_file_activity_summary(
            twin,
            "File activity · Some paths omitted",
            "0 reported rows · No displayable paths",
        );
        // Independent held-out: decoded member names are equal. Both the
        // explicit null and the otherwise valid duplicate must fall back.
        for raw in [
            r#"item/completed {"type":"fileChange","changes":[],"omitt\u0065d":null,"omitted":true}"#,
            r#"item/completed {"type":"fileChange","changes":[],"omitt\u0065d":true,"omitted":true}"#,
        ] {
            assert_file_activity_fallback(raw, None);
        }
    }

    #[test]
    fn file_activity_bounds_include_the_exact_frame_and_retained_row_limit() {
        let raw = format!(
            "item/started {}",
            json!({
                "type":"fileChange",
                "omitted":true,
                "changes":vec![json!({"path":"first","kind":{"type":"add"}});17],
            })
        );
        assert_file_activity_fallback(&raw, Some("first"));

        // Producer text bounds are in UTF-8 bytes, not scalar count.
        let path_limit = "β".repeat(2048);
        let path_over = format!("{path_limit}x");
        let path_frame = |path: &str| {
            format!(
                "item/started {}",
                json!({
                    "type":"fileChange",
                    "changes":[{"path":path,"kind":{"type":"add"}}],
                    "omitted":true,
                })
            )
        };
        assert_eq!(path_limit.len(), 4096);
        assert_eq!(path_over.len(), 4097);
        assert_file_activity_summary(
            &path_frame(&path_limit),
            "File activity · Some paths omitted",
            &format!("1 reported row · {path_limit}"),
        );
        assert_file_activity_fallback(&path_frame(&path_over), Some(&path_over));

        let move_frame = |path: &str| {
            format!(
                "item/started {}",
                json!({
                    "type":"fileChange",
                    "changes":[{"path":"first","kind":{"type":"update","move_path":path}}],
                    "omitted":true,
                })
            )
        };
        assert_file_activity_summary(
            &move_frame(&path_limit),
            "File activity · Some paths omitted",
            "1 reported row · first",
        );
        assert_file_activity_fallback(&move_frame(&path_over), Some("first"));

        let frame = |diff: &str| {
            format!(
                "item/completed {}",
                json!({
                    "type":"fileChange",
                    "changes":[{"path":"first","kind":{"type":"update"},"diff":diff}],
                    "omitted":true,
                })
            )
        };
        let bytes = 16 * 1024 - frame("").len();
        let diff = format!("{}{}", "β".repeat(bytes / 2), "x".repeat(bytes % 2));
        let exact = frame(&diff);
        assert_eq!(exact.len(), 16 * 1024);
        assert_file_activity_summary(
            &exact,
            "File activity · Some paths omitted",
            "1 reported row · first",
        );
        let above = frame(&(diff + "x"));
        assert_eq!(above.len(), 16 * 1024 + 1);
        assert!(above.chars().count() < 16 * 1024);
        assert_file_activity_fallback(&above, Some("first"));
    }

    #[test]
    fn command_activity_reports_only_explicit_failure_decline_or_nonzero_exit() {
        for (status, exit, expected) in [
            (Some("failed"), None, "Reported failed · check"),
            (Some("failed"), Some(-7), "Reported failed · exit code -7 · check"),
            (Some("declined"), None, "Reported declined · check"),
            (Some("completed"), Some(12), "Reported exit code 12 · check"),
            (None, Some(i32::MIN), "Reported exit code -2147483648 · check"),
        ] {
            let mut record = json!({
                "type":"commandExecution","command":"check","cwd":".",
                "durationMs":0,"aggregatedOutput":"<output>\nβ"
            });
            if let Some(status) = status { record["status"] = json!(status); }
            if let Some(exit) = exit { record["exitCode"] = json!(exit); }
            let raw = format!("item/completed {record}");
            assert_file_activity_summary(&raw, "Command", expected);
        }

        // A legitimate clipped directory label is still typed display-only.
        let raw = r#"item/completed {"type":"commandExecution","command":"check","cwd":"\n[truncated]","status":"failed"}"#;
        assert_file_activity_summary(raw, "Command", "Reported failed · check");
    }

    #[test]
    fn command_activity_uncertain_contradictory_or_invalid_shapes_stay_generic() {
        for (event, fields) in [
            ("item/started", json!({"status":"failed","exitCode":7})),
            ("item/started", json!({"exitCode":1})),
            ("item/completed", json!({})),
            ("item/completed", json!({"status":"completed"})),
            ("item/completed", json!({"status":"completed","exitCode":0})),
            ("item/completed", json!({"exitCode":0})),
            ("item/completed", json!({"status":"inProgress","exitCode":4})),
            ("item/completed", json!({"status":"failed","exitCode":0})),
            ("item/completed", json!({"status":"declined","exitCode":0})),
            ("item/completed", json!({"status":"declined","exitCode":3})),
            ("item/completed", json!({"status":"unknown","exitCode":5})),
            ("item/completed", json!({"status":null,"exitCode":3})),
            ("item/completed", json!({"status":["failed"],"exitCode":3})),
            ("item/completed", json!({"status":"failed","exitCode":null})),
            ("item/completed", json!({"status":"failed","exitCode":"7"})),
            ("item/completed", json!({"status":"failed","exitCode":1.5})),
            ("item/completed", json!({"status":"failed","exitCode":2147483648i64})),
            ("item/completed", json!({"status":"failed","durationMs":-1})),
            ("item/completed", json!({"status":"failed","durationMs":null})),
            ("item/completed", json!({"status":"failed","durationMs":"1"})),
            ("item/completed", json!({"status":"failed","cwd":null})),
            ("item/completed", json!({"status":"failed","cwd":["."]})),
            ("item/completed", json!({"status":"failed","cwd":"../outside"})),
            ("item/completed", json!({"status":"failed","cwd":"C:\\outside"})),
            ("item/completed", json!({"status":"failed","aggregatedOutput":{}})),
            ("item/completed", json!({"status":"failed","aggregatedOutput":null})),
            ("item/completed", json!({"status":"failed","nativeId":"unprojected"})),
        ] {
            let mut record = json!({"type":"commandExecution","command":"check"});
            for (key, value) in fields.as_object().unwrap() {
                record[key] = value.clone();
            }
            let raw = format!("{event} {record}");
            assert_file_activity_summary(&raw, "Command", "check");
        }
        for raw in [
            r#"item/completed {"type":"commandExecution","command":"check","status":"failed","st\u0061tus":"failed"}"#,
            r#"item/completed {"type":"commandExecution","command":"check","exitCode":7,"exit\u0043ode":8}"#,
            r#"item/completed {"type":"commandExecution","type":"commandExecution","command":"check","status":"failed"}"#,
            r#"item/completed {"type":"commandExecution","command":"check","comm\u0061nd":"check","status":"failed"}"#,
        ] {
            assert_file_activity_summary(raw, "Command", "check");
        }
        assert!(summary(r#"item/completed {"type":"commandExecution","status":"failed"}"#).is_none());
        assert!(summary(r#"item/completed ["commandExecution","check","failed"]"#).is_none());
        assert!(summary("Command\ncheck").is_none());
        assert!(summary("Result\nexit code 7").is_none());
        assert_eq!(
            summary(&format!("{COMMAND}\n{}", json!({"command":"check","status":"failed"}))),
            Some(("Approval requested", "check".into()))
        );
    }

    #[test]
    fn command_activity_report_survives_unicode_excerpt_and_bounded_raw_frame() {
        let prefix = "Reported failed · exit code 7 · ";
        let fit = "β".repeat(96 - prefix.chars().count());
        for extra in ["", "β", "🧪", "\nnext", "\r\nnext"] {
            let command = format!("{fit}{extra}");
            let raw = format!(
                "item/completed {}",
                json!({"type":"commandExecution","status":"failed","exitCode":7,"command":command})
            );
            let text = format!("{prefix}{command}");
            assert_file_activity_summary(&raw, "Command", &text);
            let collapsed = super::super::activity(&raw).into_string();
            let excerpt = format!("{prefix}{fit}{}", if matches!(extra, "β" | "🧪") { "…" } else { "" });
            assert!(collapsed.split_once("</summary>").unwrap().0.contains(&html! { bdi { (&excerpt) } }.into_string()));
        }

        let command = "<tag>&β\u{202e}";
        let raw = format!(
            "item/completed {}",
            json!({"type":"commandExecution","command":command,"status":"declined"})
        );
        assert_file_activity_summary(&raw, "Command", &format!("Reported declined · {}", visible(command)));

        let frame = |output: &str| format!(
            "item/completed {}",
            json!({"type":"commandExecution","command":"check","status":"failed","aggregatedOutput":output})
        );
        let bytes = 16 * 1024 - frame("").len();
        let output = format!("{}{}", "β".repeat(bytes / 2), "x".repeat(bytes % 2));
        let exact = frame(&output);
        assert_eq!(exact.len(), 16 * 1024);
        assert_file_activity_summary(&exact, "Command", "Reported failed · check");
        let above = frame(&(output + "x"));
        assert_eq!(above.len(), 16 * 1024 + 1);
        assert_file_activity_summary(&above, "Command", "check");
    }

    #[test]
    fn read_only_command_details_decode_actual_retained_fields_without_a_success_claim() {
        let raw = format!("item/completed {}", json!({
            "type":"commandExecution", "status":"completed", "command":"test <β>",
            "cwd":".", "exitCode":0, "durationMs":28, "aggregatedOutput":"\nfixture output\nsecond & line"
        }));
        let markup = super::super::activity_in_context(&raw, true).into_string();
        let prior = super::super::activity(&raw).into_string();
        assert_eq!(markup.split_once("</summary>").unwrap().0, prior.split_once("</summary>").unwrap().0);
        assert!(markup.contains("Reported status: </strong>Completed"));
        assert!(markup.contains("Reported exit code: </strong>0"));
        assert!(markup.contains("Reported duration: </strong>28 ms"));
        assert!(markup.contains("Reported working folder: </strong><bdi>.</bdi>"));
        assert!(markup.contains("not verified execution or a complete terminal transcript"));
        assert!(!markup.contains("Succeeded") && !markup.contains("data-action"));
        let pre = html! {
            pre.reported-command-output dir="ltr" tabindex="0" aria-label="Retained reported command output" {
                ("\n\nfixture output\nsecond & line")
            }
        }.into_string();
        assert!(markup.contains(&pre));
        let raw_code = prior[prior.find("<code ").unwrap()..prior.find("</code>").unwrap()+7].to_owned();
        assert_eq!(markup.matches("<code ").count(), 1);
        assert!(markup.contains(&raw_code) && !markup.contains("<β>"));
        assert!(markup.find("reported-command-output").unwrap() < markup.find("<code ").unwrap());

        for (extra, expected) in [
            (json!({"status":"declined"}), "Output not reported."),
            (json!({"aggregatedOutput":""}), "Output empty as reported."),
            (json!({"exitCode":0}), "Reported exit code: </strong>0"),
            (json!({"status":"completed","exitCode":7,"aggregatedOutput":"retained\n[truncated]"}),
                "Retained reported output (may be incomplete)."),
        ] {
            let mut row = json!({"type":"commandExecution","command":"test"});
            for (k,v) in extra.as_object().unwrap() { row[k] = v.clone(); }
            let raw = format!("item/completed {row}");
            let rendered = super::super::activity_in_context(&raw, true).into_string();
            assert!(rendered.contains(expected), "{expected}: {rendered}");
            assert!(!rendered.contains("Succeeded") && rendered.matches("<code ").count() == 1);
        }
    }

    #[test]
    fn read_only_command_details_fail_closed_for_unprojected_or_contradictory_records() {
        let row = |extra: Value| {
            let mut row = json!({"type":"commandExecution","command":"test","aggregatedOutput":"sample"});
            for (k,v) in extra.as_object().unwrap() { row[k] = v.clone(); }
            format!("item/completed {row}")
        };
        let malformed = [
            "Command\n#1 · legacy command\ncwd: .".into(),
            "Result\n#1 · completed · exit 0 · 1 ms\ncwd: .\nold".into(),
            r#"item/completed {"type":"commandExecution","command":"test"}"#.into(),
            "item/started {\"type\":\"commandExecution\",\"command\":\"test\",\"aggregatedOutput\":\"sample\"}".to_owned(),
            r#"item/completed ["commandExecution","test"]"#.into(),
            r#"item/completed {"type":"commandExecution","command":"test","aggregatedOutput":"a","aggregated\u004futput":"b"}"#.into(),
            r#"item/completed {"type":"commandExecution","command":"test","aggregatedOutput":"sample","command":"again"}"#.into(),
            r#"item/completed {"type":"commandExecution","aggregatedOutput":"sample"}"#.into(),
            row(json!({"aggregatedOutput":null})),
            row(json!({"aggregatedOutput":{"native":"unknown"}})),
            row(json!({"status":"unknown"})),
            row(json!({"status":"inProgress"})),
            row(json!({"status":"failed","exitCode":0})),
            row(json!({"status":"declined","exitCode":3})),
            row(json!({"status":"declined"})),
            row(json!({"durationMs":-1})),
            row(json!({"exitCode":1.5})),
            row(json!({"cwd":"../outside"})),
            row(json!({"providerId":"opaque"})),
            row(json!({"aggregatedOutput":"x".repeat(COMMAND_ACTIVITY_FRAME)})),
        ];
        for raw in malformed {
            let old = super::super::activity(&raw).into_string();
            let new = super::super::activity_in_context(&raw, true).into_string();
            assert_eq!(old, new, "{raw}");
        }
    }

    #[test]
    fn read_only_command_details_escape_hidden_text_and_bound_total_expansion() {
        let source = "\nline\t<&> \\u{e0061}\u{e0061}\u{e0100}\u{202e}\u{1bca0}\u{7f}\r";
        let mut room = COMMAND_ACTIVITY_DISPLAY;
        let escaped = command_report_text(source, true, &mut room).unwrap();
        assert_eq!(escaped, "\nline\t<&> \\\\u{e0061}\\u{e0061}\\u{e0100}\\u{202e}\\u{1bca0}\\u{7f}\\u{d}");
        assert_eq!(room, COMMAND_ACTIVITY_DISPLAY - escaped.len());
        let mut room = 5;
        assert_eq!(command_report_text("βabc", true, &mut room).as_deref(), Some("βabc"));
        assert_eq!(room, 0);
        assert!(command_report_text("x", true, &mut room).is_none());
        let raw = format!("item/completed {}", json!({
            "type":"commandExecution","command":"test","aggregatedOutput":source
        }));
        let markup = super::super::activity_in_context(&raw, true).into_string();
        assert!(markup.contains(&html! {
            pre.reported-command-output dir="ltr" tabindex="0" aria-label="Retained reported command output" {
                ("\n") (escaped)
            }
        }.into_string()));
        let details = &markup[markup.find("<div class=\"reported-command-details\"").unwrap()..markup.find("<code ").unwrap()];
        assert!(!details.contains('\u{e0061}') && !details.contains('\u{202e}'));
        // The sole raw code remains the original escaped JSON, which may
        // retain those literal characters for inspection as before.
        let old = super::super::activity(&raw).into_string();
        assert_eq!(&markup[markup.find("<code ").unwrap()..], &old[old.find("<code ").unwrap()..]);

        // A valid bounded wire string can expand beyond the new display cap.
        // Reject only the new decode; retain the entire original raw record.
        let raw = format!("item/completed {{\"type\":\"commandExecution\",\"command\":\"test\",\"aggregatedOutput\":\"{}\"}}",
            "\u{7f}".repeat(12_000));
        assert!(raw.len() <= COMMAND_ACTIVITY_FRAME);
        let old = super::super::activity(&raw).into_string();
        assert_eq!(super::super::activity_in_context(&raw, true).into_string(), old);
    }

    #[test]
    fn nonempty_retained_reported_output_has_an_independent_local_wrap_control() {
        let output = "\ncolumn\tβ<&> ".to_owned() + &"wide-column-".repeat(80) + "\nnext\trow";
        let raw = format!("item/completed {}", json!({
            "type":"commandExecution", "status":"completed", "command":"check",
            "aggregatedOutput":output
        }));
        let prior = super::super::activity(&raw).into_string();
        let markup = super::super::activity_in_context(&raw, true).into_string();
        let label = html! {
            label.reported-output-line-layout {
                input type="checkbox";
                "No wrap reported output"
            }
        }.into_string();
        let pre = html! {
            pre.reported-command-output dir="ltr" tabindex="0" aria-label="Retained reported command output" {
                ("\n") (&output)
            }
        }.into_string();
        assert!(markup.contains(&format!("{label}{pre}")));
        assert_eq!(markup.matches("class=\"reported-output-line-layout\"").count(), 1);
        assert_eq!(markup.matches("<input ").count(), 1);
        assert!(!label.contains("checked") && !markup.contains("data-action="));
        assert_eq!(markup.split_once("<code ").unwrap().1, prior.split_once("<code ").unwrap().1);
        assert_eq!(markup.split_once("</summary>").unwrap().0, prior.split_once("</summary>").unwrap().0);
        assert!(!prior.contains("reported-output-line-layout"));

        // Nonempty retained output and the already-admitted display context
        // are required. The chooser cannot appear on a raw-only fallback.
        for raw in [
            r#"item/completed {"type":"commandExecution","command":"check","status":"completed"}"#,
            r#"item/completed {"type":"commandExecution","command":"check","aggregatedOutput":""}"#,
            r#"item/completed {"type":"commandExecution","command":"check","aggregatedOutput":null}"#,
            r#"item/started {"type":"commandExecution","command":"check","aggregatedOutput":"sample"}"#,
            r#"item/completed {"type":"commandExecution","command":"check","status":"declined","aggregatedOutput":"sample"}"#,
            "Result\n#1 · completed · exit 0 · 1 ms\ncwd: .\nold",
        ] {
            let markup = super::super::activity_in_context(raw, true).into_string();
            assert!(!markup.contains("reported-output-line-layout"), "{raw}");
        }
    }
}
