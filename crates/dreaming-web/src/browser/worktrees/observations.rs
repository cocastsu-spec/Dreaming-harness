//! Difference between two bounded, accepted inventories. A registration
//! key is not a filesystem identity, and a missing row is not a deletion.
use std::collections::BTreeMap;

const MAX_ROWS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Observation {
    pub primary: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub locked: bool,
    pub stale: bool,
}

pub(super) struct Snapshot {
    primary: String,
    rows: BTreeMap<String, Observation>,
}

pub(super) enum Change {
    NewlyListed(Observation),
    NoLongerListed(Observation),
    Updated {
        before: Observation,
        after: Observation,
    },
}

impl Change {
    fn order(&self) -> (u8, bool, &str, &str) {
        let (category, item) = match self {
            Self::Updated { after, .. } => (0, after),
            Self::NewlyListed(row) => (1, row),
            Self::NoLongerListed(row) => (2, row),
        };
        (
            category,
            !item.primary,
            item.branch.as_deref().unwrap_or_default(),
            item.head.as_deref().unwrap_or_default(),
        )
    }
}

#[derive(Default)]
pub(super) struct Difference {
    pub updated: usize,
    pub newly_listed: usize,
    pub no_longer_listed: usize,
    pub items: Vec<Change>,
}

fn hex(input: &str) -> bool {
    input
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Snapshot {
    pub fn new(items: impl IntoIterator<Item = (String, Observation)>) -> Option<Self> {
        let mut rows = BTreeMap::new();
        let mut primary = None;
        for (id, row) in items {
            if rows.len() == MAX_ROWS
                || !id
                    .strip_prefix("wt-")
                    .is_some_and(|key| key.len() == 64 && hex(key))
                || row.branch.as_ref().is_some_and(|s| s.chars().count() > 256)
                || row
                    .head
                    .as_ref()
                    .is_some_and(|oid| !matches!(oid.len(), 40 | 64) || !hex(oid))
                || (row.primary && primary.replace(id.clone()).is_some())
                || rows.insert(id, row).is_some()
            {
                return None;
            }
        }
        Some(Self {
            primary: primary?,
            rows,
        })
    }

    pub fn compare(self, newer: &Self) -> Option<Difference> {
        // A different primary registration may mean the repository binding
        // changed; do not label every row as newly listed or missing.
        if self.primary != newer.primary {
            return None;
        }
        let mut diff = Difference::default();
        let mut old = self.rows;
        for (id, after) in &newer.rows {
            match old.remove(id) {
                Some(before) if &before != after => {
                    diff.updated += 1;
                    diff.items.push(Change::Updated {
                        before,
                        after: after.clone(),
                    });
                }
                None => {
                    diff.newly_listed += 1;
                    diff.items.push(Change::NewlyListed(after.clone()));
                }
                _ => {}
            }
        }
        for (_, before) in old {
            diff.no_longer_listed += 1;
            diff.items.push(Change::NoLongerListed(before));
        }
        diff.items.sort_by(|a, b| a.order().cmp(&b.order()));
        Some(diff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(value: usize) -> String {
        format!("wt-{value:064x}")
    }

    fn row(primary: bool, branch: Option<&str>, rev: char) -> Observation {
        Observation {
            primary,
            branch: branch.map(str::to_owned),
            head: Some(rev.to_string().repeat(40)),
            locked: false,
            stale: false,
        }
    }

    #[test]
    fn an_equal_commit_does_not_merge_two_registrations() {
        let base = row(true, Some("main"), 'a');
        let detached = row(false, None, 'a');
        let before = Snapshot::new([
            (key(0), base.clone()),
            (key(1), detached.clone()),
            (key(2), detached.clone()),
        ])
        .unwrap();
        let after = Snapshot::new([
            (key(0), base),
            (key(1), detached.clone()),
            (key(3), detached),
        ])
        .unwrap();
        let diff = before.compare(&after).unwrap();
        assert_eq!(
            (diff.updated, diff.newly_listed, diff.no_longer_listed),
            (0, 1, 1)
        );
        assert!(matches!(diff.items[0], Change::NewlyListed(_)));
        assert!(matches!(diff.items[1], Change::NoLongerListed(_)));
    }

    #[test]
    fn renders_old_new_observations_without_guessing_from_a_label() {
        let base = row(true, Some("main"), 'a');
        let before = row(false, Some("topic"), 'b');
        let mut after = row(false, Some("topic/new"), 'c');
        after.locked = true;
        after.stale = true;
        let first = Snapshot::new([(key(0), base.clone()), (key(1), before.clone())]).unwrap();
        let second = Snapshot::new([(key(0), base), (key(1), after.clone())]).unwrap();
        let diff = first.compare(&second).unwrap();
        assert_eq!(
            (diff.updated, diff.newly_listed, diff.no_longer_listed),
            (1, 0, 0)
        );
        match &diff.items[0] {
            Change::Updated {
                before: old,
                after: new,
            } => assert_eq!((old, new), (&before, &after)),
            _ => panic!("Expected an updated registration"),
        }
    }

    #[test]
    fn no_op_ordering_and_invalid_scope_are_distinct_outcomes() {
        let base = row(true, Some("main"), 'a');
        let linked = row(false, Some("topic"), 'b');
        let before = Snapshot::new([(key(0), base.clone()), (key(1), linked.clone())]).unwrap();
        let same = Snapshot::new([(key(1), linked.clone()), (key(0), base.clone())]).unwrap();
        assert!(before.compare(&same).unwrap().items.is_empty());
        let before = Snapshot::new([(key(0), base.clone())]).unwrap();
        let foreign = Snapshot::new([(key(2), base.clone())]).unwrap();
        assert!(before.compare(&foreign).is_none());
        assert!(Snapshot::new([(key(0), base.clone()), (key(0), linked.clone())]).is_none());
        assert!(Snapshot::new([(key(0), base.clone()), (key(1), base.clone())]).is_none());
        assert!(Snapshot::new([(key(1), linked.clone())]).is_none());
        assert!(Snapshot::new([(String::new(), base.clone())]).is_none());
        assert!(Snapshot::new(
            std::iter::once((key(0), base)).chain((1..=MAX_ROWS).map(|n| (key(n), linked.clone())))
        )
        .is_none());
    }
}
