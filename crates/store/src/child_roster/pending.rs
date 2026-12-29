//! Detached combined C1 pending/reconciliation Store module.
//! Its parent child_roster.rs now owns the common pending-aware schema guard
//! and routes EVERY non-test Create/Cancel through apply_prepared using
//! the exact extracted private mutation transaction helpers. Neither leaf
//! is registered in the shipping Store workspace yet. No legacy bypass.
//! A Prepared/Confirmed is local correlation, never native owner authority.
//! Native physical owner/parent custody, worker permit, lifecycle, cookie,
//! rotation and final delivery fences remain separate prerequisites.
//! Not protection against arbitrary out-of-band writers or restored backups.
use super::{
    by_id, capacity, detail, guard, hash, id, replay, state, summary, Action, Detail,
    Error, Hash, Phase, Receipt, Result, Scope, Spec, Stamp, Store,
    HistoricalSelector, RecoveredAction, MAX_RECEIPTS,
};
use rusqlite::{params, types::ValueRef, Transaction, TransactionBehavior};

pub(super) const NAME: &str = "child_roster_pending_v1";
pub(super) const DDL: &str = "CREATE TABLE child_roster_pending_v1 (
    slot INTEGER PRIMARY KEY CHECK(slot=1),
    scope TEXT NOT NULL CHECK(length(CAST(scope AS BLOB))=64),
    parent_thread TEXT NOT NULL CHECK(length(CAST(parent_thread AS BLOB))=64),
    request TEXT NOT NULL CHECK(length(CAST(request AS BLOB))=64),
    action TEXT NOT NULL CHECK(action IN ('create','cancel')),
    expected_stamp INTEGER NOT NULL CHECK(expected_stamp BETWEEN 0 AND 19999),
    origin_turn TEXT,
    child_id TEXT,
    expected_row INTEGER,
    witness BLOB NOT NULL CHECK(length(witness)=32),
    CHECK((action='create' AND origin_turn IS NOT NULL AND length(CAST(origin_turn AS BLOB))=64
        AND child_id IS NULL AND expected_row IS NULL)
        OR (action='cancel' AND origin_turn IS NULL AND child_id IS NOT NULL
        AND length(CAST(child_id AS BLOB))=64 AND expected_row IS NOT NULL
        AND expected_row BETWEEN 1 AND expected_stamp))
) STRICT";

// One independently optional singleton, never part of the roster's existing
// all-or-none table/table/index group. INTEGER PRIMARY KEY has no autoindex.
pub(super) fn relevant(name: &str) -> bool { name.eq_ignore_ascii_case(NAME) }

pub(super) enum Original<'a> {
    Create { parent: &'a str, origin: &'a str, expected: Stamp, request: &'a str, spec: &'a Spec },
    Cancel { parent: &'a str, expected: Stamp, request: &'a str, child: &'a str, expected_row: u64 },
}

#[derive(PartialEq, Eq)]
enum Kind {
    Create { origin: String },
    Cancel { child: String, expected_row: u64 },
}

#[derive(PartialEq, Eq)]
struct PendingRow {
    scope: String,
    parent: String,
    request: String,
    expected: u64,
    kind: Kind,
    witness: Hash,
}

// Intentionally not Clone/Serialize/Debug. The worker gets it only after a
// definite Prepare commit. No reconstruction from the durable row after a
// crash; the only operation on that row then is read-only reconciliation.
pub(super) struct Prepared(PendingRow);

// Non-clonable private exact positive witness. Ack may borrow this solely
// for idempotent metadata retirement; it confers no mutation or launch right.
pub(super) struct Confirmed {
    row: PendingRow,
    child: String,
    revision: u64,
    current: Stamp,
}

pub(super) enum Recovery {
    NoPending,      // metadata only, NOT evidence a request did not commit
    OtherParent,    // generic project barrier; no foreign-parent contents
    Unknown,        // no positive receipt; never retry/clear from this
    Confirmed(Confirmed),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ack { Removed, AlreadyAbsent }

fn nonzero_id(value: &str) -> bool {
    id(value) && value.bytes().any(|b| b != b'0')
}
fn stamp(value: u64) -> Stamp {
    if value == 0 { Stamp::Absent } else { Stamp::Current(value) }
}

fn create_witness(scope: &Scope, parent: &str, origin: &str, expected: u64,
    request: &str, spec: &Spec) -> Result<Hash>
{
    // Exact frozen C1 Store V2 digest domain, order and serialization.
    Ok(hash(&serde_json::to_vec(&("child-roster-create-v1", &scope.digest,
        parent, origin, expected, request, spec))?))
}
fn cancel_witness(scope: &Scope, parent: &str, expected: u64, child: &str,
    expected_row: u64, request: &str) -> Result<Hash>
{
    Ok(hash(&serde_json::to_vec(&("child-roster-cancel-v1", &scope.digest,
        parent, expected, child, expected_row, request))?))
}

impl Original<'_> {
    fn row(&self, scope: &Scope) -> Result<PendingRow> {
        let (parent, expected, request, kind, witness) = match self {
            Self::Create { parent, origin, expected, request, spec } => {
                if !id(parent) || !id(origin) || !nonzero_id(request) || !spec.valid() {
                    return Err(Error::Invalid);
                }
                let expected = expected.val()?;
                (*parent, expected, *request, Kind::Create { origin: (*origin).to_owned() },
                    create_witness(scope, parent, origin, expected, request, spec)?)
            }
            Self::Cancel { parent, expected, request, child, expected_row } => {
                let expected = expected.val()?;
                if !id(parent) || !nonzero_id(request) || !nonzero_id(child)
                    || *expected_row == 0 || *expected_row > expected {
                    return Err(Error::Invalid);
                }
                (*parent, expected, *request, Kind::Cancel {
                    child: (*child).to_owned(), expected_row: *expected_row,
                }, cancel_witness(scope, parent, expected, child, *expected_row, request)?)
            }
        };
        if expected >= MAX_RECEIPTS { return Err(Error::Conflict); }
        Ok(PendingRow { scope: scope.digest.clone(), parent: parent.to_owned(),
            request: request.to_owned(), expected, kind, witness })
    }
}

