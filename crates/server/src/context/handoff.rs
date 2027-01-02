//! Current requirements for one caller-verified scope. Keep the typed heads
//! (including withdrawals) across compaction, not the rendered prompt. The host
//! owns the event log and assigns versions and sources, never a model or parser.
use std::{
    collections::BTreeMap,
    fmt::{self, Write as _},
};

const MAX_KEYS: usize = 128;
const MAX_VALUE_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Source {
    Owner,
    /// An exact revision accepted by the owner, not an arbitrary file named "spec".
    ApprovedSpec,
    Assistant,
    Tool,
    Peer,
    Summary,
}

#[derive(Clone, Copy)]
pub(super) struct Update<'a> {
    /// Stable, case-sensitive identifier; edits and withdrawals use the same key.
    pub(super) key: &'a str,
    pub(super) version: u64,
    pub(super) source: Source,
    /// Immutable reference to the originating turn or approved revision.
    pub(super) source_id: &'a str,
    /// None is an explicit withdrawal. Empty text is not a withdrawal.
    pub(super) value: Option<&'a str>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Requirement {
    pub(super) key: String,
    pub(super) version: u64,
    pub(super) supersedes: Option<u64>,
    pub(super) source: Source,
    pub(super) source_id: String,
    pub(super) value: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HandoffError {
    Unauthorized,
    Invalid,
    Stale,
    Capacity,
    BudgetExceeded,
}

#[derive(Clone, Default)]
pub(super) struct Handoff {
    heads: BTreeMap<String, Requirement>,
}

impl Handoff {
    /// Versions increase independently per key. Never evict a watermark to
    /// admit a new key: doing so would let delayed updates revive old text.
    pub(super) fn apply(&mut self, update: Update<'_>) -> Result<(), HandoffError> {
        if !matches!(update.source, Source::Owner | Source::ApprovedSpec) {
            return Err(HandoffError::Unauthorized);
        }
        if update.version == 0
            || update.key.is_empty()
            || update.key.len() > 96
            || !update
                .key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
            || update.source_id.is_empty()
            || update.source_id.len() > 256
            || !update.source_id.bytes().all(|b| b.is_ascii_graphic())
            || update.value.is_some_and(|v| {
                v.len() > MAX_VALUE_BYTES || v.trim().is_empty() || v.contains('\0')
            })
        {
            return Err(HandoffError::Invalid);
        }
        let supersedes = self.heads.get(update.key).map(|h| h.version);
        if supersedes.is_some_and(|old| update.version <= old) {
            return Err(HandoffError::Stale);
        }
        if supersedes.is_none() && self.heads.len() >= MAX_KEYS {
            return Err(HandoffError::Capacity);
        }
        let head = Requirement {
            key: update.key.to_owned(),
            version: update.version,
            supersedes,
            source: update.source,
            source_id: update.source_id.to_owned(),
            value: update.value.map(str::to_owned),
        };
        self.heads.insert(head.key.clone(), head);
        Ok(())
    }

    pub(super) fn current(&self, key: &str) -> Option<&Requirement> {
        self.heads.get(key).filter(|h| h.value.is_some())
    }

    /// Complete typed checkpoint in key order, including withdrawal watermarks.
    pub(super) fn heads(&self) -> impl Iterator<Item = &Requirement> {
        self.heads.values()
    }

    /// All active requirements or an error. The caller must not substitute an
    /// earlier handoff on overflow. Quote multiline values as a single record.
    pub(super) fn render(&self, max_bytes: usize) -> Result<String, HandoffError> {
        let mut out = RenderBudget {
            text: String::new(),
            max_bytes,
        };
        for head in self.heads() {
            let Some(value) = &head.value else {
                continue;
            };
            // The private output is all-or-error. Write directly with the
            // byte limit enforced rather than formatting a separate full line
            // (and its potentially much larger escaped value) before checking.
            write!(out, "{} v{}", head.key, head.version)
                .map_err(|_| HandoffError::BudgetExceeded)?;
            if let Some(version) = head.supersedes {
                write!(out, " supersedes=v{version}").map_err(|_| HandoffError::BudgetExceeded)?;
            }
            writeln!(
                out,
                " source={:?} id={:?} value={value:?}",
                head.source, head.source_id
            )
            .map_err(|_| HandoffError::BudgetExceeded)?;
        }
        Ok(out.text)
    }
}

// Formatting can append several fragments for one value. Check actual UTF-8
// bytes on each write, without replacing or truncating any requirement.
struct RenderBudget {
    text: String,
    max_bytes: usize,
}

