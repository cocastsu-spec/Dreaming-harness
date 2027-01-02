//! Private staged Store ledger for owner-reviewed unsent intents only.
//! No host caller, authorization, launch, dispatcher, consumed state, or
//! native History adapter. A supplied root/binding witness is a negative
//! equality check, not proof of physical custody or a terminal predecessor.
//! Ordinary Store::open and chat_write never touch this optional table.
#![allow(dead_code)] // This private stage has no runtime caller.

use super::{schema_guard as guard, Error, Result, Store};
use rusqlite::{params, types::ValueRef, Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

// This private stage has its own bounded policy; it is not the existing
// general chat size limit. No history eviction or automatic epoch reset.
const MAX_BYTES: usize = 256 * 1024;
const MAX_CHAT_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_PENDING: usize = 4;
const MAX_KEY: usize = 128;
const MAX_BODY: usize = 4096;
const MAX_CATALOG: usize = 256;
const MAX_TEMP_CATALOG: usize = 64;
const CHAT_DDL: &str = "CREATE TABLE chat (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                state BLOB NOT NULL
            ) STRICT";
const BOX_DDL: &str = "CREATE TABLE direct_outbox_v1 (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    state BLOB NOT NULL CHECK(length(state) BETWEEN 1 AND 262144)
) STRICT";
const BOX_NAME: &str = "direct_outbox_v1";

type Hash = [u8; 32];

fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

fn token(value: &str, cap: usize) -> bool {
    !value.trim().is_empty() && value.len() <= cap && !value.contains('\0')
}

struct Scope<'a> {
    project: &'a str,
    owner: &'a str,
    // Supplied by a future trusted, separately reviewed host.
    root_witness: Hash,
}

fn scope_key(db: &Connection, scope: &Scope<'_>) -> Result<Hash> {
    if !token(scope.project, 4096) || !token(scope.owner, 4096)
        || scope.root_witness == [0; 32]
    {
        return Err(Error::Invalid);
    }
    let (project, owner) = guard::workspace_identity(db)?;
    if project != scope.project || owner != scope.owner {
        return Err(Error::Conflict);
    }
    Ok(hash(&serde_json::to_vec(&(
        "direct-outbox-scope-v1", project, owner, scope.root_witness,
    ))?))
}

fn no_attached(db: &Connection) -> Result<()> {
    let mut stmt = db.prepare("PRAGMA database_list")?;
    let mut rows = stmt.query([])?;
    let (mut main, mut temp) = (false, false);
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        match (seq, guard::bounded_text(row.get_ref(1)?, 16)?) {
            (0, "main") if !main => main = true,
            (1, "temp") if !temp => temp = true,
            _ => return Err(Error::Invalid),
        }
    }
    if !main { return Err(Error::Invalid); }
    Ok(())
}

fn relevant(name: &str) -> bool {
    name.eq_ignore_ascii_case("chat") || name.eq_ignore_ascii_case(BOX_NAME)
}

// Pre-bound catalog scan, including arbitrary aliases of either fixed name.
// A TEMP shadow is harmless to the new main-qualified operations, but a
// TEMP trigger on main.chat can still run, so reject ALL TEMP triggers.
fn catalog(db: &Connection, temporary: bool) -> Result<usize> {
    let mut stmt = db.prepare(if temporary {
        "SELECT type,name,tbl_name FROM temp.sqlite_schema LIMIT 65"
    } else {
        "SELECT type,name,tbl_name FROM main.sqlite_schema LIMIT 257"
    })?;
    let mut rows = stmt.query([])?;
    let mut n = 0;
    let cap = if temporary { MAX_TEMP_CATALOG } else { MAX_CATALOG };
    while let Some(row) = rows.next()? {
        if n == cap { return Err(Error::Invalid); }
        n += 1;
        let kind = guard::bounded_text(row.get_ref(0)?, 16)?;
        let name = guard::bounded_text(row.get_ref(1)?, 4096)?;
        let table = guard::bounded_text(row.get_ref(2)?, 4096)?;
        if !matches!(kind, "table" | "index" | "view")
            || !token(name, 4096) || !token(table, 4096)
        {
            return Err(Error::Invalid);
        }
        if temporary {
            if name.eq_ignore_ascii_case(BOX_NAME) || table.eq_ignore_ascii_case(BOX_NAME) {
                return Err(Error::Invalid);
            }
        } else {
            if relevant(name) && (kind != "table" || !matches!(name, "chat" | BOX_NAME)) {
                return Err(Error::Invalid);
            }
            // There are no extra indexes in either canonical singleton DDL.
            if kind == "index" && relevant(table) { return Err(Error::Invalid); }
        }
    }
    Ok(n)
}