impl PendingRow {
    fn operation(&self) -> Action {
        match self.kind { Kind::Create { .. } => Action::Create, Kind::Cancel { .. } => Action::Cancel }
    }
    fn ordinal(&self) -> Result<u64> {
        self.expected.checked_add(1).filter(|n| *n <= MAX_RECEIPTS).ok_or(Error::Invalid)
    }
    fn valid(&self) -> bool {
        id(&self.scope) && id(&self.parent) && nonzero_id(&self.request)
            && self.expected < MAX_RECEIPTS && match &self.kind {
                Kind::Create { origin } => id(origin),
                Kind::Cancel { child, expected_row } =>
                    nonzero_id(child) && *expected_row > 0 && *expected_row <= self.expected,
            }
    }
    fn columns(&self) -> (&'static str, Option<&str>, Option<&str>, Option<u64>) {
        match &self.kind {
            Kind::Create { origin } => ("create", Some(origin.as_str()), None, None),
            Kind::Cancel { child, expected_row } => ("cancel", None, Some(child.as_str()), Some(*expected_row)),
        }
    }
}

impl Confirmed {
    // Internal display/correlation values only. Never send the retained
    // witness digest, raw original body or profile digest to the renderer.
    pub(super) fn operation(&self) -> Action { self.row.operation() }
    pub(super) fn request(&self) -> &str { &self.row.request }
    pub(super) fn child(&self) -> &str { &self.child }
    pub(super) fn historical_revision(&self) -> u64 { self.revision }
    pub(super) fn current_stamp(&self) -> Stamp { self.current }
}

// Combined parent's state() performs the single bounded main/TEMP/attach,
// trigger/FK/canonical roster+pending schema and combined capacity guard.
pub(super) fn projected_missing(roster: bool, pending: bool) -> (usize,usize) {
    // Roster: two tables + two autoindexes + one named index.
    // Pending: one singleton table, no extra index.
    ((if roster { 0 } else { 2 }) + usize::from(!pending),
     (if roster { 0 } else { 5 }) + usize::from(!pending))
}

// Borrowed proof tied to the exact Transaction which performed inspection.
// Constructor private. All mutating helper methods below create and own
// their Immediate transaction; list/detail read-only uses its existing
// coherent read transaction. No reusable ambient proof.
struct PendingSchemaProof<'tx,'db,'scope> {
    tx: &'tx Transaction<'db>,
    scope: &'scope Scope,
    current: Stamp,
    pending_present: bool,
}
impl<'tx,'db,'scope> PendingSchemaProof<'tx,'db,'scope> {
    fn inspect(tx: &'tx Transaction<'db>, scope: &'scope Scope) -> Result<Self> {
        // state() already validates the pending canonical definition and
        // all combined schema/capacity guards. Re-read only its exact small
        // presence metadata from the same owned transaction.
        let current=state(tx,scope)?;
        let present=match guard::schema_matches(tx,NAME,DDL)? {
            None=>false,Some(true)=>true,Some(false)=>return Err(Error::Invalid),
        };
        Ok(Self { tx,scope,current,pending_present:present })
    }

    fn admissible(&self, row: &PendingRow) -> Result<()> {
        if !row.valid() || row.scope != self.scope.digest || self.current != stamp(row.expected) {
            return Err(Error::Conflict);
        }
        if self.current != Stamp::Absent {
            // A consumed historical ticket can never create a new pending
            // barrier, even if a future host erroneously reuses that key.
            let used: bool = self.tx.query_row("SELECT EXISTS(SELECT 1 FROM
                main.child_roster_receipts_v1 WHERE request=?1)", [&row.request], |r| r.get(0))?;
            if used { return Err(Error::Conflict); }
        }
        match &row.kind {
            Kind::Create { .. } => { capacity(self.tx,self.current,true)?; }
            Kind::Cancel { child,expected_row } => {
                if self.current == Stamp::Absent { return Err(Error::Conflict); }
                let current = summary(self.tx,self.scope,&row.parent,by_id(self.tx,child)?,self.current)?;
                if current.phase != Phase::Planned || current.revision != *expected_row {
                    return Err(Error::Conflict);
                }
                capacity(self.tx,self.current,false)?;
            }
        }
        Ok(())
    }

