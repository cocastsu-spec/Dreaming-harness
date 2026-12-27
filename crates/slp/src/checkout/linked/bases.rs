//! Local branch candidates for an explicit, commit-pinned checkout. No
//! network lookup, remote tracking branches, symbolic refs or typed refspecs.
use super::*;

const LIMIT: usize = 96;
const FORMAT: &str = "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(symref)";

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LocalBases {
    available: bool,
    truncated: bool,
    branches: Vec<LocalBase>,
}

#[derive(Serialize)]
pub(super) struct LocalBase {
    id: String,
    label: String,
    commit: String,
    #[serde(skip)]
    reference: String,
}

fn parse(git: &Git<'_>, raw: &str) -> Result<Option<LocalBase>> {
    let mut fields = raw.split('\0');
    let reference = fields.next().ok_or(ReadError::Git)?;
    let name = reference
        .strip_prefix("refs/heads/")
        .filter(|s| !s.is_empty())
        .ok_or(ReadError::Git)?;
    let commit = fields.next().filter(|s| oid(s)).ok_or(ReadError::Git)?;
    let kind = fields.next().ok_or(ReadError::Git)?;
    let symbolic = fields.next().ok_or(ReadError::Git)?;
    if fields.next().is_some() {
        return Err(ReadError::Git);
    }
    if kind != "commit"
        || !symbolic.is_empty()
        || name.len() > 1024
        || commit.bytes().all(|b| b == b'0')
    {
        return Ok(None);
    }
    let label = inventory::display(name);
    if label.is_empty() {
        return Ok(None);
    }
    let project = git.dir.to_str().ok_or(ReadError::Scope)?;
    let digest = sha256(format!("worktree-local-base:v1\0{project}\0{reference}").as_bytes());
    Ok(Some(LocalBase {
        id: format!("base-{}", &digest[7..]),
        label,
        commit: commit.into(),
        reference: reference.into(),
    }))
}

const LABEL_CHARS: usize = 256;
const TAIL_CHARS: usize = 40;

fn label_with_suffix(original: &str, suffix: &str) -> String {
    let room = LABEL_CHARS.saturating_sub(suffix.chars().count());
    let mut label: String = original.chars().take(room).collect();
    label.push_str(suffix);
    label
}

fn sanitized_tail(base: &LocalBase) -> String {
    let Some(name) = base.reference.strip_prefix("refs/heads/") else {
        return String::new();
    };
    // The accepted name is byte-bounded by parse. Reverse only to reuse
    // inventory::display's exact sanitization and scalar limit at the tail.
    let reversed: String = name.chars().rev().collect();
    let tail: String = inventory::display(&reversed)
        .chars()
        .take(TAIL_CHARS)
        .collect();
    tail.chars().rev().collect()
}

fn disambiguate_labels(branches: &mut [LocalBase]) -> Result<()> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut originals = BTreeMap::new();
    for base in branches.iter() {
        *originals.entry(base.label.clone()).or_insert(0usize) += 1;
    }
    // Never steal a real label, even one that looks like a generated suffix.
    let mut reserved: BTreeSet<_> = originals.keys().cloned().collect();
    let mut proposals = Vec::new();
    let mut proposed_counts = BTreeMap::new();
    for (index, base) in branches.iter().enumerate() {
        if originals.get(&base.label) == Some(&1) {
            continue;
        }
        let tail = sanitized_tail(base);
        let proposal = (!tail.is_empty() && !base.label.ends_with(&tail))
            .then(|| label_with_suffix(&base.label, &format!("…{tail}")));
        if let Some(label) = proposal.as_ref() {
            *proposed_counts.entry(label.clone()).or_insert(0usize) += 1;
        }
        proposals.push((index, proposal));
    }

    // Reserve meaningful, unique tails before assigning ordinal fallbacks.
    // A repeated tail or one colliding with an existing label is not enough.
    let mut pending = Vec::new();
    for (index, proposal) in proposals {
        if let Some(label) = proposal.filter(|label| proposed_counts.get(label) == Some(&1)) {
            if reserved.insert(label.clone()) {
                branches[index].label = label;
                continue;
            }
        }
        pending.push(index);
    }
    for index in pending {
        // At most LIMIT original and LIMIT-1 generated labels are reserved.
        // More distinct suffix candidates than that guarantee a free label
        // without hashing a reference or exposing any opaque identifier.
        let label = (1..=2 * LIMIT + 1)
            .find_map(|ordinal| {
                let candidate = label_with_suffix(
                    &branches[index].label,
                    &format!("·branch-{ordinal}"),
                );
                reserved.insert(candidate.clone()).then_some(candidate)
            })
            .ok_or(ReadError::Limit)?;
        branches[index].label = label;
    }
    Ok(())
}

