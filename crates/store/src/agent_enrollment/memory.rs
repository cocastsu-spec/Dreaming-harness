//! Explicit owner-authored statements for one current enrolled lifetime.
//! A trusted future host must authenticate owner consent and physical scope.
//! There is no capture, recall, provider, prompt, tool, grant or recipient.
//! Withdrawal/revocation removes live text logically, not free pages,
//! copied notes, restored backups or content already shared elsewhere.
use super::{Stamp as EnrollmentStamp,Snapshot as EnrollmentSnapshot};
use crate::{Error,Result,Store};
use crate::schema_guard::{
    bounded_text,inspect_main_foreign_keys,install_table,projected_capacity,
    reject_main_triggers,schema_matches,
};
use rusqlite::{params,types::ValueRef,Connection,Transaction,TransactionBehavior};
use sha2::{Digest,Sha256};

pub const MAX_LIVE:usize=128;
pub const MAX_BODY_BYTES:usize=4096;
pub const MAX_PREVIEW_BYTES:usize=256;
pub(super) const TABLE:&str="agent_memory_v1";

// One lazy table, one canonical inbound edge to the existing enrollment
// singleton, no cascade or cross-domain body relationship. The prior
// memory-unaware enrollment API rejects this edge even when empty.
const DDL:&str="CREATE TABLE agent_memory_v1 (
    ordinal INTEGER PRIMARY KEY CHECK(ordinal>=0),
    ledger INTEGER NOT NULL CHECK(ledger=1)
        REFERENCES agent_enrollment_v1(singleton) ON UPDATE NO ACTION ON DELETE RESTRICT,
    project TEXT,
    owner TEXT,
    scope TEXT CHECK(scope IS NULL OR length(scope)=71),
    incarnation TEXT CHECK(incarnation IS NULL OR length(incarnation)=32),
    enrollment_epoch INTEGER NOT NULL CHECK(enrollment_epoch>0),
    revision INTEGER CHECK(revision IS NULL OR revision>=0),
    body TEXT,
    CHECK((ordinal=0 AND project IS NOT NULL AND owner IS NOT NULL AND scope IS NOT NULL AND incarnation IS NOT NULL AND revision IS NOT NULL AND body IS NULL)
       OR (ordinal>0 AND project IS NULL AND owner IS NULL AND scope IS NULL AND incarnation IS NULL AND revision IS NULL AND enrollment_epoch%2=1 AND body IS NOT NULL AND length(CAST(body AS BLOB)) BETWEEN 1 AND 4096))
) STRICT";

/// Exact current accepted low-level scope, not permission or a wire value.
/// Revision is monotonic only within this complete enrollment lifetime.
/// Every transition to a new enrollment epoch starts revision zero. Include
/// the entire immutable enrollment stamp and bounded actual row witness so
/// even the same ordinal/revision after a new enrollment cannot be replayed.
#[derive(Clone,PartialEq,Eq)]
pub struct Stamp {
    enrollment:EnrollmentStamp,
    installed:bool,
    revision:i64,
    live_count:usize,
    rows_digest:[u8;32],
}

impl Stamp {
    pub fn enrollment_epoch(&self)->i64 {self.enrollment.epoch()}
    pub fn revision(&self)->i64 {self.revision}
    pub fn live_count(&self)->usize {self.live_count}
}

#[derive(PartialEq,Eq)]
pub struct Summary {
    pub id:String,
    pub preview:String,
    pub body_bytes:usize,
    pub preview_truncated:bool,
}
#[derive(PartialEq,Eq)]
pub struct Listing {
    pub stamp:Stamp,
    pub notes:Vec<Summary>,
    /// Storage capacity only, not owner/recipient permission or consent.
    pub can_save:bool,
}
#[derive(PartialEq,Eq)]
pub struct Note {
    pub id:String,
    pub body:String,
}
impl Note {
    pub fn provenance(&self)->&'static str {"owner-statement"}
}
#[derive(PartialEq,Eq)]
pub struct MutationReceipt {
    pub stamp:Stamp,
    pub id:String,
}
pub struct RevocationReceipt {
    pub enrollment:EnrollmentSnapshot,
    /// Revision zero in the new, retired enrollment epoch (or no ledger).
    pub memory_revision:i64,
    pub withdrawn_count:usize,
}

/// Canonical identity lookup only, used by the parent's enrollment FK
/// guard. No recursion into enrollment load, table creation or body read.
pub(super) fn canonical_schema(db:&Connection)->Result<bool> {
    let mut stmt=db.prepare_cached(
        "SELECT name FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE LIMIT 2")?;
    let mut rows=stmt.query([TABLE])?;
    if let Some(row)=rows.next()? {
        if bounded_text(row.get_ref(0)?,4096)?!=TABLE || rows.next()?.is_some() {
            return Err(Error::Invalid);
        }
    }
    drop(rows);
    drop(stmt);
    match schema_matches(db,TABLE,DDL)? {
        Some(true)=>Ok(true),
        Some(false)=>Err(Error::Invalid),
        None=>Ok(false),
    }
}

// Never permit an unrelated FK to our memory table, even before it exists.
// The parent's existing_table verifies the exact sole outgoing canonical
// memory→enrollment edge. Reserve a table slot only on first explicit Save.
fn capacity(db:&Connection,installed:bool)->Result<bool> {
    reject_main_triggers(db)?;
    let count=inspect_main_foreign_keys(db,|edge| {
        if edge.target.eq_ignore_ascii_case(TABLE) {return Err(Error::Invalid);}
        Ok(())
    })?;
    projected_capacity(count,0)?;
    Ok(installed || projected_capacity(count,1).is_ok())
}

