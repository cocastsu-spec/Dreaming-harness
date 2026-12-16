//! Metadata only, for one admitted path and one grant. Keep this ledger outside
//! the replaceable search index. Its tombstones last for the ledger's lifetime;
//! this is not durable deletion, nor does it erase any provider's history.
use super::scope::Scope;
use std::collections::{BTreeMap, BTreeSet};

const MAX_SOURCES: usize = 1024;

/// Supplied by the trusted producer, not parsed from retrieved text. An owner
/// statement establishes what was said, not the truth of a third-party claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Evidence {
    OwnerStatement,
    VerifiedObservation,
    Inference,
}

/// One immutable assertion per source atom, not per file. Both opaque IDs
/// must be stable across reindexing; neither is an index offset or rank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) id: u64,
    pub(super) source: u64,
    pub(super) revision: u64,
    pub(super) evidence: Evidence,
    pub(super) observed_at: u64,
    pub(super) expires_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reject {
    Scope,
    Invalid,
    ClockRewind,
    Conflict,
    Retired,
    Full,
}

pub(super) struct Ledger {
    grant: Scope,
    path: String,
    clock: u64,
    // None is a permanent source tombstone. Remember the assertion ID too,
    // so a stale worker cannot reintroduce it under a different source.
    sources: BTreeMap<u64, Option<Entry>>,
    seen_ids: BTreeSet<u64>,
}

impl Ledger {
    pub(super) fn new(grant: Scope, path: &str) -> Result<Self, Reject> {
        if !grant.allows(grant.workspace(), grant.grant_epoch(), path) {
            return Err(Reject::Scope);
        }
        Ok(Self {
            grant,
            path: path.to_owned(),
            clock: 0,
            sources: BTreeMap::new(),
            seen_ids: BTreeSet::new(),
        })
    }

    fn check(&self, live: &Scope) -> Result<(), Reject> {
        if !self.grant.same_grant(live)
            || !live.allows(live.workspace(), live.grant_epoch(), &self.path)
        {
            return Err(Reject::Scope);
        }
        Ok(())
    }

    /// Logical ticks, with an exclusive deadline. Reads never renew a lease.
    pub(super) fn compact(&mut self, live: &Scope, now: u64) -> Result<(), Reject> {
        self.check(live)?;
        if now < self.clock {
            return Err(Reject::ClockRewind);
        }
        self.clock = now;
        for slot in self.sources.values_mut() {
            if slot.is_some_and(|entry| entry.expires_at <= now) {
                *slot = None;
            }
        }
        Ok(())
    }

    pub(super) fn admit(&mut self, live: &Scope, entry: Entry, now: u64) -> Result<(), Reject> {
        self.compact(live, now)?;
        if entry.id == 0
            || entry.source == 0
            || entry.revision == 0
            || entry.observed_at > now
            || entry.observed_at >= entry.expires_at
        {
            return Err(Reject::Invalid);
        }
        match self.sources.get(&entry.source) {
            Some(None) => return Err(Reject::Retired),
            Some(Some(old)) if *old == entry => return Ok(()),
            Some(Some(_)) => return Err(Reject::Conflict),
            None => {}
        }
        // Never evict a revocation to make space for a fresh candidate.
        if self.sources.len() == MAX_SOURCES {
            return Err(Reject::Full);
        }
        if !self.seen_ids.insert(entry.id) {
            return Err(Reject::Conflict);
        }
        if entry.expires_at <= now {
            self.sources.insert(entry.source, None);
            return Err(Reject::Retired);
        }
        self.sources.insert(entry.source, Some(entry));
        Ok(())
    }

    /// A revocation can win before an in-flight extraction is first admitted.
    pub(super) fn revoke(&mut self, live: &Scope, source: u64) -> Result<(), Reject> {
        self.check(live)?;
        if source == 0 {
            return Err(Reject::Invalid);
        }
        if self.sources.len() == MAX_SOURCES && !self.sources.contains_key(&source) {
            return Err(Reject::Full);
        }
        self.sources.insert(source, None);
        Ok(())
    }

    pub(super) fn facts(
        &mut self,
        live: &Scope,
        now: u64,
    ) -> Result<impl Iterator<Item = &Entry>, Reject> {
        self.compact(live, now)?;
        Ok(self.sources.values().flatten().filter(|entry| {
            matches!(
                entry.evidence,
                Evidence::OwnerStatement | Evidence::VerifiedObservation
            )
        }))
    }