impl LocalBases {
    pub(super) fn inspect(git: &Git<'_>) -> Result<Self> {
        let count = format!("--count={}", LIMIT + 1);
        let raw = git.read(
            &[
                "for-each-ref",
                "--sort=refname",
                &count,
                FORMAT,
                "--",
                "refs/heads",
            ],
            512 * 1024,
        )?;
        let text = std::str::from_utf8(&raw).map_err(|_| ReadError::Unsupported)?;
        let mut list = Self {
            available: true,
            ..Self::default()
        };
        for (i, row) in text.lines().enumerate() {
            if i == LIMIT {
                list.truncated = true;
                break;
            }
            if let Some(base) = parse(git, row)? {
                list.branches.push(base);
            }
        }
        disambiguate_labels(&mut list.branches)?;
        Ok(list)
    }

    pub(super) fn selected(self, id: &str) -> Result<LocalBase> {
        if !id
            .strip_prefix("base-")
            .is_some_and(|part| part.len() == 64 && hex(part))
        {
            return Err(ReadError::Scope);
        }
        let mut candidates = self.branches.into_iter().filter(|b| b.id == id);
        let candidate = candidates.next().ok_or(ReadError::Changed)?;
        if candidates.next().is_some() {
            return Err(ReadError::Changed);
        }
        Ok(candidate)
    }
}