    fn pending(&self) -> Result<Option<PendingRow>> {
        if !self.pending_present { return Ok(None); }
        // BEFORE selecting stored payload: bound both row cardinality and
        // byte lengths/types, including corrupt TEXT with embedded NUL.
        // SQLite pinned by this Store supports octet_length(column), which
        // for a table TEXT/BLOB can use metadata. No raw objective stored.
        let mut q = self.tx.prepare(
            "SELECT slot,
                CASE WHEN typeof(scope)='text' THEN octet_length(scope) END,
                CASE WHEN typeof(parent_thread)='text' THEN octet_length(parent_thread) END,
                CASE WHEN typeof(request)='text' THEN octet_length(request) END,
                CASE WHEN typeof(action)='text' THEN octet_length(action) END,
                CASE WHEN typeof(expected_stamp)='integer' THEN expected_stamp END,
                CASE WHEN origin_turn IS NULL THEN 0 WHEN typeof(origin_turn)='text'
                    AND octet_length(origin_turn)=64 THEN 1 ELSE -1 END,
                CASE WHEN child_id IS NULL THEN 0 WHEN typeof(child_id)='text'
                    AND octet_length(child_id)=64 THEN 1 ELSE -1 END,
                CASE WHEN expected_row IS NULL THEN 0 WHEN typeof(expected_row)='integer'
                    THEN 1 ELSE -1 END,
                CASE WHEN typeof(expected_row)='integer' THEN expected_row END,
                CASE WHEN typeof(witness)='blob' THEN length(witness) END
            FROM main.child_roster_pending_v1 LIMIT 2"
        )?;
        let mut rows = q.query([])?;
        let Some(r) = rows.next()? else { return Ok(None); };
        if r.get::<_,i64>(0)? != 1
            || r.get::<_,Option<i64>>(1)? != Some(64)
            || r.get::<_,Option<i64>>(2)? != Some(64)
            || r.get::<_,Option<i64>>(3)? != Some(64)
            || r.get::<_,Option<i64>>(4)? != Some(6)
            || r.get::<_,Option<i64>>(10)? != Some(32) {
            return Err(Error::Invalid);
        }
        let expected = r.get::<_,Option<i64>>(5)?.and_then(|n| u64::try_from(n).ok())
            .filter(|n| *n < MAX_RECEIPTS).ok_or(Error::Invalid)?;
        let shape = (r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,i64>(8)?);
        let expected_row = r.get::<_,Option<i64>>(9)?;
        let shape_ok = match (shape,expected_row) {
            ((1,0,0),None) => true,
            ((0,1,1),Some(v)) => u64::try_from(v).is_ok_and(|n| n > 0 && n <= expected),
            _ => false,
        };
        if !shape_ok || rows.next()?.is_some() { return Err(Error::Invalid); }
        drop(rows);drop(q);

        let mut q = self.tx.prepare("SELECT slot,scope,parent_thread,request,action,expected_stamp,
            origin_turn,child_id,expected_row,witness FROM main.child_roster_pending_v1 LIMIT 2")?;
        let mut rows = q.query([])?;
        let r = rows.next()?.ok_or(Error::Invalid)?;
        if r.get::<_,i64>(0)? != 1 || r.get::<_,i64>(5)? != expected as i64 {
            return Err(Error::Invalid);
        }
        let scope = guard::bounded_text(r.get_ref(1)?,64)?.to_owned();
        let parent = guard::bounded_text(r.get_ref(2)?,64)?.to_owned();
        let request = guard::bounded_text(r.get_ref(3)?,64)?.to_owned();
        let action = guard::bounded_text(r.get_ref(4)?,6)?;
        let child_revision = r.get::<_,Option<i64>>(8)?;
        let kind = match (action,r.get_ref(6)?,r.get_ref(7)?,child_revision) {
            ("create",origin,ValueRef::Null,None) if shape == (1,0,0) => Kind::Create {
                origin: guard::bounded_text(origin,64)?.to_owned(),
            },
            ("cancel",ValueRef::Null,child,Some(rev)) if shape == (0,1,1) => Kind::Cancel {
                child: guard::bounded_text(child,64)?.to_owned(),
                expected_row: u64::try_from(rev).map_err(|_| Error::Invalid)?,
            },
            _ => return Err(Error::Invalid),
        };
        let witness: Hash = match r.get_ref(9)? {
            ValueRef::Blob(raw) => raw.try_into().map_err(|_| Error::Invalid)?,
            _ => return Err(Error::Invalid),
        };
        let row = PendingRow { scope,parent,request,expected,kind,witness };
        if !row.valid() || rows.next()?.is_some() { return Err(Error::Invalid); }
        if row.scope != self.scope.digest { return Err(Error::Conflict); }
        Ok(Some(row))
    }
}

// Same exact accepted Store read snapshot as list/detail, no extra catalog
// pass, no body/profile copy and no DDL. One project-wide barrier blocks
// new mutation tickets even if the pending row belongs to another parent.
pub(super) fn read_stamp_and_pending(tx:&Transaction<'_>,scope:&Scope)->Result<(Stamp,bool)> {
    let proof=PendingSchemaProof::inspect(tx,scope)?;
    Ok((proof.current,proof.pending()?.is_some()))
}

pub(super) fn prepare(store: &mut Store, scope: &Scope, original: &Original<'_>) -> Result<Prepared> {
    let row = original.row(scope)?;
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let proof = PendingSchemaProof::inspect(&tx,scope)?;
        if proof.pending()?.is_some() { return Err(Error::Conflict); } // even an identical attempt
        proof.admissible(&row)?;
        if !proof.pending_present { guard::install_table(&tx,NAME,DDL)?; }
    }
    let (action,origin,child,expected_row) = row.columns();
    if tx.execute("INSERT INTO main.child_roster_pending_v1(slot,scope,parent_thread,request,action,
        expected_stamp,origin_turn,child_id,expected_row,witness)
        VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![row.scope,row.parent,row.request,action,row.expected,origin,child,expected_row,row.witness.as_slice()])? != 1 {
        return Err(Error::Conflict);
    }
    // A failed/ambiguous commit returns no token and may leave a durable
    // pending row. Never dispatch on error; recovery only, no repeat.
    tx.commit()?;
    Ok(Prepared(row))
}

// A private future-parent seam. The supplied closure must be ONLY its
// existing exact Create/Cancel transaction body (no commit, dispatch,
// History/provider/agent/UI effects). Only the combined parent's exact
// private Create/Cancel closures call this, with no root registration yet.
// It owns the same Immediate transaction from check through verification
// and commit. Dropped Prepared can never be reminted from a pending row.
pub(super) fn apply_prepared(
    store: &mut Store, scope: &Scope, original: &Original<'_>, prepared: Prepared,
    mutate: impl FnOnce(&Transaction<'_>) -> Result<Receipt>,
) -> Result<Receipt> {
    let desired = original.row(scope)?;
    if prepared.0 != desired { return Err(Error::Conflict); }
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let proof = PendingSchemaProof::inspect(&tx,scope)?;
        if proof.pending()?.as_ref() != Some(&desired) { return Err(Error::Conflict); }
        proof.admissible(&desired)?;
    }
    let receipt = mutate(&tx)?;
    if receipt.duplicate || receipt.revision != desired.ordinal()? || !nonzero_id(&receipt.child_id) {
        return Err(Error::Conflict);
    }
    {
        let proof = PendingSchemaProof::inspect(&tx,scope)?;
        if proof.pending()?.as_ref() != Some(&desired) { return Err(Error::Conflict); }
        // Exactly one C1 revision from prepared snapshot. Never accept a
        // callback's claimed success without the exact durable row/receipt.
        if proof.current != Stamp::Current(receipt.revision) { return Err(Error::Conflict); }
        let positive = prove_receipt(&proof,&desired)?.ok_or(Error::Conflict)?;
        if positive.child != receipt.child_id || positive.revision != receipt.revision {
            return Err(Error::Conflict);
        }
    }
    tx.commit()?;
    // Pending survives commit regardless of ACK transport. Separate Ack.
    Ok(receipt)
}

fn create_detail_witness(scope: &Scope, row: &PendingRow, origin: &str, value: Detail) -> Result<Hash> {
    if value.row.origin_turn != origin { return Err(Error::Conflict); }
    let spec = Spec { title:value.row.title, objective:value.objective,
        profile_id:value.row.profile_id, profile_version:value.row.profile_version,
        profile_digest:value.profile_digest };
    if !spec.valid() { return Err(Error::Invalid); }
    // Historical private profile digest, not today's profile catalog.
    create_witness(scope,&row.parent,origin,row.expected,&row.request,&spec)
}

