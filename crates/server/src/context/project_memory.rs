//! A bounded, offline project-memory ledger. Inputs simulate trusted host
//! membership, source consent and a logical clock. No authentication, grant
//! issuance, I/O, persistence, provider handoff or cross-namespace lookup.
use std::collections::BTreeMap;

const MAX_SLOTS: usize = 128;
const MAX_SOURCES: usize = 128;
const MAX_BODY_BYTES: usize = 4_096;
const MAX_PROJECTION_BYTES: usize = 8_192;
const MAX_TTL: u64 = 10_000;

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Namespace {
    pub(crate) tenant: String,
    pub(crate) project: String,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Role {
    Reader,
    Contributor,
    Steward,
}

/// Fixture stand-in, not credentials. The consumer must supply this from its
/// own verified, current policy; constructors cannot establish membership.
#[derive(Clone)]
pub(crate) struct Member {
    pub(crate) namespace: Namespace,
    pub(crate) actor: String,
    pub(crate) epoch: u64,
    pub(crate) role: Role,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Audience {
    Stewards,
    Members,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum SourceKind {
    ProjectOwnerStatement,
    VerifiedProjectObservation,
    PrivateHistory,
    CommonKnowledge,
    Inference,
}

/// An immutable source atom in the project namespace, with a trusted
/// classification, visibility bound and exclusive consent deadline.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Source {
    pub(crate) namespace: Namespace,
    pub(crate) atom: String,
    pub(crate) revision: u64,
    pub(crate) kind: SourceKind,
    pub(crate) max_audience: Audience,
    pub(crate) consent_until: u64,
}

/// A proposal, not a fact, grant, requirement, or instruction to another actor.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Draft {
    pub(crate) id: String,
    pub(crate) body: String,
    pub(crate) source: Source,
    pub(crate) audience: Audience,
    pub(crate) expires_at: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    Denied,
    Invalid,
    ClockRewind,
    NotPending,
    Conflict,
    Retired,
    Full,
}

pub(crate) struct Projected<'a> {
    pub(crate) id: &'a str,
    pub(crate) body: &'a str,
    pub(crate) source_atom: &'a str,
    pub(crate) source_revision: u64,
    pub(crate) source_kind: SourceKind,
    pub(crate) expires_at: u64,
}

enum Slot {
    Pending(Draft),
    Active(Draft),
    Retired,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SourceState {
    Admitted,
    Withdrawn,
}

pub(crate) struct ProjectMemory {
    namespace: Namespace,
    epoch: u64,
    clock: u64,
    slots: BTreeMap<String, Slot>,
    sources: BTreeMap<String, SourceState>,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

fn valid_epoch(epoch: u64) -> bool {
    !matches!(epoch, 0 | u64::MAX)
}

impl ProjectMemory {
    /// Creating a project ledger is itself an explicit steward-only operation
    /// in the fixture. Nothing in the server constructs one automatically.
    pub(crate) fn new(steward: &Member) -> Result<Self, Refusal> {
        if steward.role != Role::Steward
            || !valid_epoch(steward.epoch)
            || !identifier(&steward.namespace.tenant)
            || !identifier(&steward.namespace.project)
            || !identifier(&steward.actor)
        {
            return Err(Refusal::Denied);
        }
        Ok(Self {
            namespace: steward.namespace.clone(),
            epoch: steward.epoch,
            clock: 0,
            slots: BTreeMap::new(),
            sources: BTreeMap::new(),
        })
    }

    fn check(&self, member: &Member) -> Result<(), Refusal> {
        if member.namespace != self.namespace
            || member.epoch != self.epoch
            || !identifier(&member.actor)
        {
            return Err(Refusal::Denied);
        }
        Ok(())
    }

    fn steward(&self, member: &Member) -> Result<(), Refusal> {
        self.check(member)?;
        if member.role != Role::Steward {
            return Err(Refusal::Denied);
        }
        Ok(())
    }

    fn tick(&mut self, now: u64) -> Result<(), Refusal> {
        if now < self.clock {
            return Err(Refusal::ClockRewind);
        }
        self.clock = now;
        for slot in self.slots.values_mut() {
            if matches!(slot, Slot::Pending(d) | Slot::Active(d) if d.expires_at <= now) {
                *slot = Slot::Retired;
            }
        }
        Ok(())
    }

