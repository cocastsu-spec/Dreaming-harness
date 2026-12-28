//! Source-only text preparation for a future native, user-confirmed export.
//! This module has no file, renderer, host, provider or network operations.
//! The native caller must independently admit the exact current host and view;
//! these pure checks do not make proposed renderer metadata authoritative.

const MAX_SOURCE_ROWS: usize = 4_096;
const MAX_EXPORTED_ROWS: usize = 512;
const MAX_BYTES: usize = 64 * 1024;
// Existing read-only native EDIT control accepts at most 131072 UTF-16 units.
// Reserve room for termination and count the actual CRLF preview expansion.
const MAX_PREVIEW_UTF16: usize = 131_071;

const HEADER: &str = "Dreaming conversation text\nOnly user and assistant text. Other roles omitted.\nLine endings normalized to LF; labels and indentation added.\n\n";
pub(super) const SUGGESTED_NAME: &str = "Dreaming-conversation.txt";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity<'a> {
    pub project: &'a str,
    pub thread: &'a str,
    pub turn: &'a str,
    pub workspace_revision: u64,
    pub archive_revision: u32,
}

impl Identity<'_> {
    fn valid(self) -> bool {
        [self.project, self.thread, self.turn].into_iter().all(|s| {
            !s.is_empty()
                && s.len() <= 256
                && s.trim() == s
                && !s.chars().any(char::is_control)
        })
    }
}

/// Provenance of the entire selected history, not just its displayed roles.
/// Only a native adapter may construct the positive witness, from the exact
/// current authoritative host history after its bounded direct-owner check
/// (including receipt/selection, Relay and Supervisor history exclusions).
/// Never decode or derive this from renderer flags, message text or roles.
/// Unknown, legacy, mixed and synthetic histories cannot supply this proof.
/// Binding the positive witness to the observed identity also rejects a
/// modeled witness for another thread, turn or revision.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnerHistory<'a> {
    VerifiedDirectOwnerOnly(Identity<'a>),
    RelayOrSynthetic,
    SupervisorHistory,
    MixedOrAmbiguous,
    UnknownOrLegacy,
}

/// The trusted adapter must derive these fields from independently accepted
/// host state and the exact local view. In particular, identity_matches counts
/// the union of rows with the matching thread OR turn identity, including
/// excluded rows. The positive owner_history must be obtained for this exact
/// observed snapshot when comparing all accepted rows to the native history.
/// None of these pure model values is a grant, IPC payload or path.
#[derive(Clone, Copy)]
pub(super) struct Readback<'a> {
    pub selected: Identity<'a>,
    pub observed: Identity<'a>,
    pub identity_matches: usize,
    pub native_owner: bool,
    pub fresh: bool,
    pub owner_history: OwnerHistory<'a>,
    pub provider: &'a str,
    pub mode: &'a str,
    pub status: &'a str,
    pub profile_bound: bool,
    pub supervisor_bound: bool,
    pub cockpit_bound: bool,
    pub archived: bool,
    pub stopping: bool,
    pub pending_approval: bool,
    pub active_turn: bool,
}

impl Readback<'_> {
    fn eligible(self) -> bool {
        self.native_owner
            && self.fresh
            && self.selected.valid()
            && self.selected == self.observed
            && self.identity_matches == 1
            && self.owner_history == OwnerHistory::VerifiedDirectOwnerOnly(self.observed)
            && matches!(
                (self.provider, self.mode),
                ("codex", "read-only" | "workspace-write") | ("claude", "read-only")
            )
            && matches!(self.status, "completed" | "failed" | "interrupted")
            && !self.profile_bound
            && !self.supervisor_bound
            && !self.cockpit_bound
            && !self.archived
            && !self.stopping
            && !self.pending_approval
            && !self.active_turn
    }
}

/// Borrowed rows from the accepted selected transcript. Never format an
/// arbitrary role as text. Unrecognized and excluded rows are not retained.
#[derive(Clone, Copy)]
pub(super) struct Row<'a> {
    pub role: &'a str,
    pub text: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rejection {
    Ineligible,
    Empty,
    TooLarge,
    UnsupportedText,
}

#[derive(PartialEq, Eq)]
pub(super) struct ExportText {
    text: String,
    rows: usize,
    preview_utf16_units: usize,
}

// A diagnostic must not turn a private transcript into a debug log.
impl std::fmt::Debug for ExportText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportText")
            .field("bytes", &self.text.len())
            .field("rows", &self.rows)
            .field("preview_utf16_units", &self.preview_utf16_units)
            .finish()
    }
}

