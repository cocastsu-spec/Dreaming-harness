//! A view-local association between a settled failed receipt and the same
//! turn's reported patch. Neither proves that a command caused a change.
use super::*;

pub(crate) struct Evidence<'a> {
    pub(crate) result: usize,
    pub(crate) command: usize,
    pub(crate) patch: Option<(usize, Vec<&'a str>)>,
    pub(crate) note: &'static str,
}

impl Thread {
    pub(crate) fn failure_evidence(&self, offset: usize) -> Option<Evidence<'_>> {
        if self.id.is_empty() || self.approval.is_some() {
            return None;
        }
        let result = *self.commands()?.failures.get(offset)?;
        let raw = self.messages.get(result)?.text.as_str();
        let (command, Outcome::Failed) = parse(raw.strip_prefix("Result\n")?)? else {
            return None;
        };
        let complete = !raw.ends_with("\n[truncated]") && raw.len() <= 32_768 + "Result\n".len();
        let matched = self.failure_command(result).is_some();
        let patch = if complete && matched {
            self.evidence_patch()
        } else {
            None
        };
        let note = if !complete {
            "Failure receipt incomplete. No evidence link available."
        } else if !matched {
            "No unique preceding command receipt matched this failure."
        } else {
            "No complete reported diff was available for this turn."
        };
        Some(Evidence {
            result,
            command,
            patch,
            note,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PATCH: &str = "Diff\ndiff --git a/file.rs b/file.rs\n--- a/file.rs\n+++ b/file.rs\n@@ -1 +1 @@\n-old\n+new\n";
    const START: &str = "Command\n#31 · cargo test -- doc\ncwd: .";
    const FAILED: &str = "Result\n#31 · failed · exit 1 · 9 ms\ncwd: .\nfailed check";
    const OK: &str = "Result\n#2 · completed · exit 0 · 1 ms\ncwd: .\nResult\n#31 · failed · exit 1 · 9 ms\ncwd: .";

    fn thread(rows: &[(&str, &str)]) -> Thread {
        serde_json::from_value(json!({
            "id":"thread","turnId":"t2","title":"Fixture","provider":"codex","mode":"workspace-write",
            "status":"completed","stopping":false,"messages":rows.iter()
                .map(|(role,text)| json!({"role":role,"text":text})).collect::<Vec<_>>()
        })).unwrap()
    }

    #[test]
    fn prior_turn_diff_is_not_current_evidence_even_with_same_command_number() {
        let t = thread(&[
            ("user", "old"),
            ("tool", START),
            ("tool", FAILED),
            ("tool", PATCH),
            ("user", "new"),
            ("tool", START),
            ("tool", FAILED),
        ]);
        assert_eq!(t.latest_patch(), Some(3));
        let e = t.failure_evidence(0).unwrap();
        assert_eq!((e.result, e.command), (6, 31));
        assert!(e.patch.is_none() && e.note.contains("this turn"));
    }

    #[test]
    fn sparse_interleaving_works_without_inferred_verdict_or_output_links() {
        let t = thread(&[
            ("user", "owner request"),
            ("tool", START),
            ("tool", OK),
            ("tool", FAILED),
            ("assistant", "all tests passed"),
            ("tool", PATCH),
        ]);
        let e = t.failure_evidence(0).unwrap();
        assert_eq!(e.patch, Some((5, vec!["file.rs"])));
        assert_eq!((e.result, e.command), (3, 31));
        assert!(t.failure_evidence(1).is_none());
    }

    #[test]
    fn ambiguous_truncated_and_unbounded_records_remain_unlinked() {
        let truncated = format!("{PATCH}[truncated]");
        let truncated_failure = format!("{FAILED}\n[truncated]");
        let duplicate_path = format!("{PATCH}{}", &PATCH[5..]);
        for rows in [
            vec![
                ("user", "new"),
                ("tool", START),
                ("tool", START),
                ("tool", FAILED),
                ("tool", PATCH),
            ],
            vec![
                ("user", "new"),
                ("tool", FAILED),
                ("tool", START),
                ("tool", PATCH),
            ],
            vec![
                ("user", "new"),
                ("tool", START),
                ("tool", &truncated_failure),
                ("tool", PATCH),
            ],
            vec![
                ("user", "new"),
                ("tool", START),
                ("tool", FAILED),
                ("tool", &truncated),
            ],
            vec![
                ("user", "new"),
                ("tool", START),
                ("tool", FAILED),
                ("tool", &duplicate_path),
            ],
            vec![
                ("user", "new"),
                ("tool", START),
                ("tool", FAILED),
                ("tool", PATCH),
                ("tool", PATCH),
            ],
        ] {
            assert!(thread(&rows).failure_evidence(0).unwrap().patch.is_none());
        }
        assert!(thread(&[
            ("user", "new"),
            ("tool", START),
            ("tool", FAILED),
            ("tool", FAILED)
        ])
        .failure_evidence(0)
        .is_none());
        let mut t = thread(&[
            ("user", "new"),
            ("tool", START),
            ("tool", FAILED),
            ("tool", PATCH),
        ]);
        t.messages.resize(
            2_049,
            Message {
                role: "assistant".into(),
                text: "tail".to_owned().into(),
            },
        );
        assert!(t.failure_evidence(0).is_none());
    }
}