    /// Proposal and published projection are different. Readers cannot
    /// propose, and neither this operation nor compaction approves anything.
    pub(crate) fn propose(
        &mut self,
        member: &Member,
        draft: &Draft,
        now: u64,
    ) -> Result<(), Refusal> {
        self.check(member)?;
        if member.role == Role::Reader
            || draft.source.namespace != self.namespace
            || !matches!(
                draft.source.kind,
                SourceKind::ProjectOwnerStatement | SourceKind::VerifiedProjectObservation
            )
            || (draft.source.max_audience == Audience::Stewards
                && draft.audience == Audience::Members)
            || (draft.audience == Audience::Stewards && member.role != Role::Steward)
        {
            return Err(Refusal::Denied);
        }
        self.tick(now)?;
        if !identifier(&draft.id)
            || !identifier(&draft.source.atom)
            || draft.source.revision == 0
            || draft.body.len() > MAX_BODY_BYTES
            || draft.body.trim().is_empty()
            || draft.body.contains('\0')
            || draft.expires_at <= now
            || draft.expires_at - now > MAX_TTL
            || draft.expires_at > draft.source.consent_until
        {
            return Err(Refusal::Invalid);
        }
        match self.slots.get(&draft.id) {
            Some(Slot::Retired) => return Err(Refusal::Retired),
            Some(_) => return Err(Refusal::Conflict),
            None => {}
        }
        match self.sources.get(&draft.source.atom) {
            Some(SourceState::Withdrawn) => return Err(Refusal::Retired),
            None if self.sources.len() >= MAX_SOURCES => return Err(Refusal::Full),
            _ => {}
        }
        if self.slots.len() >= MAX_SLOTS {
            return Err(Refusal::Full);
        }
        self.sources
            .entry(draft.source.atom.clone())
            .or_insert(SourceState::Admitted);
        self.slots
            .insert(draft.id.clone(), Slot::Pending(draft.clone()));
        Ok(())
    }

    /// The authorized reviewer supplies the exact decision input. Compare
    /// content, source, audience and deadline under one mutable borrow of the
    /// current ledger. A second approval cannot publish it again.
    pub(crate) fn approve(
        &mut self,
        steward: &Member,
        reviewed: &Draft,
        now: u64,
    ) -> Result<(), Refusal> {
        self.steward(steward)?;
        self.tick(now)?;
        let slot = self
            .slots
            .get_mut(&reviewed.id)
            .ok_or(Refusal::NotPending)?;
        match slot {
            Slot::Pending(saved) if saved == reviewed => {
                if self.sources.get(&saved.source.atom) != Some(&SourceState::Admitted) {
                    return Err(Refusal::Retired);
                }
                *slot = Slot::Active(reviewed.clone());
                Ok(())
            }
            Slot::Pending(_) => Err(Refusal::Conflict),
            Slot::Active(_) => Err(Refusal::NotPending),
            Slot::Retired => Err(Refusal::Retired),
        }
    }

    /// Only returns active facts that fit. Charge UTF-8 ID + body + source
    /// atom bytes without framing or numeric metadata; never split a record.
    /// No TTL refresh, omitted IDs, pending entries or readback fallback.
    pub(crate) fn project(
        &mut self,
        member: &Member,
        now: u64,
        byte_limit: usize,
    ) -> Result<Vec<Projected<'_>>, Refusal> {
        self.check(member)?;
        self.tick(now)?;
        let mut remaining = byte_limit.min(MAX_PROJECTION_BYTES);
        let mut output = Vec::new();
        for (id, slot) in &self.slots {
            let Slot::Active(record) = slot else {
                continue;
            };
            if (record.audience == Audience::Stewards && member.role != Role::Steward)
                || self.sources.get(&record.source.atom) != Some(&SourceState::Admitted)
            {
                continue;
            }
            let charge = id.len() + record.body.len() + record.source.atom.len();
            if charge > remaining {
                continue;
            }
            remaining -= charge;
            output.push(Projected {
                id,
                body: &record.body,
                source_atom: &record.source.atom,
                source_revision: record.source.revision,
                source_kind: record.source.kind,
                expires_at: record.expires_at,
            });
        }
        Ok(output)
    }

    pub(crate) fn withdraw_record(
        &mut self,
        steward: &Member,
        id: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        self.steward(steward)?;
        if !identifier(id) {
            return Err(Refusal::Invalid);
        }
        self.tick(now)?;
        if self.slots.len() >= MAX_SLOTS && !self.slots.contains_key(id) {
            return Err(Refusal::Full);
        }
        self.slots.insert(id.to_owned(), Slot::Retired);
        Ok(())
    }

    /// Removes all records (including proposals) backed by this atom, even
    /// across source revisions. Future proposals cannot revive the atom.
    pub(crate) fn withdraw_source(
        &mut self,
        steward: &Member,
        atom: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        self.steward(steward)?;
        if !identifier(atom) {
            return Err(Refusal::Invalid);
        }
        self.tick(now)?;
        if self.sources.len() >= MAX_SOURCES && !self.sources.contains_key(atom) {
            return Err(Refusal::Full);
        }
        self.sources.insert(atom.to_owned(), SourceState::Withdrawn);
        for slot in self.slots.values_mut() {
            if matches!(slot, Slot::Pending(d) | Slot::Active(d) if d.source.atom == atom) {
                *slot = Slot::Retired;
            }
        }
        Ok(())
    }

