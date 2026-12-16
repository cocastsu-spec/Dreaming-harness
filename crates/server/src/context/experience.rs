//! (45) Scoped, in-memory experience metadata. No participant identity,
//! source proof, or consent is verified here; the trusted owner adapter must
//! issue those handles. Nothing here grants a tool, changes a spec, or sends.
use std::{collections::BTreeMap, num::NonZeroU64};

pub const MAX_SOURCES: usize = 256;
pub const MAX_TTL_TICKS: u64 = 30 * 24 * 60 * 60;

pub type Id = NonZeroU64;

/// Opaque IDs minted by a trusted host. Instance must not be reused across
/// ledger lifetimes. No strings, paths, credentials, or transcript bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub owner: Id,
    pub workspace: Id,
    pub actor: Id,
    pub instance: Id,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Consent {
    pub version: u64,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    Hypothesis,
    OwnerReport(Id),
    VerifiedObservation(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// A stable, trusted origin ID, not derived from text or a retrieval hit.
    pub source: Id,
    /// Identifies the published snapshot, without interpreting its contents.
    pub published: Id,
    pub evidence: Evidence,
    /// Exclusive deadline in host monotonic ticks.
    pub expires_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub candidate: Candidate,
    pub version: u64,
    /// Explicit scoped review of this exact candidate. Review is not a grant.
    pub review: Option<Id>,
}

/// Exact revision and source snapshot shown to the reviewer.
pub struct ReviewTarget {
    source: Id,
    published: Id,
    expected: u64,
}

impl Candidate {
    pub fn review_target(self, expected: u64) -> ReviewTarget {
        ReviewTarget {
            source: self.source,
            published: self.published,
            expected,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    Scope,
    Disabled,
    StaleConsent,
    StaleHead,
    StaleSource,
    Missing,
    Retired,
    InvalidDeadline,
    ClockRewind,
    Unreviewable,
    Full,
}

enum Slot {
    Active(Head),
    Tombstone(Option<u64>),
}

pub struct Experience {
    scope: Scope,
    consent: Consent,
    clock: u64,
    slots: BTreeMap<Id, Slot>,
}

impl Experience {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            consent: Consent {
                version: 0,
                enabled: false,
            },
            clock: 0,
            slots: BTreeMap::new(),
        }
    }

    fn check_scope(&self, scope: Scope) -> Result<(), Reject> {
        if scope == self.scope {
            Ok(())
        } else {
            Err(Reject::Scope)
        }
    }

    pub fn consent(&self, scope: Scope) -> Result<Consent, Reject> {
        self.check_scope(scope)?;
        Ok(self.consent)
    }

    /// Compare-and-swap prevents a delayed enable or disable from changing
    /// newer consent. Disable retires all active entries; it never restores
    /// them on re-enable, and it preserves earlier tombstones.
    pub fn set_enabled(
        &mut self,
        scope: Scope,
        expected: u64,
        enabled: bool,
    ) -> Result<Consent, Reject> {
        self.check_scope(scope)?;
        if expected != self.consent.version {
            return Err(Reject::StaleConsent);
        }
        if enabled != self.consent.enabled {
            let version = expected.checked_add(1).ok_or(Reject::Full)?;
            // Reserve a final value for disable: rollover must never strand consent on.
            if enabled && version == u64::MAX {
                return Err(Reject::Full);
            }
            if !enabled {
                for slot in self.slots.values_mut() {
                    if let Slot::Active(head) = slot {
                        *slot = Slot::Tombstone(Some(head.version));
                    }
                }
            }
            self.consent = Consent { version, enabled };
        }
        Ok(self.consent)
    }

    fn active(&mut self, scope: Scope, consent: u64, now: u64) -> Result<(), Reject> {
        self.check_scope(scope)?;
        if consent != self.consent.version {
            return Err(Reject::StaleConsent);
        }
        if !self.consent.enabled {
            return Err(Reject::Disabled);
        }
        if now < self.clock {
            return Err(Reject::ClockRewind);
        }
        self.clock = now;
        for slot in self.slots.values_mut() {
            if let Slot::Active(head) = slot {
                if head.candidate.expires_at <= now {
                    *slot = Slot::Tombstone(Some(head.version));
                }
            }
        }
        Ok(())
    }

    fn check_deadline(candidate: Candidate, now: u64) -> Result<(), Reject> {
        if matches!(
            candidate.expires_at.checked_sub(now),
            Some(1..=MAX_TTL_TICKS)
        ) {
            Ok(())
        } else {
            Err(Reject::InvalidDeadline)
        }
    }

    pub fn observe(
        &mut self,
        scope: Scope,
        consent: u64,
        now: u64,
        candidate: Candidate,
    ) -> Result<Head, Reject> {
        self.active(scope, consent, now)?;
        match self.slots.get(&candidate.source) {
            Some(Slot::Tombstone(_)) => return Err(Reject::Retired),
            Some(Slot::Active(head)) if head.version == 1 && head.candidate == candidate => {
                return Ok(*head)
            }
            Some(Slot::Active(_)) => return Err(Reject::StaleHead),
            None => {}
        }
        if self.slots.len() >= MAX_SOURCES {
            return Err(Reject::Full);
        }
        if candidate.expires_at != 0 && candidate.expires_at <= now {
            // The observed origin arrived after its deadline. Remember it so a
            // delayed worker cannot replay it with a refreshed deadline.
            self.slots.insert(candidate.source, Slot::Tombstone(None));
            return Err(Reject::Retired);
        }
        Self::check_deadline(candidate, now)?;
        let head = Head {
            candidate,
            version: 1,
            review: None,
        };
        self.slots.insert(candidate.source, Slot::Active(head));
        Ok(head)
    }

    pub fn inspect(
        &mut self,
        scope: Scope,
        consent: u64,
        now: u64,
        source: Id,
    ) -> Result<Head, Reject> {
        self.active(scope, consent, now)?;
        match self.slots.get(&source) {
            Some(Slot::Active(head)) => Ok(*head),
            Some(Slot::Tombstone(_)) => Err(Reject::Retired),
            None => Err(Reject::Missing),
        }
    }

    /// Replace the head for the same origin only. Any amend drops approval.
    /// Retrying a committed CAS is stale and does not create a second revision.
    pub fn amend(
        &mut self,
        scope: Scope,
        consent: u64,
        now: u64,
        expected: u64,
        candidate: Candidate,
    ) -> Result<Head, Reject> {
        let previous = self.inspect(scope, consent, now, candidate.source)?;
        if expected != previous.version {
            return Err(Reject::StaleHead);
        }
        Self::check_deadline(candidate, now)?;
        let version = expected.checked_add(1).ok_or(Reject::Full)?;
        let head = Head {
            candidate,
            version,
            review: None,
        };
        self.slots.insert(candidate.source, Slot::Active(head));
        Ok(head)
    }

    /// Review must come from the trusted owner path, not from a model. Only a
    /// scoped, current and supported observation can become advisory metadata.
    pub fn approve(
        &mut self,
        scope: Scope,
        consent: u64,
        now: u64,
        target: ReviewTarget,
        review: Id,
    ) -> Result<Head, Reject> {
        let ReviewTarget {
            source,
            published,
            expected,
        } = target;
        let previous = self.inspect(scope, consent, now, source)?;
        if previous.version != expected {
            return Err(Reject::StaleHead);
        }
        if previous.candidate.published != published {
            return Err(Reject::StaleSource);
        }
        if previous.candidate.evidence == Evidence::Hypothesis {
            return Err(Reject::Unreviewable);
        }
        let version = expected.checked_add(1).ok_or(Reject::Full)?;
        let head = Head {
            version,
            review: Some(review),
            ..previous
        };
        self.slots.insert(source, Slot::Active(head));
        Ok(head)
    }

    /// This is a projection only, not execution authority or a lease. The
    /// consumer must recheck the current scope, source and head on later use.
    pub fn advisory(
        &mut self,
        scope: Scope,
        consent: u64,
        now: u64,
        source: Id,
        published: Id,
    ) -> Result<Head, Reject> {
        let head = self.inspect(scope, consent, now, source)?;
        if head.candidate.published != published {
            return Err(Reject::StaleSource);
        }
        if head.review.is_none() {
            return Err(Reject::Unreviewable);
        }
        Ok(head)
    }

    /// With no prior head, a None CAS creates a tombstone ahead of delayed
    /// ingestion. Only a repeat with the same head precondition is idempotent.
    pub fn forget(
        &mut self,
        scope: Scope,
        consent: u64,
        now: u64,
        source: Id,
        expected: Option<u64>,
    ) -> Result<(), Reject> {
        self.active(scope, consent, now)?;
        match self.slots.get(&source) {
            Some(Slot::Tombstone(version)) if *version == expected => return Ok(()),
            Some(Slot::Tombstone(_)) => return Err(Reject::Retired),
            Some(Slot::Active(head)) if Some(head.version) != expected => {
                return Err(Reject::StaleHead)
            }
            Some(Slot::Active(_)) => {}
            None if expected.is_some() => return Err(Reject::Missing),
            None if self.slots.len() >= MAX_SOURCES => return Err(Reject::Full),
            None => {}
        }
        self.slots.insert(source, Slot::Tombstone(expected));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> Id {
        Id::new(n).unwrap()
    }

    fn scope() -> Scope {
        Scope {
            owner: id(1),
            workspace: id(2),
            actor: id(3),
            instance: id(4),
        }
    }

    fn candidate(n: u64, evidence: Evidence) -> Candidate {
        Candidate {
            source: id(n),
            published: id(11),
            evidence,
            expires_at: 12,
        }
    }

    fn opened() -> (Experience, Scope, u64) {
        let s = scope();
        let mut ea = Experience::new(s);
        let c = ea.set_enabled(s, 0, true).unwrap();
        (ea, s, c.version)
    }

    #[test]
    fn consent_is_owner_scoped_default_off_and_cas_blocks_replay() {
        let s = scope();
        let mut e = Experience::new(s);
        let note = candidate(1, Evidence::OwnerReport(id(8)));
        assert_eq!(e.observe(s, 0, 3, note), Err(Reject::Disabled));
        assert_eq!(
            e.consent(s).unwrap(),
            Consent {
                version: 0,
                enabled: false
            }
        );
        let enabled = e.set_enabled(s, 0, true).unwrap();
        e.observe(s, enabled.version, 3, note).unwrap();
        let disabled = e.set_enabled(s, enabled.version, false).unwrap();
        assert_eq!(
            e.inspect(s, disabled.version, 3, note.source),
            Err(Reject::Disabled)
        );
        assert_eq!(e.set_enabled(s, 0, true), Err(Reject::StaleConsent));
        let reenabled = e.set_enabled(s, disabled.version, true).unwrap();
        assert_eq!(
            e.inspect(s, enabled.version, 3, note.source),
            Err(Reject::StaleConsent)
        );
        assert_eq!(
            e.observe(s, reenabled.version, 3, note),
            Err(Reject::Retired)
        );
        assert!(e
            .observe(s, reenabled.version, 3, candidate(2, Evidence::Hypothesis))
            .is_ok());
    }

    #[test]
    fn exact_live_observation_retries_do_not_reset_ttl_or_multiply_heads() {
        let (mut e, s, c) = opened();
        let note = candidate(1, Evidence::VerifiedObservation(id(7)));
        let head = e.observe(s, c, 3, note).unwrap();
        assert_eq!(e.observe(s, c, 8, note), Ok(head));
        assert_eq!(e.inspect(s, c, 11, note.source), Ok(head));
        assert_eq!(
            e.observe(
                s,
                c,
                11,
                Candidate {
                    expires_at: 20,
                    ..note
                }
            ),
            Err(Reject::StaleHead)
        );
        assert_eq!(e.inspect(s, c, 12, note.source), Err(Reject::Retired));
        assert_eq!(e.observe(s, c, 11, note), Err(Reject::ClockRewind));
        assert_eq!(
            e.observe(
                s,
                c,
                13,
                Candidate {
                    expires_at: 20,
                    ..note
                }
            ),
            Err(Reject::Retired)
        );
    }

    #[test]
    fn hypothesis_cannot_be_reviewed_while_amend_is_versioned_and_resets_review() {
        let (mut e, s, c) = opened();
        let guess = candidate(1, Evidence::Hypothesis);
        e.observe(s, c, 1, guess).unwrap();
        assert_eq!(
            e.approve(s, c, 1, guess.review_target(1), id(6)),
            Err(Reject::Unreviewable)
        );
        let verified = Candidate {
            evidence: Evidence::VerifiedObservation(id(8)),
            ..guess
        };
        let amended = e.amend(s, c, 2, 1, verified).unwrap();
        assert_eq!(amended.version, 2);
        assert_eq!(e.amend(s, c, 2, 1, verified), Err(Reject::StaleHead));
        assert_eq!(
            e.approve(
                s,
                c,
                2,
                Candidate {
                    published: id(12),
                    ..verified
                }
                .review_target(2),
                id(6)
            ),
            Err(Reject::StaleSource)
        );
        let approved = e
            .approve(s, c, 2, verified.review_target(2), id(6))
            .unwrap();
        assert_eq!(approved.review, Some(id(6)));
        assert_eq!(
            e.advisory(s, c, 3, guess.source, guess.published),
            Ok(approved)
        );
        assert_eq!(
            e.approve(s, c, 3, verified.review_target(2), id(6)),
            Err(Reject::StaleHead)
        );
        let changed = Candidate {
            published: id(12),
            evidence: Evidence::OwnerReport(id(9)),
            ..verified
        };
        let new = e.amend(s, c, 3, approved.version, changed).unwrap();
        assert_eq!(new.review, None);
        assert_eq!(
            e.advisory(s, c, 4, guess.source, guess.published),
            Err(Reject::StaleSource)
        );
        assert_eq!(
            e.advisory(s, c, 4, guess.source, changed.published),
            Err(Reject::Unreviewable)
        );
    }

    #[test]
    fn forget_wins_before_and_after_ingestion_including_approved_output() {
        let (mut e, s, c) = opened();
        let a = candidate(1, Evidence::OwnerReport(id(9)));
        let b = candidate(2, Evidence::VerifiedObservation(id(8)));
        e.forget(s, c, 1, a.source, None).unwrap();
        assert_eq!(e.observe(s, c, 1, a), Err(Reject::Retired));
        e.observe(s, c, 2, b).unwrap();
        e.approve(s, c, 3, b.review_target(1), id(5)).unwrap();
        assert_eq!(e.forget(s, c, 3, b.source, Some(1)), Err(Reject::StaleHead));
        e.forget(s, c, 3, b.source, Some(2)).unwrap();
        e.forget(s, c, 4, b.source, Some(2)).unwrap();
        assert_eq!(
            e.advisory(s, c, 4, b.source, b.published),
            Err(Reject::Retired)
        );
        assert_eq!(
            e.observe(
                s,
                c,
                4,
                Candidate {
                    published: id(12),
                    ..b
                }
            ),
            Err(Reject::Retired)
        );
    }

    #[test]
    fn scope_separates_duplicate_ids_and_wrong_scope_cannot_advance_time() {
        let (mut a, s, c) = opened();
        let item = candidate(1, Evidence::OwnerReport(id(7)));
        a.observe(s, c, 2, item).unwrap();
        for other in [
            Scope { owner: id(9), ..s },
            Scope {
                workspace: id(9),
                ..s
            },
            Scope { actor: id(9), ..s },
            Scope {
                instance: id(9),
                ..s
            },
        ] {
            let mut b = Experience::new(other);
            let d = b.set_enabled(other, 0, true).unwrap().version;
            b.observe(other, d, 2, item).unwrap();
            assert_eq!(a.inspect(other, c, 100, item.source), Err(Reject::Scope));
            assert_eq!(
                a.forget(other, c, 100, item.source, Some(1)),
                Err(Reject::Scope)
            );
            assert_eq!(b.inspect(s, d, 100, item.source), Err(Reject::Scope));
            assert_eq!(b.inspect(other, d, 3, item.source).unwrap().candidate, item);
        }
        assert_eq!(a.inspect(s, c, 3, item.source).unwrap().candidate, item);
    }

    #[test]
    fn late_first_observation_is_tombstoned_and_cannot_be_renewed() {
        let (mut e, s, c) = opened();
        let note = candidate(1, Evidence::OwnerReport(id(8)));
        assert_eq!(e.observe(s, c, 12, note), Err(Reject::Retired));
        assert_eq!(e.inspect(s, c, 12, note.source), Err(Reject::Retired));
        assert_eq!(
            e.observe(
                s,
                c,
                12,
                Candidate {
                    expires_at: 20,
                    ..note
                }
            ),
            Err(Reject::Retired)
        );
    }

    #[test]
    fn consent_version_exhaustion_never_strands_consent_on() {
        let (mut e, s, _) = opened();
        e.consent.version = u64::MAX - 2;
        let disabled = e.set_enabled(s, u64::MAX - 2, false).unwrap();
        assert_eq!(e.set_enabled(s, disabled.version, true), Err(Reject::Full));
        assert!(!e.consent(s).unwrap().enabled);
    }

    #[test]
    fn deadline_ceiling_and_capacity_refuse_without_reusing_tombstones() {
        let (mut e, s, c) = opened();
        let note = candidate(1, Evidence::Hypothesis);
        for expires_at in [0, MAX_TTL_TICKS + 2] {
            assert_eq!(
                e.observe(s, c, 1, Candidate { expires_at, ..note }),
                Err(Reject::InvalidDeadline)
            );
        }
        e.observe(s, c, 1, note).unwrap();
        for n in 2..=MAX_SOURCES as u64 {
            e.forget(s, c, 1, id(n), None).unwrap();
        }
        let extra = candidate(MAX_SOURCES as u64 + 1, Evidence::Hypothesis);
        assert_eq!(e.observe(s, c, 1, extra), Err(Reject::Full));
        assert_eq!(e.forget(s, c, 1, extra.source, None), Err(Reject::Full));
        e.forget(s, c, 1, note.source, Some(1)).unwrap();
        assert_eq!(e.observe(s, c, 1, note), Err(Reject::Retired));
    }
}