fn schema(db: &Connection) -> Result<bool> {
    no_attached(db)?;
    let n = catalog(db, false)?;
    catalog(db, true)?;
    guard::reject_main_triggers(db)?;
    if guard::schema_matches(db, "chat", CHAT_DDL)? != Some(true) {
        return Err(Error::Invalid);
    }
    let present = match guard::schema_matches(db, BOX_NAME, BOX_DDL)? {
        Some(true) => true,
        None => false,
        Some(false) => return Err(Error::Invalid),
    };
    let missing = usize::from(!present);
    if n.checked_add(missing).is_none_or(|n| n > MAX_CATALOG) {
        return Err(Error::Invalid);
    }
    let tables = guard::inspect_main_foreign_keys(db, |edge| {
        // Neither exact singleton has an outbound edge or may be a parent.
        if relevant(edge.source) || relevant(edge.target) {
            Err(Error::Invalid)
        } else {
            Ok(())
        }
    })?;
    guard::projected_capacity(tables, missing)?;
    Ok(present)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Shape {
    NonNullJson,
    Null,
    Malformed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum ChatAnchor {
    Missing,
    Oversized { bytes: u64 },
    Blob { bytes: u64, digest: Hash, shape: Shape },
}

impl ChatAnchor {
    fn candidate(self) -> bool {
        matches!(self, Self::Blob { bytes, shape: Shape::NonNullJson, .. }
            if bytes > 0 && bytes <= MAX_CHAT_BYTES as u64)
    }
}

// Distinct Missing vs present bytes, including JSON null and malformed
// BLOB. Never treats a digest or JSON shape as native History eligibility.
fn chat_anchor(db: &Connection) -> Result<ChatAnchor> {
    // Query type/length before selecting the BLOB at all. A legacy large
    // chat remains unavailable for new enqueue but does not hide an owned
    // ledger or prevent cancellation. Check multiplicity even for oversized.
    let bytes = {
        let mut stmt = db.prepare("SELECT singleton,typeof(state),length(state) FROM main.chat LIMIT 2")?;
        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else { return Ok(ChatAnchor::Missing); };
        if row.get::<_, i64>(0)? != 1 || guard::bounded_text(row.get_ref(1)?, 16)? != "blob" {
            return Err(Error::Invalid);
        }
        let bytes = u64::try_from(row.get::<_, i64>(2)?).map_err(|_| Error::Invalid)?;
        if rows.next()?.is_some() { return Err(Error::Invalid); }
        bytes
    };
    if bytes > MAX_CHAT_BYTES as u64 { return Ok(ChatAnchor::Oversized { bytes }); }
    // Same owned Immediate transaction. Read exact bytes, not normalized JSON.
    let mut stmt = db.prepare("SELECT state FROM main.chat WHERE singleton=1 LIMIT 2")?;
    let mut rows = stmt.query([])?;
    let row = rows.next()?.ok_or(Error::Invalid)?;
    let ValueRef::Blob(raw) = row.get_ref(0)? else { return Err(Error::Invalid); };
    if raw.len() as u64 != bytes { return Err(Error::Invalid); }
    let shape = if serde_json::from_slice::<serde::de::IgnoredAny>(raw).is_err() {
        Shape::Malformed
    } else if raw.iter().copied().filter(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        .eq(b"null".iter().copied())
    {
        Shape::Null
    } else {
        Shape::NonNullJson
    };
    let mut digest = Sha256::new();
    digest.update(b"direct-outbox-chat-blob-v1\0");
    digest.update(bytes.to_le_bytes());
    digest.update(raw);
    let value = ChatAnchor::Blob { bytes, digest: digest.finalize().into(), shape };
    if rows.next()?.is_some() { return Err(Error::Invalid); }
    Ok(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    incarnation: [u8; 16],
    revision: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Expected {
    Absent,
    Current(Stamp),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    thread: String,         // internal ordinary thread key
    predecessor: Hash,      // non-secret opaque binding witnesses, not grants
    session_binding: Hash,
    route_binding: Hash,
    anchor: ChatAnchor,
    text: String,
}

impl Pending {
    fn valid(&self) -> bool {
        token(&self.thread, MAX_KEY) && token(&self.text, MAX_BODY)
            && self.predecessor != [0; 32] && self.session_binding != [0; 32]
            && self.route_binding != [0; 32] && self.anchor.candidate()
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    digest: Hash,
    revision: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancellation {
    key: String,
    receipt: Receipt,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Stage {
    Pending(Pending),
    Cancelled(Cancellation),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    key: String,
    accepted: Receipt,
    stage: Stage,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u8,
    scope: Hash,
    stamp: Stamp,
    entries: Vec<Entry>,
}

fn reserve_revisions(revision: i64, pending: usize) -> Result<()> {
    if revision <= 0 || revision.checked_add(i64::try_from(pending).map_err(|_| Error::Invalid)?).is_none() {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl Ledger {
    fn pending_count(&self) -> usize {
        self.entries.iter().filter(|e| matches!(e.stage, Stage::Pending(_))).count()
    }

    // Validate all records before serialization; every transition in S1
    // has exactly one durable receipt and increments revision once.
    fn encoded(&self, expected_scope: Hash) -> Result<Vec<u8>> {
        if self.version != 1 || expected_scope == [0; 32] || self.scope != expected_scope
            || self.stamp.incarnation == [0; 16] || self.entries.is_empty()
            || self.entries.len() > MAX_ENTRIES
        {
            return Err(Error::Invalid);
        }
        let mut keys = BTreeSet::new();
        let mut revisions = BTreeSet::new();
        let mut threads = BTreeSet::new();
        let mut previous = 0;
        for e in &self.entries {
            if !token(&e.key, MAX_KEY) || !keys.insert(e.key.as_str())
                || e.accepted.revision <= previous || e.accepted.revision > self.stamp.revision
                || !revisions.insert(e.accepted.revision)
            {
                return Err(Error::Invalid);
            }
            previous = e.accepted.revision;
            match &e.stage {
                Stage::Pending(p) => {
                    if !p.valid() || !threads.insert(p.thread.as_str()) {
                        return Err(Error::Invalid);
                    }
                }
                Stage::Cancelled(c) => {
                    if !token(&c.key, MAX_KEY) || !keys.insert(c.key.as_str())
                        || c.receipt.revision <= e.accepted.revision
                        || c.receipt.revision > self.stamp.revision
                        || !revisions.insert(c.receipt.revision)
                    {
                        return Err(Error::Invalid);
                    }
                }
            }
        }
        if threads.len() > MAX_PENDING || keys.len() > 2 * MAX_ENTRIES
            || revisions.len() as i64 != self.stamp.revision
        {
            return Err(Error::Invalid);
        }
        reserve_revisions(self.stamp.revision, threads.len())?;

        // Reserve the exact maximum-width cancellation variant for each
        // pending record. A byte of control text can require 6 JSON bytes,
        // each hash byte is at most 3 decimal digits, each positive i64
        // is at most 19 digits. No caller-provided reservation or eviction.
        // Terminal replacement keeps the original enqueue receipt/key.
        let bytes = serde_json::to_vec(self)?;
        if self.reserved_len(&bytes)? > MAX_BYTES { return Err(Error::Invalid); }
        Ok(bytes)
    }

    // Called after structural validation, and by the bounded synthetic
    // byte-limit oracle to distinguish sizing failure from a shape error.
    fn reserved_len(&self, bytes: &[u8]) -> Result<usize> {
        let mut reserved = bytes.len().checked_add(
            19usize.checked_sub(self.stamp.revision.to_string().len()).ok_or(Error::Invalid)?
        ).ok_or(Error::Invalid)?;
        for e in &self.entries {
            if matches!(e.stage, Stage::Pending(_)) {
                let terminal_max = Entry {
                    key: e.key.clone(), accepted: e.accepted,
                    stage: Stage::Cancelled(Cancellation {
                        key: "\u{1}".repeat(MAX_KEY),
                        receipt: Receipt { digest: [255; 32], revision: i64::MAX },
                    }),
                };
                let extra = serde_json::to_vec(&terminal_max)?.len()
                    .saturating_sub(serde_json::to_vec(e)?.len());
                reserved = reserved.checked_add(extra).ok_or(Error::Invalid)?;
            }
        }
        Ok(reserved)
    }
}

struct Stored {
    old: Vec<u8>,
    ledger: Ledger,
}

// Bound the stored BLOB before selecting it. In the metadata query, SQLite
// can inspect a BLOB length without materializing the BLOB; do not evaluate
// length on a corrupt non-BLOB value.
fn ledger_blob_len(db: &Connection) -> Result<usize> {
    let mut stmt = db.prepare(
        "SELECT singleton,typeof(state),CASE WHEN typeof(state)='blob' THEN length(state) END
         FROM main.direct_outbox_v1 LIMIT 2",
    )?;
    let mut rows = stmt.query([])?;
    let row = rows.next()?.ok_or(Error::Invalid)?;
    if row.get::<_, i64>(0)? != 1 || guard::bounded_text(row.get_ref(1)?, 16)? != "blob" {
        return Err(Error::Invalid);
    }
    let len = usize::try_from(row.get::<_, i64>(2)?).map_err(|_| Error::Invalid)?;
    if !(1..=MAX_BYTES).contains(&len) || rows.next()?.is_some() {
        return Err(Error::Invalid);
    }
    Ok(len)
}

fn load(tx: &Transaction<'_>, present: bool, scope: Hash) -> Result<Option<Stored>> {
    if !present { return Ok(None); }
    // All callers hold the same owned Immediate transaction across the
    // metadata and payload reads. Still recheck the raw singleton and type,
    // exact prefetched length and multiplicity before decoding.
    let len = ledger_blob_len(tx)?;
    let mut stmt = tx.prepare("SELECT singleton,state FROM main.direct_outbox_v1 LIMIT 2")?;
    let mut rows = stmt.query([])?;
    let row = rows.next()?.ok_or(Error::Invalid)?;
    if row.get::<_, i64>(0)? != 1 { return Err(Error::Invalid); }
    let ValueRef::Blob(bytes) = row.get_ref(1)? else { return Err(Error::Invalid); };
    if bytes.len() != len { return Err(Error::Invalid); }
    let old = bytes.to_vec();
    if rows.next()?.is_some() { return Err(Error::Invalid); }
    let ledger: Ledger = serde_json::from_slice(&old)?;
    // Only canonical versioned snapshots written by this stage are accepted.
    if ledger.encoded(scope)? != old { return Err(Error::Invalid); }
    Ok(Some(Stored { old, ledger }))
}

struct Readback {
    anchor: ChatAnchor,
    ledger: Option<Ledger>,
}

fn read(store: &mut Store, scope: &Scope<'_>) -> Result<Readback> {
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let scope = scope_key(&tx, scope)?;
    let present = schema(&tx)?;
    let ledger = load(&tx, present, scope)?.map(|s| s.ledger);
    let anchor = chat_anchor(&tx)?;
    Ok(Readback { anchor, ledger }) // drops read transaction; no DDL
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Enqueue,
    Cancel,
}

#[derive(Debug, PartialEq, Eq)]
enum Applied {
    New { operation: Operation, revision: i64 },
    Duplicate { operation: Operation, revision: i64 },
}

// The exact S1 digest domains and tuple order are shared by the original
// mutations and the staged read-only previous-receipt lookup.
fn enqueue_digest(scope: Hash, expected: Expected, key: &str, pending: &Pending) -> Result<Hash> {
    Ok(hash(&serde_json::to_vec(&("direct-outbox-enqueue-v1", scope, expected, key, pending))?))
}

fn cancel_digest(scope: Hash, expected: Stamp, key: &str, intent: &str) -> Result<Hash> {
    Ok(hash(&serde_json::to_vec(&("direct-outbox-cancel-v1", scope, expected, key, intent))?))
}

// Scope was checked and ledger validated first. Historical receipt equality
// precedes fresh revision/anchor checks. This matcher never changes a snapshot.
fn exact_receipt<'a>(ledger: &'a Ledger, key: &str, operation: Operation, digest: Hash)
    -> Result<Option<(&'a Entry, Receipt)>>
{
    for entry in &ledger.entries {
        let mut saved = None;
        if entry.key == key {
            saved = Some((Operation::Enqueue, entry.accepted));
        } else if let Stage::Cancelled(c) = &entry.stage {
            if c.key == key {
                saved = Some((Operation::Cancel, c.receipt));
            }
        }
        if let Some((op, receipt)) = saved {
            return if operation == op && digest == receipt.digest {
                Ok(Some((entry, receipt)))
            } else {
                Err(Error::Conflict)
            };
        }
    }
    Ok(None)
}

fn replay(ledger: &Ledger, key: &str, operation: Operation, digest: Hash) -> Result<Option<Applied>> {
    Ok(exact_receipt(ledger, key, operation, digest)?
        .map(|(_, receipt)| Applied::Duplicate { operation, revision: receipt.revision }))
}

// A future trusted host must retain the original typed operation, not just
// the receipt key or a digest. The historical stamp is an input to the
// original digest, never the current revision precondition for this read.
enum PreviousOperation<'a> {
    Enqueue { expected: Expected, key: &'a str, pending: &'a Pending },
    Cancel { expected: Stamp, key: &'a str, intent: &'a str },
}

#[derive(Debug, PartialEq, Eq)]
struct PreviousReceipt {
    operation: Operation,
    historical_revision: i64,
    current_stamp: Stamp,
}

// Private staged read-only recovery. This does not attest physical custody,
// authorize, grant, or say that the intent is still pending. The caller must
// prove current owner/root scope independently. None or any error is not
// proof of a rollback; an expired or lost original memo means no lookup,
// no reconstruction from current state and no retry of a mutation.
fn previous_receipt(
    store: &mut Store, scope: &Scope<'_>, original: PreviousOperation<'_>,
) -> Result<Option<PreviousReceipt>> {
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let scope = scope_key(&tx, scope)?;
    let present = schema(&tx)?;
    let (key, operation, digest, expected, intent) = match original {
        PreviousOperation::Enqueue { expected, key, pending } => {
            if !token(key, MAX_KEY) || !pending.valid() { return Err(Error::Invalid); }
            (key, Operation::Enqueue, enqueue_digest(scope, expected, key, pending)?, expected, key)
        }
        PreviousOperation::Cancel { expected, key, intent } => {
            if !token(key, MAX_KEY) || !token(intent, MAX_KEY) { return Err(Error::Invalid); }
            (key, Operation::Cancel, cancel_digest(scope, expected, key, intent)?, Expected::Current(expected), intent)
        }
    };
    // Reject a malformed original stamp even on an absent ledger or key.
    // This positive expected+1 is historical, not a new mutation revision.
    let (historical_revision, incarnation) = match expected {
        Expected::Absent => (1, None),
        Expected::Current(stamp) => {
            if stamp.revision <= 0 || stamp.incarnation == [0; 16] {
                return Err(Error::Invalid);
            }
            (stamp.revision.checked_add(1).ok_or(Error::Invalid)?, Some(stamp.incarnation))
        }
    };
    let Some(stored) = load(&tx, present, scope)? else { return Ok(None); };
    let Some((entry, receipt)) = exact_receipt(&stored.ledger, key, operation, digest)? else {
        return Ok(None);
    };
    // A canonical ledger has continuous unique receipt ordinals, but this
    // alone does not bind a matched digest to its original transition or
    // cancellation target. Do not change the original mutation replay.
    if incarnation.is_some_and(|epoch| epoch != stored.ledger.stamp.incarnation)
        || receipt.revision != historical_revision || entry.key != intent
    {
        return Err(Error::Conflict);
    }
    Ok(Some(PreviousReceipt {
        operation,
        historical_revision: receipt.revision,
        current_stamp: stored.ledger.stamp,
    })) // drops read transaction; no new receipt, DDL or commit
}

fn fresh_incarnation(db: &Connection) -> Result<[u8; 16]> {
    let v = db.query_row("SELECT randomblob(16)", [], |r| r.get::<_, Vec<u8>>(0))?;
    let incarnation: [u8; 16] = v.try_into().map_err(|_| Error::Invalid)?;
    if incarnation == [0; 16] { return Err(Error::Invalid); }
    Ok(incarnation)
}

// State-only singleton. The CAS is exact old BLOB equality, not SQL columns
// for typed incarnation/revision. The outer Immediate transaction owns commit.
fn write(tx: &Transaction<'_>, old: Option<&[u8]>, ledger: &Ledger, scope: Hash) -> Result<()> {
    let bytes = ledger.encoded(scope)?;
    let n = if let Some(old) = old {
        tx.execute("UPDATE main.direct_outbox_v1 SET state=?1
            WHERE singleton=1 AND typeof(state)='blob' AND state=?2", params![bytes, old])?
    } else {
        // Only enqueue_tx reaches the None case. Read/open never install it.
        guard::install_table(tx, BOX_NAME, BOX_DDL)?;
        tx.execute("INSERT INTO main.direct_outbox_v1(singleton,state) VALUES(1,?1)", [bytes])?
    };
    if n != 1 { return Err(Error::Conflict); }
    Ok(())
}

fn enqueue_tx(
    tx: &Transaction<'_>, scope: &Scope<'_>, expected: Expected, key: &str, pending: &Pending,
) -> Result<Applied> {
    if !token(key, MAX_KEY) || !pending.valid() { return Err(Error::Invalid); }
    let scope = scope_key(tx, scope)?;
    let present = schema(tx)?;
    let stored = load(tx, present, scope)?;
    let digest = enqueue_digest(scope, expected, key, pending)?;
    if let Some(s) = &stored {
        if let Some(result) = replay(&s.ledger, key, Operation::Enqueue, digest)? {
            return Ok(result);
        }
    }
    // Never infer a valid terminal predecessor from the BLOB itself.
    // This is only an exact current negative comparison, including old
    // binaries that changed chat without touching this separate ledger.
    if chat_anchor(tx)? != pending.anchor { return Err(Error::Conflict); }
    let (old, mut ledger) = match (expected, stored) {
        (Expected::Absent, None) => (None, Ledger {
            version: 1, scope,
            stamp: Stamp { incarnation: fresh_incarnation(tx)?, revision: 0 },
            entries: Vec::new(),
        }),
        (Expected::Current(stamp), Some(s)) if stamp == s.ledger.stamp =>
            (Some(s.old), s.ledger),
        _ => return Err(Error::Conflict),
    };
    if ledger.entries.len() >= MAX_ENTRIES || ledger.pending_count() >= MAX_PENDING
        || ledger.entries.iter().any(|e| matches!(&e.stage,
            Stage::Pending(p) if p.thread == pending.thread))
    {
        return Err(Error::Conflict);
    }
    let revision = ledger.stamp.revision.checked_add(1).ok_or(Error::Conflict)?;
    let pending_count = ledger.pending_count().checked_add(1).ok_or(Error::Invalid)?;
    reserve_revisions(revision, pending_count)?;
    ledger.entries.push(Entry {
        key: key.to_owned(), accepted: Receipt { digest, revision },
        stage: Stage::Pending(pending.clone()),
    });
    ledger.stamp.revision = revision;
    write(tx, old.as_deref(), &ledger, scope)?;
    Ok(Applied::New { operation: Operation::Enqueue, revision })
}

fn enqueue(
    store: &mut Store, scope: &Scope<'_>, expected: Expected, key: &str, pending: &Pending,
) -> Result<Applied> {
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = enqueue_tx(&tx, scope, expected, key, pending)?;
    if matches!(result, Applied::New { .. }) { tx.commit()?; }
    Ok(result)
}

fn cancel_tx(
    tx: &Transaction<'_>, scope: &Scope<'_>, expected: Stamp, key: &str, intent: &str,
) -> Result<Applied> {
    if !token(key, MAX_KEY) || !token(intent, MAX_KEY) { return Err(Error::Invalid); }
    let scope = scope_key(tx, scope)?;
    let present = schema(tx)?;
    let Stored { old, mut ledger } = load(tx, present, scope)?.ok_or(Error::Conflict)?;
    let digest = cancel_digest(scope, expected, key, intent)?;
    if let Some(result) = replay(&ledger, key, Operation::Cancel, digest)? {
        return Ok(result);
    }
    if expected != ledger.stamp { return Err(Error::Conflict); }
    let revision = ledger.stamp.revision.checked_add(1).ok_or(Error::Conflict)?;
    let entry = ledger.entries.iter_mut().find(|e| e.key == intent
        && matches!(e.stage, Stage::Pending(_))).ok_or(Error::Conflict)?;
    // Cancels only this stored unsent intent. No chat read/write/Stop;
    // a stale/invalid chat document must not require rebind to retire it.
    entry.stage = Stage::Cancelled(Cancellation {
        key: key.to_owned(), receipt: Receipt { digest, revision },
    });
    ledger.stamp.revision = revision;
    write(tx, Some(&old), &ledger, scope)?;
    Ok(Applied::New { operation: Operation::Cancel, revision })
}

fn cancel(
    store: &mut Store, scope: &Scope<'_>, expected: Stamp, key: &str, intent: &str,
) -> Result<Applied> {
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = cancel_tx(&tx, scope, expected, key, intent)?;
    if matches!(result, Applied::New { .. }) { tx.commit()?; }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCOPE: Scope<'static> = Scope {
        project: "fixture-project", owner: "fixture-owner", root_witness: [7; 32],
    };

    fn open(path: &std::path::Path) -> Store {
        Store::open(path, SCOPE.project, SCOPE.owner).unwrap()
    }

    fn fresh() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open(dir.path());
        store.chat_write(&vec!["recorded"]).unwrap();
        assert_eq!(store.mutate("fixture", "seed", &1,
            |state: &mut super::super::Snapshot<Vec<String>>, _| {
                state.state.push("unchanged".into());
                Ok(())
            }).unwrap(), super::super::Replay::New(1));
        (dir, store)
    }

    fn pending(store: &Store, thread: &str) -> Pending {
        Pending {
            thread: thread.into(), predecessor: [1; 32], session_binding: [2; 32],
            route_binding: [3; 32], anchor: chat_anchor(&store.db).unwrap(),
            text: "chờ 🦀".into(),
        }
    }

    fn raw(store: &Store) -> (Vec<u8>, Option<Vec<u8>>) {
        let chat = store.db.query_row("SELECT state FROM main.chat WHERE singleton=1",
            [], |r| r.get::<_, Vec<u8>>(0)).unwrap();
        let ledger = if guard::schema_matches(&store.db, BOX_NAME, BOX_DDL).unwrap() == Some(true) {
            Some(store.db.query_row("SELECT state FROM main.direct_outbox_v1 WHERE singleton=1",
                [], |r| r.get::<_, Vec<u8>>(0)).unwrap())
        } else { None };
        (chat, ledger)
    }

    fn unrelated(store: &Store) -> ((i64, Vec<u8>), Vec<(String, String, Vec<u8>, i64)>) {
        let workspace = store.db.query_row("SELECT revision,state FROM main.workspace",
            [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        let mut q=store.db.prepare("SELECT actor,request,digest,revision FROM main.receipts ORDER BY rowid").unwrap();
        let receipts=q.query_map([],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))
            .unwrap().collect::<rusqlite::Result<_>>().unwrap();
        (workspace,receipts)
    }

    fn stamp(store: &mut Store) -> Stamp {
        read(store, &SCOPE).unwrap().ledger.unwrap().stamp
    }

    fn new_enq(store: &mut Store, expected: Expected, key: &str, p: &Pending, revision: i64) {
        assert_eq!(enqueue(store, &SCOPE, expected, key, p).unwrap(),
            Applied::New { operation: Operation::Enqueue, revision });
    }

    fn new_cancel(store: &mut Store, expected: Stamp, key: &str, intent: &str, revision: i64) {
        assert_eq!(cancel(store, &SCOPE, expected, key, intent).unwrap(),
            Applied::New { operation: Operation::Cancel, revision });
    }

    // Observer only for these bounded disposable fixtures, not a product
    // schema/DB reader. Compare raw chat, ledger, workspace, receipts and DDL.
    fn receipt_fixture_schema(store: &Store) -> Vec<(String, String, String, String, Option<String>)> {
        let mut q = store.db.prepare(
            "SELECT 'main',type,name,tbl_name,sql FROM main.sqlite_schema
             UNION ALL SELECT 'temp',type,name,tbl_name,sql FROM temp.sqlite_schema
             ORDER BY 1,2,3"
        ).unwrap();
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap().collect::<rusqlite::Result<_>>().unwrap();
        rows
    }

    #[test]
    fn previous_receipt_absent_or_fresh_key_never_admits_an_intent() {
        let (_dir, mut store) = fresh();
        let a = pending(&store, "a");
        let before = (raw(&store), unrelated(&store), receipt_fixture_schema(&store));
        assert_eq!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
            expected: Expected::Absent, key: "a", pending: &a,
        }).unwrap(), None);
        assert_eq!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
            expected: Stamp { incarnation: [1;16], revision: 1 }, key: "c", intent: "a",
        }).unwrap(), None);
        let malformed = [
            Stamp { incarnation: [0;16], revision: 1 },
            Stamp { incarnation: [1;16], revision: 0 },
            Stamp { incarnation: [1;16], revision: -1 },
            Stamp { incarnation: [1;16], revision: i64::MAX },
        ];
        for expected in malformed {
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                expected: Expected::Current(expected), key: "a", pending: &a,
            }), Err(Error::Invalid)));
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                expected, key: "c", intent: "a",
            }), Err(Error::Invalid)));
        }
        assert_eq!((raw(&store), unrelated(&store), receipt_fixture_schema(&store)), before);
        new_enq(&mut store, Expected::Absent, "a", &a, 1);
        let current = stamp(&mut store);
        let b = pending(&store, "b");
        let before = (raw(&store), unrelated(&store), receipt_fixture_schema(&store));
        // Both fresh operations would be admissible through their mutation
        // methods; a lookup must not create either receipt or change state.
        assert_eq!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
            expected: Expected::Current(current), key: "b", pending: &b,
        }).unwrap(), None);
        assert_eq!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
            expected: current, key: "c", intent: "a",
        }).unwrap(), None);
        for expected in malformed {
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                expected: Expected::Current(expected), key: "b", pending: &b,
            }), Err(Error::Invalid)));
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                expected, key: "c", intent: "a",
            }), Err(Error::Invalid)));
        }
        assert_eq!((raw(&store), unrelated(&store), receipt_fixture_schema(&store)), before);
    }

    #[test]
    fn previous_receipt_lost_ack_reopen_exact_historical_and_current_stamp_distinct() {
        let (dir, mut store) = fresh();
        let a = pending(&store, "same-thread");
        new_enq(&mut store, Expected::Absent, "a", &a, 1);
        let a_stamp = stamp(&mut store);
        new_cancel(&mut store, a_stamp, "a-cancel", "a", 2);
        let cancelled_stamp = stamp(&mut store);
        let b = pending(&store, "same-thread");
        new_enq(&mut store, Expected::Current(cancelled_stamp), "b", &b, 3);
        let current = stamp(&mut store);
        // Independent literal S1 wire oracle: do not compare just the new
        // shared helper against itself. The cancelled entry lost its body.
        let ledger = read(&mut store, &SCOPE).unwrap().ledger.unwrap();
        let scope = ledger.scope;
        assert_eq!(ledger.entries[0].accepted.digest,
            hash(&serde_json::to_vec(&("direct-outbox-enqueue-v1", scope, Expected::Absent, "a", &a)).unwrap()));
        let Stage::Cancelled(c) = &ledger.entries[0].stage else { panic!("cancelled expected"); };
        assert_eq!(c.receipt.digest,
            hash(&serde_json::to_vec(&("direct-outbox-cancel-v1", scope, a_stamp, "a-cancel", "a")).unwrap()));
        assert_eq!(ledger.entries[1].accepted.digest,
            hash(&serde_json::to_vec(&("direct-outbox-enqueue-v1", scope,
                Expected::Current(cancelled_stamp), "b", &b)).unwrap()));
        // Legitimate old writer advances chat without changing ledger.
        store.chat_write(&vec!["x".repeat(MAX_CHAT_BYTES)]).unwrap();
        let before = (raw(&store), unrelated(&store), receipt_fixture_schema(&store));
        assert!(before.0.0.len() > MAX_CHAT_BYTES);
        drop(store);
        let mut store = open(dir.path());
        assert_eq!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
            expected: Expected::Absent, key: "a", pending: &a,
        }).unwrap(), Some(PreviousReceipt {
            operation: Operation::Enqueue, historical_revision: 1, current_stamp: current,
        }));
        assert_eq!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
            expected: a_stamp, key: "a-cancel", intent: "a",
        }).unwrap(), Some(PreviousReceipt {
            operation: Operation::Cancel, historical_revision: 2, current_stamp: current,
        }));
        assert_eq!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
            expected: Expected::Current(cancelled_stamp), key: "b", pending: &b,
        }).unwrap(), Some(PreviousReceipt {
            operation: Operation::Enqueue, historical_revision: 3, current_stamp: current,
        }));
        assert_eq!((raw(&store), unrelated(&store), receipt_fixture_schema(&store)), before);
    }

    #[test]
    fn previous_receipt_wrong_original_fields_scope_or_verb_never_confirm() {
        let (_dir, mut store) = fresh();
        let a = pending(&store, "a");
        new_enq(&mut store, Expected::Absent, "a", &a, 1);
        let a_stamp = stamp(&mut store);
        new_cancel(&mut store, a_stamp, "c", "a", 2);
        let current = stamp(&mut store);
        let before = (raw(&store), unrelated(&store), receipt_fixture_schema(&store));
        // Each independently changed field is still a valid shape.
        let mut changed = Vec::new();
        for i in 0..6 {
            let mut p = a.clone();
            match i {
                0 => p.text.push('!'),
                1 => p.thread.push('!'),
                2 => p.predecessor = [11;32],
                3 => p.session_binding = [12;32],
                4 => p.route_binding = [13;32],
                _ => p.anchor = ChatAnchor::Blob { bytes: 1, digest: [14;32], shape: Shape::NonNullJson },
            }
            assert!(p.valid());
            changed.push(p);
        }
        for p in &changed {
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                expected: Expected::Absent, key: "a", pending: p,
            }), Err(Error::Conflict)));
        }
        for original in [
            PreviousOperation::Enqueue { expected: Expected::Current(a_stamp), key: "a", pending: &a },
            PreviousOperation::Enqueue { expected: Expected::Absent, key: "c", pending: &a },
            PreviousOperation::Cancel { expected: a_stamp, key: "a", intent: "a" },
            PreviousOperation::Cancel { expected: current, key: "c", intent: "a" },
            PreviousOperation::Cancel { expected: a_stamp, key: "c", intent: "other" },
            PreviousOperation::Cancel { expected: Stamp { incarnation: [19;16], revision: a_stamp.revision }, key: "c", intent: "a" },
        ] {
            assert!(matches!(previous_receipt(&mut store, &SCOPE, original), Err(Error::Conflict)));
        }
        for scope in [
            Scope { project: "other", owner: SCOPE.owner, root_witness: SCOPE.root_witness },
            Scope { project: SCOPE.project, owner: "other", root_witness: SCOPE.root_witness },
            Scope { project: SCOPE.project, owner: SCOPE.owner, root_witness: [8;32] },
            Scope { project: SCOPE.project, owner: SCOPE.owner, root_witness: [0;32] },
        ] {
            assert!(previous_receipt(&mut store, &scope, PreviousOperation::Enqueue {
                expected: Expected::Absent, key: "a", pending: &a,
            }).is_err());
        }
        for bad in [" ".to_owned(), "x".repeat(MAX_KEY+1), "x\0y".to_owned()] {
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                expected: Expected::Absent, key: &bad, pending: &a,
            }), Err(Error::Invalid)));
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                expected: a_stamp, key: &bad, intent: "a",
            }), Err(Error::Invalid)));
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                expected: a_stamp, key: "c", intent: &bad,
            }), Err(Error::Invalid)));
        }
        for i in 0..10 {
            let mut p = a.clone();
            match i {
                0 => p.text = " ".into(),
                1 => p.text = "x".repeat(MAX_BODY+1),
                2 => p.text = "x\0y".into(),
                3 => p.thread = " ".into(),
                4 => p.thread = "x".repeat(MAX_KEY+1),
                5 => p.thread = "x\0y".into(),
                6 => p.predecessor = [0;32],
                7 => p.session_binding = [0;32],
                8 => p.route_binding = [0;32],
                _ => p.anchor = ChatAnchor::Missing,
            }
            assert!(!p.valid());
            assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                expected: Expected::Absent, key: "a", pending: &p,
            }), Err(Error::Invalid)));
        }
        assert_eq!((raw(&store), unrelated(&store), receipt_fixture_schema(&store)), before);
    }

    #[test]
    fn previous_receipt_guard_or_malformed_ledger_failure_never_resets() {
        let (_dir, mut store) = fresh();
        let a = pending(&store, "a");
        new_enq(&mut store, Expected::Absent, "a", &a, 1);
        store.db.execute_batch("CREATE TEMP TRIGGER fixture AFTER UPDATE ON main.chat BEGIN SELECT 1; END").unwrap();
        let before = (raw(&store), unrelated(&store), receipt_fixture_schema(&store));
        assert!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
            expected: Expected::Absent, key: "a", pending: &a,
        }).is_err());
        assert_eq!((raw(&store), unrelated(&store), receipt_fixture_schema(&store)), before);
        store.db.execute_batch("DROP TRIGGER temp.fixture").unwrap();
        store.db.execute("UPDATE main.direct_outbox_v1 SET state=?1", [b"{".as_slice()]).unwrap();
        let before = (raw(&store), unrelated(&store), receipt_fixture_schema(&store));
        assert!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
            expected: Expected::Absent, key: "a", pending: &a,
        }).is_err());
        assert_eq!((raw(&store), unrelated(&store), receipt_fixture_schema(&store)), before);

        // Independent synthetic canonical-but-misbound ledger: three
        // accepts then three cancels, all revisions 1..6. Existing S1
        // structural validation MUST accept each corruption below; reject
        // only because lookup binds the original transition and target.
        let (_dir, mut store) = fresh();
        let a = pending(&store, "a");
        let b = pending(&store, "b");
        let c = pending(&store, "c");
        new_enq(&mut store, Expected::Absent, "a", &a, 1);
        let s1 = stamp(&mut store);
        new_enq(&mut store, Expected::Current(s1), "b", &b, 2);
        let s2 = stamp(&mut store);
        new_enq(&mut store, Expected::Current(s2), "c", &c, 3);
        let s3 = stamp(&mut store);
        new_cancel(&mut store, s3, "ca", "a", 4);
        let s4 = stamp(&mut store);
        new_cancel(&mut store, s4, "cb", "b", 5);
        let s5 = stamp(&mut store);
        new_cancel(&mut store, s5, "cc", "c", 6);
        let good = raw(&store).1.unwrap();
        let scope = scope_key(&store.db, &SCOPE).unwrap();
        let current = stamp(&mut store);
        for case in 0..4 {
            let mut ledger: Ledger = serde_json::from_slice(&good).unwrap();
            match case {
                0 => {
                    // Exchange ordinals C accepted3 / A cancelled4.
                    ledger.entries[2].accepted.revision = 4;
                    let Stage::Cancelled(ca) = &mut ledger.entries[0].stage else { panic!() };
                    ca.receipt.revision = 3;
                }
                1 => {
                    // Exchange cancellation records (key + digest + rev)
                    // between A/B, leaving exact original ordinal intact.
                    let (a, b) = ledger.entries.split_at_mut(1);
                    std::mem::swap(&mut a[0].stage, &mut b[0].stage);
                }
                2 => {
                    // Incarnation changed; exact original Current digest
                    // and ordinal still match, but historical epoch differs.
                    ledger.stamp.incarnation = if current.incarnation == [7;16] { [8;16] } else { [7;16] };
                }
                _ => {
                    // Exchange accepted keys/digests A/B but leave numeric
                    // ordinals at 1,2. Original Absent receipt now lies at 2.
                    let (a, b) = ledger.entries.split_at_mut(1);
                    std::mem::swap(&mut a[0].key, &mut b[0].key);
                    std::mem::swap(&mut a[0].accepted.digest, &mut b[0].accepted.digest);
                }
            }
            let corrupted = ledger.encoded(scope).unwrap();
            assert_ne!(corrupted, good);
            store.db.execute("UPDATE main.direct_outbox_v1 SET state=?1", [&corrupted]).unwrap();
            // Validate through the same loader as production lookup,
            // not just the serializer; no rejection by unrelated guards.
            {
                let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
                assert!(schema(&tx).unwrap());
                assert!(load(&tx,true,scope).unwrap().is_some());
            }
            let before = (raw(&store), unrelated(&store), receipt_fixture_schema(&store));
            match case {
                0 => {
                    assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                        expected: Expected::Current(s2), key: "c", pending: &c,
                    }), Err(Error::Conflict)));
                    assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                        expected: s3, key: "ca", intent: "a",
                    }), Err(Error::Conflict)));
                }
                1 => {
                    assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                        expected: s3, key: "ca", intent: "a",
                    }), Err(Error::Conflict)));
                    assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                        expected: s4, key: "cb", intent: "b",
                    }), Err(Error::Conflict)));
                }
                2 => {
                    assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                        expected: Expected::Current(s1), key: "b", pending: &b,
                    }), Err(Error::Conflict)));
                    assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Cancel {
                        expected: s3, key: "ca", intent: "a",
                    }), Err(Error::Conflict)));
                }
                _ => assert!(matches!(previous_receipt(&mut store, &SCOPE, PreviousOperation::Enqueue {
                    expected: Expected::Absent, key: "a", pending: &a,
                }), Err(Error::Conflict))),
            }
            assert_eq!((raw(&store), unrelated(&store), receipt_fixture_schema(&store)), before);
            // Pure legacy replay still reports the matching old stored
            // ordinal; no old mutation or fresh receipt invoked.
            let (key, op, digest, revision) = match case {
                0 => ("c", Operation::Enqueue, enqueue_digest(scope, Expected::Current(s2), "c", &c).unwrap(), 4),
                1 => ("ca", Operation::Cancel, cancel_digest(scope, s3, "ca", "a").unwrap(), 4),
                2 => ("b", Operation::Enqueue, enqueue_digest(scope, Expected::Current(s1), "b", &b).unwrap(), 2),
                _ => ("a", Operation::Enqueue, enqueue_digest(scope, Expected::Absent, "a", &a).unwrap(), 2),
            };
            assert_eq!(replay(&ledger,key,op,digest).unwrap(),
                Some(Applied::Duplicate { operation: op, revision }));
        }
    }

    #[test]
    fn absent_open_read_cancel_never_install_and_initial_enqueue_is_atomic() {
        let (dir, mut store) = fresh();
        let before = raw(&store);
        let unrelated_before = unrelated(&store);
        assert!(read(&mut store, &SCOPE).unwrap().ledger.is_none());
        assert!(cancel(&mut store, &SCOPE, Stamp { incarnation: [1; 16], revision: 1 },
            "c", "missing").is_err());
        assert_eq!(raw(&store), before);
        let p = pending(&store, "thread-1");
        // Direct fault cut after DDL, before singleton.
        {
            let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
            assert!(!schema(&tx).unwrap());
            guard::install_table(&tx, BOX_NAME, BOX_DDL).unwrap();
        }
        assert_eq!(raw(&store), before);
        assert_eq!(unrelated(&store), unrelated_before);
        assert_eq!(guard::schema_matches(&store.db, BOX_NAME, BOX_DDL).unwrap(), None);
        // Actual staged enqueue body, stop before commit after both DDL+row.
        {
            let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
            assert_eq!(enqueue_tx(&tx, &SCOPE, Expected::Absent, "a", &p).unwrap(),
                Applied::New { operation: Operation::Enqueue, revision: 1 });
            assert!(schema(&tx).unwrap());
        }
        assert_eq!(raw(&store), before);
        assert_eq!(unrelated(&store), unrelated_before);
        assert_eq!(guard::schema_matches(&store.db, BOX_NAME, BOX_DDL).unwrap(), None);
        drop(store);
        let mut store = open(dir.path());
        assert!(read(&mut store, &SCOPE).unwrap().ledger.is_none());
        new_enq(&mut store, Expected::Absent, "a", &p, 1);
        let after = raw(&store);
        assert_eq!(after.0, before.0);
        assert_eq!(unrelated(&store), unrelated_before);
        let incarnation = stamp(&mut store).incarnation;
        assert_ne!(incarnation, [0; 16]);
        drop(store);
        let mut store = open(dir.path());
        assert_eq!(raw(&store), after);
        assert_eq!(enqueue(&mut store, &SCOPE, Expected::Absent, "a", &p).unwrap(),
            Applied::Duplicate { operation: Operation::Enqueue, revision: 1 });
        assert_eq!(raw(&store), after);
        assert_eq!(unrelated(&store), unrelated_before);
        assert_eq!(stamp(&mut store).incarnation, incarnation);
    }

    #[test]
    fn cancelled_a_and_later_b_same_thread_preserve_both_historical_replays() {
        let (dir, mut store) = fresh();
        let a = pending(&store, "same-thread");
        new_enq(&mut store, Expected::Absent, "a", &a, 1);
        let a_stamp = stamp(&mut store);
        new_cancel(&mut store, a_stamp, "a-cancel", "a", 2);
        let b_stamp = stamp(&mut store);
        let b = pending(&store, "same-thread");
        new_enq(&mut store, Expected::Current(b_stamp), "b", &b, 3);
        let before = raw(&store);
        drop(store);
        let mut store = open(dir.path());
        assert_eq!(enqueue(&mut store, &SCOPE, Expected::Absent, "a", &a).unwrap(),
            Applied::Duplicate { operation: Operation::Enqueue, revision: 1 });
        assert_eq!(cancel(&mut store, &SCOPE, a_stamp, "a-cancel", "a").unwrap(),
            Applied::Duplicate { operation: Operation::Cancel, revision: 2 });
        let mut changed = a.clone(); changed.text = "other".into();
        assert!(matches!(enqueue(&mut store, &SCOPE, Expected::Absent, "a", &changed),
            Err(Error::Conflict)));
        assert!(matches!(cancel(&mut store, &SCOPE, a_stamp, "a-cancel", "b"),
            Err(Error::Conflict)));
        assert!(matches!(cancel(&mut store, &SCOPE, a_stamp, "a", "a"),
            Err(Error::Conflict)));
        assert!(matches!(enqueue(&mut store, &SCOPE, Expected::Current(a_stamp), "b", &b),
            Err(Error::Conflict)));
        let current = stamp(&mut store);
        assert!(matches!(cancel(&mut store,&SCOPE,current,"new-key-retired-a","a"),
            Err(Error::Conflict)));
        assert_eq!(raw(&store), before);
        let ledger = read(&mut store, &SCOPE).unwrap().ledger.unwrap();
        assert_eq!(ledger.pending_count(), 1);
        assert_eq!(ledger.entries.len(), 2);
        assert!(matches!(ledger.entries[0].stage, Stage::Cancelled(_)));
        assert!(matches!(ledger.entries[1].stage, Stage::Pending(_)));
    }

    #[test]
    fn legacy_chat_write_preserves_ledger_and_stale_anchor_blocks_fresh_enqueue_not_cancel() {
        let (dir, mut store) = fresh();
        let a = pending(&store, "a");
        new_enq(&mut store, Expected::Absent, "a", &a, 1);
        let before = raw(&store);
        let a_stamp = stamp(&mut store);
        drop(store);
        let mut store = open(dir.path()); // unchanged Store open & legacy chat write
        store.chat_write(&vec!["legacy changed"]).unwrap();
        let after = raw(&store);
        assert_ne!(before.0, after.0);
        assert_eq!(before.1, after.1);
        assert_eq!(enqueue(&mut store, &SCOPE, Expected::Absent, "a", &a).unwrap(),
            Applied::Duplicate { operation: Operation::Enqueue, revision: 1 });
        let mut b = a.clone(); b.thread = "b".into();
        assert!(matches!(enqueue(&mut store, &SCOPE, Expected::Current(a_stamp), "b", &b),
            Err(Error::Conflict)));
        assert_eq!(raw(&store), after);
        new_cancel(&mut store, a_stamp, "c", "a", 2);
        let cancelled = raw(&store);
        assert_eq!(cancelled.0, after.0);
        drop(store);
        let mut store = open(dir.path());
        assert_eq!(cancel(&mut store, &SCOPE, a_stamp, "c", "a").unwrap(),
            Applied::Duplicate { operation: Operation::Cancel, revision: 2 });
        assert_eq!(raw(&store), cancelled);
    }

    #[test]
    fn cap_four_unique_threads_and_lifetime_slots_reserve_all_terminal_keys() {
        let (_dir, mut store) = fresh();
        let mut expected = Expected::Absent;
        let mut revision = 0;
        // 252 retained cancellations plus four live rows reaches the total
        // lifetime cap. Every admitted row still has its terminal key slot.
        for i in 0..MAX_ENTRIES - MAX_PENDING {
            let p = pending(&store, "reused-thread");
            revision += 1;
            new_enq(&mut store, expected, &format!("e{i}"), &p, revision);
            let s = stamp(&mut store);
            revision += 1;
            new_cancel(&mut store, s, &format!("c{i}"), &format!("e{i}"), revision);
            expected = Expected::Current(stamp(&mut store));
        }
        for i in 0..MAX_PENDING {
            let p = pending(&store, &format!("live-{i}"));
            revision += 1;
            new_enq(&mut store, expected, &format!("live{i}"), &p, revision);
            expected = Expected::Current(stamp(&mut store));
        }
        let before = raw(&store);
        let p = pending(&store, "fifth");
        assert!(enqueue(&mut store, &SCOPE, expected, "fifth", &p).is_err());
        assert_eq!(raw(&store), before);
        for i in 0..MAX_PENDING {
            let s = stamp(&mut store);
            revision += 1;
            new_cancel(&mut store, s, &format!("last{i}"), &format!("live{i}"), revision);
        }
        let ledger = read(&mut store, &SCOPE).unwrap().ledger.unwrap();
        assert_eq!(ledger.entries.len(), MAX_ENTRIES);
        assert_eq!(ledger.pending_count(), 0);
        assert_eq!(ledger.stamp.revision, (2 * MAX_ENTRIES) as i64);
        let done = raw(&store);
        assert!(enqueue(&mut store, &SCOPE, Expected::Current(ledger.stamp), "no-eviction", &p).is_err());
        assert_eq!(raw(&store), done);
        assert_eq!(before.0, done.0);
    }

    #[test]
    fn fourth_admits_fifth_and_matching_thread_deny_without_mutation() {
        let (_dir, mut store) = fresh();
        let mut expected = Expected::Absent;
        for i in 0..MAX_PENDING {
            let p = pending(&store, &format!("t{i}"));
            new_enq(&mut store, expected, &format!("e{i}"), &p, i as i64 + 1);
            expected = Expected::Current(stamp(&mut store));
            if i == 0 {
                let image = raw(&store);
                assert!(enqueue(&mut store, &SCOPE, expected, "duplicate-thread", &p).is_err());
                assert_eq!(raw(&store), image);
            }
        }
        let image = raw(&store);
        let p = pending(&store, "fifth");
        assert!(enqueue(&mut store, &SCOPE, expected, "fifth", &p).is_err());
        assert_eq!(raw(&store), image);
    }

    #[test]
    fn terminal_reservation_covers_maximum_escaping_and_revision_headroom() {
        // Near-limit revision helper is a pure arithmetic control. A forged
        // high ledger revision with missing receipts is *not* a valid S1 row.
        assert!(reserve_revisions(i64::MAX - 4, 4).is_ok());
        assert!(reserve_revisions(i64::MAX - 3, 4).is_err());
        assert!(reserve_revisions(i64::MAX, 0).is_ok());
        assert!(reserve_revisions(0, 0).is_err());
        let (_dir, mut store) = fresh();
        let p = pending(&store, "tiny");
        new_enq(&mut store, Expected::Absent, "a", &p, 1);
        let s = stamp(&mut store);
        new_cancel(&mut store, s, &"\u{1}".repeat(MAX_KEY), "a", 2);
        let ledger = read(&mut store, &SCOPE).unwrap().ledger.unwrap();
        assert_eq!(ledger.pending_count(), 0);

        // Worst-case valid terminal keys consume 768 escaped JSON bytes
        // each. Force the byte cap before the distinct record cap using
        // owner-intent keys with the same worst-case encoding.
        let mut ledger = Ledger { version: 1, scope: [1; 32],
            stamp: Stamp { incarnation: [2; 16], revision: 0 }, entries: Vec::new() };
        let mut saturated = false;
        for i in 0..MAX_ENTRIES {
            let enq = 2 * i as i64 + 1;
            let prior = ledger.stamp.revision;
            ledger.stamp.revision = enq + 1;
            ledger.entries.push(Entry {
                key: format!("e{i}{}", "\u{1}".repeat(MAX_KEY - 4)),
                accepted: Receipt { digest: [255; 32], revision: enq },
                stage: Stage::Cancelled(Cancellation {
                    key: format!("c{i}{}", "\u{1}".repeat(MAX_KEY - 4)),
                    receipt: Receipt { digest: [255; 32], revision: enq + 1 },
                }),
            });
            if ledger.encoded([1;32]).is_err() {
                let exact = serde_json::to_vec(&ledger).unwrap();
                assert!(ledger.reserved_len(&exact).unwrap() > MAX_BYTES);
                assert!(i < MAX_ENTRIES - 1);
                ledger.entries.pop(); ledger.stamp.revision = prior;
                assert!(ledger.encoded([1;32]).is_ok());
                saturated = true;
                break;
            }
        }
        assert!(saturated);
        // A pending row at the actual reserved byte boundary can retire:
        // use a valid prefix and fill with terminal shapes until next
        // addition fails; then swap any admitted pending for worst terminal.
        while !ledger.entries.is_empty() {
            let prior = ledger.stamp.revision;
            let next = prior + 1;
            ledger.stamp.revision = next;
            ledger.entries.push(Entry {
                key: "held".into(), accepted: Receipt { digest: [9;32], revision: next },
                stage: Stage::Pending(p.clone()),
            });
            if ledger.encoded([1;32]).is_ok() {
                let terminal_rev = next + 1;
                ledger.stamp.revision = terminal_rev;
                ledger.entries.last_mut().unwrap().stage = Stage::Cancelled(Cancellation {
                    key: format!("z{}", "\u{1}".repeat(MAX_KEY-1)),
                    receipt: Receipt { digest: [255;32], revision: terminal_rev },
                });
                assert!(ledger.encoded([1;32]).is_ok());
                return;
            }
            assert!(ledger.reserved_len(&serde_json::to_vec(&ledger).unwrap()).unwrap() > MAX_BYTES);
            ledger.entries.pop();
            ledger.entries.pop();
            ledger.stamp.revision = prior - 2;
        }
        panic!("no bounded pending fixture");
    }

    #[test]
    fn scope_stamp_and_exact_raw_chat_anchor_fail_closed() {
        let (_dir, mut store) = fresh();
        let p = pending(&store, "a");
        for scope in [
            Scope { owner: "other", ..SCOPE },
            Scope { project: "wrong", ..SCOPE },
            Scope { root_witness: [0;32], ..SCOPE },
        ] {
            assert!(enqueue(&mut store,&scope,Expected::Absent,"a",&p).is_err());
            assert!(raw(&store).1.is_none());
        }
        new_enq(&mut store, Expected::Absent, "a", &p, 1);
        let s = stamp(&mut store);
        let before = raw(&store);
        let root_changed = Scope { root_witness:[8;32], ..SCOPE };
        assert!(read(&mut store, &root_changed).is_err());
        assert!(cancel(&mut store,&root_changed,s,"c","a").is_err());
        assert!(enqueue(&mut store,&root_changed,Expected::Absent,"a",&p).is_err());
        let b = pending(&store,"b");
        for bad in [Stamp { incarnation: [0;16], ..s }, Stamp { revision: s.revision+1, ..s }] {
            assert!(enqueue(&mut store,&SCOPE,Expected::Current(bad),"b",&b).is_err());
        }
        assert_eq!(raw(&store),before);

        // Same typed JSON, different actual UTF-8 bytes: no normalization.
        store.db.execute("UPDATE main.chat SET state=?1", [&b"[ \"recorded\" ]"[..]]).unwrap();
        let changed=raw(&store);
        assert_ne!(chat_anchor(&store.db).unwrap(),b.anchor);
        assert!(enqueue(&mut store,&SCOPE,Expected::Current(s),"b",&b).is_err());
        assert_eq!(raw(&store),changed);
    }

    #[test]
    fn chat_witness_missing_null_empty_malformed_and_oversize_are_distinct() {
        let (_dir, mut store) = fresh();
        store.db.execute("DELETE FROM main.chat", []).unwrap();
        assert_eq!(chat_anchor(&store.db).unwrap(), ChatAnchor::Missing);
        let missing = pending(&store,"a");
        assert!(enqueue(&mut store,&SCOPE,Expected::Absent,"a",&missing).is_err());
        let mut witnesses = Vec::new();
        for contents in [&b"null"[..], &b" null \t"[..], &b""[..], &b"{"[..]] {
            store.db.execute("INSERT INTO main.chat VALUES(1,?1)
                ON CONFLICT(singleton) DO UPDATE SET state=excluded.state", [contents]).unwrap();
            let anchor=chat_anchor(&store.db).unwrap();
            assert!(!anchor.candidate());
            assert_ne!(anchor, ChatAnchor::Missing);
            assert!(!witnesses.contains(&anchor));
            witnesses.push(anchor);
            let p=pending(&store,"a");
            assert!(enqueue(&mut store,&SCOPE,Expected::Absent,"a",&p).is_err());
            assert!(raw(&store).1.is_none());
        }
        store.db.execute("UPDATE main.chat SET state=zeroblob(?1)", [MAX_CHAT_BYTES+1]).unwrap();
        assert_eq!(chat_anchor(&store.db).unwrap(), ChatAnchor::Oversized {
            bytes: (MAX_CHAT_BYTES + 1) as u64 });
        assert!(guard::schema_matches(&store.db,BOX_NAME,BOX_DDL).unwrap().is_none());
        // Actual non-BLOB negative oracle uses a malformed disposable schema,
        // never a modified production DB; both raw read and schema reject.
        store.db.execute_batch("DROP TABLE main.chat; CREATE TABLE main.chat(singleton,state);
            INSERT INTO main.chat VALUES(1,'null')").unwrap();
        assert!(matches!(chat_anchor(&store.db),Err(Error::Invalid)));
        assert!(read(&mut store, &SCOPE).is_err());
        store.db.execute("UPDATE main.chat SET state=NULL", []).unwrap();
        assert!(matches!(chat_anchor(&store.db),Err(Error::Invalid)));
    }

    #[test]
    fn oversized_legacy_chat_leaves_ledger_readable_and_cancellable() {
        let (dir, mut store) = fresh();
        let p = pending(&store, "a");
        new_enq(&mut store, Expected::Absent, "a", &p, 1);
        let s = stamp(&mut store);
        let old_ledger = raw(&store).1.unwrap();
        // Genuine unchanged legacy writer may serialize a chat beyond the
        // narrower staged outbox witness cap; that is not a chat write error.
        store.chat_write(&"x".repeat(MAX_CHAT_BYTES)).unwrap();
        let length: u64 = store.db.query_row("SELECT length(state) FROM main.chat", [],
            |r| r.get(0)).unwrap();
        assert!(length > MAX_CHAT_BYTES as u64);
        drop(store);
        let mut store = open(dir.path());
        let reading = read(&mut store, &SCOPE).unwrap();
        assert_eq!(reading.anchor, ChatAnchor::Oversized { bytes: length });
        assert_eq!(reading.ledger.unwrap().stamp, s);
        let ledger_bytes: Vec<u8> = store.db.query_row(
            "SELECT state FROM main.direct_outbox_v1", [], |r|r.get(0)).unwrap();
        assert_eq!(ledger_bytes, old_ledger);
        let mut b = p.clone(); b.thread = "b".into();
        assert!(matches!(enqueue(&mut store,&SCOPE,Expected::Current(s),"b",&b),
            Err(Error::Conflict)));
        b.anchor = reading.anchor;
        assert!(matches!(enqueue(&mut store,&SCOPE,Expected::Current(s),"b",&b),
            Err(Error::Invalid)));
        new_cancel(&mut store,s,"c","a",2);
        let reading = read(&mut store,&SCOPE).unwrap();
        assert_eq!(reading.anchor,ChatAnchor::Oversized { bytes:length });
        assert_eq!(reading.ledger.unwrap().pending_count(),0);
        assert_eq!(store.db.query_row("SELECT length(state) FROM main.chat",[],
            |r|r.get::<_,u64>(0)).unwrap(),length);
    }

    #[test]
    fn main_only_shadow_okay_but_temp_trigger_attached_alias_and_foreign_edges_deny() {
        let (_dir, mut store) = fresh();
        let p=pending(&store,"a");
        store.db.execute_batch("CREATE TEMP TABLE chat(singleton,state);
            INSERT INTO temp.chat VALUES(1,x'11')").unwrap();
        new_enq(&mut store,Expected::Absent,"a",&p,1);
        let v=store.db.query_row("SELECT state FROM temp.chat",[],|r|r.get::<_,Vec<u8>>(0)).unwrap();
        assert_eq!(v,[0x11]);
        let s=stamp(&mut store);
        let before=raw(&store);
        store.db.execute_batch("CREATE TEMP TRIGGER bad AFTER UPDATE ON main.chat
            BEGIN SELECT 1; END").unwrap();
        assert!(cancel(&mut store,&SCOPE,s,"c","a").is_err());
        assert_eq!(raw(&store),before);
        for setup in [
            "CREATE TABLE DIRECT_OUTBOX_V1(x)",
            "CREATE VIEW Direct_Outbox_V1 AS SELECT 1",
            "CREATE INDEX DIRECT_OUTBOX_V1 ON chat(state)",
            "CREATE TEMP TABLE DIRECT_OUTBOX_V1(x)",
            "CREATE TEMP VIEW Direct_Outbox_V1 AS SELECT 1",
            "CREATE TEMP TABLE x(y); CREATE INDEX temp.DIRECT_OUTBOX_V1 ON x(y)",
            "CREATE UNIQUE INDEX extra_chat ON chat(state)",
            "CREATE TABLE extra(x REFERENCES CHAT(singleton))",
            "CREATE TABLE extra(x REFERENCES DIRECT_OUTBOX_V1(singleton))",
            "CREATE TRIGGER bad AFTER INSERT ON main.chat BEGIN SELECT 1; END",
            "ATTACH DATABASE ':memory:' AS other",
        ] {
            let (_dir,mut store)=fresh();
            let p=pending(&store,"a");
            store.db.execute_batch(setup).unwrap();
            assert!(enqueue(&mut store,&SCOPE,Expected::Absent,"a",&p).is_err(), "{setup}");
        }
    }

    #[test]
    fn table_and_catalog_caps_project_optional_create() {
        for catalog_only in [false,true] {
            for spare in [0usize,1] {
                let (dir,mut store)=fresh();
                let n:usize=store.db.query_row(if catalog_only {
                    "SELECT COUNT(*) FROM main.sqlite_schema"
                } else {
                    "SELECT COUNT(*) FROM main.sqlite_schema WHERE type='table'"
                },[],|r|r.get(0)).unwrap();
                let cap=if catalog_only { MAX_CATALOG } else { 64 };
                for i in n..cap-spare {
                    store.db.execute_batch(&if catalog_only {
                        format!("CREATE VIEW filler_{i} AS SELECT 1")
                    } else {
                        format!("CREATE TABLE filler_{i}(x INTEGER) STRICT")
                    }).unwrap();
                }
                let p=pending(&store,"a");
                let result=enqueue(&mut store,&SCOPE,Expected::Absent,"a",&p);
                assert_eq!(result.is_ok(),spare==1);
                assert_eq!(guard::schema_matches(&store.db,BOX_NAME,BOX_DDL).unwrap(),
                    if spare==1 { Some(true) } else { None });
                if spare == 1 {
                    let before=raw(&store);
                    assert_eq!(read(&mut store,&SCOPE).unwrap().ledger.unwrap().pending_count(),1);
                    drop(store);
                    let mut store=open(dir.path());
                    assert_eq!(read(&mut store,&SCOPE).unwrap().ledger.unwrap().pending_count(),1);
                    assert_eq!(raw(&store),before);
                }
            }
        }
        for excess in [false,true] {
            let (dir,mut store)=fresh();
            for i in 0..MAX_TEMP_CATALOG+usize::from(excess) {
                store.db.execute_batch(&format!("CREATE TEMP VIEW filler_{i} AS SELECT 1")).unwrap();
            }
            let p=pending(&store,"a");
            assert_eq!(enqueue(&mut store,&SCOPE,Expected::Absent,"a",&p).is_ok(),!excess);
            assert_eq!(guard::schema_matches(&store.db,BOX_NAME,BOX_DDL).unwrap(),
                if excess { None } else { Some(true) });
            if !excess {
                let before=raw(&store);
                assert_eq!(read(&mut store,&SCOPE).unwrap().ledger.unwrap().pending_count(),1);
                drop(store);
                let mut store=open(dir.path());
                assert_eq!(read(&mut store,&SCOPE).unwrap().ledger.unwrap().pending_count(),1);
                assert_eq!(raw(&store),before);
            }
        }
    }

    #[test]
    fn empty_malformed_oversized_and_wrong_version_are_never_reset() {
        // Engine metadata-only oracle on a disposable malformed shape.
        // No accepted legacy schema is changed for these isolated cases.
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE main.direct_outbox_v1(singleton,state)").unwrap();
        assert!(ledger_blob_len(&db).is_err());
        for setup in [
            "INSERT INTO main.direct_outbox_v1 VALUES(2,x'01')",
            "INSERT INTO main.direct_outbox_v1 VALUES(1,NULL)",
            "INSERT INTO main.direct_outbox_v1 VALUES(1,'text')",
            "INSERT INTO main.direct_outbox_v1 VALUES(1,42)",
            "INSERT INTO main.direct_outbox_v1 VALUES(1,x'')",
            "INSERT INTO main.direct_outbox_v1 VALUES(1,x'01'),(1,x'02')",
        ] {
            db.execute_batch(setup).unwrap();
            assert!(ledger_blob_len(&db).is_err(), "{setup}");
            db.execute("DELETE FROM main.direct_outbox_v1", []).unwrap();
        }
        db.execute("INSERT INTO main.direct_outbox_v1 VALUES(1,zeroblob(?1))", [MAX_BYTES]).unwrap();
        assert_eq!(ledger_blob_len(&db).unwrap(), MAX_BYTES);
        db.execute("UPDATE main.direct_outbox_v1 SET state=zeroblob(?1)", [MAX_BYTES+1]).unwrap();
        assert!(matches!(ledger_blob_len(&db),Err(Error::Invalid)));

        let (_dir,mut store)=fresh();
        let p=pending(&store,"a");
        store.db.execute_batch(BOX_DDL).unwrap();
        assert!(read(&mut store,&SCOPE).is_err());
        assert!(enqueue(&mut store,&SCOPE,Expected::Absent,"a",&p).is_err());
        let n:i64=store.db.query_row("SELECT COUNT(*) FROM main.direct_outbox_v1",[],|r|r.get(0)).unwrap();
        assert_eq!(n,0);

        let (dir,mut store)=fresh();
        let p=pending(&store,"a");
        new_enq(&mut store,Expected::Absent,"a",&p,1);
        let s=stamp(&mut store);
        let good=raw(&store).1.unwrap();
        for bad in {
            let mut wrong:Ledger=serde_json::from_slice(&good).unwrap(); wrong.version=2;
            let mut forged:Ledger=serde_json::from_slice(&good).unwrap(); forged.stamp.revision=i64::MAX;
            let mut whitespace=good.clone(); whitespace.push(b' ');
            vec![b"{".to_vec(), serde_json::to_vec(&wrong).unwrap(),
                serde_json::to_vec(&forged).unwrap(), whitespace]
        } {
            assert_eq!(store.db.execute("UPDATE main.direct_outbox_v1 SET state=?1",[&bad]).unwrap(),1);
            assert!(read(&mut store,&SCOPE).is_err());
            assert!(cancel(&mut store,&SCOPE,s,"c","a").is_err());
            assert_eq!(raw(&store).1,Some(bad));
        }
        // Existing schema CHECK rejects oversize writes. The private raw
        // load independently enforces size even on a malformed fixture.
        assert!(store.db.execute("UPDATE main.direct_outbox_v1 SET state=zeroblob(?1)",
            [MAX_BYTES+1]).is_err());
        store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
        store.db.execute("UPDATE main.direct_outbox_v1 SET state=zeroblob(?1)",[MAX_BYTES+1]).unwrap();
        store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
        // Only the fixture oracle reads the known MAX_BYTES+1 raw BLOB to
        // compare exact unchanged data. The staged load must reject from
        // its metadata helper before reaching the payload SELECT.
        let before=raw(&store);
        let ancillary=unrelated(&store);
        assert_eq!(before.1.as_ref().unwrap().len(),MAX_BYTES+1);
        {
            let tx=store.db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
            let scope=scope_key(&tx,&SCOPE).unwrap();
            assert!(matches!(ledger_blob_len(&tx),Err(Error::Invalid)));
            assert!(matches!(load(&tx,true,scope),Err(Error::Invalid)));
        }
        assert!(read(&mut store,&SCOPE).is_err());
        assert!(cancel(&mut store,&SCOPE,s,"c","a").is_err());
        assert!(enqueue(&mut store,&SCOPE,Expected::Current(s),"b",&p).is_err());
        assert_eq!(raw(&store),before);
        assert_eq!(unrelated(&store),ancillary);
        drop(store);
        let mut store=open(dir.path());
        assert!(read(&mut store,&SCOPE).is_err());
        assert_eq!(raw(&store),before);
        assert_eq!(unrelated(&store),ancillary);
    }
}