    /// The host models a policy change by advancing the epoch. Old membership
    /// and pending approvals stop working; current members can still read
    /// previously approved project content within its exact audience.
    pub(crate) fn advance_epoch(&mut self, steward: &Member, next: u64) -> Result<(), Refusal> {
        self.steward(steward)?;
        if next <= self.epoch || !valid_epoch(next) {
            return Err(Refusal::Invalid);
        }
        self.epoch = next;
        for slot in self.slots.values_mut() {
            if matches!(slot, Slot::Pending(_)) {
                *slot = Slot::Retired;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(tenant: &str, actor: &str, epoch: u64, role: Role) -> Member {
        Member {
            namespace: Namespace {
                tenant: tenant.into(),
                project: "same-project".into(),
            },
            actor: actor.into(),
            epoch,
            role,
        }
    }

    fn draft(steward: &Member, id: &str, atom: &str) -> Draft {
        Draft {
            id: id.into(),
            body: "Use sorted wire identifiers in the codec tests.".into(),
            source: Source {
                namespace: steward.namespace.clone(),
                atom: atom.into(),
                revision: 3,
                kind: SourceKind::ProjectOwnerStatement,
                max_audience: Audience::Members,
                consent_until: 12,
            },
            audience: Audience::Members,
            expires_at: 10,
        }
    }

    #[test]
    fn explicit_approval_exact_scope_and_audience() {
        let steward = member("tenant-a", "maintainer", 1, Role::Steward);
        let contributor = member("tenant-a", "writer", 1, Role::Contributor);
        let viewer = member("tenant-a", "viewer", 1, Role::Reader);
        let foreign = member("tenant-b", "viewer", 1, Role::Reader);
        let mut other_project = viewer.clone();
        other_project.namespace.project = "other-project".into();
        let mut memory = ProjectMemory::new(&steward).unwrap();
        let record = draft(&steward, "decision", "review");
        assert!(matches!(ProjectMemory::new(&viewer), Err(Refusal::Denied)));
        assert_eq!(memory.propose(&viewer, &record, 1), Err(Refusal::Denied));
        assert_eq!(
            memory.approve(&steward, &record, 1),
            Err(Refusal::NotPending)
        );
        memory.propose(&contributor, &record, 1).unwrap();
        assert!(memory.project(&viewer, 1, 1_000).unwrap().is_empty());
        assert_eq!(
            memory.approve(&contributor, &record, 1),
            Err(Refusal::Denied)
        );
        let mut altered = record.clone();
        altered.source.revision += 1;
        assert_eq!(
            memory.approve(&steward, &altered, 1),
            Err(Refusal::Conflict)
        );
        altered = record.clone();
        altered.body.push('!');
        assert_eq!(
            memory.approve(&steward, &altered, 1),
            Err(Refusal::Conflict)
        );
        memory.approve(&steward, &record, 1).unwrap();
        assert_eq!(
            memory.approve(&steward, &record, 1),
            Err(Refusal::NotPending)
        );
        assert!(matches!(
            memory.project(&foreign, 100, 1_000),
            Err(Refusal::Denied)
        ));
        assert!(matches!(
            memory.project(&other_project, 100, 1_000),
            Err(Refusal::Denied)
        ));
        let rows = memory.project(&viewer, 1, 1_000).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].id, rows[0].body, rows[0].source_atom),
            ("decision", record.body.as_str(), "review")
        );
        assert_eq!((rows[0].source_revision, rows[0].expires_at), (3, 10));
        assert!(rows[0].source_kind == SourceKind::ProjectOwnerStatement);

        let mut restricted = draft(&steward, "restricted", "review2");
        restricted.source.max_audience = Audience::Stewards;
        assert_eq!(
            memory.propose(&steward, &restricted, 2),
            Err(Refusal::Denied)
        );
        restricted.audience = Audience::Stewards;
        assert_eq!(
            memory.propose(&contributor, &restricted, 2),
            Err(Refusal::Denied)
        );
        memory.propose(&steward, &restricted, 2).unwrap();
        memory.approve(&steward, &restricted, 2).unwrap();
        assert_eq!(memory.project(&viewer, 2, 1_000).unwrap().len(), 1);
        assert_eq!(memory.project(&steward, 2, 1_000).unwrap().len(), 2);
    }