fn valid_body(value:&str)->bool {
    value.len()<=MAX_BODY_BYTES && !value.trim().is_empty()
        && !value.chars().any(|c|{
            (c.is_control() && !matches!(c,'\n'|'\t'))
                || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'
                    |'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

fn require_active(current:&EnrollmentStamp)->Result<()> {
    if current.active.is_none() || current.epoch<=0 || current.epoch%2!=1
        || current.incarnation.is_none()
    {
        return Err(Error::Conflict);
    }
    Ok(())
}
fn require_current(current:&Stamp,expected:&Stamp)->Result<()> {
    if current!=expected {return Err(Error::Conflict);}
    Ok(())
}

// Reserve a revision increment for every still-live future withdrawal, not
// just one final withdrawal. A Save needs an increment now AND a slot for
// the new note. Withdraw preserves (revision+live count). Enrollment
// revocation retires the entire epoch and resets revision, never incrementing
// a saturated per-lifetime revision.
fn withdrawable(revision:i64,count:usize)->bool {
    // Epoch starts at (revision,live)=(0,0); both Save (+1,+1)
    // and Withdraw (+1,-1) preserve parity. Reject impossible states as
    // well as any state which cannot finish every future withdrawal.
    revision>=0 && count<=MAX_LIVE
        && revision%2==(count%2) as i64
        && revision.checked_add(count as i64).is_some()
}
fn next_save(stamp:&Stamp)->Option<i64> {
    let next=stamp.revision.checked_add(1)?;
    let count=stamp.live_count.checked_add(1)?;
    withdrawable(next,count).then_some(next)
}

struct Loaded {
    stamp:Stamp,
    capacity:bool,
}

fn start_hash(current:&EnrollmentStamp,installed:bool,revision:i64)->Sha256 {
    let mut hash=Sha256::new();
    hash.update(b"dreaming-agent-private-memory-rows-v1");
    hash.update(current.epoch.to_be_bytes());
    hash.update([u8::from(installed)]);
    hash.update(revision.to_be_bytes());
    hash
}
fn finish_stamp(current:&EnrollmentStamp,installed:bool,revision:i64,count:usize,mut hash:Sha256)->Stamp {
    hash.update((count as u64).to_be_bytes());
    Stamp{enrollment:current.clone(),installed,revision,live_count:count,rows_digest:hash.finalize().into()}
}

// Inspect ALL rows including meta and every positive row, never WHERE epoch
// (which would hide a stale foreign body). Limit detects a 129th note. The
// bounded borrowed text is validated before hashing or any owned output.
fn load(db:&Connection,current:&EnrollmentStamp,mut visit:impl FnMut(i64,&str)->Result<()>)
    ->Result<Loaded>
{
    let installed=canonical_schema(db)?;
    let capacity=capacity(db,installed)?;
    if !installed {
        return Ok(Loaded{stamp:finish_stamp(current,false,0,0,start_hash(current,false,0)),capacity});
    }
    let incarnation=current.incarnation.as_deref().ok_or(Error::Invalid)?;
    if current.epoch<=0 {return Err(Error::Invalid);}
    let mut stmt=db.prepare_cached(
        "SELECT ordinal,ledger,project,owner,scope,incarnation,enrollment_epoch,revision,body
         FROM main.agent_memory_v1 ORDER BY ordinal LIMIT 130")?;
    let mut rows=stmt.query([])?;
    let row=rows.next()?.ok_or(Error::Invalid)?;
    if row.get::<_,i64>(0)?!=0 || row.get::<_,i64>(1)?!=1
        || bounded_text(row.get_ref(2)?,4096)?!=current.project.as_str()
        || bounded_text(row.get_ref(3)?,4096)?!=current.owner.as_str()
        || bounded_text(row.get_ref(4)?,71)?!=current.scope.as_str()
        || bounded_text(row.get_ref(5)?,32)?!=incarnation
        || row.get::<_,i64>(6)?!=current.epoch
        || !matches!(row.get_ref(8)?,ValueRef::Null)
    {
        return Err(Error::Invalid);
    }
    let revision=row.get::<_,i64>(7)?;
    if revision<0 || (current.active.is_none() && revision!=0) {return Err(Error::Invalid);}
    let mut hash=start_hash(current,true,revision);
    let mut last=0i64;
    let mut count=0usize;
    while let Some(row)=rows.next()? {
        let ordinal=row.get::<_,i64>(0)?;
        if count==MAX_LIVE || current.active.is_none() || ordinal<=last || ordinal>revision
            || row.get::<_,i64>(1)?!=1 || row.get::<_,i64>(6)?!=current.epoch
            || !matches!(row.get_ref(2)?,ValueRef::Null)
            || !matches!(row.get_ref(3)?,ValueRef::Null)
            || !matches!(row.get_ref(4)?,ValueRef::Null)
            || !matches!(row.get_ref(5)?,ValueRef::Null)
            || !matches!(row.get_ref(7)?,ValueRef::Null)
        {
            return Err(Error::Invalid);
        }
        let body=bounded_text(row.get_ref(8)?,MAX_BODY_BYTES)?;
        if !valid_body(body) {return Err(Error::Invalid);}
        hash.update(ordinal.to_be_bytes());
        hash.update((body.len() as u64).to_be_bytes());
        hash.update(body.as_bytes());
        visit(ordinal,body)?;
        count+=1;
        last=ordinal;
    }
    if !withdrawable(revision,count) {return Err(Error::Invalid);}
    Ok(Loaded{stamp:finish_stamp(current,true,revision,count,hash),capacity})
}

fn id(current:&EnrollmentStamp,ordinal:i64)->Result<String> {
    require_active(current)?;
    if ordinal<=0 {return Err(Error::Invalid);}
    let incarnation=current.incarnation.as_deref().ok_or(Error::Invalid)?;
    let digest=super::digest(&("dreaming-agent-private-memory-note-id-v1",&current.project,
        &current.owner,&current.scope,incarnation,current.epoch,ordinal))?;
    // Include both issued ordinals in the raw opaque ID: no reuse even if
    // a digest collision occurred between two different lifetime epochs.
    Ok(format!("am-v1-{:016x}-{ordinal:016x}-{digest}",current.epoch))
}
fn ordinal(current:&EnrollmentStamp,raw:&str)->Result<i64> {
    if raw.len()!=104 {return Err(Error::Invalid);}
    let (epoch,rest)=raw.strip_prefix("am-v1-").and_then(|v|v.split_once('-')).ok_or(Error::Invalid)?;
    let (number,hash)=rest.split_once('-').ok_or(Error::Invalid)?;
    if !super::lower_hex(epoch,16) || !super::lower_hex(number,16) || !super::lower_hex(hash,64) {
        return Err(Error::Invalid);
    }
    let e=i64::from_str_radix(epoch,16).map_err(|_|Error::Invalid)?;
    let n=i64::from_str_radix(number,16).map_err(|_|Error::Invalid)?;
    if e!=current.epoch || n<=0 || id(current,n)?!=raw {return Err(Error::Conflict);}
    Ok(n)
}
fn preview(body:&str)->(&str,bool) {
    let line=body.split('\n').find(|line|!line.trim().is_empty()).unwrap_or("");
    let mut end=line.len().min(MAX_PREVIEW_BYTES);
    while !line.is_char_boundary(end) {end-=1;}
    let text=&line[..end];
    (text,text!=body)
}

fn set_revision(tx:&Transaction<'_>,current:&EnrollmentStamp,old:i64,new:i64)->Result<()> {
    let inc=current.incarnation.as_deref().ok_or(Error::Invalid)?;
    if new!=old.checked_add(1).ok_or(Error::Conflict)? {return Err(Error::Conflict);}
    if tx.execute(
        "UPDATE main.agent_memory_v1 SET revision=?1 WHERE ordinal=0 AND ledger=1
         AND project=?2 AND owner=?3 AND scope=?4 AND incarnation=?5 AND enrollment_epoch=?6
         AND revision=?7 AND body IS NULL",
        params![new,&current.project,&current.owner,&current.scope,inc,current.epoch,old])?!=1
    {
        return Err(Error::Conflict);
    }
    Ok(())
}
fn set_epoch(tx:&Transaction<'_>,current:&EnrollmentStamp,old_revision:i64,new_epoch:i64)->Result<()> {
    let inc=current.incarnation.as_deref().ok_or(Error::Invalid)?;
    if current.epoch.checked_add(1)!=Some(new_epoch) {return Err(Error::Conflict);}
    if tx.execute(
        "UPDATE main.agent_memory_v1 SET enrollment_epoch=?1,revision=0 WHERE ordinal=0 AND ledger=1
         AND project=?2 AND owner=?3 AND scope=?4 AND incarnation=?5 AND enrollment_epoch=?6
         AND revision=?7 AND body IS NULL",
        params![new_epoch,&current.project,&current.owner,&current.scope,inc,current.epoch,old_revision])?!=1
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

// Called only from the existing enrollment Immediate transaction. Absence
// must not reserve a new table or install anything on an empty lifecycle.
pub(super) fn advance_empty_on_enroll(tx:&Transaction<'_>,current:&EnrollmentStamp,new:&EnrollmentStamp)
    ->Result<bool>
{
    if !canonical_schema(tx)? {return Ok(false);}
    let old=load(tx,current,|_,_|Ok(()))?.stamp;
    if current.active.is_some() || new.active.is_none() || old.live_count!=0 || old.revision!=0 {
        return Err(Error::Invalid);
    }
    set_epoch(tx,current,old.revision,new.epoch)?;
    Ok(true)
}

// Old revoke cannot erase live memory. A separately confirmed destructive
// action supplies the exact private current Stamp and positive displayed
// count. Actual rows deleted and retired epoch must match, in the same
// transaction as the parent's existing enrollment CAS.
pub(super) fn retire_on_revoke(tx:&Transaction<'_>,current:&EnrollmentStamp,new_epoch:i64,
    confirmation:Option<(&Stamp,usize)>)->Result<(bool,usize)>
{
    if !canonical_schema(tx)? {
        return if confirmation.is_none() {Ok((false,0))} else {Err(Error::Conflict)};
    }
    if let Some((expected,_))=confirmation {
        super::require_current(current,&expected.enrollment)?;
    }
    let old=load(tx,current,|_,_|Ok(()))?.stamp;
    if let Some((expected,count))=confirmation {
        require_current(&old,expected)?;
        if count==0 || count!=old.live_count {return Err(Error::Conflict);}
    } else if old.live_count!=0 {
        return Err(Error::Rejected("Explicitly withdraw the private memories or confirm revocation with them."));
    }
    if old.live_count>0 {
        let deleted=tx.execute(
            "DELETE FROM main.agent_memory_v1 WHERE ordinal>0 AND ledger=1 AND enrollment_epoch=?1",
            [current.epoch])?;
        if deleted!=old.live_count {return Err(Error::Conflict);}
    }
    let any:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.agent_memory_v1 WHERE ordinal<>0)",[],|r|r.get(0))?;
    if any {return Err(Error::Conflict);}
    set_epoch(tx,current,old.revision,new_epoch)?;
    Ok((true,old.live_count))
}

pub(super) fn verify_empty_transition(tx:&Transaction<'_>,new:&EnrollmentStamp,installed:bool)->Result<()> {
    if !installed {
        return if !canonical_schema(tx)? {Ok(())} else {Err(Error::Invalid)};
    }
    let after=load(tx,new,|_,_|Ok(()))?.stamp;
    if !after.installed || after.revision!=0 || after.live_count!=0 {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl Store {
    /// Explicit current owner memory ledger list only. No DDL on read,
    /// no provider, delivery, ownership inference or enrollment authority.
    pub fn agent_memory_list(&self,scope:&str,expected_enrollment:&EnrollmentStamp)->Result<Listing> {
        let tx=self.db.unchecked_transaction()?;
        let current=super::load(&tx,scope)?;
        super::require_current(&current,expected_enrollment)?;
        require_active(&current)?;
        let mut notes=Vec::new();
        let loaded=load(&tx,&current,|ordinal,body|{
            let (text,truncated)=preview(body);
            notes.push(Summary{id:id(&current,ordinal)?,preview:text.to_owned(),
                body_bytes:body.len(),preview_truncated:truncated});
            Ok(())
        })?;
        let can_save=loaded.capacity && next_save(&loaded.stamp).is_some();
        let value=Listing{stamp:loaded.stamp,notes,can_save};
        tx.commit()?;
        Ok(value)
    }

    pub fn agent_memory_read(&self,scope:&str,expected:&Stamp,note_id:&str)->Result<Note> {
        let tx=self.db.unchecked_transaction()?;
        let current=super::load(&tx,scope)?;
        require_active(&current)?;
        super::require_current(&current,&expected.enrollment)?;
        let wanted=ordinal(&current,note_id)?;
        let loaded=load(&tx,&current,|_,_|Ok(()))?;
        require_current(&loaded.stamp,expected)?;
        if !loaded.stamp.installed {return Err(Error::Conflict);}
        // The complete row set has already passed exact CAS in this same
        // read transaction. Only now copy the selected body's bytes.
        let body={
            let mut stmt=tx.prepare_cached(
                "SELECT ledger,enrollment_epoch,body FROM main.agent_memory_v1 WHERE ordinal=?1 LIMIT 2")?;
            let mut rows=stmt.query([wanted])?;
            let row=rows.next()?.ok_or(Error::Conflict)?;
            if row.get::<_,i64>(0)?!=1 || row.get::<_,i64>(1)?!=current.epoch {
                return Err(Error::Invalid);
            }
            let body=bounded_text(row.get_ref(2)?,MAX_BODY_BYTES)?;
            if !valid_body(body) {return Err(Error::Invalid);}
            let body=body.to_owned();
            if rows.next()?.is_some() {return Err(Error::Invalid);}
            body
        };
        tx.commit()?;
        Ok(Note{id:note_id.to_owned(),body})
    }

    /// First valid explicit Save alone may install the exact table, then
    /// meta and issued note in one transaction. No random new identity:
    /// the accepted C1a immutable ledger incarnation binds every note.
    pub fn agent_memory_save(&mut self,scope:&str,expected:&Stamp,body:&str)->Result<MutationReceipt> {
        if !valid_body(body) {return Err(Error::Invalid);}
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current=super::load(&tx,scope)?;
        require_active(&current)?;
        super::require_current(&current,&expected.enrollment)?;
        let loaded=load(&tx,&current,|_,_|Ok(()))?;
        require_current(&loaded.stamp,expected)?;
        if !loaded.capacity {return Err(Error::Rejected("Private memory storage has no available table slot."));}
        let revision=next_save(&loaded.stamp).ok_or(Error::Rejected("Private memory capacity reached."))?;
        if !loaded.stamp.installed {
            let inc=current.incarnation.as_deref().ok_or(Error::Invalid)?;
            install_table(&tx,TABLE,DDL)?;
            // Verify the actually created canonical outgoing edge and all
            // inbound target guards before writing any row; otherwise the
            // whole first-save transaction, including DDL, rolls back.
            if !super::existing_table(&tx)? || !canonical_schema(&tx)? || !capacity(&tx,true)? {
                return Err(Error::Invalid);
            }
            if tx.execute(
                "INSERT INTO main.agent_memory_v1
                 (ordinal,ledger,project,owner,scope,incarnation,enrollment_epoch,revision,body)
                 VALUES(0,1,?1,?2,?3,?4,?5,?6,NULL)",
                params![&current.project,&current.owner,&current.scope,inc,current.epoch,revision])?!=1
            {
                return Err(Error::Conflict);
            }
        } else {
            set_revision(&tx,&current,loaded.stamp.revision,revision)?;
        }
        if tx.execute(
            "INSERT INTO main.agent_memory_v1(ordinal,ledger,enrollment_epoch,body) VALUES(?1,1,?2,?3)",
            params![revision,current.epoch,body])?!=1
        {
            return Err(Error::Conflict);
        }
        let mut inserted=false;
        let after=load(&tx,&current,|n,text|{
            if n==revision {
                if text!=body {return Err(Error::Invalid);}
                inserted=true;
            }
            Ok(())
        })?.stamp;
        if !inserted || after.revision!=revision || after.live_count!=loaded.stamp.live_count+1 {
            return Err(Error::Invalid);
        }
        let value=MutationReceipt{stamp:after,id:id(&current,revision)?};
        tx.commit()?;
        Ok(value)
    }

    pub fn agent_memory_withdraw(&mut self,scope:&str,expected:&Stamp,note_id:&str)->Result<MutationReceipt> {
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current=super::load(&tx,scope)?;
        require_active(&current)?;
        super::require_current(&current,&expected.enrollment)?;
        let wanted=ordinal(&current,note_id)?;
        let mut found=false;
        let old=load(&tx,&current,|n,_|{
            if n==wanted {found=true;}
            Ok(())
        })?.stamp;
        require_current(&old,expected)?;
        if !found {return Err(Error::Conflict);}
        let revision=old.revision.checked_add(1).ok_or(Error::Invalid)?;
        let count=old.live_count.checked_sub(1).ok_or(Error::Invalid)?;
        if !withdrawable(revision,count) {return Err(Error::Invalid);}
        if tx.execute("DELETE FROM main.agent_memory_v1 WHERE ordinal=?1 AND ledger=1 AND enrollment_epoch=?2",
            params![wanted,current.epoch])?!=1
        {
            return Err(Error::Conflict);
        }
        set_revision(&tx,&current,old.revision,revision)?;
        let after=load(&tx,&current,|n,_|{
            if n==wanted {return Err(Error::Conflict);}
            Ok(())
        })?.stamp;
        if after.revision!=revision || after.live_count!=count {return Err(Error::Invalid);}
        let value=MutationReceipt{stamp:after,id:note_id.to_owned()};
        tx.commit()?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{owner_rule,Replay,Snapshot as WorkspaceSnapshot};
    use rusqlite::types::Value;

    fn scope(c:char)->String {format!("sha256:{}",c.to_string().repeat(64))}
    fn witness()->super::super::DirectWitness {
        super::super::DirectWitness::new(&"b".repeat(64),&"c".repeat(64),&scope('d'),4).unwrap()
    }
    fn open(path:&std::path::Path)->Store {
        Store::open(path,"fixture-project","fixture-owner").unwrap()
    }
    fn enroll(store:&mut Store,scope:&str)->EnrollmentSnapshot {
        let old=store.agent_enrollment_read(scope).unwrap();
        store.agent_enroll(scope,&old.stamp,&witness()).unwrap()
    }
    fn scalar(db:&Connection,sql:&str)->i64 {db.query_row(sql,[],|r|r.get(0)).unwrap()}
    fn table_count(db:&Connection)->i64 {scalar(db,"SELECT count(*) FROM main.sqlite_schema WHERE type='table'")}
    fn table_rows(db:&Connection,sql:&str)->Vec<Vec<Value>> {
        let mut stmt=db.prepare(sql).unwrap();
        let width=stmt.column_count();
        let rows=stmt.query_map([],|row|(0..width).map(|i|row.get::<_,Value>(i)).collect::<rusqlite::Result<Vec<_>>>())
            .unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        rows
    }
    fn unrelated(db:&Connection)->Vec<Vec<Vec<Value>>> {
        ["SELECT * FROM main.workspace ORDER BY singleton","SELECT * FROM main.chat ORDER BY singleton",
         "SELECT * FROM main.receipts ORDER BY actor,request",
         "SELECT * FROM main.owner_rule_v1 ORDER BY singleton","SELECT * FROM main.project_notes_meta_v1 ORDER BY singleton",
         "SELECT * FROM main.project_notes_v1 ORDER BY ordinal","SELECT * FROM main.linked_checkout_receipts ORDER BY id",
         "SELECT * FROM main.effects ORDER BY id","SELECT * FROM main.streams ORDER BY id"]
            .iter().map(|s|table_rows(db,s)).collect()
    }
    fn exact_owned(db:&Connection)->(Vec<Vec<Value>>,Vec<Vec<Value>>) {
        (table_rows(db,"SELECT * FROM agent_enrollment_v1 ORDER BY rowid"),
            table_rows(db,"SELECT * FROM agent_memory_v1 ORDER BY ordinal"))
    }
    fn exact_meta(db:&Connection,epoch:i64,revision:i64,count:i64) {
        assert_eq!(scalar(db,"SELECT enrollment_epoch FROM agent_memory_v1 WHERE ordinal=0"),epoch);
        assert_eq!(scalar(db,"SELECT revision FROM agent_memory_v1 WHERE ordinal=0"),revision);
        assert_eq!(scalar(db,"SELECT count(*) FROM agent_memory_v1 WHERE ordinal<>0"),count);
    }
    fn seed_unrelated(store:&mut Store,scope:&str) {
        assert_eq!(store.mutate::<Vec<String>>("fixture-owner","unrelated-memory", &1,
            |state:&mut WorkspaceSnapshot<Vec<String>>,tx|{
                state.state.push("unrelated workspace".into());
                tx.begin("fixture-memory-stream")?;
                tx.enqueue("fixture-memory-stream",1,"fixture-memory-effect",crate::PLANNING_PENDING,&"inert fixture")?;
                Ok(())
            }).unwrap(),Replay::New(1));
        store.chat_write(&vec!["ordinary private chat, not agent memory"]).unwrap();
        store.owner_rule_change(scope,0,owner_rule::Change::Save("separate owner rule")).unwrap();
        let separate=store.project_notes_list(scope).unwrap();
        store.project_note_save(scope,&separate.stamp,"separate project statement").unwrap();
        store.record_linked_checkout(&format!("wt-{}","a".repeat(64)),&"unrelated receipt").unwrap();
    }

    #[test]
    fn agent_memory_lazy_unicode_exact_read_withdraw_reopen_preserves_other_domains() {
        let dir=tempfile::tempdir().unwrap();
        let other=tempfile::tempdir().unwrap();
        let other_project=tempfile::tempdir().unwrap();
        let a=scope('a');
        let mut store=open(dir.path());
        seed_unrelated(&mut store,&a);
        let active=enroll(&mut store,&a);
        let before=unrelated(&store.db);
        let initial_count=table_count(&store.db);
        let empty=store.agent_memory_list(&a,&active.stamp).unwrap();
        assert!(empty.notes.is_empty() && empty.can_save);
        assert_eq!((empty.stamp.enrollment_epoch(),empty.stamp.revision(),empty.stamp.live_count()),(1,0,0));
        assert!(!canonical_schema(&store.db).unwrap());
        for invalid in ["","  \n\t","bad\0body","bidi\u{202e}body"] {
            assert!(matches!(store.agent_memory_save(&a,&empty.stamp,invalid),Err(Error::Invalid)));
        }
        assert!(matches!(store.agent_memory_save(&a,&empty.stamp,&"🧪".repeat(1025)),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_save(&scope('b'),&empty.stamp,"foreign scope"),Err(Error::Conflict)));
        let mut other_store=Store::open(other.path(),"fixture-project","other-owner").unwrap();
        let other_active=enroll(&mut other_store,&a);
        assert!(matches!(other_store.agent_memory_list(&a,&active.stamp),Err(Error::Conflict)));
        assert!(matches!(other_store.agent_memory_save(&a,&empty.stamp,"foreign owner"),Err(Error::Conflict)));
        assert!(other_store.agent_memory_list(&a,&other_active.stamp).unwrap().notes.is_empty());
        let mut other_store=Store::open(other_project.path(),"different-project","fixture-owner").unwrap();
        let other_active=enroll(&mut other_store,&a);
        assert!(matches!(other_store.agent_memory_save(&a,&empty.stamp,"foreign project"),Err(Error::Conflict)));
        assert!(other_store.agent_memory_list(&a,&other_active.stamp).unwrap().notes.is_empty());
        assert!(!canonical_schema(&store.db).unwrap());
        assert_eq!(table_count(&store.db),initial_count);

        let body="  Tiếng Việt 🧪\n\tsecond exact line\n";
        let saved=store.agent_memory_save(&a,&empty.stamp,body).unwrap();
        assert_eq!(saved.id.len(),104);
        assert!(saved.id.starts_with("am-v1-0000000000000001-0000000000000001-"));
        assert_eq!((saved.stamp.revision(),saved.stamp.live_count()),(1,1));
        assert_eq!(table_count(&store.db),initial_count+1);
        assert_eq!(store.agent_memory_read(&a,&saved.stamp,&saved.id).unwrap().body,body);
        assert_eq!(store.agent_memory_read(&a,&saved.stamp,&saved.id).unwrap().provenance(),"owner-statement");
        assert!(matches!(store.agent_memory_save(&a,&empty.stamp,"stale"),Err(Error::Conflict)));
        assert!(matches!(store.agent_memory_read(&a,&empty.stamp,&saved.id),Err(Error::Conflict)));
        assert!(matches!(store.agent_memory_withdraw(&a,&empty.stamp,&saved.id),Err(Error::Conflict)));
        let exact="🧪".repeat(1024); // exact 4096 UTF-8 bytes
        let second=store.agent_memory_save(&a,&saved.stamp,&exact).unwrap();
        let current=store.agent_memory_list(&a,&active.stamp).unwrap();
        assert!(current.stamp==second.stamp);
        assert_eq!(current.notes.len(),2);
        assert_eq!(current.notes[0].preview,"  Tiếng Việt 🧪");
        assert!(current.notes[0].preview_truncated);
        assert_eq!(current.notes[1].preview,"🧪".repeat(64));
        assert!(current.notes[1].preview_truncated);
        assert_eq!(current.notes[1].body_bytes,4096);
        assert_eq!(store.agent_memory_read(&a,&current.stamp,&second.id).unwrap().body,exact);
        assert!(unrelated(&store.db)==before);
        drop(store);
        let mut store=open(dir.path());
        let reopened=store.agent_memory_list(&a,&active.stamp).unwrap();
        assert!(reopened==current);
        assert_eq!(store.agent_memory_read(&a,&reopened.stamp,&saved.id).unwrap().body,body);
        let removed=store.agent_memory_withdraw(&a,&reopened.stamp,&saved.id).unwrap();
        assert_eq!(removed.id,saved.id);
        assert_eq!((removed.stamp.revision(),removed.stamp.live_count()),(3,1));
        assert!(matches!(store.agent_memory_read(&a,&removed.stamp,&saved.id),Err(Error::Conflict)));
        assert_eq!(store.agent_memory_read(&a,&removed.stamp,&second.id).unwrap().body,exact);
        let removed=store.agent_memory_withdraw(&a,&removed.stamp,&second.id).unwrap();
        assert_eq!((removed.stamp.revision(),removed.stamp.live_count()),(4,0));
        assert!(unrelated(&store.db)==before);
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM agent_memory_v1 WHERE body IS NOT NULL"),0);
    }

    #[test]
    fn agent_memory_projected_cap_before_first_ddl_preserves_ordinary_enrollment() {
        for count in [63i64,64] {
            let dir=tempfile::tempdir().unwrap();
            let a=scope('a');
            let mut store=open(dir.path());
            let active=enroll(&mut store,&a);
            let extras=count-table_count(&store.db);
            assert!(extras>0);
            for n in 0..extras {
                store.db.execute_batch(&format!("CREATE TABLE fixture_memory_aux_{n}(value INTEGER NOT NULL) STRICT;")).unwrap();
                store.db.execute(&format!("INSERT INTO fixture_memory_aux_{n} VALUES(?1)"),[n]).unwrap();
            }
            assert_eq!(table_count(&store.db),count);
            let initial=store.agent_memory_list(&a,&active.stamp).unwrap();
            assert!(initial.notes.is_empty());
            assert_eq!(initial.can_save,count==63);
            assert!(!canonical_schema(&store.db).unwrap());
            if count==63 {
                let first=store.agent_memory_save(&a,&initial.stamp,"exact cap note").unwrap();
                assert_eq!(table_count(&store.db),64);
                drop(store);
                let mut store=open(dir.path());
                assert_eq!(store.agent_memory_read(&a,&first.stamp,&first.id).unwrap().body,"exact cap note");
                let removed=store.agent_memory_withdraw(&a,&first.stamp,&first.id).unwrap();
                assert_eq!(removed.stamp.live_count(),0);
                let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
                exact_meta(&store.db,2,0,0);
                let next=store.agent_enroll(&a,&retired.stamp,&witness()).unwrap();
                exact_meta(&store.db,3,0,0);
                let empty=store.agent_memory_list(&a,&next.stamp).unwrap();
                assert!(empty.can_save && empty.notes.is_empty());
                store.agent_memory_save(&a,&empty.stamp,"new lifetime at existing cap").unwrap();
                assert_eq!(table_count(&store.db),64);
                for n in 0..extras {
                    assert_eq!(scalar(&store.db,&format!("SELECT value FROM fixture_memory_aux_{n}")),n);
                }
            } else {
                assert!(matches!(store.agent_memory_save(&a,&initial.stamp,"no slot"),Err(Error::Rejected(_))));
                assert!(!canonical_schema(&store.db).unwrap());
                assert_eq!(table_count(&store.db),64);
                let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
                let next=store.agent_enroll(&a,&retired.stamp,&witness()).unwrap();
                assert_eq!(next.stamp.epoch(),3);
                assert!(!canonical_schema(&store.db).unwrap());
                drop(store);
                let mut store=open(dir.path());
                assert!(store.agent_enrollment_read(&a).unwrap()==next);
                let empty=store.agent_memory_list(&a,&next.stamp).unwrap();
                assert!(empty.notes.is_empty() && !empty.can_save);
                let notes=store.project_notes_list(&a).unwrap();
                store.project_note_save(&a,&notes.stamp,"ordinary project notes still work").unwrap();
                store.agent_enrollment_revoke(&a,&next.stamp).unwrap();
                assert_eq!(table_count(&store.db),64);
                assert!(!canonical_schema(&store.db).unwrap());
                for n in 0..extras {
                    assert_eq!(scalar(&store.db,&format!("SELECT value FROM fixture_memory_aux_{n}")),n);
                }
            }
        }
    }

    #[test]
    fn agent_memory_live_cap_per_lifetime_highwater_and_stale_ids() {
        let dir=tempfile::tempdir().unwrap();let a=scope('a');
        let mut store=open(dir.path());
        let active=enroll(&mut store,&a);
        let mut stamp=store.agent_memory_list(&a,&active.stamp).unwrap().stamp;
        let mut ids=Vec::new();
        for i in 0..MAX_LIVE {
            let saved=store.agent_memory_save(&a,&stamp,&format!("note {i}")).unwrap();
            assert_eq!(saved.stamp.live_count(),i+1);
            assert_eq!(saved.stamp.revision(),(i+1) as i64);
            assert!(!ids.contains(&saved.id));
            stamp=saved.stamp;ids.push(saved.id);
        }
        assert!(!store.agent_memory_list(&a,&active.stamp).unwrap().can_save);
        assert!(matches!(store.agent_memory_save(&a,&stamp,"129th"),Err(Error::Rejected(_))));
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM agent_memory_v1 WHERE ordinal>0"),128);
        for id in &ids {
            stamp=store.agent_memory_withdraw(&a,&stamp,id).unwrap().stamp;
        }
        assert_eq!((stamp.revision(),stamp.live_count()),(256,0));
        let extra=store.agent_memory_save(&a,&stamp,"129th lifetime save").unwrap();
        assert_eq!(extra.stamp.revision(),257);
        assert!(!ids.contains(&extra.id));
        let old=store.agent_memory_withdraw(&a,&extra.stamp,&extra.id).unwrap();
        let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
        exact_meta(&store.db,2,0,0);
        let next=store.agent_enroll(&a,&retired.stamp,&witness()).unwrap();
        let initial=store.agent_memory_list(&a,&next.stamp).unwrap();
        assert_eq!((initial.stamp.enrollment_epoch(),initial.stamp.revision()),(3,0));
        assert!(initial.notes.is_empty());
        assert!(matches!(store.agent_memory_save(&a,&old.stamp,"old lifetime"),Err(Error::Conflict)));
        let first=store.agent_memory_save(&a,&initial.stamp,"note 0").unwrap();
        assert!(first.id.starts_with("am-v1-0000000000000003-0000000000000001-"));
        assert_ne!(first.id,ids[0]);
        assert!(matches!(store.agent_memory_read(&a,&first.stamp,&ids[0]),Err(Error::Conflict)));
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Conflict)));
        assert!(matches!(store.agent_memory_withdraw(&a,&old.stamp,&first.id),Err(Error::Conflict)));
    }

    #[test]
    fn agent_memory_atomic_explicit_revoke_deletes_live_rows_and_rejects_old_path() {
        let dir=tempfile::tempdir().unwrap();let a=scope('a');
        let mut store=open(dir.path());
        seed_unrelated(&mut store,&a);
        let active=enroll(&mut store,&a);
        let initial=store.agent_memory_list(&a,&active.stamp).unwrap();
        let first=store.agent_memory_save(&a,&initial.stamp,"first private").unwrap();
        let second=store.agent_memory_save(&a,&first.stamp,"second private").unwrap();
        let original=exact_owned(&store.db);
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&first.stamp,1),Err(Error::Conflict)));
        assert!(exact_owned(&store.db)==original);
        let withdrawn=store.agent_memory_withdraw(&a,&second.stamp,&first.id).unwrap();
        let after_withdraw=exact_owned(&store.db);
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&second.stamp,2),Err(Error::Conflict)));
        assert!(exact_owned(&store.db)==after_withdraw);
        let third=store.agent_memory_save(&a,&withdrawn.stamp,"third private").unwrap();
        let exact=exact_owned(&store.db);let before=unrelated(&store.db);
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Rejected(_))));
        for count in [0,1,3] {
            assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&third.stamp,count),Err(Error::Conflict)));
        }
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&first.stamp,1),Err(Error::Conflict)));
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&scope('e'),&active.stamp,&third.stamp,2),Err(Error::Conflict)));
        assert!(exact_owned(&store.db)==exact);
        // Actual SQL failure in the parent enrollment CAS AFTER the memory
        // delete+meta update: a disposable expression index errors on an
        // even epoch. This exercises rollback, not a fake failed receipt.
        store.db.execute_batch("CREATE INDEX fixture_memory_fail_even ON agent_enrollment_v1(
            CASE WHEN epoch%2=0 THEN abs(-9223372036854775808) ELSE epoch END);").unwrap();
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&third.stamp,2),Err(Error::Database(_))));
        assert!(exact_owned(&store.db)==exact);
        assert!(unrelated(&store.db)==before);
        store.db.execute_batch("DROP INDEX fixture_memory_fail_even;").unwrap();
        let retired=store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&third.stamp,2).unwrap();
        assert_eq!(retired.withdrawn_count,2);
        assert_eq!(retired.memory_revision,0);
        assert_eq!(retired.enrollment.stamp.epoch(),2);
        assert!(retired.enrollment.active.is_none());
        exact_meta(&store.db,2,0,0);
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM agent_memory_v1 WHERE body IS NOT NULL"),0);
        assert!(matches!(store.agent_memory_read(&a,&third.stamp,&second.id),Err(Error::Conflict)));
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&third.stamp,2),Err(Error::Conflict)));
        assert!(unrelated(&store.db)==before);
        drop(store);
        let mut store=open(dir.path());
        let mut state=retired.enrollment;
        for epoch in [3i64,5,7] {
            let next=store.agent_enroll(&a,&state.stamp,&witness()).unwrap();
            exact_meta(&store.db,epoch,0,0);
            assert!(store.agent_memory_list(&a,&next.stamp).unwrap().notes.is_empty());
            state=store.agent_enrollment_revoke(&a,&next.stamp).unwrap();
            exact_meta(&store.db,epoch+1,0,0);
        }
        assert!(unrelated(&store.db)==before);
    }

    #[test]
    fn agent_memory_schema_guards_refuse_alias_future_inbound_and_extra_downgrade_edges() {
        let dir=tempfile::tempdir().unwrap();let a=scope('a');
        let mut store=open(dir.path());
        let mut active=enroll(&mut store,&a);
        let initial=store.agent_memory_list(&a,&active.stamp).unwrap();
        let before=unrelated(&store.db);
        // Case-insensitive alias may be a non-table schema object.
        store.db.execute_batch("CREATE INDEX AGENT_MEMORY_V1 ON workspace(revision);").unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_save(&a,&initial.stamp,"not here"),Err(Error::Invalid)));
        store.db.execute_batch("DROP INDEX AGENT_MEMORY_V1;").unwrap();
        store.db.execute_batch("CREATE TABLE agent_memory_v1(ordinal INTEGER,body TEXT);").unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute_batch("DROP TABLE agent_memory_v1;").unwrap();
        // A canonical but empty installed table is not first-use absence.
        store.db.execute_batch(DDL).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute_batch("DROP TABLE agent_memory_v1;").unwrap();
        // Future incoming FK before lazy CREATE. Refuse first Save, while
        // empty ordinary enrollment transitions do not reserve/install it.
        store.db.pragma_update(None,"foreign_keys",false).unwrap();
        store.db.execute_batch("CREATE TABLE fixture_memory_future(
            target INTEGER REFERENCES AGENT_MEMORY_V1(ordinal) ON DELETE CASCADE) STRICT;
            INSERT INTO fixture_memory_future VALUES(1);").unwrap();
        store.db.pragma_update(None,"foreign_keys",true).unwrap();
        assert!(matches!(store.agent_memory_save(&a,&initial.stamp,"blocked future edge"),Err(Error::Invalid)));
        assert!(!canonical_schema(&store.db).unwrap());
        let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
        active=store.agent_enroll(&a,&retired.stamp,&witness()).unwrap();
        assert!(!canonical_schema(&store.db).unwrap());
        assert_eq!(scalar(&store.db,"SELECT target FROM fixture_memory_future"),1);
        store.db.execute_batch("DROP TABLE fixture_memory_future;").unwrap();
        let ready=store.agent_memory_list(&a,&active.stamp).unwrap();
        let saved=store.agent_memory_save(&a,&ready.stamp,"actual private memory").unwrap();
        let exact=exact_owned(&store.db);
        // The now-present owned canonical edge is accepted by this binary.
        // The literal earlier C1b inbound rule would reject it: source
        // model from old existing_table, not an executed older binary.
        let old_inbound_rule=inspect_main_foreign_keys(&store.db,|edge|{
            if edge.target.eq_ignore_ascii_case(super::super::TABLE) {return Err(Error::Invalid);}
            Ok(())
        });
        assert!(matches!(old_inbound_rule,Err(Error::Invalid)));
        assert!(super::super::existing_table(&store.db).unwrap());
        let mut count=0;
        inspect_main_foreign_keys(&store.db,|edge|{
            if edge.source==TABLE {
                assert!(edge.target==super::super::TABLE && edge.id==0 && edge.seq==0
                    && edge.from=="ledger" && edge.to==Some("singleton")
                    && edge.update=="NO ACTION" && edge.delete=="RESTRICT");
                count+=1;
            }
            Ok(())
        }).unwrap();
        assert_eq!(count,1);
        store.db.execute_batch("CREATE TABLE fixture_memory_child(
            target INTEGER REFERENCES \"AGENT_MEMORY_V1\"(ordinal) ON DELETE CASCADE) STRICT;
            INSERT INTO fixture_memory_child VALUES(1);").unwrap();
        {
            let tx=store.db.transaction().unwrap();
            assert_eq!(tx.execute("DELETE FROM agent_memory_v1 WHERE ordinal=1",[]).unwrap(),1);
            assert_eq!(scalar(&tx,"SELECT count(*) FROM fixture_memory_child"),0);
            tx.rollback().unwrap();
        }
        assert!(matches!(store.agent_memory_withdraw(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&saved.stamp,1),Err(Error::Invalid)));
        assert_eq!(scalar(&store.db,"SELECT target FROM fixture_memory_child"),1);
        assert!(exact_owned(&store.db)==exact);
        store.db.execute_batch("DROP TABLE fixture_memory_child;").unwrap();
        // A quoted/casefolded implicit-PK incoming enrollment edge is not
        // the exact canonical explicit singleton FK. Nor is an index-based
        // FK to the epoch column, even if a unique index permits it.
        for ddl in [
            "CREATE TABLE fixture_memory_extra(ledger INTEGER REFERENCES \"AGENT_ENROLLMENT_V1\") STRICT",
            "CREATE TABLE fixture_memory_extra(ledger INTEGER REFERENCES agent_enrollment_v1(singleton), second INTEGER REFERENCES agent_enrollment_v1(singleton)) STRICT",
        ] {
            store.db.execute_batch(ddl).unwrap();
            assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
            assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&saved.stamp,1),Err(Error::Invalid)));
            assert!(exact_owned(&store.db)==exact);
            store.db.execute_batch("DROP TABLE fixture_memory_extra;").unwrap();
        }
        store.db.execute_batch("CREATE UNIQUE INDEX fixture_memory_epoch ON agent_enrollment_v1(epoch);
            CREATE TABLE fixture_memory_extra(ledger INTEGER REFERENCES agent_enrollment_v1(epoch) ON UPDATE CASCADE) STRICT;
            INSERT INTO fixture_memory_extra VALUES(3);").unwrap();
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&saved.stamp,1),Err(Error::Invalid)));
        assert_eq!(scalar(&store.db,"SELECT ledger FROM fixture_memory_extra"),3);
        store.db.execute_batch("DROP TABLE fixture_memory_extra; DROP INDEX fixture_memory_epoch;").unwrap();
        store.db.execute_batch("CREATE TRIGGER fixture_memory_trigger AFTER UPDATE ON workspace
            BEGIN UPDATE agent_memory_v1 SET body='unrelated hidden change' WHERE ordinal>0; END;").unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&saved.stamp,1),Err(Error::Invalid)));
        assert!(exact_owned(&store.db)==exact);
        store.db.execute_batch("DROP TRIGGER fixture_memory_trigger;").unwrap();
        assert_eq!(store.agent_memory_read(&a,&saved.stamp,&saved.id).unwrap().body,"actual private memory");
        assert!(unrelated(&store.db)==before);
    }

    #[test]
    fn agent_memory_all_rows_validated_not_hidden_by_epoch_and_invalid_old_transition() {
        let dir=tempfile::tempdir().unwrap();let a=scope('a');
        let mut store=open(dir.path());
        let active=enroll(&mut store,&a);
        let initial=store.agent_memory_list(&a,&active.stamp).unwrap();
        let saved=store.agent_memory_save(&a,&initial.stamp,"private note").unwrap();
        let old=exact_owned(&store.db);
        // A valid-looking SQL row in another odd epoch must reject the
        // entire ledger, not disappear from a SELECT filtered by epoch.
        store.db.execute("UPDATE agent_memory_v1 SET enrollment_epoch=3 WHERE ordinal=1",[]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_read(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_save(&a,&saved.stamp,"not accepted"),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_withdraw(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        let invalid=exact_owned(&store.db);
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&saved.stamp,1),Err(Error::Invalid)));
        assert!(exact_owned(&store.db)==invalid);
        store.db.execute("UPDATE agent_memory_v1 SET enrollment_epoch=1 WHERE ordinal=1",[]).unwrap();
        assert!(exact_owned(&store.db)==old);
        // Mixed rows, wrong meta and a body valid under SQL length alone.
        store.db.execute("UPDATE agent_memory_v1 SET revision=2 WHERE ordinal=0",[]).unwrap();
        store.db.execute("INSERT INTO agent_memory_v1(ordinal,ledger,enrollment_epoch,body) VALUES(2,1,3,'stale')",[]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("DELETE FROM agent_memory_v1 WHERE ordinal=2",[]).unwrap();
        store.db.execute("UPDATE agent_memory_v1 SET revision=1,owner='foreign' WHERE ordinal=0",[]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET owner='fixture-owner',enrollment_epoch=2 WHERE ordinal=0",[]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET enrollment_epoch=1,project='foreign' WHERE ordinal=0",[]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET project='fixture-project',scope=?1 WHERE ordinal=0",[scope('e')]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET scope=?1,incarnation=?2 WHERE ordinal=0",params![&a,"0".repeat(32)]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET incarnation=?1,revision=0 WHERE ordinal=0",
            [active.stamp.incarnation.as_deref().unwrap()]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET revision=1 WHERE ordinal=0",[]).unwrap();
        store.db.execute("UPDATE agent_memory_v1 SET body=?1 WHERE ordinal=1",["\u{202e}bad"]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET body='private note' WHERE ordinal=1",[]).unwrap();
        // Read exact metadata independently of SQLite CHECK assumptions.
        store.db.pragma_update(None,"ignore_check_constraints",true).unwrap();
        store.db.execute("UPDATE agent_memory_v1 SET owner='must be NULL' WHERE ordinal=1",[]).unwrap();
        store.db.pragma_update(None,"ignore_check_constraints",false).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET owner=NULL WHERE ordinal=1",[]).unwrap();
        assert!(exact_owned(&store.db)==old);
        // Even revision with one live row is unreachable from epoch zero
        // by Save/Withdraw, although ordinal and withdrawal capacity fit.
        store.db.execute("UPDATE agent_memory_v1 SET revision=2 WHERE ordinal=0",[]).unwrap();
        let impossible=exact_owned(&store.db);
        assert!(matches!(store.agent_memory_list(&a,&active.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_read(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_save(&a,&saved.stamp,"not accepted"),Err(Error::Invalid)));
        assert!(matches!(store.agent_memory_withdraw(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&saved.stamp,1),Err(Error::Invalid)));
        assert!(exact_owned(&store.db)==impossible);
        store.db.execute("UPDATE agent_memory_v1 SET revision=1 WHERE ordinal=0",[]).unwrap();
        assert!(exact_owned(&store.db)==old);
        // A structurally valid changed body under the same raw meta revision
        // is detected by the accepted bounded row witness, not count alone.
        store.db.execute("UPDATE agent_memory_v1 SET body='different note' WHERE ordinal=1",[]).unwrap();
        assert!(matches!(store.agent_memory_read(&a,&saved.stamp,&saved.id),Err(Error::Conflict)));
        store.db.execute("UPDATE agent_memory_v1 SET body='private note' WHERE ordinal=1",[]).unwrap();
        let retired=store.agent_enrollment_revoke_with_memory(&a,&active.stamp,&saved.stamp,1).unwrap().enrollment;
        exact_meta(&store.db,2,0,0);
        store.db.execute("INSERT INTO agent_memory_v1(ordinal,ledger,enrollment_epoch,body) VALUES(1,1,1,'old hidden')",[]).unwrap();
        let invalid=exact_owned(&store.db);
        assert!(matches!(store.agent_enroll(&a,&retired.stamp,&witness()),Err(Error::Invalid)));
        assert!(exact_owned(&store.db)==invalid);
        store.db.execute("DELETE FROM agent_memory_v1 WHERE ordinal=1",[]).unwrap();
        let next=store.agent_enroll(&a,&retired.stamp,&witness()).unwrap();
        assert!(store.agent_memory_list(&a,&next.stamp).unwrap().notes.is_empty());
        let first=store.agent_memory_list(&a,&next.stamp).unwrap();
        store.agent_memory_save(&a,&first.stamp,"one").unwrap();
        store.db.execute("UPDATE agent_memory_v1 SET revision=129 WHERE ordinal=0",[]).unwrap();
        for n in 2..=129i64 {
            store.db.execute("INSERT INTO agent_memory_v1(ordinal,ledger,enrollment_epoch,body) VALUES(?1,1,3,'extra')",[n]).unwrap();
        }
        assert!(matches!(store.agent_memory_list(&a,&next.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke(&a,&next.stamp),Err(Error::Invalid)));
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM agent_memory_v1 WHERE ordinal>0"),129);
    }

    #[test]
    fn agent_memory_revision_reserves_every_live_withdrawal_and_epoch_reset_never_strands() {
        let dir=tempfile::tempdir().unwrap();let a=scope('a');
        let mut store=open(dir.path());
        let active=enroll(&mut store,&a);
        let empty=store.agent_memory_list(&a,&active.stamp).unwrap();
        let first=store.agent_memory_save(&a,&empty.stamp,"first").unwrap();
        let second=store.agent_memory_save(&a,&first.stamp,"second").unwrap();
        // Synthetic largest parity-correct high-water with two live
        // old ordinals and enough room to withdraw both. MAX is odd.
        store.db.execute("UPDATE agent_memory_v1 SET revision=?1 WHERE ordinal=0",[i64::MAX-3]).unwrap();
        let exact=store.agent_memory_list(&a,&active.stamp).unwrap();
        assert_eq!(exact.stamp.revision(),i64::MAX-3);
        assert_eq!(exact.stamp.live_count(),2);
        assert!(!exact.can_save);
        assert!(matches!(store.agent_memory_save(&a,&exact.stamp,"would strand"),Err(Error::Rejected(_))));
        let removed=store.agent_memory_withdraw(&a,&exact.stamp,&first.id).unwrap();
        assert_eq!((removed.stamp.revision(),removed.stamp.live_count()),(i64::MAX-2,1));
        let removed=store.agent_memory_withdraw(&a,&removed.stamp,&second.id).unwrap();
        assert_eq!((removed.stamp.revision(),removed.stamp.live_count()),(i64::MAX-1,0));
        assert!(matches!(store.agent_memory_save(&a,&removed.stamp,"no wrap"),Err(Error::Rejected(_))));
        let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
        exact_meta(&store.db,2,0,0);
        let next=store.agent_enroll(&a,&retired.stamp,&witness()).unwrap();
        exact_meta(&store.db,3,0,0);
        let fresh=store.agent_memory_list(&a,&next.stamp).unwrap();
        let new=store.agent_memory_save(&a,&fresh.stamp,"new lifetime first").unwrap();
        assert_eq!(new.stamp.revision(),1);
        assert_ne!(new.id,first.id);
        // Invalid high-water that would strand one actual live row fails.
        store.db.execute("UPDATE agent_memory_v1 SET revision=?1 WHERE ordinal=0",[i64::MAX]).unwrap();
        assert!(matches!(store.agent_memory_list(&a,&next.stamp),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke(&a,&next.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_memory_v1 SET revision=?1 WHERE ordinal=0",[i64::MAX-2]).unwrap();
        let bound=store.agent_memory_list(&a,&next.stamp).unwrap();
        assert_eq!(bound.stamp.revision(),i64::MAX-2);
        assert!(!bound.can_save);
        let retired=store.agent_enrollment_revoke_with_memory(&a,&next.stamp,&bound.stamp,1).unwrap();
        assert_eq!(retired.withdrawn_count,1);
        exact_meta(&store.db,4,0,0);
    }
}
