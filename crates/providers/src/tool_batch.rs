//! Private typed tool-batch prerequisite. The owner supplies a fully parsed
//! candidate and a current, exact fixture grant. This module does not parse wire
//! JSON, open paths, invoke providers, authorize tools, or persist effects.
//! One owner-held ledger per turn is required; replay protection here is
//! process-local, not crash recovery, provider delivery or permission proof.
//! Original Rust design informed by Pi's ordered tool-batch behavior
//! (earendil-works/pi 23b38e60d3506a7fefc2b31db65e680f4d7a8350,
//! packages/agent/src/agent-loop.ts; no donor code copied).
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const MAX_CALLS: usize = 16;
const MAX_BATCHES: usize = 16;
const MAX_IDS: usize = MAX_CALLS * MAX_BATCHES;
const MAX_RESOURCES: usize = 32;
const MAX_RESOURCE_BYTES: u64 = 1024 * 1024;
const MAX_READ: u64 = 32 * 1024;
const MAX_BATCH_BYTES: u64 = 64 * 1024;

fn opaque(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

// Resource identifiers are opaque fixture keys, never path/URI labels.
// Reject rather than normalize; only exact positive catalog membership counts.
fn resource_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    owner: String,
    project: String,
    turn: String,
    attempt: String,
    generation: u64,
    grant_epoch: u64,
}

impl Scope {
    pub(crate) fn new(
        owner: &str,
        project: &str,
        turn: &str,
        attempt: &str,
        generation: u64,
        grant_epoch: u64,
    ) -> Result<Self, Error> {
        if ![owner, project, turn, attempt].into_iter().all(opaque)
            || !matches!(generation, 1..=9223372036854775807)
            || !matches!(grant_epoch, 1..=9223372036854775807)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            owner: owner.into(),
            project: project.into(),
            turn: turn.into(),
            attempt: attempt.into(),
            generation,
            grant_epoch,
        })
    }
}

/// An exact host-owned fixture snapshot, not an authorization DTO. No
/// deserialization or arbitrary file opens are provided by this kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FixtureGrant {
    scope: Scope,
    resources: BTreeMap<String, u64>,
}

