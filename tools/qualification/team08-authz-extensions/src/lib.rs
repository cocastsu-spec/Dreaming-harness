//! Read-only qualification of a typed, authority-provided extension inventory.
//! Input provenance must be established outside this leaf. A display status is
//! not a grant, and this API cannot open, load, install or execute anything.

use std::collections::BTreeMap;
use std::num::{NonZeroU128, NonZeroU64};

pub const MAX_ENTRIES: usize = 256;

/// Opaque identities from a trusted caller, never path or input strings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope {
    pub project: NonZeroU128,
    pub tab: NonZeroU128,
    pub generation: NonZeroU64,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Source {
    BuiltIn,
    User,
    Project,
    Explicit,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Key {
    pub source: Source,
    /// An already canonical identity, not a filesystem path or display label.
    pub id: NonZeroU128,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Review {
    Verified,
    Denied,
    Revoked,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub key: Key,
    pub review: Review,
    pub configured: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Snapshot<'a> {
    pub scope: Scope,
    pub entries: &'a [Entry],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayState {
    /// A current, verified configuration flag, not execution permission.
    ConfiguredEnabled,
    Disabled,
    Denied,
    Revoked,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Row {
    pub key: Key,
    pub state: DisplayState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Blocked {
    Unavailable,
    StaleScope,
    TooManyEntries,
    ConflictingEvidence,
}

/// Return deterministic rows only for the current scope. Exact duplicate
/// canonical records collapse; conflicting evidence fails the whole report.
pub fn project_inventory(
    current: Scope,
    snapshot: Option<Snapshot<'_>>,
) -> Result<Vec<Row>, Blocked> {
    let snapshot = snapshot.ok_or(Blocked::Unavailable)?;
    if snapshot.scope != current {
        return Err(Blocked::StaleScope);
    }
    if snapshot.entries.len() > MAX_ENTRIES {
        return Err(Blocked::TooManyEntries);
    }

    let mut index = BTreeMap::new();
    for &entry in snapshot.entries {
        use std::collections::btree_map::Entry as Slot;
        match index.entry(entry.key) {
            Slot::Vacant(slot) => {
                slot.insert(entry);
            }
            Slot::Occupied(slot) if *slot.get() == entry => {}
            Slot::Occupied(_) => return Err(Blocked::ConflictingEvidence),
        }
    }

    Ok(index.into_values().map(|entry| Row {
        key: entry.key,
        state: match (entry.review, entry.configured) {
            (Review::Denied, _) => DisplayState::Denied,
            (Review::Revoked, _) => DisplayState::Revoked,
            (Review::Unknown, _) => DisplayState::Unknown,
            (Review::Verified, true) => DisplayState::ConfiguredEnabled,
            (Review::Verified, false) => DisplayState::Disabled,
        },
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            project: 10.try_into().unwrap(),
            tab: 20.try_into().unwrap(),
            generation: 1.try_into().unwrap(),
        }
    }

    fn entry(source: Source, id: u128, review: Review, configured: bool) -> Entry {
        Entry { key: Key { source, id: id.try_into().unwrap() }, review, configured }
    }

    fn list(entries: &[Entry]) -> Result<Vec<Row>, Blocked> {
        project_inventory(scope(), Some(Snapshot { scope: scope(), entries }))
    }

    #[test]
    fn missing_snapshot_is_not_an_empty_verified_inventory() {
        assert_eq!(project_inventory(scope(), None), Err(Blocked::Unavailable));
        assert_eq!(list(&[]), Ok(Vec::new()));
    }

    #[test]
    fn wrong_project_tab_or_generation_is_blocked_without_rows() {
        let original = scope();
        let old = [entry(Source::Project, 1, Review::Verified, true)];
        let snapshot = Some(Snapshot { scope: original, entries: &old });
        for current in [
            Scope { project: 11.try_into().unwrap(), ..original },
            Scope { tab: 21.try_into().unwrap(), ..original },
            Scope { generation: 2.try_into().unwrap(), ..original },
        ] {
            assert_eq!(project_inventory(current, snapshot), Err(Blocked::StaleScope));
        }
    }

    #[test]
    fn denied_revoked_and_unknown_cannot_appear_enabled() {
        let entries = [
            entry(Source::Project, 1, Review::Denied, true),
            entry(Source::Project, 2, Review::Revoked, true),
            entry(Source::Project, 3, Review::Unknown, true),
            entry(Source::Project, 4, Review::Verified, false),
            entry(Source::Project, 5, Review::Verified, true),
        ];
        assert_eq!(list(&entries).unwrap().into_iter().map(|r| r.state).collect::<Vec<_>>(),
            [DisplayState::Denied, DisplayState::Revoked, DisplayState::Unknown,
             DisplayState::Disabled, DisplayState::ConfiguredEnabled]);
    }

    #[test]
    fn verified_new_snapshot_reports_revoked_even_if_config_unchanged() {
        let previous = scope();
        let mut latest = [entry(Source::User, 5, Review::Verified, true)];
        assert_eq!(list(&latest).unwrap()[0].state, DisplayState::ConfiguredEnabled);
        let current = Scope { generation: 2.try_into().unwrap(), ..previous };
        latest[0].review = Review::Revoked;
        assert_eq!(project_inventory(current, Some(Snapshot { scope: current, entries: &latest }))
            .unwrap()[0].state, DisplayState::Revoked);
    }

    #[test]
    fn canonical_duplicates_deduplicate_without_merging_other_scopes() {
        let user = entry(Source::User, 3, Review::Verified, true);
        let project = entry(Source::Project, 3, Review::Unknown, true);
        let explicit = entry(Source::Explicit, 1, Review::Denied, true);
        let builtin = entry(Source::BuiltIn, 2, Review::Verified, false);
        let rows = list(&[explicit, user, user, project, builtin]).unwrap();
        assert_eq!(rows.into_iter().map(|r| r.key).collect::<Vec<_>>(),
                   [builtin.key, user.key, project.key, explicit.key]);
    }

    #[test]
    fn conflicting_duplicates_fail_in_both_orders() {
        let enabled = entry(Source::User, 3, Review::Verified, true);
        let revoked = entry(Source::User, 3, Review::Revoked, true);
        let disabled = entry(Source::User, 3, Review::Verified, false);
        for sample in [[enabled, revoked], [revoked, enabled], [enabled, disabled]] {
            assert_eq!(list(&sample), Err(Blocked::ConflictingEvidence));
        }
    }

    #[test]
    fn limit_applies_before_deduplication() {
        let duplicate = entry(Source::User, 3, Review::Verified, true);
        assert_eq!(list(&[duplicate; MAX_ENTRIES]).unwrap().len(), 1);
        assert_eq!(list(&[duplicate; MAX_ENTRIES + 1]), Err(Blocked::TooManyEntries));
    }
}