    pub(super) fn guesses(
        &mut self,
        live: &Scope,
        now: u64,
    ) -> Result<impl Iterator<Item = &Entry>, Reject> {
        self.compact(live, now)?;
        Ok(self
            .sources
            .values()
            .flatten()
            .filter(|entry| entry.evidence == Evidence::Inference))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "src/lib.rs";

    fn fixture() -> (Scope, Ledger) {
        let grant = Scope::new("project-a", 1, &[PATH]).unwrap();
        let ledger = Ledger::new(grant.clone(), PATH).unwrap();
        (grant, ledger)
    }

    fn entry(id: u64, evidence: Evidence) -> Entry {
        Entry {
            id,
            source: id + 100,
            revision: 17,
            evidence,
            observed_at: 2,
            expires_at: 10,
        }
    }

    #[test]
    fn compaction_preserves_provenance_and_never_promotes_inferences() {
        let (g, mut ledger) = fixture();
        let owner = entry(1, Evidence::OwnerStatement);
        let observed = entry(2, Evidence::VerifiedObservation);
        let guess = entry(3, Evidence::Inference);
        for candidate in [guess, owner, observed, guess] {
            ledger.admit(&g, candidate, 3).unwrap();
        }
        let promotion = Entry {
            evidence: Evidence::OwnerStatement,
            ..guess
        };
        assert_eq!(ledger.admit(&g, promotion, 4), Err(Reject::Conflict));
        ledger.compact(&g, 5).unwrap();
        assert!(ledger.facts(&g, 5).unwrap().copied().eq([owner, observed]));
        assert!(ledger.guesses(&g, 5).unwrap().copied().eq([guess]));
    }

    #[test]
    fn exclusive_expiry_survives_clock_rewind_and_reindex() {
        let (g, mut ledger) = fixture();
        let old = entry(1, Evidence::VerifiedObservation);
        ledger.admit(&g, old, 2).unwrap();
        assert_eq!(ledger.facts(&g, 9).unwrap().count(), 1);
        assert_eq!(ledger.facts(&g, 10).unwrap().count(), 0);
        assert!(matches!(ledger.facts(&g, 9), Err(Reject::ClockRewind)));
        let renewed = Entry {
            expires_at: 99,
            ..old
        };
        assert_eq!(ledger.admit(&g, renewed, 11), Err(Reject::Retired));
        let late = entry(2, Evidence::Inference);
        assert_eq!(ledger.admit(&g, late, 11), Err(Reject::Retired));
        assert_eq!(ledger.guesses(&g, 11).unwrap().count(), 0);
    }

    #[test]
    fn revocation_wins_before_or_after_extraction_even_if_one_id_changes() {
        let (g, mut ledger) = fixture();
        let old = entry(1, Evidence::OwnerStatement);
        let keep = entry(2, Evidence::VerifiedObservation);
        let delayed = entry(3, Evidence::Inference);
        ledger.admit(&g, old, 2).unwrap();
        ledger.admit(&g, keep, 2).unwrap();
        for source in [old.source, delayed.source, old.source] {
            ledger.revoke(&g, source).unwrap();
        }
        ledger.compact(&g, 3).unwrap();
        for replay in [
            old,
            delayed,
            Entry {
                id: 40,
                revision: 18,
                ..old
            },
        ] {
            assert_eq!(ledger.admit(&g, replay, 4), Err(Reject::Retired));
        }
        let relabeled = Entry { source: 88, ..old };
        assert_eq!(ledger.admit(&g, relabeled, 4), Err(Reject::Conflict));
        assert!(ledger.facts(&g, 4).unwrap().copied().eq([keep]));
        assert_eq!(ledger.guesses(&g, 4).unwrap().count(), 0);
    }

    #[test]
    fn wrong_scope_cannot_read_revoke_or_advance_time() {
        let (g, mut ledger) = fixture();
        assert!(matches!(
            Ledger::new(g.clone(), "private.rs"),
            Err(Reject::Scope)
        ));
        let fact = entry(1, Evidence::VerifiedObservation);
        ledger.admit(&g, fact, 2).unwrap();
        for other in [
            Scope::new("project-b", 1, &[PATH]).unwrap(),
            Scope::new("project-a", 2, &[PATH]).unwrap(),
            Scope::new("project-a", 1, &[]).unwrap(),
        ] {
            assert!(matches!(ledger.facts(&other, 90), Err(Reject::Scope)));
            assert!(matches!(ledger.guesses(&other, 90), Err(Reject::Scope)));
            assert_eq!(ledger.revoke(&other, fact.source), Err(Reject::Scope));
            assert_eq!(ledger.admit(&other, fact, 90), Err(Reject::Scope));
        }
        assert!(ledger.facts(&g, 3).unwrap().copied().eq([fact]));
    }

    #[test]
    fn malformed_provenance_and_invalid_time_ranges_do_not_consume_ids() {
        let (g, mut ledger) = fixture();
        let valid = entry(1, Evidence::OwnerStatement);
        for bad in [
            Entry { source: 0, ..valid },
            Entry { id: 0, ..valid },
            Entry {
                revision: 0,
                ..valid
            },
            Entry {
                observed_at: 5,
                ..valid
            },
            Entry {
                expires_at: 2,
                ..valid
            },
        ] {
            assert_eq!(ledger.admit(&g, bad, 4), Err(Reject::Invalid));
        }
        ledger.admit(&g, valid, 4).unwrap();
    }

    #[test]
    fn a_full_ledger_never_evicts_tombstones_or_blocks_known_revocations() {
        let (g, mut ledger) = fixture();
        let fact = entry(1, Evidence::VerifiedObservation);
        ledger.admit(&g, fact, 2).unwrap();
        for source in 1..=MAX_SOURCES as u64 {
            if source == fact.source {
                continue;
            }
            ledger.revoke(&g, source).unwrap();
        }
        let other = entry(MAX_SOURCES as u64, Evidence::Inference);
        assert_eq!(ledger.admit(&g, other, 3), Err(Reject::Full));
        assert_eq!(ledger.revoke(&g, other.source), Err(Reject::Full));
        assert_eq!(ledger.facts(&g, 3).unwrap().count(), 1);
        ledger.revoke(&g, fact.source).unwrap();
        assert_eq!(ledger.admit(&g, fact, 3), Err(Reject::Retired));
        assert_eq!(ledger.facts(&g, 3).unwrap().count(), 0);
    }
}
