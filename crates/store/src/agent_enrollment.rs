//! Owner-bound enrollment storage and its separately scoped owner-authored
//! memory ledger. No automatic capture, prompt, provider, tool, route or
//! authority. A trusted future native host must independently validate the selected current
//! conversation, physical directory and original owner session before using
//! these low-level methods. Same accepted intact SQLite lineage only; no
//! restored backup, trusted time, physical erasure or external-write claim.
use super::{Error, Result, Store};
use super::schema_guard::{
    bounded_text, inspect_main_foreign_keys, install_table, projected_capacity,
    reject_main_triggers, schema_matches, workspace_identity,
};
use rusqlite::{params, types::ValueRef, Connection, Transaction, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};

pub mod memory;

const MAX_CHAT_WITNESS_BYTES:usize=8*1024*1024;
const TABLE:&str="agent_enrollment_v1";
const DDL:&str="CREATE TABLE agent_enrollment_v1 (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    project TEXT NOT NULL,
    owner TEXT NOT NULL,
    scope TEXT NOT NULL CHECK(length(scope)=71),
    incarnation TEXT NOT NULL CHECK(length(incarnation)=32),
    epoch INTEGER NOT NULL CHECK(epoch>0),
    thread_id TEXT CHECK(thread_id IS NULL OR length(thread_id)=64),
    origin_turn_id TEXT CHECK(origin_turn_id IS NULL OR length(origin_turn_id)=64),
    origin_tip_digest TEXT CHECK(origin_tip_digest IS NULL OR length(origin_tip_digest)=71),
    archive_revision INTEGER CHECK(archive_revision IS NULL OR archive_revision BETWEEN 0 AND 4294967295),
    CHECK((thread_id IS NULL AND origin_turn_id IS NULL AND origin_tip_digest IS NULL AND archive_revision IS NULL)
       OR (thread_id IS NOT NULL AND origin_turn_id IS NOT NULL AND origin_tip_digest IS NOT NULL AND archive_revision IS NOT NULL))
) STRICT";

fn lower_hex(value:&str,n:usize)->bool {
    value.len()==n && value.bytes().all(|b|b.is_ascii_digit() || matches!(b,b'a'..=b'f'))
}

fn valid_digest(value:&str)->bool {
    value.len()==71 && value.strip_prefix("sha256:").is_some_and(|v|lower_hex(v,64))
}

fn valid_incarnation(value:&str)->bool {
    lower_hex(value,32) && value.bytes().any(|b|b!=b'0')
}

fn digest(value:&impl Serialize)->Result<String> {
    Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(value)?)))
}

/// A historical enrollment-origin witness supplied by the trusted host.
/// This type validates only bounded canonical shape, not authorization,
/// actual provenance, a live recipient or the current provider conversation.
/// The tip digest is domain-separated by the future host from a private
/// confirmed DirectTip; no provider session or transcript is stored here.
#[derive(Clone, PartialEq, Eq)]
pub struct DirectWitness {
    thread_id:String,
    origin_turn_id:String,
    origin_tip_digest:String,
    archive_revision:u32,
}

impl DirectWitness {
    pub fn new(thread_id:&str,origin_turn_id:&str,origin_tip_digest:&str,archive_revision:u32)->Result<Self> {
        if !lower_hex(thread_id,64) || !lower_hex(origin_turn_id,64)
            || !valid_digest(origin_tip_digest)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            thread_id:thread_id.to_owned(),
            origin_turn_id:origin_turn_id.to_owned(),
            origin_tip_digest:origin_tip_digest.to_owned(),
            archive_revision,
        })
    }

    pub fn thread_id(&self)->&str { &self.thread_id }
    pub fn origin_turn_id(&self)->&str { &self.origin_turn_id }
    pub fn origin_tip_digest(&self)->&str { &self.origin_tip_digest }
    pub fn archive_revision(&self)->u32 { self.archive_revision }
}

/// Entire current low-level CAS state, not a bearer credential or wire value.
/// Epoch zero is only a genuinely absent table; once installed, its singleton
/// is never removed or recreated from an empty row. Scope is immutable even
/// when no enrollment is active. No serialization or raw provider data.
#[derive(Clone, PartialEq, Eq)]
pub struct Stamp {
    project:String,
    owner:String,
    scope:String,
    incarnation:Option<String>,
    epoch:i64,
    active:Option<DirectWitness>,
}

impl Stamp {
    pub fn epoch(&self)->i64 { self.epoch }
}

/// Opaque logical IDs minted by the enrolled ledger, never external agent
/// identities, capability targets, credentials or provider session IDs.
#[derive(Clone, PartialEq, Eq)]
pub struct Enrollment {
    agent_id:String,
    lifetime_id:String,
    witness:DirectWitness,
}

impl Enrollment {
    pub fn agent_id(&self)->&str { &self.agent_id }
    pub fn lifetime_id(&self)->&str { &self.lifetime_id }
    pub fn witness(&self)->&DirectWitness { &self.witness }
}