impl FixtureGrant {
    pub(crate) fn new(scope: Scope, resources: &[(&str, u64)]) -> Result<Self, Error> {
        if resources.is_empty() || resources.len() > MAX_RESOURCES {
            return Err(Error::Invalid);
        }
        let mut allowed = BTreeMap::new();
        for &(key, bytes) in resources {
            if !resource_key(key)
                || bytes > MAX_RESOURCE_BYTES
                || allowed.insert(key.to_owned(), bytes).is_some()
            {
                return Err(Error::Invalid);
            }
        }
        Ok(Self { scope, resources: allowed })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CallId {
    Number(i64),
    Text(String),
}
impl CallId {
    fn valid(&self) -> bool {
        match self {
            Self::Number(_) => true,
            Self::Text(value) => opaque(value),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    ReadFixture { resource: String, offset: u64, length: u64 },
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) id: CallId,
    pub(crate) request: Request,
}

/// Observed by the trusted adapter, never a tool argument. A typed candidate
/// without an explicit complete-tool-calls boundary is not admissible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finish {
    CompleteToolCalls,
    Truncated,
    Cancelled,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Invalid,
    Denied,
    Conflict,
    Busy,
    Fenced,
    NotReady,
    Capacity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    Prepared,
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Ready,
    Claimed,
    Completed,
    Failed,
    Cancelled,
    Uncertain,
}

#[derive(Debug)]
struct Row {
    call: Call,
    status: Status,
    bytes: Option<Vec<u8>>,
}

#[derive(Debug)]
struct Batch {
    id: String,
    rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Receipt {
    pub(crate) id: CallId,
    pub(crate) ordinal: usize,
    pub(crate) status: Status,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadResult {
    pub(crate) id: CallId,
    pub(crate) ordinal: usize,
    pub(crate) bytes: Vec<u8>,
}

/// A one-use ticket: neither public fields nor Clone. An owner must not
/// invoke until claim_next succeeds; inability to settle a claimed action is
/// uncertain, not a reason to claim it again.
#[must_use]
pub(crate) struct Claim {
    ledger: Arc<()>,
    batch: String,
    ordinal: usize,
    call: Call,
}
impl Claim {
    pub(crate) fn call(&self) -> &Call { &self.call }
    pub(crate) fn ordinal(&self) -> usize { self.ordinal }
}

pub(crate) enum Outcome {
    Read(Vec<u8>),
    Failed,
    Unknown,
}

/// All state belongs to one trusted owner for one exact turn/attempt.
/// Constructing a second ledger is not an authorization or recovery protocol.
pub(crate) struct Ledger {
    identity: Arc<()>,
    grant: FixtureGrant,
    batches: Vec<Batch>,
    ids: BTreeSet<CallId>,
    fenced: bool,
}

impl Ledger {
    pub(crate) fn new(grant: FixtureGrant) -> Self {
        Self {
            identity: Arc::new(()),
            grant,
            batches: Vec::new(),
            ids: BTreeSet::new(),
            fenced: false,
        }
    }

    fn check_scope(&self, scope: &Scope) -> Result<(), Error> {
        if &self.grant.scope != scope {
            Err(Error::Denied)
        } else {
            Ok(())
        }
    }

    // A foreign scope must not be able to cancel this turn. An exact owner
    // scope without its original complete live grant, however, fails closed.
    fn check_live(&mut self, scope: &Scope, live: Option<&FixtureGrant>) -> Result<(), Error> {
        self.check_scope(scope)?;
        if live != Some(&self.grant) {
            self.fence();
            return Err(Error::Denied);
        }
        Ok(())
    }

    fn fence(&mut self) {
        self.fenced = true;
        for batch in &mut self.batches {
            for row in &mut batch.rows {
                row.status = match row.status {
                    Status::Ready => Status::Cancelled,
                    Status::Claimed => Status::Uncertain,
                    retained => retained,
                };
                // Retain outcome metadata, but no new result projection after
                // Stop/revocation/uncertainty. Not a secure erasure guarantee.
                row.bytes = None;
            }
        }
    }

    pub(crate) fn stop(&mut self, scope: &Scope) -> Result<(), Error> {
        self.check_scope(scope)?;
        self.fence();
        Ok(())
    }

    fn batch_index(&self, batch: &str) -> Result<usize, Error> {
        self.batches.iter().position(|b| b.id == batch).ok_or(Error::NotReady)
    }

    /// Whole-batch validation is pure. No call ticket, result, or state
    /// insertion occurs unless every row and the complete boundary pass.
    fn validate(&self, finish: Finish, calls: &[Call]) -> Result<BTreeSet<CallId>, Error> {
        if finish != Finish::CompleteToolCalls || calls.is_empty() || calls.len() > MAX_CALLS {
            return Err(Error::Invalid);
        }
        let mut ids = BTreeSet::new();
        let mut bytes = 0u64;
        for call in calls {
            if !call.id.valid() || !ids.insert(call.id.clone()) {
                return Err(Error::Invalid);
            }
            if self.ids.contains(&call.id) {
                return Err(Error::Conflict);
            }
            let Request::ReadFixture { resource, offset, length } = &call.request else {
                return Err(Error::Invalid);
            };
            if !resource_key(resource) || *length == 0 || *length > MAX_READ {
                return Err(Error::Invalid);
            }
            let limit = self.grant.resources.get(resource).ok_or(Error::Denied)?;
            if offset.checked_add(*length).is_none_or(|end| end > *limit) {
                return Err(Error::Invalid);
            }
            bytes = bytes.checked_add(*length).ok_or(Error::Invalid)?;
            if bytes > MAX_BATCH_BYTES {
                return Err(Error::Capacity);
            }
        }
        Ok(ids)
    }

    /// Exact same-key replay returns metadata only, even at capacity. Any
    /// changed request under that key conflicts. No result is released here.
    pub(crate) fn admit(
        &mut self,
        scope: &Scope,
        live: Option<&FixtureGrant>,
        batch: &str,
        finish: Finish,
        calls: &[Call],
    ) -> Result<Admission, Error> {
        self.check_live(scope, live)?;
        if !opaque(batch) {
            return Err(Error::Invalid);
        }
        if let Ok(index) = self.batch_index(batch) {
            let old = &self.batches[index].rows;
            if finish != Finish::CompleteToolCalls
                || old.len() != calls.len()
                || !old.iter().zip(calls).all(|(row, call)| &row.call == call)
            {
                return Err(Error::Conflict);
            }
            return Ok(Admission::Duplicate);
        }
        if self.fenced {
            return Err(Error::Fenced);
        }
        let ids = self.validate(finish, calls)?;
        if self.batches.len() >= MAX_BATCHES || self.ids.len() + ids.len() > MAX_IDS {
            return Err(Error::Capacity);
        }
        if self.batches.iter().any(|b| {
            b.rows.iter().any(|r| matches!(r.status, Status::Ready | Status::Claimed))
        }) {
            return Err(Error::Busy);
        }

        self.ids.extend(ids);
        self.batches.push(Batch {
            id: batch.into(),
            rows: calls.iter().cloned().map(|call| Row {
                call,
                status: Status::Ready,
                bytes: None,
            }).collect(),
        });
        Ok(Admission::Prepared)
    }

    /// Sequential v1. The one-shot claim is recorded before issuing a ticket
    /// to the trusted fixture executor. A second claim while one is in flight
    /// is Busy; later/lost callbacks cannot acquire another ticket.
    pub(crate) fn claim_next(
        &mut self,
        scope: &Scope,
        live: Option<&FixtureGrant>,
        batch: &str,
    ) -> Result<Option<Claim>, Error> {
        self.check_live(scope, live)?;
        if self.fenced {
            return Err(Error::Fenced);
        }
        let index = self.batch_index(batch)?;
        let rows = &mut self.batches[index].rows;
        if rows.iter().any(|r| r.status == Status::Claimed) {
            return Err(Error::Busy);
        }
        let Some((ordinal, row)) = rows.iter_mut().enumerate().find(|(_, row)| row.status == Status::Ready) else {
            return Ok(None);
        };
        row.status = Status::Claimed;
        Ok(Some(Claim {
            ledger: Arc::clone(&self.identity),
            batch: batch.into(),
            ordinal,
            call: row.call.clone(),
        }))
    }

    /// A result is fixture-execution evidence only. Exact length is required;
    /// failed, unverifiable, Stop, and stale conditions never auto-continue.
    pub(crate) fn finish(
        &mut self,
        scope: &Scope,
        live: Option<&FixtureGrant>,
        claim: Claim,
        result: Outcome,
    ) -> Result<(), Error> {
        self.check_live(scope, live)?;
        if self.fenced {
            return Err(Error::Fenced);
        }
        if !Arc::ptr_eq(&claim.ledger, &self.identity) {
            return Err(Error::Conflict);
        }
        let index = self.batch_index(&claim.batch)?;
        let row = self.batches[index].rows.get_mut(claim.ordinal).ok_or(Error::Conflict)?;
        if row.call != claim.call || row.status != Status::Claimed {
            return Err(Error::Conflict);
        }
        let Request::ReadFixture { length, .. } = &row.call.request else {
            return Err(Error::Conflict);
        };
        match result {
            Outcome::Read(bytes) if bytes.len() as u64 == *length => {
                row.bytes = Some(bytes);
                row.status = Status::Completed;
                Ok(())
            }
            Outcome::Read(_) | Outcome::Failed => {
                row.status = Status::Failed;
                self.fence();
                Err(Error::NotReady)
            }
            Outcome::Unknown => {
                row.status = Status::Uncertain;
                self.fence();
                Err(Error::NotReady)
            }
        }
    }

    // Ordered status receipt metadata, not raw paths or returned contents.
    // Only the exact trusted turn can inspect its own historical statuses.
    pub(crate) fn receipts(&self, scope: &Scope, batch: &str) -> Result<Vec<Receipt>, Error> {
        self.check_scope(scope)?;
        let index = self.batch_index(batch)?;
        Ok(self.batches[index].rows.iter().enumerate().map(|(ordinal, row)| Receipt {
            id: row.call.id.clone(),
            ordinal,
            status: row.status,
        }).collect())
    }

    /// A result vector becomes eligible only after all calls have settled
    /// successfully, and still-current exact authority is checked once more.
    /// Future transport must independently fence delivery; this pure kernel
    /// does not promise persistence, an atomic authority lock, or provider ACK.
    pub(crate) fn results(
        &mut self,
        scope: &Scope,
        live: Option<&FixtureGrant>,
        batch: &str,
    ) -> Result<Vec<ReadResult>, Error> {
        self.check_live(scope, live)?;
        if self.fenced {
            return Err(Error::Fenced);
        }
        let index = self.batch_index(batch)?;
        self.batches[index].rows.iter().enumerate().map(|(ordinal, row)| {
            if row.status != Status::Completed {
                return Err(Error::NotReady);
            }
            Ok(ReadResult {
                id: row.call.id.clone(),
                ordinal,
                bytes: row.bytes.as_ref().ok_or(Error::NotReady)?.clone(),
            })
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File, OpenOptions};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scope() -> Scope {
        Scope::new("fixture-owner", "fixture-project", "turn", "attempt", 3, 7).unwrap()
    }
    fn grant() -> FixtureGrant {
        FixtureGrant::new(scope(), &[("fixture_key", 128 * 1024)]).unwrap()
    }
    fn call(id: CallId, offset: u64, length: u64) -> Call {
        Call { id, request: Request::ReadFixture { resource: "fixture_key".into(), offset, length } }
    }
    fn two() -> Vec<Call> {
        vec![call(CallId::Number(7), 0, 3), call(CallId::Text("7".into()), 3, 3)]
    }
    fn statuses(l: &Ledger, s: &Scope, b: &str) -> Vec<Status> {
        l.receipts(s, b).unwrap().into_iter().map(|r| r.status).collect()
    }

    // Actual disposable file, opened by the trusted fixture, never a path
    // chosen from model data. Cleanup is restricted to our one file/dir.
    struct LocalFile { dir: PathBuf }
    impl LocalFile {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir();
            for _ in 0..64 {
                let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
                let dir = root.join(format!("dreaming-tool-fixture-{}-{nonce}", std::process::id()));
                match fs::create_dir(&dir) {
                    Ok(()) => {
                        let fixture = Self { dir };
                        let mut f = OpenOptions::new().create_new(true).write(true)
                            .open(fixture.dir.join("data")).unwrap();
                        f.write_all(b"abcdef").unwrap();
                        return fixture;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture creation: {e}"),
                }
            }
            panic!("no disposable fixture directory");
        }
        fn open(&self) -> File { File::open(self.dir.join("data")).unwrap() }
    }
    impl Drop for LocalFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.dir.join("data"));
            let _ = fs::remove_dir(&self.dir);
        }
    }

    #[test]
    fn exact_ordered_read_claims_and_replay_do_not_dispatch_twice() {
        let fixture = LocalFile::new();
        let mut file = fixture.open();
        let s = scope();
        let g = FixtureGrant::new(s.clone(), &[("fixture_key", 6)]).unwrap();
        let mut l = Ledger::new(g.clone());
        let calls = two();
        assert_eq!(l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls), Ok(Admission::Prepared));
        assert_eq!(statuses(&l, &s, "batch"), [Status::Ready, Status::Ready]);
        assert_eq!(l.results(&s, Some(&g), "batch"), Err(Error::NotReady));
        let mut invocations = 0;
        for ordinal in 0..2 {
            let claim = l.claim_next(&s, Some(&g), "batch").unwrap().unwrap();
            assert_eq!(claim.ordinal(), ordinal);
            assert_eq!(claim.call(), &calls[ordinal]);
            assert!(matches!(l.claim_next(&s, Some(&g), "batch"), Err(Error::Busy)));
            assert_eq!(l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls), Ok(Admission::Duplicate));
            let Request::ReadFixture { resource, offset, length } = &claim.call().request else { panic!() };
            assert_eq!(resource, "fixture_key");
            file.seek(SeekFrom::Start(*offset)).unwrap();
            let mut bytes = vec![0; *length as usize];
            invocations += 1;
            file.read_exact(&mut bytes).unwrap();
            l.finish(&s, Some(&g), claim, Outcome::Read(bytes)).unwrap();
        }
        assert!(l.claim_next(&s, Some(&g), "batch").unwrap().is_none());
        assert_eq!(l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls), Ok(Admission::Duplicate));
        assert_eq!(invocations, 2);
        assert_eq!(l.results(&s, Some(&g), "batch").unwrap(), [
            ReadResult { id: CallId::Number(7), ordinal: 0, bytes: b"abc".to_vec() },
            ReadResult { id: CallId::Text("7".into()), ordinal: 1, bytes: b"def".to_vec() },
        ]);
        let mut after = Vec::new();
        fixture.open().read_to_end(&mut after).unwrap();
        assert_eq!(after, b"abcdef");
    }

