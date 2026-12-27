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
    NewlyListed(String, Observation),
    NoLongerListed(String, Observation),
    Updated {
        id: String,
        before: Observation,
        after: Observation,
    },
}

impl Change {
    pub fn id(&self) -> &str {
        match self {
            Self::NewlyListed(id, _) | Self::NoLongerListed(id, _) | Self::Updated { id, .. } => id,
        }
    }

    fn order(&self) -> (u8, bool, &str, &str) {
        let (category, item) = match self {
            Self::Updated { after, .. } => (0, after),
            Self::NewlyListed(_, row) => (1, row),
            Self::NoLongerListed(_, row) => (2, row),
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
                        id: id.clone(),
                        before,
                        after: after.clone(),
                    });
                }
                None => {
                    diff.newly_listed += 1;
                    diff.items.push(Change::NewlyListed(id.clone(), after.clone()));
                }
                _ => {}
            }
        }
        for (id, before) in old {
            diff.no_longer_listed += 1;
            diff.items.push(Change::NoLongerListed(id, before));
        }
        diff.items.sort_by(|a, b| a.order().cmp(&b.order()));
        Some(diff)
    }
}

// Presentation-only numbers scoped to one open dialog and its latest
// accepted snapshot. Keep the full opaque key internal; numbers never
// identify paths, authorize operations, or claim filesystem identity.
pub(super) type Labels = BTreeMap<String, u64>;

pub(super) struct Aliases {
    primary: Option<String>,
    current: Labels,
    // None disables the entire marker layer after exhaustion, until reset.
    last: Option<u64>,
}

impl Default for Aliases {
    fn default() -> Self {
        Self {
            primary: None,
            current: Labels::new(),
            last: Some(0),
        }
    }
}

impl Aliases {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn current(&self) -> &Labels {
        &self.current
    }

    /// Accept only a validated full list, independent of visual filters.
    /// Return the current/previous union for this comparison render alone.
    pub fn accept(&mut self, snapshot: Option<&Snapshot>) -> Labels {
        let Some(snapshot) = snapshot else {
            self.reset();
            return Labels::new();
        };
        if self.primary.as_ref() != Some(&snapshot.primary) {
            self.reset();
            self.primary = Some(snapshot.primary.clone());
        }
        let Some(mut last) = self.last else {
            return Labels::new();
        };
        let mut comparison = self.current.clone();
        // Primary is first on a new baseline; assignments are otherwise
        // deterministic and independent of grouping, filtering or changes.
        for id in std::iter::once(&snapshot.primary)
            .chain(snapshot.rows.keys().filter(|id| *id != &snapshot.primary))
        {
            if !comparison.contains_key(id) {
                let Some(next) = last.checked_add(1) else {
                    self.last = None;
                    self.current.clear();
                    return Labels::new();
                };
                last = next;
                comparison.insert(id.clone(), last);
            }
        }
        // Each validated list has at most MAX_ROWS, sharing its primary.
        // Retired labels survive only in the immediately rendered comparison.
        debug_assert!(comparison.len() <= 2 * MAX_ROWS - 1);
        self.current = comparison
            .iter()
            .filter(|(id, _)| snapshot.rows.contains_key(*id))
            .map(|(id, label)| (id.clone(), *label))
            .collect();
        self.last = Some(last);
        comparison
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
        assert!(matches!(diff.items[0], Change::NewlyListed(_, _)));
        assert!(matches!(diff.items[1], Change::NoLongerListed(_, _)));
        assert_eq!(diff.items[0].id(), key(3));
        assert_eq!(diff.items[1].id(), key(2));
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
                id,
                before: old,
                after: new,
            } => {
                assert_eq!(id, &key(1));
                assert_eq!((old, new), (&before, &after));
            }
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

    #[test]
    fn labels_survive_the_same_registration_and_retire_only_after_comparison() {
        let base = row(true, Some("main"), 'a');
        let same = row(false, None, 'a');
        // Every key shares its leading digits and all linked observations
        // have the same HEAD/status/branch. A shortened key cannot distinguish.
        let first = Snapshot::new([
            (key(0), base.clone()),
            (key(1), same.clone()),
            (key(2), same.clone()),
        ])
        .unwrap();
        let second = Snapshot::new([
            (key(0), base.clone()),
            (key(1), same.clone()),
            (key(3), same.clone()),
        ])
        .unwrap();
        let third = Snapshot::new([
            (key(0), base),
            (key(1), same.clone()),
            (key(2), same),
        ])
        .unwrap();
        let mut aliases = Aliases::default();
        let initial = aliases.accept(Some(&first));
        assert_eq!(
            initial,
            Labels::from([(key(0), 1), (key(1), 2), (key(2), 3)])
        );
        let union = aliases.accept(Some(&second));
        let changes = first.compare(&second).unwrap();
        assert_eq!(
            (changes.updated, changes.newly_listed, changes.no_longer_listed),
            (0, 1, 1)
        );
        assert_eq!(union[changes.items[0].id()], 4);
        assert_eq!(union[changes.items[1].id()], 3);
        assert_eq!(aliases.current()[&key(1)], 2);
        assert!(!aliases.current().contains_key(&key(2)));
        let union = aliases.accept(Some(&third));
        assert_eq!(union[&key(2)], 5);
        assert_eq!(union[&key(3)], 4);
        assert_eq!(aliases.current()[&key(1)], 2);
        assert!(!aliases.current().contains_key(&key(3)));
        aliases.accept(Some(&third));
        assert_eq!(aliases.current()[&key(2)], 5);
        assert_eq!(aliases.current().len(), 3);
    }

    #[test]
    fn labels_are_bounded_resettable_and_all_or_nothing_on_exhaustion() {
        let primary = row(true, Some("main"), 'a');
        let linked = row(false, None, 'a');
        let snapshot = |start| {
            Snapshot::new(std::iter::once((key(0), primary.clone())).chain(
                (start..start + MAX_ROWS - 1).map(|i| (key(i), linked.clone())),
            ))
            .unwrap()
        };
        let first = snapshot(1);
        let second = snapshot(MAX_ROWS);
        let mut aliases = Aliases::default();
        assert_eq!(aliases.accept(Some(&first)).len(), MAX_ROWS);
        assert_eq!(aliases.accept(Some(&second)).len(), 2 * MAX_ROWS - 1);
        assert_eq!(aliases.current().len(), MAX_ROWS);
        aliases.last = Some(u64::MAX - 1);
        assert!(aliases.accept(Some(&first)).is_empty());
        assert!(aliases.current().is_empty());
        assert!(aliases.accept(Some(&second)).is_empty());
        aliases.accept(None);
        assert_eq!(aliases.accept(Some(&first))[&key(0)], 1);
        let foreign = Snapshot::new([(key(999), primary)]).unwrap();
        let new_baseline = aliases.accept(Some(&foreign));
        assert_eq!(new_baseline, Labels::from([(key(999), 1)]));
        aliases.reset();
        assert!(aliases.current().is_empty());
    }
}