// Private read-only proof for a host-retained original PendingRow; never
// uses mutation/replay admission APIs. The original receipt revision and
// current global ledger stamp are deliberately separate values.
fn prove_receipt(proof: &PendingSchemaProof<'_,'_,'_>, row: &PendingRow) -> Result<Option<Confirmed>> {
    if !row.valid() || row.scope != proof.scope.digest { return Err(Error::Conflict); }
    let Some(receipt) = replay(proof.tx,proof.scope,&row.parent,&row.request,
        row.operation(),row.witness,proof.current)? else { return Ok(None); };
    if !receipt.duplicate || receipt.revision != row.ordinal()?
        || receipt.revision > proof.current.val()? || !nonzero_id(&receipt.child_id) {
        return Err(Error::Conflict);
    }
    let seq = by_id(proof.tx,&receipt.child_id)?;
    let expected_digest = match &row.kind {
        Kind::Create { origin } => {
            let value = detail(proof.tx,proof.scope,&row.parent,seq,proof.current)?;
            if value.row.sequence != receipt.revision || value.row.child_id != receipt.child_id {
                return Err(Error::Conflict);
            }
            create_detail_witness(proof.scope,row,origin,value)?
        }
        Kind::Cancel { child,expected_row } => {
            if receipt.child_id != *child { return Err(Error::Conflict); }
            let value = summary(proof.tx,proof.scope,&row.parent,seq,proof.current)?;
            // A plan's original Planned row revision was its sequence.
            if value.child_id != *child || value.sequence != *expected_row
                || value.phase != Phase::Cancelled || value.revision != receipt.revision {
                return Err(Error::Conflict);
            }
            cancel_witness(proof.scope,&row.parent,row.expected,child,*expected_row,&row.request)?
        }
    };
    if expected_digest != row.witness { return Err(Error::Conflict); }
    // Reconstitute only the bounded metadata; never duplicate raw plan body.
    let kind = match &row.kind {
        Kind::Create { origin } => Kind::Create { origin:origin.clone() },
        Kind::Cancel { child,expected_row } => Kind::Cancel { child:child.clone(),expected_row:*expected_row },
    };
    Ok(Some(Confirmed { row:PendingRow { scope:row.scope.clone(),parent:row.parent.clone(),
        request:row.request.clone(),expected:row.expected,kind,witness:row.witness },
        child:receipt.child_id,revision:receipt.revision,current:proof.current }))
}

pub(super) fn reconcile(store: &mut Store, scope: &Scope, current_parent: &str) -> Result<Recovery> {
    if !id(current_parent) { return Err(Error::Invalid); }
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let proof = PendingSchemaProof::inspect(&tx,scope)?;
    let Some(row) = proof.pending()? else { return Ok(Recovery::NoPending); };
    if row.parent != current_parent { return Ok(Recovery::OtherParent); }
    Ok(match prove_receipt(&proof,&row)? {
        Some(confirmed) => Recovery::Confirmed(confirmed),
        None => Recovery::Unknown,
    }) // read-only drop; no DDL, Delete, commit or replay of a mutation
}

pub(super) fn valid_historical(request:&str,action:RecoveredAction,revision:u64,
    known_child:Option<&str>)->bool
{
    nonzero_id(request) && known_child.is_none_or(nonzero_id) && match action {
        // Every Create reserves a future terminal Cancel, so it cannot
        // consume the last receipt ordinal. Cancel can consume that ordinal.
        RecoveredAction::Create=>(1..MAX_RECEIPTS).contains(&revision),
        RecoveredAction::Cancel=>(2..=MAX_RECEIPTS).contains(&revision) && known_child.is_some(),
    }
}

fn valid_reproof_capacity(proof:&PendingSchemaProof<'_,'_,'_>)->Result<()> {
    // Reuse bounded aggregate child/receipt and future-reserve validation.
    // A legitimate full ledger is valid for a READ even though capacity()
    // rejects its next mutation. All inconsistent counts remain errors.
    match capacity(proof.tx,proof.current,false) {
        Ok(_)=>Ok(()),
        Err(Error::Conflict) if proof.current==Stamp::Current(MAX_RECEIPTS)=>Ok(()),
        Err(error)=>Err(error),
    }
}