    #[test]
    fn invalid_entire_batch_has_no_claim_or_partial_reservation() {
        let s = scope();
        let g = grant();
        let mut l = Ledger::new(g.clone());
        let a = call(CallId::Number(1), 0, 1);
        let denied = Call { id: CallId::Number(2), request: Request::ReadFixture { resource: "ungranted".into(), offset: 0, length: 1 } };
        let bad_path = Call { id: CallId::Number(2), request: Request::ReadFixture { resource: "../fixture_key".into(), offset: 0, length: 1 } };
        let unknown = Call { id: CallId::Number(2), request: Request::Unsupported };
        let rejects = [
            (Finish::Truncated, vec![a.clone()], Error::Invalid),
            (Finish::Cancelled, vec![a.clone()], Error::Invalid),
            (Finish::Other, vec![a.clone()], Error::Invalid),
            (Finish::CompleteToolCalls, vec![], Error::Invalid),
            (Finish::CompleteToolCalls, vec![a.clone(), a.clone()], Error::Invalid),
            (Finish::CompleteToolCalls, vec![a.clone(), denied], Error::Denied),
            (Finish::CompleteToolCalls, vec![a.clone(), bad_path], Error::Invalid),
            (Finish::CompleteToolCalls, vec![a.clone(), unknown], Error::Invalid),
            (Finish::CompleteToolCalls, vec![a.clone(), call(CallId::Text(" bad".into()), 0, 1)], Error::Invalid),
            (Finish::CompleteToolCalls, vec![a.clone(), call(CallId::Number(2), u64::MAX, 1)], Error::Invalid),
            (Finish::CompleteToolCalls, vec![a.clone(), call(CallId::Number(2), 0, 0)], Error::Invalid),
            (Finish::CompleteToolCalls, vec![a.clone(), call(CallId::Number(2), 0, MAX_READ + 1)], Error::Invalid),
            (Finish::CompleteToolCalls, (0..=MAX_CALLS).map(|n| call(CallId::Number(n as i64), 0, 1)).collect(), Error::Invalid),
            (Finish::CompleteToolCalls, (0..3).map(|n| call(CallId::Number(n), 0, MAX_READ)).collect(), Error::Capacity),
        ];
        for (finish, list, expected) in rejects {
            assert_eq!(l.admit(&s, Some(&g), "bad", finish, &list), Err(expected));
            assert!(matches!(l.claim_next(&s, Some(&g), "bad"), Err(Error::NotReady)));
            assert!(l.batches.is_empty() && l.ids.is_empty());
        }
        assert_eq!(l.admit(&s, Some(&g), "good", Finish::CompleteToolCalls, &[a]), Ok(Admission::Prepared));
    }