    #[test]
    fn private_common_inferred_or_foreign_sources_never_publish() {
        let steward = member("tenant-a", "maintainer", 1, Role::Steward);
        let mut memory = ProjectMemory::new(&steward).unwrap();
        let mut record = draft(&steward, "decision", "review");
        for kind in [
            SourceKind::PrivateHistory,
            SourceKind::CommonKnowledge,
            SourceKind::Inference,
        ] {
            record.source.kind = kind;
            assert_eq!(memory.propose(&steward, &record, 1), Err(Refusal::Denied));
        }
        record.source.kind = SourceKind::VerifiedProjectObservation;
        record.source.namespace.tenant = "tenant-b".into();
        assert_eq!(memory.propose(&steward, &record, 1), Err(Refusal::Denied));
        record.source.namespace = steward.namespace.clone();
        record.source.consent_until = record.expires_at - 1;
        assert_eq!(memory.propose(&steward, &record, 1), Err(Refusal::Invalid));
        record.source.consent_until = record.expires_at;
        memory.propose(&steward, &record, 1).unwrap();
        assert!(memory.project(&steward, 1, 1_000).unwrap().is_empty());
        memory.approve(&steward, &record, 1).unwrap();
        assert_eq!(memory.project(&steward, 1, 1_000).unwrap().len(), 1);
    }

    #[test]
    fn expiry_revocation_and_source_withdrawal_stop_delayed_approvals() {
        let mut steward = member("tenant-a", "maintainer", 1, Role::Steward);
        let old = steward.clone();
        let mut memory = ProjectMemory::new(&steward).unwrap();
        let record = draft(&steward, "active", "source");
        let pending = draft(&steward, "pending", "source");
        memory.propose(&steward, &record, 1).unwrap();
        memory.approve(&steward, &record, 1).unwrap();
        memory.propose(&steward, &pending, 1).unwrap();
        memory.advance_epoch(&steward, 2).unwrap();
        steward.epoch = 2;
        assert!(matches!(
            memory.project(&old, 100, 1_000),
            Err(Refusal::Denied)
        ));
        assert_eq!(memory.approve(&old, &pending, 2), Err(Refusal::Denied));
        assert_eq!(memory.approve(&steward, &pending, 2), Err(Refusal::Retired));
        assert_eq!(memory.project(&steward, 2, 1_000).unwrap().len(), 1);
        memory.withdraw_source(&steward, "source", 2).unwrap();
        assert!(memory.project(&steward, 2, 1_000).unwrap().is_empty());
        let mut delayed = pending;
        delayed.id = "new-id".into();
        delayed.source.revision += 1;
        assert_eq!(memory.propose(&steward, &delayed, 2), Err(Refusal::Retired));

        let fresh = draft(&steward, "fresh", "other-source");
        memory.propose(&steward, &fresh, 3).unwrap();
        memory.approve(&steward, &fresh, 3).unwrap();
        assert_eq!(memory.project(&steward, 9, 1_000).unwrap().len(), 1);
        assert!(memory.project(&steward, 10, 1_000).unwrap().is_empty());
        assert!(matches!(
            memory.project(&steward, 9, 1_000),
            Err(Refusal::ClockRewind)
        ));
        assert_eq!(memory.approve(&steward, &fresh, 10), Err(Refusal::Retired));
    }

    #[test]
    fn utf8_budget_and_full_maps_do_not_evict_withdrawals() {
        let steward = member("tenant-a", "maintainer", 1, Role::Steward);
        let mut memory = ProjectMemory::new(&steward).unwrap();
        let mut record = draft(&steward, "budget", "atom");
        record.body = "tiếng Việt".into();
        memory.propose(&steward, &record, 1).unwrap();
        memory.approve(&steward, &record, 1).unwrap();
        let charge = record.id.len() + record.body.len() + record.source.atom.len();
        assert!(memory.project(&steward, 1, charge - 1).unwrap().is_empty());
        assert_eq!(
            memory.project(&steward, 1, charge).unwrap()[0].body,
            "tiếng Việt"
        );
        for i in 0..MAX_SLOTS - 1 {
            memory
                .withdraw_record(&steward, &format!("gone-{i}"), 1)
                .unwrap();
        }
        for i in 0..MAX_SOURCES - 1 {
            memory
                .withdraw_source(&steward, &format!("source-{i}"), 1)
                .unwrap();
        }
        assert_eq!(
            memory.withdraw_record(&steward, "overflow", 1),
            Err(Refusal::Full)
        );
        assert_eq!(
            memory.withdraw_source(&steward, "overflow", 1),
            Err(Refusal::Full)
        );
        memory.withdraw_source(&steward, "atom", 1).unwrap();
        memory.withdraw_record(&steward, "budget", 1).unwrap();
        assert_eq!(memory.propose(&steward, &record, 1), Err(Refusal::Retired));
        assert!(memory.project(&steward, 1, usize::MAX).unwrap().is_empty());
    }
}