// Entire lookup and materialization stay inside the same inspected
// transaction. The exact consumed request is inert correlation, not a
// historical search or an authorization. Never load an overlong payload.
fn historical_pending(proof:&PendingSchemaProof<'_,'_,'_>,parent:&str,
    selector:&HistoricalSelector)->Result<Option<PendingRow>>
{
    if proof.current==Stamp::Absent || selector.historical_revision>proof.current.val()? {
        return Ok(None);
    }
    let mut q=proof.tx.prepare("SELECT child_id,digest FROM main.child_roster_receipts_v1
        WHERE request=?1 AND scope=?2 AND parent_thread=?3 AND action=?4 AND seq=?5
        AND typeof(child_id)='text' AND octet_length(child_id)=64
        AND typeof(digest)='blob' AND length(digest)=32 LIMIT 2")?;
    let mut rows=q.query(params![selector.request,proof.scope.digest,parent,
        selector.operation().label(),selector.historical_revision])?;
    let Some(raw)=rows.next()? else {return Ok(None);};
    let child=guard::bounded_text(raw.get_ref(0)?,64)?.to_owned();
    let witness:Hash=match raw.get_ref(1)? {
        ValueRef::Blob(bytes)=>bytes.try_into().map_err(|_|Error::Invalid)?,
        _=>return Err(Error::Invalid),
    };
    if !nonzero_id(&child) || rows.next()?.is_some() {return Err(Error::Invalid);}
    drop(rows);drop(q);
    let value=summary(proof.tx,proof.scope,parent,by_id(proof.tx,&child)?,proof.current)?;
    if value.child_id!=child {return Err(Error::Conflict);}
    let expected=selector.historical_revision.checked_sub(1).ok_or(Error::Invalid)?;
    let kind=match selector.operation() {
        Action::Create if value.sequence==selector.historical_revision=>
            Kind::Create {origin:value.origin_turn},
        Action::Cancel if value.phase==Phase::Cancelled
            && value.revision==selector.historical_revision && value.sequence<=expected=>
            Kind::Cancel {child,expected_row:value.sequence},
        _=>return Err(Error::Conflict),
    };
    // Only reconstruct bounded proof metadata, not a Prepared or a
    // mutation body. prove_receipt re-computes the persisted immutable
    // Create detail or Cancel witness from the actual scoped stored row.
    // No claim against coherent arbitrary rewrite of row AND digest by
    // an out-of-band database writer, or restored backups.
    Ok(Some(PendingRow {scope:proof.scope.digest.clone(),parent:parent.into(),
        request:selector.request.clone(),expected,kind,witness}))
}

pub(super) fn recheck_historical(store:&mut Store,scope:&Scope,current_parent:&str,
    selector:&HistoricalSelector)->Result<Recovery>
{
    if !id(current_parent) || !valid_historical(&selector.request,selector.action,
        selector.historical_revision,selector.known_child.as_deref()) {return Err(Error::Invalid);}
    let tx=store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let proof=PendingSchemaProof::inspect(&tx,scope)?;
    let row=match proof.pending()? {
        Some(row)=>{
            if row.parent!=current_parent {return Ok(Recovery::OtherParent);}
            if row.request!=selector.request || row.operation()!=selector.operation()
                || row.ordinal()?!=selector.historical_revision {return Ok(Recovery::Unknown);}
            // Create's pending row has no child. Compare a known positive
            // child ONLY after proving the actual returned durable receipt.
            row
        }
        None=>{
            let Some(row)=historical_pending(&proof,current_parent,selector)? else {
                return Ok(Recovery::Unknown);
            };
            row
        }
    };
    // Prepare-only has no committed receipt yet, including on restart.
    if selector.historical_revision>proof.current.val()? {return Ok(Recovery::Unknown);}
    valid_reproof_capacity(&proof)?;
    Ok(match prove_receipt(&proof,&row)? {
        Some(positive) if selector.known_child.as_ref().is_none_or(|id|id==&positive.child)
            && positive.revision==selector.historical_revision=>Recovery::Confirmed(positive),
        _=>Recovery::Unknown,
    }) // read-only drop; never Ack, write, install, commit or repeat mutation
}

pub(super) fn recheck_accepted(store:&mut Store,scope:&Scope,current_parent:&str,
    accepted:&Confirmed)->Result<Recovery>
{
    if !id(current_parent) || accepted.row.scope!=scope.digest
        || accepted.row.parent!=current_parent {return Err(Error::Conflict);}
    let tx=store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let proof=PendingSchemaProof::inspect(&tx,scope)?;
    if let Some(row)=proof.pending()? {
        if row.parent!=current_parent {return Ok(Recovery::OtherParent);}
        if row!=accepted.row {return Ok(Recovery::Unknown);}
    }
    if proof.current.val()?<accepted.current.val()? {return Ok(Recovery::Unknown);}
    valid_reproof_capacity(&proof)?;
    Ok(match prove_receipt(&proof,&accepted.row)? {
        Some(positive) if positive.child==accepted.child && positive.revision==accepted.revision=>
            Recovery::Confirmed(positive),
        _=>Recovery::Unknown,
    }) // readonly even if an old matching pending singleton exists
}

// Only after the native owner/renderer actually accepted an exact positive
// receipt; not "response assembly". Future host must hold the current
// physical scope and purpose-bound confirmation before calling. Metadata
// Ack may be repeated only with this existing positive witness. A missing
// pending row is NEVER proof by itself, even if the previous Ack was lost.
pub(super) fn acknowledge(
    store: &mut Store, scope: &Scope, current_parent: &str, accepted: &Confirmed,
) -> Result<Ack> {
    if !id(current_parent) || accepted.row.scope != scope.digest || accepted.row.parent != current_parent {
        return Err(Error::Conflict);
    }
    let tx = store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let proof = PendingSchemaProof::inspect(&tx,scope)?;
        let present = proof.pending()?;
        if present.as_ref().is_some_and(|row| row != &accepted.row) {
            return Err(Error::Conflict); // cannot retire a newer attempt
        }
        let positive = prove_receipt(&proof,&accepted.row)?.ok_or(Error::Conflict)?;
        if positive.child != accepted.child || positive.revision != accepted.revision {
            return Err(Error::Conflict);
        }
        if present.is_none() { return Ok(Ack::AlreadyAbsent); } // exact receipt re-proven
    }
    let (action,origin,child,expected_row) = accepted.row.columns();
    if tx.execute("DELETE FROM main.child_roster_pending_v1 WHERE slot=1
        AND scope=?1 AND parent_thread=?2 AND request=?3 AND action=?4 AND expected_stamp=?5
        AND origin_turn IS ?6 AND child_id IS ?7 AND expected_row IS ?8
        AND witness=?9",
        params![accepted.row.scope,accepted.row.parent,accepted.row.request,action,
            accepted.row.expected,origin,child,expected_row,accepted.row.witness.as_slice()])? != 1 {
        return Err(Error::Conflict);
    }
    tx.commit()?;
    Ok(Ack::Removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use rusqlite::OptionalExtension;

    fn key(n: u64) -> String { format!("{n:064x}") }
    fn scope() -> Scope { Scope::new("project","owner","held-root").unwrap() }
    fn spec() -> Spec { Spec { title:"Kiểm tra β".into(), objective:"Lưu cục việc\nKhông gọi model.".into(),
        profile_id:"engineer".into(), profile_version:"7".into(), profile_digest:format!("sha256:{}","a".repeat(64)) } }
    fn open(path: &Path) -> Store { Store::open(path,"project","owner").unwrap() }
    fn fresh() -> (tempfile::TempDir,Store) {
        let dir = tempfile::tempdir().unwrap(); let mut store = open(dir.path());
        store.chat_write(&vec!["fixture-chat"]).unwrap();
        assert_eq!(store.mutate("fixture","seed",&1,
            |snapshot: &mut crate::Snapshot<Vec<String>>, _| {
                snapshot.state.push("unchanged".into()); Ok(())
            }).unwrap(),crate::Replay::New(1));
        (dir,store)
    }
    fn create<'a>(parent: &'a str, origin: &'a str, expected: Stamp, request: &'a str,
        spec: &'a Spec) -> Original<'a> {
        Original::Create { parent,origin,expected,request,spec }
    }
    fn confirmed(state: Recovery) -> Confirmed {
        match state { Recovery::Confirmed(value) => value, _ => panic!("positive receipt expected") }
    }
    fn present(store: &Store) -> Option<bool> { guard::schema_matches(&store.db,NAME,DDL).unwrap() }
    fn unrelated(store: &Store) -> ((i64,Option<Vec<u8>>),Option<Vec<u8>>,Vec<(String,String,Vec<u8>,i64)>) {
        let workspace=store.db.query_row("SELECT revision,state FROM main.workspace",[],
            |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        let chat=store.db.query_row("SELECT state FROM main.chat WHERE singleton=1",[],|r|r.get(0))
            .optional().unwrap();
        let mut q=store.db.prepare("SELECT actor,request,digest,revision FROM main.receipts ORDER BY rowid").unwrap();
        let receipts=q.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))
            .unwrap().collect::<rusqlite::Result<_>>().unwrap();
        (workspace,chat,receipts)
    }
    fn count(store: &Store, tables: bool) -> usize {
        let sql = if tables { "SELECT count(*) FROM main.sqlite_schema WHERE type='table'" }
            else { "SELECT count(*) FROM main.sqlite_schema" };
        store.db.query_row(sql,[],|r|r.get(0)).unwrap()
    }
    // Existing V2 low-level mutations are used ONLY in these detached
    // fixtures to seed exact canonical historical receipts. They bypass
    // the draft barrier and do NOT prove combined wrapper atomicity. The
    // combined parent now confines those old wrappers to cfg(test); its
    // separate new tests exercise the real production helper seam.
    fn seed_create(store: &mut Store, scope: &Scope, parent: &str, origin: &str,
        expected: Stamp, request: &str, spec: &Spec) -> Receipt {
        store.child_roster_create(scope,parent,origin,expected,request,spec).unwrap()
    }
    fn seed_cancel(store: &mut Store, scope: &Scope, parent: &str, expected: Stamp,
        request: &str, child: &str, expected_row: u64) -> Receipt {
        store.child_roster_cancel(scope,parent,expected,child,expected_row,request).unwrap()
    }

    #[test]
    fn absent_read_prepare_only_pending_and_unresolved_reopen_never_reissues() {
        let (dir,mut store)=fresh();let sc=scope();let p=key(9);let origin=key(8);let req=key(1);let spec=spec();
        let original=create(&p,&origin,Stamp::Absent,&req,&spec);
        let before=unrelated(&store);
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::NoPending));
        assert_eq!(present(&store),None);
        let tables=count(&store,true);let objects=count(&store,false);
        let prepared=prepare(&mut store,&sc,&original).unwrap();drop(prepared);
        assert_eq!(present(&store),Some(true));
        assert_eq!(count(&store,true),tables+1);assert_eq!(count(&store,false),objects+1);
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Absent);
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::Unknown));
        assert!(prepare(&mut store,&sc,&original).is_err());
        assert!(matches!(reconcile(&mut store,&sc,&key(10)).unwrap(),Recovery::OtherParent));
        assert_eq!(unrelated(&store),before);
        drop(store);let mut store=open(dir.path());
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::Unknown));
        assert!(prepare(&mut store,&sc,&original).is_err());
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Absent);
        assert_eq!(unrelated(&store),before);
    }

    #[test]
    fn projected_joint_tables_and_catalog_reserve_before_any_pending_ddl() {
        assert_eq!(projected_missing(false,false),(3,6));
        assert_eq!(projected_missing(false,true),(2,5));
        assert_eq!(projected_missing(true,false),(1,1));
        assert_eq!(projected_missing(true,true),(0,0));
        let sc=scope();let p=key(9);let o=key(8);let r=key(1);let spec=spec();
        let original=create(&p,&o,Stamp::Absent,&r,&spec);
        for target in [61usize,62] {
            let (_dir,mut store)=fresh();
            for i in count(&store,true)..target {
                store.db.execute_batch(&format!("CREATE TABLE fixture_cap_{i}(x INTEGER) STRICT")).unwrap();
            }
            assert_eq!(count(&store,true),target);
            assert_eq!(prepare(&mut store,&sc,&original).is_ok(),target==61);
            assert_eq!(present(&store),if target==61 { Some(true) } else { None });
        }
        for target in [250usize,251] {
            let (_dir,mut store)=fresh();
            for i in count(&store,false)..target {
                store.db.execute_batch(&format!("CREATE VIEW fixture_view_{i} AS SELECT 1")).unwrap();
            }
            assert_eq!(count(&store,false),target);
            assert_eq!(prepare(&mut store,&sc,&original).is_ok(),target==250);
            assert_eq!(present(&store),if target==250 { Some(true) } else { None });
        }
    }

    #[test]
    fn schema_temp_alias_foreign_edges_and_canonical_pending_guard_fail_closed() {
        let sc=scope();let p=key(9);let o=key(8);let r=key(1);let spec=spec();
        let original=create(&p,&o,Stamp::Absent,&r,&spec);
        for sql in [
            "CREATE TEMP TABLE Child_Roster_Pending_V1(slot INTEGER)",
            "CREATE TEMP TABLE pragma_foreign_key_list(id INTEGER)",
            "CREATE TABLE fixture_edge(x INTEGER REFERENCES child_roster_pending_v1(slot)) STRICT",
            "CREATE TABLE child_roster_pending_v1(slot INTEGER PRIMARY KEY) STRICT",
            "CREATE TABLE fixture_trigger(x INTEGER); CREATE TRIGGER fixture_t AFTER INSERT ON fixture_trigger BEGIN SELECT 1; END",
        ] {
            let (_dir,mut store)=fresh();store.db.execute_batch(sql).unwrap();
            let before=count(&store,false);
            assert!(prepare(&mut store,&sc,&original).is_err());
            assert!(reconcile(&mut store,&sc,&p).is_err());
            assert_eq!(count(&store,false),before);
        }
    }

    #[test]
    fn bounded_pending_metadata_rejects_corruption_without_repair_or_scope_leak() {
        let (_dir,mut store)=fresh();let sc=scope();let p=key(9);let o=key(8);let r=key(1);let spec=spec();
        let original=create(&p,&o,Stamp::Absent,&r,&spec);
        drop(prepare(&mut store,&sc,&original).unwrap());
        let foreign=Scope::new("project","owner","different physical root").unwrap();
        assert!(reconcile(&mut store,&foreign,&p).is_err());
        store.db.execute_batch("PRAGMA ignore_check_constraints=ON;
            UPDATE main.child_roster_pending_v1 SET witness=zeroblob(4096) WHERE slot=1;
            PRAGMA ignore_check_constraints=OFF;").unwrap();
        assert!(reconcile(&mut store,&sc,&p).is_err());
        assert!(prepare(&mut store,&sc,&original).is_err());
        let len:i64=store.db.query_row("SELECT length(witness) FROM main.child_roster_pending_v1",[],|r|r.get(0)).unwrap();
        assert_eq!(len,4096);assert_eq!(present(&store),Some(true));
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Absent);
        // TEXT length cannot hide a very large suffix behind an embedded
        // NUL; octet_length checks the bytes before projection.
        let original_row=original.row(&sc).unwrap();
        let malformed=format!("a\0{}","x".repeat(4096));
        store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
        store.db.execute("UPDATE main.child_roster_pending_v1 SET witness=?1,request=?2 WHERE slot=1",
            params![original_row.witness.as_slice(),malformed]).unwrap();
        store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
        assert!(reconcile(&mut store,&sc,&p).is_err());
        let len:i64=store.db.query_row("SELECT octet_length(request) FROM main.child_roster_pending_v1",[],|r|r.get(0)).unwrap();
        assert_eq!(len,4098);
    }

    #[test]
    fn prepared_original_mismatch_and_forged_callback_never_publish_or_clear() {
        let sc=scope();let p=key(9);let o=key(8);let r=key(1);let sp=spec();
        let original=create(&p,&o,Stamp::Absent,&r,&sp);
        let (_dir,mut store)=fresh();let before=unrelated(&store);
        let prepared=prepare(&mut store,&sc,&original).unwrap();
        let mut wrong=spec();wrong.objective.push('!');
        let other=create(&p,&o,Stamp::Absent,&r,&wrong);
        assert!(apply_prepared(&mut store,&sc,&other,prepared,|_|panic!("wrong body reached mutator")).is_err());
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::Unknown));
        assert_eq!(unrelated(&store),before);
        let (_dir2,mut store)=fresh();
        let prepared=prepare(&mut store,&sc,&original).unwrap();
        // A claimed success without an exact actual row/receipt rolls back.
        // No production Create/Cancel SQL is duplicated in this leaf.
        let calls=std::cell::Cell::new(0);
        assert!(apply_prepared(&mut store,&sc,&original,prepared,|_|{
            calls.set(calls.get()+1);
            Ok(Receipt{child_id:key(5),revision:1,duplicate:false})
        }).is_err());
        assert_eq!(calls.get(),1);
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::Unknown));
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Absent);
        let (_dir3,mut store)=fresh();
        let prepared=prepare(&mut store,&sc,&original).unwrap();
        // Test-only error after a real write in the owned transaction.
        // The committed Prepare survives; the later scratch write rolls back.
        assert!(apply_prepared(&mut store,&sc,&original,prepared,|tx|{
            tx.execute("UPDATE main.child_roster_pending_v1 SET witness=zeroblob(32) WHERE slot=1",[])?;
            Err(Error::Conflict)
        }).is_err());
        let tx=store.db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        let proof=PendingSchemaProof::inspect(&tx,&sc).unwrap();
        assert!(proof.pending().unwrap().as_ref()==Some(&original.row(&sc).unwrap()));
        drop(proof);drop(tx);
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::Unknown));
    }

    #[test]
    fn cancel_prepare_requires_current_exact_planned_row_before_ddl() {
        let (_dir,mut store)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let prior=seed_create(&mut store,&sc,&p,&o,Stamp::Absent,&req,&sp);
        // Even a structurally valid current-stamp attempt cannot prepare
        // a ticket already present in historical receipts.
        let reused=create(&p,&o,Stamp::Current(1),&req,&sp);
        assert!(prepare(&mut store,&sc,&reused).is_err());
        assert_eq!(present(&store),None);
        let cr=key(2);
        let wrong=Original::Cancel{parent:&p,expected:Stamp::Current(1),request:&cr,
            child:&prior.child_id,expected_row:2};
        assert!(prepare(&mut store,&sc,&wrong).is_err());
        assert_eq!(present(&store),None);
        let other=key(10);
        let wrong=Original::Cancel{parent:&other,expected:Stamp::Current(1),request:&cr,
            child:&prior.child_id,expected_row:1};
        assert!(prepare(&mut store,&sc,&wrong).is_err());
        assert_eq!(present(&store),None);
        let old=Original::Cancel{parent:&p,expected:Stamp::Current(2),request:&cr,
            child:&prior.child_id,expected_row:1};
        assert!(prepare(&mut store,&sc,&old).is_err());
        assert_eq!(present(&store),None);
        let valid=Original::Cancel{parent:&p,expected:Stamp::Current(1),request:&cr,
            child:&prior.child_id,expected_row:1};
        assert!(prepare(&mut store,&sc,&valid).is_ok());
        assert_eq!(present(&store),Some(true));
    }

    #[test]
    fn exact_create_receipt_reopen_and_positive_ack_idempotent_metadata_only() {
        let (dir,mut store)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let original=create(&p,&o,Stamp::Absent,&req,&sp);let before=unrelated(&store);
        drop(prepare(&mut store,&sc,&original).unwrap());
        // Detached fixture, not an actual combined mutation-wrapper run.
        let receipt=seed_create(&mut store,&sc,&p,&o,Stamp::Absent,&req,&sp);
        drop(store);let mut store=open(dir.path());
        let accepted=confirmed(reconcile(&mut store,&sc,&p).unwrap());
        assert!(accepted.operation()==Action::Create);
        assert_eq!(accepted.request(),req);assert_eq!(accepted.child(),receipt.child_id);
        assert_eq!(accepted.historical_revision(),1);assert_eq!(accepted.current_stamp(),Stamp::Current(1));
        assert_eq!(acknowledge(&mut store,&sc,&p,&accepted).unwrap(),Ack::Removed);
        assert_eq!(present(&store),Some(true));
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::NoPending));
        assert_eq!(acknowledge(&mut store,&sc,&p,&accepted).unwrap(),Ack::AlreadyAbsent);
        assert_eq!(unrelated(&store),before);
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Current(1));
    }

    #[test]
    fn exact_cancel_recovery_binds_original_child_and_old_ack_cannot_retire_new_pending() {
        let (_dir,mut store)=fresh();let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let c=key(3);
        let sp=spec();let first=seed_create(&mut store,&sc,&p,&o,Stamp::Absent,&a,&sp);
        let original=Original::Cancel{parent:&p,expected:Stamp::Current(1),request:&b,
            child:&first.child_id,expected_row:1};
        drop(prepare(&mut store,&sc,&original).unwrap());
        let receipt=seed_cancel(&mut store,&sc,&p,Stamp::Current(1),&b,&first.child_id,1);
        let accepted=confirmed(reconcile(&mut store,&sc,&p).unwrap());
        assert!(accepted.operation()==Action::Cancel);assert_eq!(accepted.child(),receipt.child_id);
        assert_eq!(accepted.historical_revision(),2);assert_eq!(accepted.current_stamp(),Stamp::Current(2));
        assert!(acknowledge(&mut store,&sc,&key(10),&accepted).is_err());
        assert_eq!(acknowledge(&mut store,&sc,&p,&accepted).unwrap(),Ack::Removed);
        let new=create(&p,&o,Stamp::Current(2),&c,&sp);
        drop(prepare(&mut store,&sc,&new).unwrap());
        assert!(acknowledge(&mut store,&sc,&p,&accepted).is_err());
        assert!(matches!(reconcile(&mut store,&sc,&p).unwrap(),Recovery::Unknown));
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Current(2));
    }

    #[test]
    fn exact_receipt_ordinal_and_cancel_owner_are_independent_of_digest_match() {
        let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let c=key(3);let sp=spec();
        let (_dir,mut store)=fresh();
        let first=seed_create(&mut store,&sc,&p,&o,Stamp::Absent,&a,&sp);
        let original=Original::Cancel{parent:&p,expected:Stamp::Current(1),request:&b,
            child:&first.child_id,expected_row:1};
        drop(prepare(&mut store,&sc,&original).unwrap());
        seed_cancel(&mut store,&sc,&p,Stamp::Current(1),&b,&first.child_id,1);
        // Fixture-only old writer advances global stamp while a pending
        // receipt exists; production barrier must prohibit this bypass.
        seed_create(&mut store,&sc,&p,&o,Stamp::Current(2),&c,&sp);
        let accepted=confirmed(reconcile(&mut store,&sc,&p).unwrap());
        assert_eq!(accepted.historical_revision(),2);
        assert_eq!(accepted.current_stamp(),Stamp::Current(3));
        // Structurally continuous ledger, exact original receipt digest,
        // impossible historical ordinal. Tamper only synthetic database.
        store.db.execute_batch("UPDATE main.child_roster_receipts_v1 SET seq=20000 WHERE seq=2;
            UPDATE main.child_roster_receipts_v1 SET seq=2 WHERE seq=3;
            UPDATE main.child_roster_receipts_v1 SET seq=3 WHERE seq=20000;
            UPDATE main.child_roster_v1 SET revision=3 WHERE seq=1;
            UPDATE main.child_roster_v1 SET seq=2,revision=2 WHERE seq=3;").unwrap();
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Current(3));
        assert!(reconcile(&mut store,&sc,&p).is_err());
        assert!(acknowledge(&mut store,&sc,&p,&accepted).is_err());

        let (_dir2,mut store)=fresh();
        let first=seed_create(&mut store,&sc,&p,&o,Stamp::Absent,&a,&sp);
        let second=seed_create(&mut store,&sc,&p,&o,Stamp::Current(1),&b,&sp);
        let original=Original::Cancel{parent:&p,expected:Stamp::Current(2),request:&c,
            child:&first.child_id,expected_row:1};
        drop(prepare(&mut store,&sc,&original).unwrap());
        seed_cancel(&mut store,&sc,&p,Stamp::Current(2),&c,&first.child_id,1);
        let accepted=confirmed(reconcile(&mut store,&sc,&p).unwrap());
        // Same exact cancellation key/digest/ordinal, attached to the
        // wrong owning child in an otherwise valid canonical shape.
        store.db.execute("UPDATE main.child_roster_v1 SET phase='planned',revision=1 WHERE child_id=?1",
            [&first.child_id]).unwrap();
        store.db.execute("UPDATE main.child_roster_v1 SET phase='cancelled',revision=3 WHERE child_id=?1",
            [&second.child_id]).unwrap();
        store.db.execute("UPDATE main.child_roster_receipts_v1 SET child_id=?1 WHERE request=?2",
            params![second.child_id,c]).unwrap();
        assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Current(3));
        assert!(reconcile(&mut store,&sc,&p).is_err());
        assert!(acknowledge(&mut store,&sc,&p,&accepted).is_err());
        let n:i64=store.db.query_row("SELECT count(*) FROM main.child_roster_pending_v1",[],|r|r.get(0)).unwrap();
        assert_eq!(n,1);
    }

    #[test]
    fn canonical_detail_changed_under_same_receipt_denies_positive_ack() {
        let (_dir,mut store)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let original=create(&p,&o,Stamp::Absent,&req,&sp);drop(prepare(&mut store,&sc,&original).unwrap());
        let receipt=seed_create(&mut store,&sc,&p,&o,Stamp::Absent,&req,&sp);
        let accepted=confirmed(reconcile(&mut store,&sc,&p).unwrap());
        store.db.execute("UPDATE main.child_roster_v1 SET objective=?1 WHERE child_id=?2",
            params![b"Different valid objective".as_slice(),receipt.child_id]).unwrap();
        assert!(reconcile(&mut store,&sc,&p).is_err());
        assert!(acknowledge(&mut store,&sc,&p,&accepted).is_err());
        let n:i64=store.db.query_row("SELECT count(*) FROM main.child_roster_pending_v1",[],|r|r.get(0)).unwrap();
        assert_eq!(n,1);assert_eq!(state(&store.db,&sc).unwrap(),Stamp::Current(1));
    }
}