    #[test]
    fn replay_conflict_global_call_identity_and_capacity_keep_prior_ledger() {
        let s = scope(); let g = grant(); let mut l = Ledger::new(g.clone());
        for n in 0..MAX_BATCHES {
            let batch = format!("batch-{n}"); let input = call(CallId::Number(n as i64), 0, 1);
            assert_eq!(l.admit(&s, Some(&g), &batch, Finish::CompleteToolCalls, &[input.clone()]), Ok(Admission::Prepared));
            assert_eq!(l.admit(&s, Some(&g), "other", Finish::CompleteToolCalls, &[input.clone()]), Err(Error::Conflict));
            let new_id = call(CallId::Text("new".into()), 0, 1);
            assert_eq!(l.admit(&s, Some(&g), &batch, Finish::CompleteToolCalls, &[new_id.clone()]), Err(Error::Conflict));
            if n + 1 < MAX_BATCHES {
                assert_eq!(l.admit(&s, Some(&g), "other", Finish::CompleteToolCalls, &[new_id]), Err(Error::Busy));
            }
            let claim = l.claim_next(&s, Some(&g), &batch).unwrap().unwrap();
            l.finish(&s, Some(&g), claim, Outcome::Read(vec![n as u8])).unwrap();
        }
        let first = call(CallId::Number(0), 0, 1);
        assert_eq!(l.admit(&s, Some(&g), "batch-0", Finish::CompleteToolCalls, &[first]), Ok(Admission::Duplicate));
        assert!(l.claim_next(&s, Some(&g), "batch-0").unwrap().is_none());
        assert_eq!(l.admit(&s, Some(&g), "over", Finish::CompleteToolCalls, &[call(CallId::Text("new".into()), 0, 1)]), Err(Error::Capacity));
        assert_eq!(l.results(&s, Some(&g), "batch-0").unwrap()[0].bytes, [0]);
    }