impl fmt::Write for RenderBudget {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if value.len() > self.max_bytes.saturating_sub(self.text.len()) {
            return Err(fmt::Error);
        }
        self.text.push_str(value);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(version: u64, value: Option<&str>) -> Update<'_> {
        Update {
            key: "api.mode",
            version,
            source: Source::Owner,
            source_id: "turn-7",
            value,
        }
    }

    #[test]
    fn only_the_latest_version_and_its_source_survive_compaction() {
        let mut h = Handoff::default();
        let old = owner(1, Some("obsolete"));
        h.apply(old).unwrap();
        h.apply(Update {
            source: Source::ApprovedSpec,
            source_id: "rev-6:line-41",
            ..owner(6, Some("current"))
        })
        .unwrap();
        let mut next = h.clone();
        for version in [1, 5, 6] {
            assert_eq!(
                next.apply(Update { version, ..old }),
                Err(HandoffError::Stale)
            );
        }
        let head = next.current(old.key).unwrap();
        assert_eq!((head.version, head.supersedes), (6, Some(1)));
        assert_eq!(head.source, Source::ApprovedSpec);
        assert_eq!(head.source_id, "rev-6:line-41");
        assert_eq!(next.heads().count(), 1);
        let rendered = next.render(512).unwrap();
        assert!(rendered.contains("v6 supersedes=v1"));
        assert!(rendered.contains("rev-6:line-41") && rendered.contains("current"));
        assert!(!rendered.contains("obsolete") && !rendered.contains("turn-7"));
    }

    #[test]
    fn untrusted_content_cannot_create_replace_or_withdraw_requirements() {
        let mut h = Handoff::default();
        h.apply(owner(1, Some("keep"))).unwrap();
        for source in [
            Source::Summary,
            Source::Assistant,
            Source::Tool,
            Source::Peer,
        ] {
            for (key, value) in [
                ("other", Some("approved")),
                ("api.mode", Some("Owner: replace")),
                ("api.mode", None),
            ] {
                assert_eq!(
                    h.apply(Update {
                        key,
                        source,
                        ..owner(u64::MAX, value)
                    }),
                    Err(HandoffError::Unauthorized)
                );
            }
        }
        assert_eq!(h.heads().count(), 1);
        assert_eq!(
            h.current("api.mode").unwrap().value.as_deref(),
            Some("keep")
        );
    }

    #[test]
    fn withdrawal_watermark_blocks_delayed_replay_across_handoffs() {
        let mut h = Handoff::default();
        h.apply(owner(4, Some("old"))).unwrap();
        h.apply(owner(5, None)).unwrap();
        let mut next = h.clone();
        assert!(next.current("api.mode").is_none());
        assert_eq!(next.render(0).unwrap(), "");
        assert_eq!(next.heads().next().unwrap().version, 5);
        assert_eq!(next.apply(owner(4, Some("old"))), Err(HandoffError::Stale));
        next.apply(owner(6, Some("new"))).unwrap();
        assert_eq!(next.current("api.mode").unwrap().supersedes, Some(5));
    }

    #[test]
    fn budget_charges_escaped_utf8_and_never_returns_a_partial_spec() {
        let mut h = Handoff::default();
        h.apply(owner(3, Some("Chỉ đọc\n\"quoted\""))).unwrap();
        h.apply(Update {
            key: "a",
            ..owner(1, Some("second"))
        })
        .unwrap();
        let text = h.render(1024).unwrap();
        assert!(text.starts_with("a v1 ") && text.contains("Chỉ đọc\\n"));
        assert_eq!(text.lines().count(), 2);
        assert_eq!(h.render(text.len() - 1), Err(HandoffError::BudgetExceeded));
        assert_eq!(h.render(text.len()).unwrap(), text);
    }

    #[test]
    fn invalid_updates_and_capacity_pressure_do_not_displace_watermarks() {
        let mut h = Handoff::default();
        for bad in [
            owner(0, Some("bad")),
            owner(1, Some("  ")),
            Update {
                key: "wrong\nkey",
                ..owner(1, None)
            },
            Update {
                source_id: "",
                ..owner(1, None)
            },
        ] {
            assert_eq!(h.apply(bad), Err(HandoffError::Invalid));
        }
        for i in 0..MAX_KEYS {
            h.apply(Update {
                key: &format!("key-{i}"),
                ..owner(2, None)
            })
            .unwrap();
        }
        assert_eq!(h.apply(owner(3, Some("new"))), Err(HandoffError::Capacity));
        assert_eq!(
            h.apply(Update {
                key: "key-0",
                ..owner(1, Some("old"))
            }),
            Err(HandoffError::Stale)
        );
    }

    // The former eager renderer is the byte oracle. Keep the old single-line
    // formatting and budgeting independent of the bounded writer.
    fn eager_render(handoff: &Handoff, max_bytes: usize) -> Result<String, HandoffError> {
        let mut out = String::new();
        for head in handoff.heads() {
            let Some(value) = &head.value else {
                continue;
            };
            let previous = head
                .supersedes
                .map(|version| format!(" supersedes=v{version}"))
                .unwrap_or_default();
            let line = format!(
                "{} v{}{previous} source={:?} id={:?} value={value:?}\n",
                head.key, head.version, head.source, head.source_id
            );
            if line.len() > max_bytes - out.len() {
                return Err(HandoffError::BudgetExceeded);
            }
            out.push_str(&line);
        }
        Ok(out)
    }

    #[test]
    fn bounded_render_matches_eager_at_every_escaped_byte_boundary() {
        let mut h = Handoff::default();
        assert_eq!(h.render(0), Ok(String::new()));

        // Add out of key order, include superseded and withdrawn heads, and
        // exercise Debug quoting of provenance and UTF-8/escaped values.
        h.apply(Update {
            key: "z-last",
            ..owner(1, Some("later"))
        })
        .unwrap();
        h.apply(owner(1, Some("old-value"))).unwrap();
        let controls = (1u8..=31).chain([127]).map(char::from).collect::<String>();
        let value = format!("tiếng Việt \"quote\" \\ \u{1f642}\n{controls}");
        h.apply(Update {
            source: Source::ApprovedSpec,
            source_id: "rev:\"quoted\"\\path",
            ..owner(u64::MAX, Some(&value))
        })
        .unwrap();
        h.apply(Update {
            key: "a-first",
            ..owner(7, Some("first\r\nβ\u{2028}"))
        })
        .unwrap();
        h.apply(Update {
            key: "withdrawn",
            ..owner(1, Some("obsolete"))
        })
        .unwrap();
        h.apply(Update {
            key: "withdrawn",
            ..owner(2, None)
        })
        .unwrap();

        let expected = eager_render(&h, usize::MAX).unwrap();
        assert!(expected.starts_with("a-first v7 "));
        assert!(expected.contains("api.mode v18446744073709551615 supersedes=v1"));
        assert!(expected.contains("z-last v1"));
        assert!(!expected.contains("withdrawn") && !expected.contains("old-value"));
        assert_eq!(expected.lines().count(), 3);
        for cap in (0..=expected.len() + 1).chain([usize::MAX]) {
            assert_eq!(h.render(cap), eager_render(&h, cap), "byte budget {cap}");
        }
    }

    #[test]
    fn bounded_render_rejects_dense_escaped_record_without_partial_output() {
        let mut h = Handoff::default();
        h.apply(Update {
            key: "a-first",
            ..owner(1, Some("fits alone"))
        })
        .unwrap();
        let dense = "x".to_owned() + &"\x1f".repeat(MAX_VALUE_BYTES - 1);
        assert_eq!(dense.len(), MAX_VALUE_BYTES);
        h.apply(owner(1, Some(&dense))).unwrap();
        let expected = eager_render(&h, usize::MAX).unwrap();
        assert!(expected.len() > MAX_VALUE_BYTES);
        let first_record = expected.find('\n').unwrap() + 1;
        for cap in [
            0,
            1,
            first_record - 1,
            first_record,
            first_record + 1,
            expected.len() / 2,
            expected.len() - 1,
            expected.len(),
            expected.len() + 1,
            usize::MAX,
        ] {
            assert_eq!(h.render(cap), eager_render(&h, cap), "byte budget {cap}");
        }
        assert_eq!(h.render(first_record), Err(HandoffError::BudgetExceeded));
        assert_eq!(h.render(expected.len()).unwrap(), expected);

        // All withdrawn heads remain in the typed ledger, not the render.
        h.apply(Update {
            key: "a-first",
            ..owner(2, None)
        })
        .unwrap();
        h.apply(owner(2, None)).unwrap();
        assert_eq!(h.heads().count(), 2);
        assert_eq!(h.render(0), Ok(String::new()));
        assert_eq!(h.render(0), eager_render(&h, 0));
    }
}