impl LocalBase {
    pub(super) fn recheck(&self, git: &Git<'_>, expected: &str) -> Result<()> {
        if self.commit != expected {
            return Err(ReadError::Changed);
        }
        // The name is from the bounded Git report, never from a command
        // payload. Re-resolve the exact fully-qualified ref before writing.
        // Pass only the immutable approved OID to the checkout subprocess.
        let raw = git.lines(&[
            "for-each-ref",
            "--sort=refname",
            "--count=2",
            FORMAT,
            "--",
            &self.reference,
        ])?;
        let mut found = false;
        for raw in raw.lines() {
            if let Some(row) = parse(git, raw)?.filter(|row| row.reference == self.reference) {
                if found || row.id != self.id || row.commit != expected {
                    return Err(ReadError::Changed);
                }
                found = true;
            }
        }
        if !found {
            return Err(ReadError::Changed);
        }
        Ok(())
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    // Exercise the actual accepted-row parser with bounded synthetic refs,
    // without reading any repository or launching Git.
    fn base(name: &str) -> LocalBase {
        let git = Git {
            executable: Path::new("/usr/bin/git"),
            dir: Path::new("/fixture"),
            deadline: Instant::now() + Duration::from_secs(5),
        };
        let raw = format!("refs/heads/{name}\0{}\0commit\0", "a".repeat(40));
        parse(&git, &raw).unwrap().unwrap()
    }

    fn identities(branches: &[LocalBase]) -> Vec<(String, String, String)> {
        branches.iter().map(|b| {
            (b.id.clone(), b.reference.clone(), b.commit.clone())
        }).collect()
    }

    fn labels(branches: &[LocalBase]) -> Vec<&str> {
        branches.iter().map(|b| b.label.as_str()).collect()
    }

    fn assert_safe_unique(branches: &[LocalBase]) {
        let labels = labels(branches);
        assert_eq!(
            labels.iter().copied().collect::<std::collections::BTreeSet<_>>().len(),
            labels.len()
        );
        for label in labels {
            assert!(label.chars().count() <= LABEL_CHARS);
            // The shared display sanitizer must not remove anything from a
            // generated label, including spoofing controls.
            assert_eq!(inventory::display(label), label);
        }
    }

    fn long_prefix(piece: &str) -> String {
        // Multi-component branch name, each component safely under 255
        // bytes for the ASCII and two-byte Unicode cases below.
        let prefix = format!("{}/{}/{}", piece.repeat(120), piece.repeat(120), piece.repeat(14));
        assert_eq!(prefix.chars().count(), LABEL_CHARS);
        prefix
    }

    #[test]
    fn duplicate_long_base_labels_use_meaningful_tail_and_preserve_selection() {
        let prefix = long_prefix("p");
        let mut rows = vec![
            base(&format!("{prefix}/alpha")),
            base("ordinary"),
            base(&format!("{prefix}/beta")),
        ];
        assert_eq!(rows[0].label, rows[2].label);
        assert_eq!(rows[0].commit, rows[2].commit);
        let before = identities(&rows);
        let selected_id = rows[2].id.clone();
        disambiguate_labels(&mut rows).unwrap();
        assert!(rows[0].label.ends_with("/alpha"));
        assert!(rows[2].label.ends_with("/beta"));
        assert_eq!(rows[1].label, "ordinary");
        assert_safe_unique(&rows);
        assert_eq!(identities(&rows), before);

        let list = LocalBases { available: true, truncated: false, branches: rows };
        let selected = list.selected(&selected_id).unwrap();
        assert_eq!(selected.reference, before[2].1);
        assert_eq!(selected.commit, before[2].2);
    }

    #[test]
    fn duplicate_base_labels_reserve_real_tail_and_ordinal_lookalikes() {
        let prefix = long_prefix("q");
        let first = base(&format!("{prefix}/left"));
        let reserved_tail = label_with_suffix(
            &first.label,
            &format!("…{}", sanitized_tail(&first)),
        );
        let real_tail = base(&reserved_tail);
        assert_eq!(real_tail.label, reserved_tail);
        let mut rows = vec![
            first,
            base(&format!("{prefix}/right")),
            real_tail,
            base("topic\u{202e}"),
            base("topic"),
            base("topic·branch-1"),
            base("topic·branch-2"),
        ];
        assert_eq!(rows[3].label, rows[4].label);
        let before = identities(&rows);
        disambiguate_labels(&mut rows).unwrap();
        assert_eq!(rows[2].label, reserved_tail);
        assert!(rows[1].label.ends_with("/right"));
        assert_eq!(rows[3].label, "topic·branch-3");
        assert_eq!(rows[4].label, "topic·branch-4");
        assert_eq!(rows[5].label, "topic·branch-1");
        assert_eq!(rows[6].label, "topic·branch-2");
        assert_safe_unique(&rows);
        assert_eq!(identities(&rows), before);
    }

    #[test]
    fn generated_unicode_base_labels_are_scalar_bounded_and_sanitized() {
        let prefix = long_prefix("β");
        let mut rows = vec![
            base(&format!("{prefix}/尾\u{202e}甲")),
            base(&format!("{prefix}/尾\u{2067}乙")),
            base("普通分支"),
        ];
        let before = identities(&rows);
        disambiguate_labels(&mut rows).unwrap();
        assert!(rows[0].label.ends_with("尾甲"));
        assert!(rows[1].label.ends_with("尾乙"));
        assert_eq!(rows[0].label.chars().count(), LABEL_CHARS);
        assert_eq!(rows[1].label.chars().count(), LABEL_CHARS);
        assert_eq!(rows[2].label, "普通分支");
        assert_safe_unique(&rows);
        assert_eq!(identities(&rows), before);
    }

    #[test]
    fn duplicate_tails_and_bounded_catalog_use_deterministic_free_ordinals() {
        // Two different long names also share their sanitized final tail;
        // neither misleading repeated tail should be treated as distinctive.
        let prefix = long_prefix("r");
        let tail = "x".repeat(TAIL_CHARS + 5);
        let mut same_tail = vec![
            base(&format!("{prefix}/left/{tail}")),
            base(&format!("{prefix}/right/{tail}")),
        ];
        assert_eq!(sanitized_tail(&same_tail[0]), sanitized_tail(&same_tail[1]));
        disambiguate_labels(&mut same_tail).unwrap();
        assert!(same_tail[0].label.ends_with("·branch-1"));
        assert!(same_tail[1].label.ends_with("·branch-2"));
        assert_safe_unique(&same_tail);

        let catalog = || {
            let mut rows = vec![base("same\u{202e}"), base("same")];
            rows.extend((1..=LIMIT - 2).map(|ordinal| base(&format!("same·branch-{ordinal}"))));
            rows
        };
        let mut rows = catalog();
        let mut repeat = catalog();
        let before = identities(&rows);
        let ordinary_labels = labels(&rows)[2..].iter().map(|label| (*label).to_owned()).collect::<Vec<_>>();
        assert_eq!(rows.len(), LIMIT);
        disambiguate_labels(&mut rows).unwrap();
        disambiguate_labels(&mut repeat).unwrap();
        assert_eq!(rows[0].label, format!("same·branch-{}", LIMIT - 1));
        assert_eq!(rows[1].label, format!("same·branch-{LIMIT}"));
        assert!(rows[2..].iter().map(|row| row.label.as_str()).eq(ordinary_labels.iter().map(String::as_str)));
        assert_eq!(labels(&rows), labels(&repeat));
        assert_safe_unique(&rows);
        assert_eq!(identities(&rows), before);
    }
}