    #[test]
    fn foreign_scope_cannot_cancel_and_exact_grant_narrowing_fences_remaining() {
        let s = scope(); let g = grant(); let mut l = Ledger::new(g.clone()); let calls = two();
        l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls).unwrap();
        let foreign = Scope::new("other-owner", "fixture-project", "turn", "attempt", 3, 7).unwrap();
        assert_eq!(l.stop(&foreign), Err(Error::Denied));
        assert!(matches!(l.claim_next(&foreign, Some(&g), "batch"), Err(Error::Denied)));
        assert_eq!(statuses(&l, &s, "batch"), [Status::Ready, Status::Ready]);
        let claim = l.claim_next(&s, Some(&g), "batch").unwrap().unwrap();
        l.finish(&s, Some(&g), claim, Outcome::Read(vec![1, 2, 3])).unwrap();
        let narrowed = FixtureGrant::new(s.clone(), &[("fixture_key", 1)]).unwrap();
        assert!(matches!(l.claim_next(&s, Some(&narrowed), "batch"), Err(Error::Denied)));
        assert_eq!(statuses(&l, &s, "batch"), [Status::Completed, Status::Cancelled]);
        assert_eq!(l.results(&s, Some(&g), "batch"), Err(Error::Fenced));
        assert_eq!(l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls), Ok(Admission::Duplicate));
        assert!(matches!(l.claim_next(&s, Some(&g), "batch"), Err(Error::Fenced)));
    }

    #[test]
    fn stopped_or_uncertain_claims_cannot_resume_or_publish_results() {
        for stop in [true, false] {
            let s = scope(); let g = grant(); let mut l = Ledger::new(g.clone()); let calls = two();
            l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls).unwrap();
            let claim = l.claim_next(&s, Some(&g), "batch").unwrap().unwrap();
            if stop {
                l.stop(&s).unwrap();
                assert_eq!(l.finish(&s, Some(&g), claim, Outcome::Read(vec![1, 2, 3])), Err(Error::Fenced));
            } else {
                assert_eq!(l.finish(&s, Some(&g), claim, Outcome::Unknown), Err(Error::NotReady));
            }
            assert_eq!(statuses(&l, &s, "batch"), [Status::Uncertain, Status::Cancelled]);
            assert_eq!(l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls), Ok(Admission::Duplicate));
            assert!(matches!(l.claim_next(&s, Some(&g), "batch"), Err(Error::Fenced)));
            assert_eq!(l.results(&s, Some(&g), "batch"), Err(Error::Fenced));
        }
    }

    #[test]
    fn foreign_claim_ticket_and_changed_replay_do_not_reopen_a_read() {
        let s = scope(); let g = grant(); let mut l = Ledger::new(g.clone()); let calls = two();
        l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls).unwrap();
        let mut changed = calls.clone();
        changed.reverse();
        assert_eq!(l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &changed), Err(Error::Conflict));
        assert_eq!(l.admit(&s, Some(&g), "batch", Finish::Truncated, &calls), Err(Error::Conflict));
        let claim = l.claim_next(&s, Some(&g), "batch").unwrap().unwrap();

        // A separately constructed ledger is not an authoritative replay
        // path. It cannot settle a claim ticket minted by the first ledger.
        let mut foreign = Ledger::new(g.clone());
        foreign.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls).unwrap();
        assert_eq!(foreign.finish(&s, Some(&g), claim, Outcome::Read(vec![1, 2, 3])), Err(Error::Conflict));
        assert_eq!(statuses(&foreign, &s, "batch"), [Status::Ready, Status::Ready]);
        assert_eq!(statuses(&l, &s, "batch"), [Status::Claimed, Status::Ready]);
        assert!(matches!(l.claim_next(&s, Some(&g), "batch"), Err(Error::Busy)));
        l.stop(&s).unwrap();
        assert_eq!(statuses(&l, &s, "batch"), [Status::Uncertain, Status::Cancelled]);
    }

    #[test]
    fn fixture_scope_and_catalog_require_exact_positive_bounded_keys() {
        assert!(matches!(Scope::new("owner", "project", "turn", "attempt", 0, 7), Err(Error::Invalid)));
        assert!(matches!(Scope::new("owner", "project", "turn", "attempt", 1, u64::MAX), Err(Error::Invalid)));
        let s = scope();
        for resources in [
            vec![],
            vec![("fixture_key", 1), ("fixture_key", 2)],
            vec![("../fixture", 1)],
            vec![("fixture:key", 1)],
            vec![("fixture_key", MAX_RESOURCE_BYTES + 1)],
        ] {
            assert!(matches!(FixtureGrant::new(s.clone(), &resources), Err(Error::Invalid)));
        }
        let g = FixtureGrant::new(s.clone(), &[("fixture_key", 1)]).unwrap();
        let mut l = Ledger::new(g.clone());
        let wrong_epoch = FixtureGrant::new(
            Scope::new("fixture-owner", "fixture-project", "turn", "attempt", 3, 8).unwrap(),
            &[("fixture_key", 1)],
        ).unwrap();
        let calls = vec![call(CallId::Number(1), 0, 1)];
        assert_eq!(l.admit(&s, Some(&wrong_epoch), "batch", Finish::CompleteToolCalls, &calls), Err(Error::Denied));
        assert_eq!(l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls), Err(Error::Fenced));
        assert!(l.batches.is_empty());
    }

    #[test]
    fn failed_or_short_read_and_post_completion_revocation_never_publish() {
        for result in [Outcome::Failed, Outcome::Read(vec![1, 2])] {
            let s = scope(); let g = grant(); let mut l = Ledger::new(g.clone()); let calls = two();
            l.admit(&s, Some(&g), "batch", Finish::CompleteToolCalls, &calls).unwrap();
            let claim = l.claim_next(&s, Some(&g), "batch").unwrap().unwrap();
            assert_eq!(l.finish(&s, Some(&g), claim, result), Err(Error::NotReady));
            assert_eq!(statuses(&l, &s, "batch"), [Status::Failed, Status::Cancelled]);
            assert_eq!(l.results(&s, Some(&g), "batch"), Err(Error::Fenced));
        }
        let s = scope(); let g = grant(); let mut l = Ledger::new(g.clone());
        l.admit(&s, Some(&g), "one", Finish::CompleteToolCalls, &[two()[0].clone()]).unwrap();
        let claim = l.claim_next(&s, Some(&g), "one").unwrap().unwrap();
        l.finish(&s, Some(&g), claim, Outcome::Read(vec![1, 2, 3])).unwrap();
        assert_eq!(l.results(&s, None, "one"), Err(Error::Denied));
        assert_eq!(statuses(&l, &s, "one"), [Status::Completed]);
        assert_eq!(l.results(&s, Some(&g), "one"), Err(Error::Fenced));
    }
}
