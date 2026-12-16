//! Current requirements for one caller-verified scope. Keep the typed heads
//! (including withdrawals) across compaction, not the rendered prompt. The host
//! owns the event log and assigns versions and sources, never a model or parser.
use std::collections::BTreeMap;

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
        let mut out = String::new();
        for head in self.heads() {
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
}