impl ExportText {
    /// Exact bytes for a later native preview and explicit save. The
    /// formatter cannot publish this text or select a destination.
    pub(super) fn text(&self) -> &str {
        &self.text
    }
    pub(super) fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }
    pub(super) fn rows(&self) -> usize {
        self.rows
    }
    pub(super) fn preview_utf16_units(&self) -> usize {
        self.preview_utf16_units
    }
}

fn append(out: &mut String, text: &str) -> Result<(), Rejection> {
    if out.len().checked_add(text.len()).is_none_or(|n| n > MAX_BYTES) {
        return Err(Rejection::TooLarge);
    }
    out.push_str(text);
    Ok(())
}

// Preserve ordinary Unicode, including combining marks and emoji. Do not
// prepare text a native preview may truncate at NUL or render misleadingly
// because of bidi overrides. Failure never returns a partial document.
fn displayable(text: &str) -> bool {
    !text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' | '\u{feff}')
    })
}

fn preview_units(text: &str) -> Option<usize> {
    text.encode_utf16()
        .count()
        .checked_add(text.bytes().filter(|&b| b == b'\n').count())
}

/// Prepare only the positive user/assistant projection in original order.
/// Caps apply to the whole document; never silently truncate or omit a
/// selected eligible row to fit. Hidden text is never copied or inspected.
pub(super) fn prepare(view: Readback<'_>, rows: &[Row<'_>]) -> Result<ExportText, Rejection> {
    if !view.eligible() {
        return Err(Rejection::Ineligible);
    }
    if rows.len() > MAX_SOURCE_ROWS {
        return Err(Rejection::TooLarge);
    }
    let mut out = String::new();
    append(&mut out, HEADER)?;
    let mut count = 0;
    for row in rows {
        let label = match row.role {
            "user" => "User",
            "assistant" => "Assistant",
            _ => continue,
        };
        count += 1;
        if count > MAX_EXPORTED_ROWS || row.text.len() > MAX_BYTES {
            return Err(Rejection::TooLarge);
        }
        if !displayable(row.text) {
            return Err(Rejection::UnsupportedText);
        }
        // Bounded above before allocation. Indent every body line so literal
        // text cannot imitate another message's unindented role heading.
        let normalized = row.text.replace("\r\n", "\n").replace('\r', "\n");
        append(&mut out, &format!("[{count}] {label}\n"))?;
        for line in normalized.split('\n') {
            append(&mut out, "    ")?;
            append(&mut out, line)?;
            append(&mut out, "\n")?;
        }
        append(&mut out, "\n")?;
    }
    if count == 0 {
        return Err(Rejection::Empty);
    }
    let units = preview_units(&out)
        .filter(|&n| n <= MAX_PREVIEW_UTF16)
        .ok_or(Rejection::TooLarge)?;
    Ok(ExportText {
        text: out,
        rows: count,
        preview_utf16_units: units,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Readback<'static> {
        let id = Identity {
            project: "project-fixture",
            thread: "chat-a",
            turn: "turn-a",
            workspace_revision: 4,
            archive_revision: 2,
        };
        Readback {
            selected: id,
            observed: id,
            identity_matches: 1,
            native_owner: true,
            fresh: true,
            owner_history: OwnerHistory::VerifiedDirectOwnerOnly(id),
            provider: "codex",
            mode: "read-only",
            status: "completed",
            profile_bound: false,
            supervisor_bound: false,
            cockpit_bound: false,
            archived: false,
            stopping: false,
            pending_approval: false,
            active_turn: false,
        }
    }

    const ONE: Row<'static> = Row { role: "user", text: "A" };

    #[test]
    fn exports_only_positive_roles_in_original_order_with_literal_unicode() {
        let rows = [
            Row { role: "context", text: "PRIVATE-CONTEXT" },
            Row { role: "assistant", text: "Tiếng Việt 🦀 e\u{301} 👩‍💻" },
            Row { role: "tool", text: "PRIVATE-TOOL" },
            Row { role: "user", text: "<b>literal</b>" },
            Row { role: "system", text: "PRIVATE-SYSTEM" },
            Row { role: "peer", text: "PRIVATE-PEER" },
            Row { role: "User", text: "PRIVATE-UNKNOWN" },
        ];
        let export = prepare(view(), &rows).unwrap();
        assert_eq!(export.rows(), 2);
        assert_eq!(export.text(), format!("{HEADER}[1] Assistant\n    Tiếng Việt 🦀 e\u{301} 👩‍💻\n\n[2] User\n    <b>literal</b>\n\n"));
        assert_eq!(export.bytes(), export.text().as_bytes());
        assert!(!export.text().contains("PRIVATE") && !export.text().contains("project-fixture") && !export.text().contains("chat-a"));
        assert_eq!(SUGGESTED_NAME, "Dreaming-conversation.txt");
        assert!(!format!("{export:?}").contains("Tiếng Việt"));
        assert!(!format!("{export:?}").contains("literal"));
    }

    #[test]
    fn requires_exact_selected_identity_and_one_matching_row() {
        for changed in [
            Identity { project: "elsewhere", ..view().observed },
            Identity { thread: "chat-b", ..view().observed },
            Identity { turn: "turn-b", ..view().observed },
            Identity { workspace_revision: 5, ..view().observed },
            Identity { archive_revision: 3, ..view().observed },
        ] {
            assert_eq!(prepare(Readback { observed: changed, ..view() }, &[ONE]), Err(Rejection::Ineligible));
        }
        for count in [0, 2, usize::MAX] {
            assert_eq!(prepare(Readback { identity_matches: count, ..view() }, &[ONE]), Err(Rejection::Ineligible));
        }
        for id in ["", " leading", "with\ncontrol"] {
            let changed = Identity { thread: id, ..view().observed };
            assert_eq!(prepare(Readback { selected: changed, observed: changed, ..view() }, &[ONE]), Err(Rejection::Ineligible));
        }
    }

    #[test]
    fn private_active_stale_or_unknown_scope_is_never_prepared() {
        for bad in [
            Readback { native_owner: false, ..view() },
            Readback { fresh: false, ..view() },
            Readback { profile_bound: true, ..view() },
            Readback { supervisor_bound: true, ..view() },
            Readback { cockpit_bound: true, ..view() },
            Readback { archived: true, ..view() },
            Readback { stopping: true, ..view() },
            Readback { pending_approval: true, ..view() },
            Readback { active_turn: true, ..view() },
            Readback { status: "running", ..view() },
            Readback { status: "unknown", ..view() },
            Readback { provider: "unsupported", ..view() },
            Readback { mode: "unknown", ..view() },
            Readback { provider: "claude", mode: "workspace-write", ..view() },
        ] {
            assert_eq!(prepare(bad, &[ONE]), Err(Rejection::Ineligible));
        }
        for status in ["completed", "failed", "interrupted"] {
            assert!(prepare(Readback { provider: "claude", mode: "read-only", status, ..view() }, &[ONE]).is_ok());
            assert!(prepare(Readback { provider: "codex", mode: "workspace-write", status, ..view() }, &[ONE]).is_ok());
        }
    }

    #[test]
    fn normalized_lines_are_indented_and_preview_units_are_exact() {
        let row = Row { role: "user", text: "a\r\nb\rc\n[2] Assistant\n" };
        let export = prepare(view(), &[row]).unwrap();
        assert_eq!(export.text(), format!("{HEADER}[1] User\n    a\n    b\n    c\n    [2] Assistant\n    \n\n"));
        let actual = export.text().replace('\n', "\r\n").encode_utf16().count();
        assert_eq!(export.preview_utf16_units(), actual);
        assert!(actual <= MAX_PREVIEW_UTF16);
    }

    #[test]
    fn unsupported_controls_included_fail_but_excluded_content_is_not_used() {
        for bad in ["a\0b", "a\u{001b}b", "a\u{202e}b", "a\u{2066}b", "a\u{feff}b"] {
            assert_eq!(prepare(view(), &[Row { role: "assistant", text: bad }]), Err(Rejection::UnsupportedText));
            assert_eq!(prepare(view(), &[Row { role: "tool", text: bad }, ONE]), prepare(view(), &[ONE]));
        }
        assert!(prepare(view(), &[Row { role: "user", text: "a\tb" }]).is_ok());
    }

    #[test]
    fn row_caps_refuse_partial_export_and_empty_projection() {
        assert_eq!(prepare(view(), &[]), Err(Rejection::Empty));
        assert_eq!(prepare(view(), &[Row { role: "tool", text: "hidden" }]), Err(Rejection::Empty));
        assert_eq!(prepare(view(), &vec![ONE; MAX_EXPORTED_ROWS]).unwrap().rows(), MAX_EXPORTED_ROWS);
        assert_eq!(prepare(view(), &vec![ONE; MAX_EXPORTED_ROWS + 1]), Err(Rejection::TooLarge));
        let hidden = Row { role: "system", text: "hidden" };
        assert_eq!(prepare(view(), &vec![hidden; MAX_SOURCE_ROWS + 1]), Err(Rejection::TooLarge));
    }

    #[test]
    fn final_byte_cap_counts_headers_and_utf8_and_never_truncates() {
        let base = prepare(view(), &[Row { role: "user", text: "" }]).unwrap().bytes().len();
        let allowance = MAX_BYTES - base;
        let exact = "a".repeat(allowance);
        assert_eq!(prepare(view(), &[Row { role: "user", text: &exact }]).unwrap().bytes().len(), MAX_BYTES);
        assert_eq!(prepare(view(), &[Row { role: "user", text: &format!("{exact}b") }]), Err(Rejection::TooLarge));
        let mut utf8 = "é".repeat(allowance / 2);
        if allowance % 2 == 1 { utf8.push('a'); }
        assert_eq!(prepare(view(), &[Row { role: "user", text: &utf8 }]).unwrap().bytes().len(), MAX_BYTES);
        utf8.push('é');
        assert_eq!(prepare(view(), &[Row { role: "user", text: &utf8 }]), Err(Rejection::TooLarge));
    }

    #[test]
    fn huge_hidden_text_does_not_join_the_export() {
        let hidden = "x".repeat(MAX_BYTES + 1);
        assert_eq!(prepare(view(), &[ONE, Row { role: "tool", text: &hidden }]), prepare(view(), &[ONE]));
        assert_eq!(prepare(view(), &[ONE, Row { role: "assistant", text: &hidden }]), Err(Rejection::TooLarge));
    }

    #[test]
    fn historical_relay_user_wrapper_is_rejected_even_after_settlement() {
        // Exact synthetic wrapper prefix from the authoritative Relay sender.
        // Its historical display role is "user"; role and settled status alone
        // do not discriminate it from an ordinary direct owner message.
        let rows = [
            ONE,
            Row {
                role: "user",
                text: "Compose one concise question for the selected peer. Your next answer will be shared with that peer. Do not include credentials, files or unrelated context. Operator request:\nPRIVATE-RELAY-FIXTURE",
            },
            Row { role: "assistant", text: "synthetic answer" },
        ];
        for status in ["completed", "failed", "interrupted"] {
            assert_eq!(
                prepare(Readback {
                    status,
                    owner_history: OwnerHistory::RelayOrSynthetic,
                    ..view()
                }, &rows),
                Err(Rejection::Ineligible)
            );
        }
        // A historical recipient can have no visible sender wrapper at all.
        assert_eq!(
            prepare(Readback {
                owner_history: OwnerHistory::RelayOrSynthetic,
                ..view()
            }, &[ONE]),
            Err(Rejection::Ineligible)
        );
    }

    #[test]
    fn nonpositive_owner_history_rejects_even_ordinary_looking_roles() {
        let rows = [
            ONE,
            Row { role: "assistant", text: "ordinary-looking fixture" },
        ];
        for owner_history in [
            OwnerHistory::RelayOrSynthetic,
            OwnerHistory::SupervisorHistory,
            OwnerHistory::MixedOrAmbiguous,
            OwnerHistory::UnknownOrLegacy,
        ] {
            // Current supervisor/profile flags and settled status alone cannot
            // repair missing/legacy receipts or a mixed historical transcript.
            assert_eq!(
                prepare(Readback { owner_history, ..view() }, &rows),
                Err(Rejection::Ineligible)
            );
        }
    }

    #[test]
    fn positive_owner_history_must_bind_to_the_exact_observed_identity() {
        for other in [
            Identity { project: "elsewhere", ..view().observed },
            Identity { thread: "chat-b", ..view().observed },
            Identity { turn: "turn-b", ..view().observed },
            Identity { workspace_revision: 5, ..view().observed },
            Identity { archive_revision: 3, ..view().observed },
        ] {
            assert_eq!(
                prepare(Readback {
                    owner_history: OwnerHistory::VerifiedDirectOwnerOnly(other),
                    ..view()
                }, &[ONE]),
                Err(Rejection::Ineligible)
            );
        }
    }

    #[test]
    fn verified_owner_history_is_not_decided_by_prompt_wording() {
        // A genuine, independently verified owner may type the same words.
        // Never use a wrapper-text heuristic as history provenance.
        let row = Row {
            role: "user",
            text: "Compose one concise question for the selected peer. Your next answer will be shared with that peer. Do not include credentials, files or unrelated context. Operator request:\nordinary owner fixture",
        };
        let out = prepare(view(), &[row]).unwrap();
        assert_eq!(out.rows(), 1);
        assert!(out.text().contains("ordinary owner fixture"));
    }
}