#[derive(PartialEq, Eq)]
pub struct Snapshot {
    pub stamp:Stamp,
    pub active:Option<Enrollment>,
}

fn snapshot(stamp:Stamp)->Result<Snapshot> {
    let active=stamp.active.as_ref().map(|w| {
        let incarnation=stamp.incarnation.as_deref().ok_or(Error::Invalid)?;
        // Domain-separated identities include the positive issued ordinal,
        // so even digest collision cannot reuse an earlier within-ledger ID.
        // Explicit next enrollment starts a different lifetime and agent.
        let id=|domain:&str,prefix:&str| -> Result<String> {
            let key=digest(&(domain,&stamp.project,&stamp.owner,&stamp.scope,incarnation,stamp.epoch))?;
            Ok(format!("{prefix}-v1-{:016x}-{key}",stamp.epoch))
        };
        Ok::<_,Error>(Enrollment {
            agent_id:id("dreaming-direct-enrollment-agent-id-v1","ag")?,
            lifetime_id:id("dreaming-direct-enrollment-lifetime-id-v1","al")?,
            witness:w.clone(),
        })
    }).transpose()?;
    Ok(Snapshot {stamp,active})
}

// Called only by an explicit enrollment inspection or mutation, never by
// Store::open. Even before the table exists, an unrelated FK could target
// it and later change or constrain another table on enrollment/revocation.
// The exact same bounded Stage A metadata scan and projected ceiling apply.
// The empty read or rejected enrollment must not install any DDL.
fn existing_table(db:&Connection)->Result<bool> {
    reject_main_triggers(db)?;
    {
        // SQLite identifiers are ASCII case-insensitive. A differently
        // spelled lookalike is not absence, even if the exact lookup below
        // uses the canonical binary name.
        let mut stmt=db.prepare_cached(
            "SELECT name FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE LIMIT 2")?;
        let mut rows=stmt.query([TABLE])?;
        if let Some(row)=rows.next()? {
            if bounded_text(row.get_ref(0)?,4096)? != TABLE || rows.next()?.is_some() {
                return Err(Error::Invalid);
            }
        }
    }
    let schema=schema_matches(db,TABLE,DDL)?;
    if schema==Some(false) { return Err(Error::Invalid); }
    // Only the exact new owned memory table may reference the enrollment
    // singleton. An older memory-unaware enrollment API rejects this edge
    // even when the memory ledger is empty. It is a downgrade fence for
    // enrollment, not a claim that an old app cannot open its Store.
    let has_memory=memory::canonical_schema(db)?;
    if has_memory && schema!=Some(true) { return Err(Error::Invalid); }
    let mut canonical_edges=0usize;
    let count=inspect_main_foreign_keys(db,|edge| {
        if !edge.target.eq_ignore_ascii_case(TABLE) { return Ok(()); }
        if has_memory && schema==Some(true) && edge.source==memory::TABLE
            && edge.target==TABLE && edge.id==0 && edge.seq==0
            && edge.from=="ledger" && edge.to==Some("singleton")
            && edge.update=="NO ACTION" && edge.delete=="RESTRICT"
            && canonical_edges==0
        {
            canonical_edges+=1;
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    })?;
    if has_memory!=(canonical_edges==1) { return Err(Error::Invalid); }
    projected_capacity(count,schema.is_none() as usize)?;
    Ok(schema==Some(true))
}

fn load(db:&Connection,scope:&str)->Result<Stamp> {
    if !valid_digest(scope) { return Err(Error::Invalid); }
    let (project,owner)=workspace_identity(db)?;
    if !existing_table(db)? {
        return Ok(Stamp {project,owner,scope:scope.to_owned(),incarnation:None,epoch:0,active:None});
    }
    let mut stmt=db.prepare_cached(
        "SELECT singleton,project,owner,scope,incarnation,epoch,thread_id,origin_turn_id,origin_tip_digest,archive_revision
         FROM main.agent_enrollment_v1 ORDER BY rowid LIMIT 2")?;
    let mut rows=stmt.query([])?;
    // Existing table without singleton is not initial state. A valid first
    // Enroll installs both the table and the positive row in one transaction.
    let row=rows.next()?.ok_or(Error::Invalid)?;
    if row.get::<_,i64>(0)? != 1 { return Err(Error::Invalid); }
    if bounded_text(row.get_ref(1)?,4096)?!=project.as_str()
        || bounded_text(row.get_ref(2)?,4096)?!=owner.as_str()
        || bounded_text(row.get_ref(3)?,71)?!=scope
    {
        return Err(Error::Conflict);
    }
    let incarnation=bounded_text(row.get_ref(4)?,32)?.to_owned();
    let epoch=row.get::<_,i64>(5)?;
    if epoch<=0 || !valid_incarnation(&incarnation) { return Err(Error::Invalid); }
    let active=match row.get_ref(6)? {
        ValueRef::Null => {
            if !matches!(row.get_ref(7)?,ValueRef::Null)
                || !matches!(row.get_ref(8)?,ValueRef::Null)
                || !matches!(row.get_ref(9)?,ValueRef::Null)
            {
                return Err(Error::Invalid);
            }
            None
        }
        thread => {
            let thread=bounded_text(thread,64)?;
            let turn=bounded_text(row.get_ref(7)?,64)?;
            let tip=bounded_text(row.get_ref(8)?,71)?;
            let archive=u32::try_from(row.get::<_,i64>(9)?).map_err(|_|Error::Invalid)?;
            Some(DirectWitness::new(thread,turn,tip,archive)?)
        }
    };
    // The only valid transitions alternate explicit Enroll and Revoke.
    // Reserve a revocation step: a legitimate new active enrollment can
    // never become impossible to revoke because epoch capacity ran out.
    if active.is_some()!=(epoch%2==1)
        || (active.is_some() && epoch.checked_add(1).is_none())
        || rows.next()?.is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(Stamp {project,owner,scope:scope.to_owned(),incarnation:Some(incarnation),epoch,active})
}

fn require_current(current:&Stamp,expected:&Stamp)->Result<()> {
    if current!=expected { return Err(Error::Conflict); }
    Ok(())
}

fn persist_enroll(tx:&Transaction<'_>,old:&Stamp,new:&Stamp)->Result<()> {
    let active=new.active.as_ref().ok_or(Error::Invalid)?;
    let incarnation=new.incarnation.as_deref().ok_or(Error::Invalid)?;
    let changed=if let Some(prior)=old.incarnation.as_deref() {
        tx.execute(
            "UPDATE main.agent_enrollment_v1 SET epoch=?1,thread_id=?2,origin_turn_id=?3,origin_tip_digest=?4,archive_revision=?5
             WHERE singleton=1 AND project=?6 AND owner=?7 AND scope=?8 AND incarnation=?9 AND epoch=?10
             AND thread_id IS NULL AND origin_turn_id IS NULL AND origin_tip_digest IS NULL AND archive_revision IS NULL",
            params![new.epoch,&active.thread_id,&active.origin_turn_id,&active.origin_tip_digest,
                i64::from(active.archive_revision),&old.project,&old.owner,&old.scope,prior,old.epoch])?
    } else {
        // Only this explicit valid first Enroll installs the fixed schema.
        // A failed insert or commit cannot leave an empty ledger behind.
        install_table(tx,TABLE,DDL)?;
        tx.execute(
            "INSERT INTO main.agent_enrollment_v1
             (singleton,project,owner,scope,incarnation,epoch,thread_id,origin_turn_id,origin_tip_digest,archive_revision)
             VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![&new.project,&new.owner,&new.scope,incarnation,new.epoch,&active.thread_id,
                &active.origin_turn_id,&active.origin_tip_digest,i64::from(active.archive_revision)])?
    };
    if changed!=1 { return Err(Error::Conflict); }
    Ok(())
}

impl Store {
    /// Explicit native enrollment proof only. Same existing bounded
    /// durable chat read, not a separate permission or ordinary chat reader.
    pub fn agent_enrollment_chat_read<T:DeserializeOwned>(&self)->Result<T> {
        self.owner_history_chat_read()
    }

    /// Bounded canonical chat singleton for deliberate native owner history
    /// proof. Unlike the ordinary reader, absence and invalid BLOBs fail
    /// closed before owned serde decoding. This grants no enrollment, export,
    /// renderer access or other authority; the native caller checks scope.
    pub fn owner_history_chat_read<T:DeserializeOwned>(&self)->Result<T> {
        let mut stmt=self.db.prepare_cached(
            "SELECT singleton,CASE WHEN typeof(state)='blob'
             AND length(state) BETWEEN 1 AND ?1 THEN state ELSE NULL END
             FROM main.chat ORDER BY rowid LIMIT 2")?;
        let mut rows=stmt.query([MAX_CHAT_WITNESS_BYTES as i64])?;
        let row=rows.next()?.ok_or(Error::Invalid)?;
        if row.get::<_,i64>(0)?!=1 { return Err(Error::Invalid); }
        let bytes=match row.get_ref(1)? {
            ValueRef::Blob(bytes) if !bytes.is_empty() && bytes.len()<=MAX_CHAT_WITNESS_BYTES=>bytes,
            _=>return Err(Error::Invalid),
        };
        let decoded=serde_json::from_slice(bytes)?;
        if rows.next()?.is_some() { return Err(Error::Invalid); }
        Ok(decoded)
    }

    /// Explicit owner metadata inspection only; no DDL, new random identity,
    /// memory notes, authority or delivery. Host supplies the physical scope.
    pub fn agent_enrollment_read(&self,scope:&str)->Result<Snapshot> {
        let tx=self.db.unchecked_transaction()?;
        let value=snapshot(load(&tx,scope)?)?;
        tx.commit()?;
        Ok(value)
    }

    /// Explicit owner-selected conversation enrollment. Host must authenticate
    /// and validate the actual current Direct witness outside this low-level
    /// storage contract. Never adopt an existing active lifetime, even if the
    /// same thread was proposed; revoke explicitly first.
    pub fn agent_enroll(&mut self,scope:&str,expected:&Stamp,witness:&DirectWitness)->Result<Snapshot> {
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current=load(&tx,scope)?;
        require_current(&current,expected)?;
        if current.active.is_some() { return Err(Error::Conflict); }
        let epoch=current.epoch.checked_add(1).ok_or(Error::Conflict)?;
        if epoch.checked_add(1).is_none() { return Err(Error::Conflict); }
        let incarnation=match &current.incarnation {
            Some(value)=>value.clone(),
            None=>{
                // New noncredential lineage only on the first explicit write.
                let value=tx.query_row("SELECT lower(hex(randomblob(16)))",[],|r|r.get::<_,String>(0))?;
                if !valid_incarnation(&value) { return Err(Error::Invalid); }
                value
            }
        };
        let new=Stamp {
            project:current.project.clone(),owner:current.owner.clone(),scope:current.scope.clone(),
            incarnation:Some(incarnation),epoch,active:Some(witness.clone()),
        };
        let memory_exists=memory::advance_empty_on_enroll(&tx,&current,&new)?;
        persist_enroll(&tx,&current,&new)?;
        memory::verify_empty_transition(&tx,&new,memory_exists)?;
        let value=snapshot(new)?;
        tx.commit()?;
        Ok(value)
    }

    /// Explicit exact owner revocation, even when the previously selected
    /// conversation is no longer eligible. This original action cannot erase
    /// live memory bodies; the dual-stamp explicit confirmation is separate.
    pub fn agent_enrollment_revoke(&mut self,scope:&str,expected:&Stamp)->Result<Snapshot> {
        Ok(self.revoke_enrollment(scope,expected,None)?.enrollment)
    }

    /// Explicitly confirmed logical withdrawal of every live memory in this
    /// enrollment plus revocation, atomically. Both exact current low-level
    /// stamps and the positive confirmed count are required. The trusted
    /// owner host must separately obtain actual consent; this is not auth.
    pub fn agent_enrollment_revoke_with_memory(&mut self,scope:&str,expected:&Stamp,
        expected_memory:&memory::Stamp,confirmed_live_count:usize)->Result<memory::RevocationReceipt>
    {
        self.revoke_enrollment(scope,expected,Some((expected_memory,confirmed_live_count)))
    }

    fn revoke_enrollment(&mut self,scope:&str,expected:&Stamp,
        confirmation:Option<(&memory::Stamp,usize)>)->Result<memory::RevocationReceipt>
    {
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current=load(&tx,scope)?;
        require_current(&current,expected)?;
        let active=current.active.as_ref().ok_or(Error::Conflict)?;
        let incarnation=current.incarnation.as_deref().ok_or(Error::Invalid)?;
        let epoch=current.epoch.checked_add(1).ok_or(Error::Conflict)?;
        let (memory_exists,withdrawn_count)=memory::retire_on_revoke(&tx,&current,epoch,confirmation)?;
        if tx.execute(
            "UPDATE main.agent_enrollment_v1 SET epoch=?1,thread_id=NULL,origin_turn_id=NULL,origin_tip_digest=NULL,archive_revision=NULL
             WHERE singleton=1 AND project=?2 AND owner=?3 AND scope=?4 AND incarnation=?5 AND epoch=?6
             AND thread_id=?7 AND origin_turn_id=?8 AND origin_tip_digest=?9 AND archive_revision=?10",
            params![epoch,&current.project,&current.owner,&current.scope,incarnation,current.epoch,
                &active.thread_id,&active.origin_turn_id,&active.origin_tip_digest,i64::from(active.archive_revision)])?!=1
        {
            return Err(Error::Conflict);
        }
        let new=Stamp {
            project:current.project,owner:current.owner,scope:current.scope,incarnation:current.incarnation,
            epoch,active:None,
        };
        memory::verify_empty_transition(&tx,&new,memory_exists)?;
        let value=memory::RevocationReceipt {
            enrollment:snapshot(new)?,memory_revision:0,withdrawn_count,
        };
        tx.commit()?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{owner_rule, Replay, Snapshot as WorkspaceSnapshot};

    fn scope(c:char)->String {
        format!("sha256:{}",c.to_string().repeat(64))
    }

    fn witness(c:char,archive:u32)->DirectWitness {
        DirectWitness::new(&c.to_string().repeat(64),&"c".repeat(64),&scope('d'),archive).unwrap()
    }

    fn open(path:&std::path::Path)->Store {
        Store::open(path,"fixture-project","fixture-owner").unwrap()
    }

    fn scalar(db:&Connection,sql:&str)->i64 {
        db.query_row(sql,[],|r|r.get(0)).unwrap()
    }

    fn table_count(db:&Connection)->i64 {
        scalar(db,"SELECT count(*) FROM main.sqlite_schema WHERE type='table'")
    }

    fn enrollment_exists(db:&Connection)->i64 {
        scalar(db,"SELECT count(*) FROM main.sqlite_schema WHERE name='agent_enrollment_v1'")
    }

    fn unrelated(db:&Connection)->Vec<Vec<Vec<rusqlite::types::Value>>> {
        // Exact durable witnesses of every current unrelated Store domain,
        // including existing Stage A owner/project notes. No provider work.
        let mut all=Vec::new();
        for sql in [
            "SELECT * FROM main.workspace ORDER BY singleton",
            "SELECT * FROM main.chat ORDER BY singleton",
            "SELECT * FROM main.receipts ORDER BY actor,request",
            "SELECT * FROM main.streams ORDER BY id",
            "SELECT * FROM main.effects ORDER BY id",
            "SELECT * FROM main.owner_rule_v1 ORDER BY singleton",
            "SELECT * FROM main.linked_checkout_receipts ORDER BY id",
            "SELECT * FROM main.project_notes_meta_v1 ORDER BY singleton",
            "SELECT * FROM main.project_notes_v1 ORDER BY ordinal",
        ] {
            let mut stmt=db.prepare(sql).unwrap();
            let n=stmt.column_count();
            let rows=stmt.query_map([],|row|{
                (0..n).map(|i|row.get::<_,rusqlite::types::Value>(i)).collect::<rusqlite::Result<Vec<_>>>()
            }).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
            all.push(rows);
        }
        all
    }

    #[test]
    fn agent_enrollment_lazy_scope_cas_reopen_revoke_and_distinct_lifetime() {
        let dir=tempfile::tempdir().unwrap();
        let other=tempfile::tempdir().unwrap();
        let a=scope('a'); let b=scope('b');
        let mut store=open(dir.path());
        assert_eq!(store.mutate::<Vec<String>>("fixture-owner","unrelated",&1,|state:&mut WorkspaceSnapshot<Vec<String>>,tx|{
            state.state.push("workspace fixture".into());
            tx.begin("fixture-stream")?;
            tx.enqueue("fixture-stream",1,"fixture-effect",crate::PLANNING_PENDING,&"inert planning fixture")?;
            Ok(())
        }).unwrap(),Replay::New(1));
        store.chat_write(&vec!["private unrelated chat"]).unwrap();
        store.owner_rule_change(&a,0,owner_rule::Change::Save("separate project rule")).unwrap();
        store.record_linked_checkout(&format!("wt-{}","a".repeat(64)),&"fixture receipt").unwrap();
        let notes=store.project_notes_list(&a).unwrap();
        let note=store.project_note_save(&a,&notes.stamp,"separate project note").unwrap();
        let before=unrelated(&store.db);
        let original_tables=table_count(&store.db);
        let empty=store.agent_enrollment_read(&a).unwrap();
        assert_eq!(empty.stamp.epoch(),0);
        assert!(empty.active.is_none());
        assert_eq!(enrollment_exists(&store.db),0);
        assert!(unrelated(&store.db)==before);
        let other_scope=store.agent_enrollment_read(&b).unwrap();
        assert!(other_scope.stamp!=empty.stamp);
        let bind=witness('b',7);
        assert!(matches!(store.agent_enroll(&a,&other_scope.stamp,&bind),Err(Error::Conflict)));
        assert_eq!(enrollment_exists(&store.db),0);
        let mut foreign=Store::open(other.path(),"fixture-project","foreign-owner").unwrap();
        assert!(matches!(foreign.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Conflict)));
        assert_eq!(enrollment_exists(&foreign.db),0);
        for invalid in ["", "sha256:short", "sha256:ABCDEF"] {
            assert!(matches!(store.agent_enrollment_read(invalid),Err(Error::Invalid)));
        }
        assert!(DirectWitness::new("","c",&scope('d'),7).is_err());
        assert!(DirectWitness::new(&"A".repeat(64),&"c".repeat(64),&scope('d'),7).is_err());
        assert!(DirectWitness::new(&"b".repeat(65),&"c".repeat(64),&scope('d'),7).is_err());
        assert!(DirectWitness::new(&"b".repeat(64),&"c".repeat(4096),&scope('d'),7).is_err());
        assert!(DirectWitness::new(&"b".repeat(64),&"c".repeat(64),&"d".repeat(64),7).is_err());
        assert_eq!(enrollment_exists(&store.db),0);

        let active=store.agent_enroll(&a,&empty.stamp,&bind).unwrap();
        assert_eq!(active.stamp.epoch(),1);
        assert_eq!(table_count(&store.db),original_tables+1);
        let first=active.active.as_ref().unwrap();
        assert!(first.witness()==&bind);
        assert!(first.agent_id().starts_with("ag-v1-0000000000000001-"));
        assert!(first.lifetime_id().starts_with("al-v1-0000000000000001-"));
        assert_ne!(first.agent_id(),first.lifetime_id());
        assert_ne!(first.agent_id(),bind.thread_id());
        assert!(store.agent_enrollment_read(&a).unwrap()==active);
        assert!(matches!(store.agent_enrollment_read(&b),Err(Error::Conflict)));
        assert!(matches!(store.agent_enroll(&b,&active.stamp,&bind),Err(Error::Conflict)));
        assert!(matches!(store.agent_enrollment_revoke(&b,&active.stamp),Err(Error::Conflict)));
        assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Conflict)));
        assert!(matches!(store.agent_enroll(&a,&active.stamp,&bind),Err(Error::Conflict)));
        assert!(unrelated(&store.db)==before);
        drop(store);

        // Genuine same accepted intact project DB reopen, not a backup
        // rollback or independent physical-custody proof from this Store.
        assert!(matches!(Store::open(dir.path(),"wrong-project","fixture-owner"),Err(Error::Invalid)));
        assert!(matches!(Store::open(dir.path(),"fixture-project","wrong-owner"),Err(Error::Invalid)));
        let mut store=open(dir.path());
        assert!(store.agent_enrollment_read(&a).unwrap()==active);
        assert!(unrelated(&store.db)==before);
        assert_eq!(store.project_note_read(&a,&note.stamp,&note.id).unwrap().body,"separate project note");
        let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
        assert_eq!(retired.stamp.epoch(),2);
        assert!(retired.active.is_none());
        assert_eq!(enrollment_exists(&store.db),1);
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM agent_enrollment_v1 WHERE thread_id IS NULL AND origin_turn_id IS NULL AND origin_tip_digest IS NULL AND archive_revision IS NULL"),1);
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Conflict)));
        assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Conflict)));
        assert!(matches!(store.agent_enroll(&a,&active.stamp,&bind),Err(Error::Conflict)));
        assert!(unrelated(&store.db)==before);
        drop(store);

        let mut store=open(dir.path());
        assert!(store.agent_enrollment_read(&a).unwrap()==retired);
        assert!(matches!(store.agent_enrollment_revoke(&a,&retired.stamp),Err(Error::Conflict)));
        let different=witness('b',9); // explicitly accepted new host binding.
        let next=store.agent_enroll(&a,&retired.stamp,&different).unwrap();
        assert_eq!(next.stamp.epoch(),3);
        let second=next.active.as_ref().unwrap();
        assert!(second.witness()==&different);
        assert_ne!(first.agent_id(),second.agent_id());
        assert_ne!(first.lifetime_id(),second.lifetime_id());
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Conflict)));
        assert!(matches!(store.agent_enroll(&a,&retired.stamp,&different),Err(Error::Conflict)));
        assert!(unrelated(&store.db)==before);
        assert_eq!(table_count(&store.db),original_tables+1);
    }

    #[test]
    fn agent_enrollment_projected_capacity_reserves_lazy_table_without_breaking_open() {
        let a=scope('a');
        let bind=witness('b',0);
        for (before_count,allow) in [(63i64,true),(64i64,false)] {
            let dir=tempfile::tempdir().unwrap();
            let mut store=open(dir.path());
            let empty=store.agent_enrollment_read(&a).unwrap();
            assert_eq!(empty.stamp.epoch(),0);
            assert_eq!(enrollment_exists(&store.db),0);
            let extras=before_count-table_count(&store.db);
            assert!(extras>0);
            for n in 0..extras {
                // Fixed numeric synthetic fixture identifiers, never user SQL.
                store.db.execute_batch(&format!("CREATE TABLE fixture_agent_aux_{n}(value INTEGER NOT NULL) STRICT;")).unwrap();
                store.db.execute(&format!("INSERT INTO fixture_agent_aux_{n} VALUES(?1)"),[n]).unwrap();
            }
            let before=unrelated(&store.db);
            assert_eq!(table_count(&store.db),before_count);
            if allow {
                assert!(store.agent_enrollment_read(&a).unwrap()==empty);
                assert_eq!(enrollment_exists(&store.db),0);
                let active=store.agent_enroll(&a,&empty.stamp,&bind).unwrap();
                assert_eq!(table_count(&store.db),64);
                assert_eq!(active.stamp.epoch(),1);
                assert!(unrelated(&store.db)==before);
                drop(store);
                let mut store=open(dir.path());
                assert_eq!(table_count(&store.db),64);
                assert!(store.agent_enrollment_read(&a).unwrap()==active);
                let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
                assert_eq!(retired.stamp.epoch(),2);
                assert!(retired.active.is_none());
                assert_eq!(table_count(&store.db),64);
                assert!(unrelated(&store.db)==before);
                for n in 0..extras {
                    assert_eq!(scalar(&store.db,&format!("SELECT value FROM fixture_agent_aux_{n}")),n);
                }
            } else {
                assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
                assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Invalid)));
                assert_eq!(enrollment_exists(&store.db),0);
                assert_eq!(table_count(&store.db),64);
                assert!(unrelated(&store.db)==before);
                drop(store);
                // Ordinary Store and existing notes are still usable at the
                // preceding supported cap; Enroll did not poison reopening.
                let mut store=open(dir.path());
                assert_eq!(table_count(&store.db),64);
                let notes=store.project_notes_list(&a).unwrap();
                let saved=store.project_note_save(&a,&notes.stamp,"still works").unwrap();
                assert_eq!(store.project_note_read(&a,&saved.stamp,&saved.id).unwrap().body,"still works");
                assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
                assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Invalid)));
                assert_eq!(enrollment_exists(&store.db),0);
                assert_eq!(table_count(&store.db),64);
                for n in 0..extras {
                    assert_eq!(scalar(&store.db,&format!("SELECT value FROM fixture_agent_aux_{n}")),n);
                }
            }
        }
    }

    #[test]
    fn agent_enrollment_refuses_lookalike_empty_ledger_and_inbound_fk_actions() {
        let dir=tempfile::tempdir().unwrap();
        let a=scope('a');let bind=witness('b',0);
        let mut store=open(dir.path());
        let empty=store.agent_enrollment_read(&a).unwrap();
        let before=unrelated(&store.db);
        // Future target referenced by a noncanonical unrelated table.
        store.db.pragma_update(None,"foreign_keys",false).unwrap();
        store.db.execute_batch("CREATE TABLE fixture_agent_child(
            target INTEGER REFERENCES AGENT_ENROLLMENT_V1(epoch) ON UPDATE CASCADE) STRICT;
            INSERT INTO fixture_agent_child VALUES(1);").unwrap();
        store.db.pragma_update(None,"foreign_keys",true).unwrap();
        assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
        assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Invalid)));
        assert_eq!(enrollment_exists(&store.db),0);
        assert_eq!(scalar(&store.db,"SELECT target FROM fixture_agent_child"),1);
        assert!(unrelated(&store.db)==before);
        drop(store);
        let mut store=open(dir.path()); // Existing ordinary Store remains usable.
        assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
        assert_eq!(scalar(&store.db,"SELECT target FROM fixture_agent_child"),1);
        store.db.execute_batch("DROP TABLE fixture_agent_child;").unwrap();
        for ddl in [
            "CREATE TABLE agent_enrollment_v1(singleton INTEGER,epoch INTEGER)",
            "CREATE TABLE AGENT_ENROLLMENT_V1(singleton INTEGER,epoch INTEGER)",
            DDL, // exact table without its atomically issued singleton
        ] {
            store.db.execute_batch(ddl).unwrap();
            assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
            assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Invalid)));
            assert_eq!(scalar(&store.db,"SELECT count(*) FROM agent_enrollment_v1"),0);
            store.db.execute_batch("DROP TABLE agent_enrollment_v1;").unwrap();
        }
        store.db.execute_batch("CREATE TRIGGER fixture_agent_trigger AFTER UPDATE ON workspace
            BEGIN UPDATE agent_enrollment_v1 SET epoch=2; END;").unwrap();
        assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Invalid)));
        assert_eq!(enrollment_exists(&store.db),0);
        store.db.execute_batch("DROP TRIGGER fixture_agent_trigger;").unwrap();

        let active=store.agent_enroll(&a,&empty.stamp,&bind).unwrap();
        // Existing exact target, now with an actual incoming FK update
        // cascade. An independently added unique index enables this synthetic
        // threat; the Store must never install or repair these objects.
        store.db.execute_batch("CREATE UNIQUE INDEX fixture_agent_epoch ON agent_enrollment_v1(epoch);
            CREATE TABLE fixture_agent_child(
            target INTEGER REFERENCES AGENT_ENROLLMENT_V1(epoch) ON UPDATE CASCADE) STRICT;
            INSERT INTO fixture_agent_child VALUES(1);").unwrap();
        {
            let tx=store.db.transaction().unwrap();
            assert_eq!(tx.execute("UPDATE agent_enrollment_v1 SET epoch=2 WHERE singleton=1",[]).unwrap(),1);
            assert_eq!(scalar(&tx,"SELECT target FROM fixture_agent_child"),2);
            tx.rollback().unwrap();
        }
        assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Invalid)));
        assert_eq!(scalar(&store.db,"SELECT epoch FROM agent_enrollment_v1"),1);
        assert_eq!(scalar(&store.db,"SELECT target FROM fixture_agent_child"),1);
        assert!(unrelated(&store.db)==before);
        drop(store);
        let mut store=open(dir.path());
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Invalid)));
        assert_eq!(scalar(&store.db,"SELECT target FROM fixture_agent_child"),1);
        // Only the disposable test fixture removes its synthetic schema.
        store.db.execute_batch("DROP TABLE fixture_agent_child; DROP INDEX fixture_agent_epoch;").unwrap();
        assert!(store.agent_enrollment_read(&a).unwrap()==active);
        let retired=store.agent_enrollment_revoke(&a,&active.stamp).unwrap();
        assert_eq!(retired.stamp.epoch(),2);
        assert!(unrelated(&store.db)==before);
    }

    #[test]
    fn agent_enrollment_validates_malformed_rows_and_reserves_revocation_epoch() {
        let dir=tempfile::tempdir().unwrap();
        let a=scope('a');let bind=witness('b',u32::MAX);
        let mut store=open(dir.path());
        let empty=store.agent_enrollment_read(&a).unwrap();
        let active=store.agent_enroll(&a,&empty.stamp,&bind).unwrap();
        let before=unrelated(&store.db);
        // SQL CHECK length alone cannot prove canonical host evidence or a
        // valid active/retired epoch. Corrupt only this disposable fixture.
        let malformed=format!("sha256:{}","A".repeat(64));
        store.db.execute("UPDATE agent_enrollment_v1 SET origin_tip_digest=?1",[&malformed]).unwrap();
        assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
        assert!(matches!(store.agent_enrollment_revoke(&a,&active.stamp),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_enrollment_v1 SET origin_tip_digest=?1",[bind.origin_tip_digest()]).unwrap();
        store.db.execute("UPDATE agent_enrollment_v1 SET epoch=2",[]).unwrap();
        assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
        store.db.execute("UPDATE agent_enrollment_v1 SET epoch=?1",[i64::MAX]).unwrap();
        assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
        // Last safe active epoch still has exactly one revocation capacity.
        store.db.execute("UPDATE agent_enrollment_v1 SET epoch=?1",[i64::MAX-2]).unwrap();
        let final_active=store.agent_enrollment_read(&a).unwrap();
        assert_eq!(final_active.stamp.epoch(),i64::MAX-2);
        let final_retired=store.agent_enrollment_revoke(&a,&final_active.stamp).unwrap();
        assert_eq!(final_retired.stamp.epoch(),i64::MAX-1);
        assert!(final_retired.active.is_none());
        assert!(matches!(store.agent_enroll(&a,&final_retired.stamp,&bind),Err(Error::Conflict)));
        assert!(store.agent_enrollment_read(&a).unwrap()==final_retired);
        assert!(unrelated(&store.db)==before);
        // Even a malformed external DELETE cannot turn an existing table
        // with no row back into initial state. No automatic repair/reset.
        store.db.execute("DELETE FROM agent_enrollment_v1",[]).unwrap();
        assert!(matches!(store.agent_enrollment_read(&a),Err(Error::Invalid)));
        assert!(matches!(store.agent_enroll(&a,&empty.stamp,&bind),Err(Error::Invalid)));
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM agent_enrollment_v1"),0);
        assert!(unrelated(&store.db)==before);
    }


    #[test]
    fn enrollment_durable_chat_reader_rejects_absence_wrong_type_and_boundaries() {
        let dir=tempfile::tempdir().unwrap();
        let mut store=open(dir.path());
        assert!(matches!(store.agent_enrollment_chat_read::<serde_json::Value>(),Err(Error::Invalid)));
        let ordinary=serde_json::json!({"threads":[{"text":"Tiếng Việt 🧪"}]});
        store.chat_write(&ordinary).unwrap();
        assert_eq!(store.agent_enrollment_chat_read::<serde_json::Value>().unwrap(),ordinary);
        let exact="a".repeat(MAX_CHAT_WITNESS_BYTES-2);
        store.chat_write(&exact).unwrap();
        assert_eq!(store.agent_enrollment_chat_read::<String>().unwrap(),exact);
        let mut too_large=exact;too_large.push('b');
        store.chat_write(&too_large).unwrap();
        assert!(matches!(store.agent_enrollment_chat_read::<String>(),Err(Error::Invalid)));
        // The old reader is not redefined by the enrollment proof cap.
        assert_eq!(store.chat_read::<String>().unwrap(),too_large);
        store.db.execute("UPDATE chat SET state=?1 WHERE singleton=1",[b"not JSON".as_slice()]).unwrap();
        assert!(matches!(store.agent_enrollment_chat_read::<serde_json::Value>(),Err(Error::Json(_))));
        store.db.execute_batch("DROP TABLE chat; CREATE TABLE chat(singleton INTEGER PRIMARY KEY,state);").unwrap();
        store.db.execute("INSERT INTO chat VALUES(1,?1)",["{}"]).unwrap();
        assert!(matches!(store.agent_enrollment_chat_read::<serde_json::Value>(),Err(Error::Invalid)));
        store.db.execute("UPDATE chat SET state=?1 WHERE singleton=1",[b"{}".as_slice()]).unwrap();
        store.db.execute("INSERT INTO chat VALUES(2,?1)",[b"{}".as_slice()]).unwrap();
        assert!(matches!(store.agent_enrollment_chat_read::<serde_json::Value>(),Err(Error::Invalid)));
    }
}
