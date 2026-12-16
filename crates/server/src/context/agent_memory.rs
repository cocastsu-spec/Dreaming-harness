//! (25) Offline private-memory selection. Values below are caller-verified
//! fixtures, not login credentials, project grants, or provider authorization.
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::sync::Arc;

const MAX_IDS_PER_EPOCH: usize = 256;
const MAX_TEXT_BYTES: usize = 2048;
const MAX_QUERY_BYTES: usize = 512;
const MAX_HITS: usize = 16;
const MAX_QUERY_TERMS: usize = 16;

/// Stable opaque identifiers, never display names or native session tokens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AgentScope {
    tenant: NonZeroU64,
    workspace: NonZeroU64,
    agent: NonZeroU64,
    lifetime: NonZeroU64,
}

impl AgentScope {
    pub fn new(tenant: u64, workspace: u64, agent: u64, lifetime: u64) -> Option<Self> {
        Some(Self {
            tenant: NonZeroU64::new(tenant)?,
            workspace: NonZeroU64::new(workspace)?,
            agent: NonZeroU64::new(agent)?,
            lifetime: NonZeroU64::new(lifetime)?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FixturePolicy {
    scope: AgentScope,
    session: NonZeroU64,
    epoch: NonZeroU64,
    continuity: bool,
}

impl FixturePolicy {
    pub fn new(scope: AgentScope, session: u64, epoch: u64) -> Option<Self> {
        Some(Self {
            scope,
            session: NonZeroU64::new(session)?,
            epoch: NonZeroU64::new(epoch)?,
            continuity: false,
        })
    }

    /// Fixture opt-in, not a permission change. The real host must mint the
    /// live policy and rotate the epoch on a consent or authorization change.
    pub fn with_agent_continuity(self) -> Self {
        Self {
            continuity: true,
            ..self
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Retention {
    #[default]
    SessionOnly,
    AgentPrivate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    OwnerConfirmed,
    VerifiedObservation,
    Inference,
}

pub struct Draft<'a> {
    pub id: u64,
    pub text: &'a str,
    pub basis: Basis,
    pub retention: Retention,
    pub observed_at: u64,
    pub expires_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Scope,
    Epoch,
    Clock,
    Invalid,
    ContinuityDisabled,
    Duplicate,
    Capacity,
    StaleSelection,
}

struct Row {
    id: NonZeroU64,
    text: String,
    basis: Basis,
    session: Option<NonZeroU64>,
    expires_at: u64,
}

impl Row {
    fn visible(&self, policy: FixturePolicy, now: u64) -> bool {
        now < self.expires_at
            && match self.session {
                Some(session) => session == policy.session,
                None => policy.continuity,
            }
    }
}

pub struct AgentMemory {
    scope: AgentScope,
    epoch: NonZeroU64,
    clock: u64,
    revision: u64,
    instance: Arc<()>,
    used_ids: BTreeSet<NonZeroU64>,
    rows: BTreeMap<NonZeroU64, Row>,
}

/// One-shot preview selection, with no text, no enumerable hits, no clone,
/// and no way to move it to another store instance. It is not authority.
pub struct Prepared {
    instance: Arc<()>,
    policy: FixturePolicy,
    revision: u64,
    hits: Vec<NonZeroU64>,
}

/// Liveness and evidence metadata only. Retained text never leaves this module.
pub struct Match {
    pub id: u64,
    pub basis: Basis,
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c != '_' && !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
}

impl AgentMemory {
    pub fn new(policy: FixturePolicy) -> Self {
        Self {
            scope: policy.scope,
            epoch: policy.epoch,
            clock: 0,
            revision: 0,
            instance: Arc::new(()),
            used_ids: BTreeSet::new(),
            rows: BTreeMap::new(),
        }
    }

    fn check(&self, policy: FixturePolicy) -> Result<(), Refusal> {
        if self.scope != policy.scope {
            return Err(Refusal::Scope);
        }
        if self.epoch != policy.epoch {
            return Err(Refusal::Epoch);
        }
        Ok(())
    }

    fn tick(&mut self, now: u64) -> Result<(), Refusal> {
        if now < self.clock {
            return Err(Refusal::Clock);
        }
        self.clock = now;
        Ok(())
    }

    fn bump(&mut self) -> Result<(), Refusal> {
        self.revision = self.revision.checked_add(1).ok_or(Refusal::Capacity)?;
        Ok(())
    }

    /// Conservatively drop the old epoch's rows and all pending selections.
    /// No migration or regrant of old content is inferred.
    pub fn rotate_epoch(
        &mut self,
        prior: FixturePolicy,
        next: FixturePolicy,
        now: u64,
    ) -> Result<(), Refusal> {
        self.check(prior)?;
        if next.scope != self.scope {
            return Err(Refusal::Scope);
        }
        if next.epoch <= self.epoch {
            return Err(Refusal::Epoch);
        }
        self.tick(now)?;
        self.bump()?;
        self.epoch = next.epoch;
        self.used_ids.clear();
        self.rows.clear();
        Ok(())
    }

    pub fn admit(
        &mut self,
        policy: FixturePolicy,
        draft: Draft<'_>,
        now: u64,
    ) -> Result<(), Refusal> {
        self.check(policy)?;
        self.tick(now)?;
        let id = NonZeroU64::new(draft.id).ok_or(Refusal::Invalid)?;
        if draft.observed_at > now
            || now >= draft.expires_at
            || draft.text.trim().is_empty()
            || draft.text.len() > MAX_TEXT_BYTES
            || draft.text.contains('\0')
        {
            return Err(Refusal::Invalid);
        }
        let session = match draft.retention {
            Retention::SessionOnly => Some(policy.session),
            Retention::AgentPrivate if policy.continuity => None,
            Retention::AgentPrivate => return Err(Refusal::ContinuityDisabled),
        };
        if self.used_ids.contains(&id) {
            return Err(Refusal::Duplicate);
        }
        if self.used_ids.len() == MAX_IDS_PER_EPOCH {
            return Err(Refusal::Capacity);
        }
        self.bump()?;
        self.used_ids.insert(id);
        self.rows.insert(
            id,
            Row {
                id,
                text: draft.text.to_owned(),
                basis: draft.basis,
                session,
                expires_at: draft.expires_at,
            },
        );
        Ok(())
    }

    /// Forget-withdrawal and durable erasure are outside this module. The
    /// controlled sweep drops expired row payloads, not their in-epoch IDs.
    pub fn sweep_expired(&mut self, policy: FixturePolicy, now: u64) -> Result<(), Refusal> {
        self.check(policy)?;
        self.tick(now)?;
        if self.rows.values().any(|row| row.expires_at <= now) {
            self.bump()?;
            self.rows.retain(|_, row| now < row.expires_at);
        }
        Ok(())
    }

    /// Case-sensitive exact lexical anchors; only visible, live rows enter
    /// ranking. Distinct matching terms first, then stable numeric ID.
    pub fn prepare(
        &mut self,
        policy: FixturePolicy,
        query: &str,
        limit: usize,
        now: u64,
    ) -> Result<Prepared, Refusal> {
        self.check(policy)?;
        self.tick(now)?;
        if query.len() > MAX_QUERY_BYTES || query.contains('\0') || limit == 0 || limit > MAX_HITS {
            return Err(Refusal::Invalid);
        }
        let terms: BTreeSet<_> = words(query).collect();
        if terms.is_empty() || terms.len() > MAX_QUERY_TERMS {
            return Err(Refusal::Invalid);
        }
        let mut hits = Vec::new();
        for row in self.rows.values().filter(|row| row.visible(policy, now)) {
            let score = words(&row.text)
                .filter(|word| terms.contains(word))
                .collect::<BTreeSet<_>>()
                .len();
            if score > 0 {
                hits.push((std::cmp::Reverse(score), row.id));
            }
        }
        hits.sort_unstable();
        hits.truncate(limit);
        Ok(Prepared {
            instance: self.instance.clone(),
            policy,
            revision: self.revision,
            hits: hits.into_iter().map(|(_, id)| id).collect(),
        })
    }

    /// Test-time release check. A real host must serialize validation with
    /// delivery and independently validate the recipient and native session.
    /// Only metadata is returned; this is not an API for transferring content.
    pub fn release(
        &mut self,
        prepared: Prepared,
        live: FixturePolicy,
        now: u64,
    ) -> Result<Vec<Match>, Refusal> {
        self.check(live)?;
        self.tick(now)?;
        if !Arc::ptr_eq(&prepared.instance, &self.instance)
            || prepared.revision != self.revision
            || prepared.policy != live
        {
            return Err(Refusal::StaleSelection);
        }
        prepared
            .hits
            .iter()
            .map(|id| {
                let row = self
                    .rows
                    .get(id)
                    .filter(|row| row.visible(live, now))
                    .ok_or(Refusal::StaleSelection)?;
                Ok(Match {
                    id: id.get(),
                    basis: row.basis,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> AgentScope {
        AgentScope::new(11, 21, 31, 41).unwrap()
    }

    fn policy(session: u64) -> FixturePolicy {
        FixturePolicy::new(scope(), session, 7).unwrap()
    }

    fn draft(id: u64, text: &str) -> Draft<'_> {
        Draft {
            id,
            text,
            basis: Basis::OwnerConfirmed,
            retention: Retention::default(),
            observed_at: 1,
            expires_at: 9,
        }
    }

    #[test]
    fn session_default_and_exact_scope() {
        let original = policy(51);
        let mut memory = AgentMemory::new(original);
        memory
            .admit(original, draft(1, "anchor phiên một"), 1)
            .unwrap();
        for other in [
            AgentScope::new(12, 21, 31, 41),
            AgentScope::new(11, 22, 31, 41),
            AgentScope::new(11, 21, 32, 41),
            AgentScope::new(11, 21, 31, 42),
        ] {
            let other = FixturePolicy::new(other.unwrap(), 51, 7).unwrap();
            assert_eq!(
                memory.prepare(other, "anchor", 1, 2).err(),
                Some(Refusal::Scope)
            );
            assert_eq!(
                memory.admit(other, draft(2, "foreign"), 2),
                Err(Refusal::Scope)
            );
        }
        let next_session = policy(52);
        let preview = memory.prepare(next_session, "anchor", 1, 2).unwrap();
        assert!(memory.release(preview, next_session, 2).unwrap().is_empty());
        let preview = memory.prepare(original, "anchor", 1, 2).unwrap();
        let hits = memory.release(preview, original, 2).unwrap();
        assert_eq!(hits[0].id, 1);
    }

    #[test]
    fn only_explicit_agent_continuity_survives_session_change() {
        let original = policy(51);
        let reader = policy(52);
        let mut memory = AgentMemory::new(original);
        let retained = || Draft {
            retention: Retention::AgentPrivate,
            ..draft(8, "anchor đã xác nhận")
        };
        assert_eq!(
            memory.admit(original, retained(), 1),
            Err(Refusal::ContinuityDisabled)
        );
        memory
            .admit(original.with_agent_continuity(), retained(), 1)
            .unwrap();
        let preview = memory.prepare(reader, "anchor", 1, 2).unwrap();
        assert!(memory.release(preview, reader, 2).unwrap().is_empty());
        let reader = reader.with_agent_continuity();
        let preview = memory.prepare(reader, "anchor", 1, 2).unwrap();
        let hits = memory.release(preview, reader, 2).unwrap();
        assert_eq!(hits[0].id, 8);
        assert_eq!(hits[0].basis, Basis::OwnerConfirmed);
    }

    #[test]
    fn private_rows_do_not_steal_the_top_k_slot() {
        let reader = policy(51);
        let other = policy(52);
        let mut memory = AgentMemory::new(reader);
        memory.admit(reader, draft(9, "encode"), 1).unwrap();
        let before = memory.prepare(reader, "encode checksum", 1, 1).unwrap();
        assert_eq!(memory.release(before, reader, 1).unwrap()[0].id, 9);
        memory
            .admit(other, draft(1, "encode checksum fixture"), 1)
            .unwrap();
        let after = memory.prepare(reader, "encode checksum", 1, 1).unwrap();
        let hits = memory.release(after, reader, 1).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, 9);
    }

    #[test]
    fn deadline_is_exclusive_before_sweep_and_reads_never_renew() {
        let p = policy(51);
        let mut memory = AgentMemory::new(p);
        memory.admit(p, draft(1, "anchor"), 1).unwrap();
        for now in [2, 8] {
            let view = memory.prepare(p, "anchor", 1, now).unwrap();
            assert_eq!(memory.release(view, p, now).unwrap().len(), 1);
        }
        let pending = memory.prepare(p, "anchor", 1, 8).unwrap();
        assert_eq!(
            memory.release(pending, p, 9).err(),
            Some(Refusal::StaleSelection)
        );
        assert_eq!(
            memory.prepare(p, "anchor", 1, 8).err(),
            Some(Refusal::Clock)
        );
        assert_eq!(memory.rows.len(), 1);
        let view = memory.prepare(p, "anchor", 1, 9).unwrap();
        assert!(memory.release(view, p, 9).unwrap().is_empty());
        memory.sweep_expired(p, 9).unwrap();
        assert!(memory.rows.is_empty());
        let replay = Draft {
            expires_at: 90,
            ..draft(1, "anchor")
        };
        assert_eq!(memory.admit(p, replay, 9), Err(Refusal::Duplicate));
    }

    #[test]
    fn prepared_selection_is_bound_to_session_live_policy_and_store_revision() {
        let original = policy(51).with_agent_continuity();
        let mut memory = AgentMemory::new(original);
        memory.admit(original, draft(1, "anchor"), 1).unwrap();
        let ticket = memory.prepare(original, "anchor", 1, 2).unwrap();
        assert_eq!(
            memory.release(ticket, policy(51), 2).err(),
            Some(Refusal::StaleSelection)
        );
        let ticket = memory.prepare(original, "anchor", 1, 2).unwrap();
        let new_session = policy(52).with_agent_continuity();
        assert_eq!(
            memory.release(ticket, new_session, 2).err(),
            Some(Refusal::StaleSelection)
        );
        let ticket = memory.prepare(original, "anchor", 1, 2).unwrap();
        memory.admit(original, draft(2, "anchor newer"), 2).unwrap();
        assert_eq!(
            memory.release(ticket, original, 2).err(),
            Some(Refusal::StaleSelection)
        );
        let ticket = memory.prepare(original, "anchor", 1, 2).unwrap();
        let rotated = FixturePolicy::new(scope(), 51, 8).unwrap();
        memory.rotate_epoch(original, rotated, 2).unwrap();
        assert_eq!(
            memory.release(ticket, rotated, 2).err(),
            Some(Refusal::StaleSelection)
        );
        assert_eq!(
            memory.prepare(original, "anchor", 1, 2).err(),
            Some(Refusal::Epoch)
        );
        let empty = memory.prepare(rotated, "anchor", 1, 2).unwrap();
        assert!(memory.release(empty, rotated, 2).unwrap().is_empty());
    }

    #[test]
    fn capacity_pressure_does_not_discard_expired_id_receipts() {
        let p = policy(51);
        let mut memory = AgentMemory::new(p);
        for id in 1..=MAX_IDS_PER_EPOCH as u64 {
            memory.admit(p, draft(id, "anchor"), 1).unwrap();
        }
        memory.sweep_expired(p, 9).unwrap();
        assert!(memory.rows.is_empty());
        let attempt = |id| Draft {
            id,
            expires_at: 20,
            ..draft(1, "other")
        };
        assert_eq!(memory.admit(p, attempt(1), 9), Err(Refusal::Duplicate));
        assert_eq!(
            memory.admit(p, attempt(MAX_IDS_PER_EPOCH as u64 + 1), 9),
            Err(Refusal::Capacity)
        );
    }

    #[test]
    fn independent_stores_and_malformed_fixture_inputs_do_not_share_authority() {
        let p = policy(51);
        assert!(AgentScope::new(0, 21, 31, 41).is_none());
        assert!(FixturePolicy::new(scope(), 0, 7).is_none());
        assert!(FixturePolicy::new(scope(), 51, 0).is_none());
        let mut first = AgentMemory::new(p);
        let mut second = AgentMemory::new(p);
        for store in [&mut first, &mut second] {
            let unknown_future = Draft {
                observed_at: 3,
                ..draft(1, "anchor")
            };
            assert_eq!(store.admit(p, unknown_future, 1), Err(Refusal::Invalid));
            store.admit(p, draft(1, "anchor"), 1).unwrap();
            assert_eq!(store.prepare(p, "!!!", 1, 1).err(), Some(Refusal::Invalid));
        }
        let ticket = first.prepare(p, "anchor", 1, 1).unwrap();
        assert_eq!(
            second.release(ticket, p, 1).err(),
            Some(Refusal::StaleSelection)
        );
    }
}
