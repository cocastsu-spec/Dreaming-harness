//! Pure, bounded projection of app-owned objective records. Scope and DB
//! revision checks belong to the host; this module opens nothing and grants
//! nothing. IDs are producer-supplied provenance, not authority.
use serde::Serialize;
use std::collections::BTreeSet;

pub(crate) const MAX_RECORDS: usize = 128;
pub(crate) const MAX_CORPUS_BYTES: usize = 128 * 1024;
pub(crate) const MAX_RECORD_BYTES: usize = 4096;
const MAX_QUERY_BYTES: usize = 256;
const MAX_PAGE: usize = 32;
const MAX_EXCERPT_BYTES: usize = 384;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    MissionObjective,
    TaskObjective,
}

pub(crate) struct Record {
    pub(crate) source_id: String,
    pub(crate) kind: Kind,
    pub(crate) mission_id: String,
    /// An opaque fingerprint of the persisted task identity, not the raw
    /// model-supplied task identifier. For a mission objective this is None.
    pub(crate) task_id: Option<String>,
    pub(crate) text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Invalid,
    Limit,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Item {
    pub(crate) source_id: String,
    pub(crate) kind: Kind,
    pub(crate) mission_id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) line_count: usize,
    pub(crate) display_line: Option<String>,
    pub(crate) display_truncated: bool,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Match {
    pub(crate) source_id: String,
    pub(crate) kind: Kind,
    pub(crate) mission_id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) line: usize,
    pub(crate) excerpt: String,
    pub(crate) excerpt_truncated: bool,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub(crate) items: Vec<Item>,
    pub(crate) total: usize,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchPage {
    pub(crate) matches: Vec<Match>,
    pub(crate) has_more: bool,
}

struct Row {
    record: Record,
    suppress_text: bool,
}

pub(crate) struct Inventory {
    rows: Vec<Row>,
}

fn prefixed_digest(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn provenance(record: &Record) -> bool {
    prefixed_digest(&record.mission_id, "sha256:")
        && match record.kind {
            Kind::MissionObjective => {
                prefixed_digest(&record.source_id, "mission:sha256:") && record.task_id.is_none()
            }
            Kind::TaskObjective => {
                prefixed_digest(&record.source_id, "task:sha256:")
                    && record.task_id.as_deref() == Some(record.source_id.as_str())
            }
        }
}

fn hidden_char(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(
            c,
            '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
}

// A conservative display guard for a few familiar markers. Arbitrary secrets
// embedded in an objective are not identifiable by syntax; this is not a
// credential scanner. Suppress the entire objective for either view when a
// marker is recognized, independently of the query.
fn suppress_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "private key-----",
        "authorization: bearer ",
        "ghp_",
        "github_pat_",
        "sk-proj-",
        "sk-ant-",
        "sk-live-",
        "api_key=",
        "access_token=",
        "password=",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn displayable(line: &str) -> bool {
    !line.trim().is_empty() && !line.chars().any(hidden_char)
}

// Work with byte offsets but return an unchanged UTF-8 slice. A matched
// literal (max 256 bytes) always fits entirely in the returned 384-byte window.
fn clip(line: &str, hit: Option<(usize, usize)>) -> (&str, bool) {
    if line.len() <= MAX_EXCERPT_BYTES {
        return (line, false);
    }
    let start = hit
        .map(|(at, len)| at.saturating_sub((MAX_EXCERPT_BYTES - len) / 2))
        .unwrap_or(0)
        .min(line.len() - MAX_EXCERPT_BYTES);
    let mut start = start;
    while !line.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (start + MAX_EXCERPT_BYTES).min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    (&line[start..end], true)
}

fn check_limit(limit: usize) -> Result<(), Error> {
    if (1..=MAX_PAGE).contains(&limit) {
        Ok(())
    } else {
        Err(Error::Limit)
    }
}

impl Inventory {
    pub(crate) fn build(mut records: Vec<Record>) -> Result<Self, Error> {
        if records.len() > MAX_RECORDS {
            return Err(Error::Limit);
        }
        let mut ids = BTreeSet::new();
        let mut total = 0;
        for record in &records {
            if record.text.len() > MAX_RECORD_BYTES {
                return Err(Error::Limit);
            }
            if !provenance(record)
                || record.text.trim().is_empty()
                || record.text.contains('\0')
                || !ids.insert(record.source_id.as_str())
            {
                return Err(Error::Invalid);
            }
            total += record.text.len()
                + record.source_id.len()
                + record.mission_id.len()
                + record.task_id.as_deref().map_or(0, str::len);
            if total > MAX_CORPUS_BYTES {
                return Err(Error::Limit);
            }
        }
        records.sort_unstable_by(|a, b| {
            (&a.mission_id, a.kind, &a.source_id).cmp(&(&b.mission_id, b.kind, &b.source_id))
        });
        let rows = records
            .into_iter()
            .map(|record| Row {
                suppress_text: suppress_text(&record.text),
                record,
            })
            .collect();
        Ok(Self { rows })
    }

    pub(crate) fn list(&self, offset: usize, limit: usize) -> Result<Page, Error> {
        check_limit(limit)?;
        if offset > MAX_RECORDS {
            return Err(Error::Limit);
        }
        let items = self
            .rows
            .iter()
            .skip(offset)
            .take(limit)
            .map(|row| {
                let r = &row.record;
                let (display_line, display_truncated) = if row.suppress_text {
                    (None, false)
                } else if let Some(line) = r.text.lines().find(|line| displayable(line)) {
                    let prefix = clip(line, None);
                    // The complete line was already admitted. If the byte
                    // prefix contains only whitespace, keep an unchanged
                    // excerpt around its first visible scalar instead.
                    let (excerpt, truncated) = if prefix.0.trim().is_empty() {
                        line.char_indices()
                            .find(|(_, ch)| !ch.is_whitespace())
                            .map(|(at, ch)| clip(line, Some((at, ch.len_utf8()))))
                            .unwrap_or(prefix)
                    } else {
                        prefix
                    };
                    (Some(excerpt.to_owned()), truncated)
                } else {
                    (None, false)
                };
                Item {
                    source_id: r.source_id.clone(),
                    kind: r.kind,
                    mission_id: r.mission_id.clone(),
                    task_id: r.task_id.clone(),
                    line_count: r.text.lines().count(),
                    display_line,
                    display_truncated,
                }
            })
            .collect();
        Ok(Page {
            items,
            total: self.rows.len(),
        })
    }

    pub(crate) fn search(&self, query: &str, limit: usize) -> Result<SearchPage, Error> {
        self.search_kind(query, None, limit)
    }

    /// A case-sensitive exact literal, not a pattern or an instruction.
    pub(crate) fn search_kind(
        &self,
        query: &str,
        kind: Option<Kind>,
        limit: usize,
    ) -> Result<SearchPage, Error> {
        check_limit(limit)?;
        if query.len() > MAX_QUERY_BYTES {
            return Err(Error::Limit);
        }
        if !displayable(query) {
            return Err(Error::Invalid);
        }
        let mut page = SearchPage {
            matches: Vec::new(),
            has_more: false,
        };
        for row in &self.rows {
            let r = &row.record;
            if row.suppress_text || kind.is_some_and(|kind| kind != r.kind) {
                continue;
            }
            for (n, line) in r.text.lines().enumerate() {
                let Some(at) = line.find(query).filter(|_| displayable(line)) else {
                    continue;
                };
                if page.matches.len() == limit {
                    page.has_more = true;
                    return Ok(page);
                }
                let (excerpt, excerpt_truncated) = clip(line, Some((at, query.len())));
                page.matches.push(Match {
                    source_id: r.source_id.clone(),
                    kind: r.kind,
                    mission_id: r.mission_id.clone(),
                    task_id: r.task_id.clone(),
                    line: n + 1,
                    excerpt: excerpt.to_owned(),
                    excerpt_truncated,
                });
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(n: u64, kind: Kind, text: &str) -> Record {
        let prefix = match kind {
            Kind::MissionObjective => "mission",
            Kind::TaskObjective => "task",
        };
        let source_id = format!("{prefix}:sha256:{n:064x}");
        Record {
            task_id: (kind == Kind::TaskObjective).then(|| source_id.clone()),
            source_id,
            kind,
            mission_id: format!("sha256:{:064x}", 7),
            text: text.to_owned(),
        }
    }

    #[test]
    fn listing_stably_provides_only_objective_metadata() {
        let mission = record(3, Kind::MissionObjective, "Mục tiêu\r\nDetail");
        let task = record(1, Kind::TaskObjective, "Task target");
        let source_id = task.source_id.clone();
        let inventory = Inventory::build(vec![task, mission]).unwrap();
        let page = inventory.list(0, 1).unwrap();
        assert_eq!(page.total, 2);
        let row = &page.items[0];
        assert_eq!(row.kind, Kind::MissionObjective);
        assert_eq!(row.line_count, 2);
        assert_eq!(row.display_line.as_deref(), Some("Mục tiêu"));
        assert!(!row.display_truncated);
        assert!(row.task_id.is_none());
        let second = serde_json::to_value(inventory.list(1, 1).unwrap()).unwrap();
        assert_eq!(second["items"][0]["kind"], "taskObjective");
        assert_eq!(second["items"][0]["taskId"], source_id);
        assert!(second["items"][0]["text"].is_null());
        assert!(inventory.list(3, 1).unwrap().items.is_empty());
    }

    #[test]
    fn search_is_literal_case_sensitive_scoped_to_kind_and_one_based() {
        let mission = record(
            3,
            Kind::MissionObjective,
            "X\n[anchor].\r\n[anchor]. second",
        );
        let task = record(1, Kind::TaskObjective, "Use [anchor].");
        let inventory = Inventory::build(vec![task, mission]).unwrap();
        let page = inventory.search("[anchor].", 1).unwrap();
        assert!(page.has_more);
        assert_eq!(page.matches[0].line, 2);
        assert_eq!(page.matches[0].excerpt, "[anchor].");
        assert_eq!(page.matches[0].kind, Kind::MissionObjective);
        assert!(inventory.search("[Anchor].", 1).unwrap().matches.is_empty());
        let tasks = inventory
            .search_kind("[anchor].", Some(Kind::TaskObjective), 3)
            .unwrap();
        assert_eq!(tasks.matches.len(), 1);
        assert_eq!(tasks.matches[0].line, 1);
        assert!(!tasks.has_more);
    }

    #[test]
    fn exact_unicode_literals_keep_distinct_saved_task_sources() {
        let nfc = "cà phê";
        let decomposed = "ca\u{0300} phe\u{0302}";
        assert_ne!(nfc, decomposed);
        let nfc_text = format!("Mô tả\r\n\r\n{nfc}");
        let decomposed_text = format!("Mô tả\r\n\r\n{decomposed}");
        let inventory = Inventory::build(vec![
            record(11, Kind::TaskObjective, &nfc_text),
            record(5, Kind::TaskObjective, &decomposed_text),
            record(2, Kind::TaskObjective, &nfc_text),
        ])
        .unwrap();

        let parent = format!("sha256:{:064x}", 7);
        let check_hit = |hit: &Match, n: u64, exact: &str| {
            let source = format!("task:sha256:{n:064x}");
            assert_eq!(hit.kind, Kind::TaskObjective);
            assert_eq!(hit.mission_id, parent);
            assert_eq!(hit.source_id, source);
            assert_eq!(hit.task_id.as_deref(), Some(source.as_str()));
            assert_eq!(hit.line, 3);
            assert_eq!(hit.excerpt, exact);
            assert!(!hit.excerpt_truncated);
        };

        let nfc_results = inventory.search(nfc, 8).unwrap();
        assert_eq!(nfc_results.matches.len(), 2);
        assert!(!nfc_results.has_more);
        check_hit(&nfc_results.matches[0], 2, nfc);
        check_hit(&nfc_results.matches[1], 11, nfc);

        let decomposed_results = inventory.search(decomposed, 8).unwrap();
        assert_eq!(decomposed_results.matches.len(), 1);
        assert!(!decomposed_results.has_more);
        check_hit(&decomposed_results.matches[0], 5, decomposed);
    }

    #[test]
    fn unicode_excerpt_never_splits_bytes_or_loses_long_line_match() {
        let line = format!("{} mục tiêu {}", "đ".repeat(300), "あ".repeat(120));
        let inventory = Inventory::build(vec![record(1, Kind::MissionObjective, &line)]).unwrap();
        let page = inventory.search("mục tiêu", 1).unwrap();
        let hit = &page.matches[0];
        assert!(hit.excerpt_truncated);
        assert!(hit.excerpt.contains("mục tiêu"));
        assert!(hit.excerpt.len() <= MAX_EXCERPT_BYTES);
        assert!(line.contains(&hit.excerpt));
        let item = &inventory.list(0, 1).unwrap().items[0];
        assert!(item.display_truncated);
        assert!(line.starts_with(item.display_line.as_deref().unwrap()));
    }

    #[test]
    fn suppresses_known_markers_and_hidden_controls_without_query_oracle() {
        let inventory = Inventory::build(vec![
            record(
                0,
                Kind::TaskObjective,
                "same\nAccess_Token=fixture-redaction\nkeep",
            ),
            record(1, Kind::MissionObjective, "\u{202e}keep"),
            record(2, Kind::MissionObjective, "keep this text"),
        ])
        .unwrap();
        let page = inventory.search("keep", 1).unwrap();
        assert_eq!(page.matches.len(), 1);
        assert_eq!(page.matches[0].excerpt, "keep this text");
        assert!(!page.has_more);
        let task = inventory.list(2, 1).unwrap();
        assert!(task.items[0].display_line.is_none());
        assert!(inventory
            .search("fixture-redaction", 1)
            .unwrap()
            .matches
            .is_empty());
    }

    #[test]
    fn rejects_bad_limits_provenance_and_corpus_without_partial_results() {
        let bad = Record {
            task_id: Some("raw-provider-id".to_owned()),
            ..record(0, Kind::TaskObjective, "valid body")
        };
        assert!(matches!(Inventory::build(vec![bad]), Err(Error::Invalid)));
        let duplicates = vec![
            record(0, Kind::MissionObjective, "a"),
            record(0, Kind::MissionObjective, "b"),
        ];
        assert!(matches!(Inventory::build(duplicates), Err(Error::Invalid)));
        let records: Vec<_> = (0..33)
            .map(|n| record(n, Kind::MissionObjective, &"a".repeat(MAX_RECORD_BYTES)))
            .collect();
        assert!(matches!(Inventory::build(records), Err(Error::Limit)));
        let inventory = Inventory::build(vec![]).unwrap();
        assert_eq!(inventory.list(0, 0), Err(Error::Limit));
        assert_eq!(inventory.search("a\nb", 1), Err(Error::Invalid));
        assert_eq!(
            inventory.search(&"x".repeat(MAX_QUERY_BYTES + 1), 1),
            Err(Error::Limit)
        );
    }

    #[test]
    fn listing_whitespace_prefix_keeps_first_visible_utf8_excerpt_and_scope() {
        for (leading, visible) in [
            (" ".repeat(384), "Mục tiêu"),
            (" ".repeat(383), "đích"),
            ("\u{3000}".repeat(128), "🚀 Việt"),
        ] {
            let line = format!("{leading}{visible}");
            let text = format!("{line}\nLater line");
            // Prove the original prefix was a genuine whitespace-only clip.
            let prefix = clip(&line, None);
            assert!(prefix.1 && prefix.0.trim().is_empty());
            let row = record(17, Kind::TaskObjective, &text);
            let source = row.source_id.clone();
            let mission = row.mission_id.clone();
            let task = row.task_id.clone();
            let inv = Inventory::build(vec![row]).unwrap();
            let page = inv.list(0, 1).unwrap();
            assert_eq!(page.total, 1);
            let item = &page.items[0];
            assert_eq!(item.source_id, source);
            assert_eq!(item.mission_id, mission);
            assert_eq!(item.task_id, task);
            assert_eq!(item.kind, Kind::TaskObjective);
            assert_eq!(item.line_count, 2);
            assert!(item.display_truncated);
            let excerpt = item.display_line.as_deref().unwrap();
            assert!(!excerpt.trim().is_empty());
            assert!(excerpt.ends_with(visible));
            assert!(line.ends_with(excerpt) && excerpt.len() <= MAX_EXCERPT_BYTES);
            assert!(!excerpt.contains("Later line"));
            assert_eq!(inv.rows[0].record.text, text);

            let matches = inv.search(visible, 1).unwrap();
            assert_eq!(matches.matches.len(), 1);
            assert!(!matches.has_more);
            let hit = &matches.matches[0];
            assert_eq!(hit.source_id, item.source_id);
            assert_eq!(hit.mission_id, item.mission_id);
            assert_eq!(hit.task_id, item.task_id);
            assert_eq!(hit.kind, item.kind);
            assert_eq!(hit.line, 1);
            assert!(hit.excerpt_truncated);
            assert_eq!(hit.excerpt, excerpt);
        }

        let normal = format!("Ordinary {}", "đ".repeat(300));
        let prefix = clip(&normal, None);
        assert!(prefix.1 && !prefix.0.trim().is_empty());
        let inv = Inventory::build(vec![record(18, Kind::MissionObjective, &normal)]).unwrap();
        let page = inv.list(0, 1).unwrap();
        assert_eq!(page.items[0].display_line.as_deref(), Some(prefix.0));
        assert_eq!(page.items[0].display_truncated, prefix.1);

        let hidden = format!("{}\u{202e}hidden-only", " ".repeat(384));
        let blocked = format!("{}suppressed-first\nACCESS_TOKEN=fixture-redaction", " ".repeat(384));
        let inv = Inventory::build(vec![
            record(19, Kind::MissionObjective, &hidden),
            record(20, Kind::MissionObjective, &blocked),
        ]).unwrap();
        let page = inv.list(0, 2).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items[0].line_count, 1);
        assert_eq!(page.items[1].line_count, 2);
        assert!(page.items.iter().all(|row| row.display_line.is_none() && !row.display_truncated));
        assert!(inv.search("hidden-only", 2).unwrap().matches.is_empty());
        assert!(inv.search("suppressed-first", 2).unwrap().matches.is_empty());
    }
}
