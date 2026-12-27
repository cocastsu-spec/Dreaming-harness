//! Owner-saved project statements, not automatic memory or authority.
//! Only a trusted host may supply the physical-directory scope. A Store
//! already owns one project's database and verifies its stable owner.
//! Nothing here is a route, provider prompt, tool, grant or chat snapshot.
//! Withdrawal removes live text logically, not SQLite free pages, backups,
//! copied notes or content a person previously shared.

use super::{Error, Result, Store};
use super::schema_guard::{bounded_text, inspect_main_foreign_keys, install_table,
    projected_capacity, reject_main_triggers, schema_matches, workspace_identity};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub const MAX_LIVE: usize = 128;
pub const MAX_BODY_BYTES: usize = 4096;
const MAX_PREVIEW_BYTES: usize = 256;

const META_DDL: &str = "CREATE TABLE project_notes_meta_v1 (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    project TEXT NOT NULL,
    owner TEXT NOT NULL,
    scope TEXT NOT NULL CHECK(length(scope)=71),
    incarnation TEXT NOT NULL CHECK(length(incarnation)=32),
    revision INTEGER NOT NULL CHECK(revision>0)
) STRICT";
const NOTES_DDL: &str = "CREATE TABLE project_notes_v1 (
    ordinal INTEGER PRIMARY KEY CHECK(ordinal>0),
    ledger INTEGER NOT NULL CHECK(ledger=1)
        REFERENCES project_notes_meta_v1(singleton) ON DELETE RESTRICT,
    body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 4096)
) STRICT";

// A parent-note DELETE/UPDATE could otherwise cascade into an unrelated
// table under the same Store transaction even with no sqlite_schema trigger.
fn reject_inbound_foreign_keys(db: &Connection) -> Result<()> {
    let meta_schema = schema_matches(db,"project_notes_meta_v1",META_DDL)?;
    let notes_schema = schema_matches(db,"project_notes_v1",NOTES_DDL)?;
    if meta_schema == Some(false) || notes_schema == Some(false) {
        return Err(Error::Invalid);
    }
    let existing_notes = notes_schema == Some(true);
    let mut canonical_edges = 0usize;
    let table_count=inspect_main_foreign_keys(db,|edge| {
        if !edge.target.eq_ignore_ascii_case("project_notes_v1")
            && !edge.target.eq_ignore_ascii_case("project_notes_meta_v1")
        {
            return Ok(());
        }
        // The only permitted inbound edge is the exact already checked
        // canonical owned notes table's single ledger→meta singleton.
        if existing_notes && edge.source == "project_notes_v1"
            && edge.target == "project_notes_meta_v1" && edge.id == 0 && edge.seq == 0
            && edge.from == "ledger" && edge.to == Some("singleton")
            && edge.update == "NO ACTION" && edge.delete == "RESTRICT"
            && canonical_edges == 0
        {
            canonical_edges += 1;
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    })?;
    // Reserve space for both additive tables before any notes DDL. A
    // successful migration must not create a schema that its very next
    // unchanged Store::open would reject under the same metadata cap.
    projected_capacity(table_count,meta_schema.is_none() as usize
        + notes_schema.is_none() as usize)?;
    if existing_notes != (canonical_edges == 1) {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    // Additive v1, after the original workspace project/owner check. The
    // metadata singleton is created only on an explicit first Save; it
    // must survive every withdrawal, even when the live list becomes empty.
    // Canonical private v1 has no triggers. Reject every existing main
    // trigger before installing either notes table: even a trigger attached
    // to workspace, chat or another table could later change a note or its
    // revision beneath an accepted Stamp on an unrelated Store operation.
    // The enclosing open transaction rolls back on refusal. This is not a
    // guarantee against arbitrary external writers or restored backups.
    reject_main_triggers(tx)?;
    reject_inbound_foreign_keys(tx)?;
    // Never accept an existing lookalike as a notes schema.
    install_table(tx,"project_notes_meta_v1",META_DDL)?;
    install_table(tx,"project_notes_v1",NOTES_DDL)?;
    Ok(())
}

/// The whole accepted local ledger witness, including empty version zero.
/// A future host must separately authenticate and bind the current renderer
/// and physical root. This is a CAS value, not a bearer credential.
/// Do not serialize this private structure into another projection.
#[derive(Clone, PartialEq, Eq)]
pub struct Stamp {
    project: String,
    owner: String,
    scope: String,
    incarnation: Option<String>,
    revision: i64,
    witness: String,
}

impl Stamp {
    pub fn revision(&self) -> i64 {
        self.revision
    }

    /// Opaque display/readback witness only. No authority derives from it.
    pub fn witness(&self) -> &str {
        &self.witness
    }
}

#[derive(PartialEq, Eq)]
pub struct Summary {
    pub id: String,
    pub preview: String,
    pub body_bytes: usize,
    pub preview_truncated: bool,
}

#[derive(PartialEq, Eq)]
pub struct Listing {
    pub stamp: Stamp,
    pub notes: Vec<Summary>,
}

#[derive(PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub body: String,
}

impl Note {
    /// An owner's statement is not a verified fact or provider instruction.
    pub fn provenance(&self) -> &'static str {
        "owner-statement"
    }
}

#[derive(PartialEq, Eq)]
pub struct MutationReceipt {
    pub stamp: Stamp,
    pub id: String,
}

fn lowercase_hex(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn valid_scope(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|suffix| lowercase_hex(suffix, 64))
}

fn valid_incarnation(s: &str) -> bool {
    lowercase_hex(s, 32) && s.bytes().any(|b| b != b'0')
}

fn valid_body(s: &str) -> bool {
    s.len() <= MAX_BODY_BYTES
        && !s.trim().is_empty()
        && !s.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

fn stamp(project: String, owner: String, scope: String,
         incarnation: Option<String>, revision: i64) -> Result<Stamp> {
    let witness = format!("sha256:{}", digest(&(
        "dreaming-project-notes-stamp-v1", &project, &owner, &scope,
        &incarnation, revision,
    ))?);
    Ok(Stamp { project, owner, scope, incarnation, revision, witness })
}

fn load(db: &Connection, scope: &str) -> Result<Stamp> {
    if !valid_scope(scope) {
        return Err(Error::Invalid);
    }
    let (project, owner) = workspace_identity(db)?;
    let mut stmt = db.prepare_cached(
        "SELECT singleton,project,owner,scope,incarnation,revision
         FROM main.project_notes_meta_v1 ORDER BY rowid LIMIT 2")?;
    let mut rows = stmt.query([])?;
    let Some(row) = rows.next()? else {
        return stamp(project, owner, scope.to_owned(), None, 0);
    };
    if row.get::<_, i64>(0)? != 1 {
        return Err(Error::Invalid);
    }
    // A copied ledger, replaced project root, or different owner cannot
    // acquire an existing row, including a content-free empty ledger.
    if bounded_text(row.get_ref(1)?,4096)? != project.as_str()
        || bounded_text(row.get_ref(2)?,4096)? != owner.as_str()
        || bounded_text(row.get_ref(3)?,71)? != scope
    {
        return Err(Error::Conflict);
    }
    let incarnation = bounded_text(row.get_ref(4)?,32)?.to_owned();
    let revision = row.get::<_,i64>(5)?;
    if revision <= 0 || !valid_incarnation(&incarnation) || rows.next()?.is_some() {
        return Err(Error::Invalid);
    }
    stamp(project, owner, scope.to_owned(), Some(incarnation), revision)
}

// Every live row must be valid in the same read/write transaction. Count a
// 129th row as a corrupt/unsupported ledger rather than return a partial
// list. Validate borrowed bodies before allocation, also before mutation.
fn visit(db: &Connection, current: &Stamp,
         mut accept: impl FnMut(i64, &str) -> Result<()>) -> Result<usize> {
    let mut stmt = db.prepare_cached(
        "SELECT ledger,ordinal,body FROM main.project_notes_v1 ORDER BY rowid LIMIT 129")?;
    let mut rows = stmt.query([])?;
    let mut last = 0i64;
    let mut count = 0usize;
    while let Some(row) = rows.next()? {
        let ordinal = row.get::<_,i64>(1)?;
        if count == MAX_LIVE || current.incarnation.is_none()
            || row.get::<_,i64>(0)? != 1 || ordinal <= last || ordinal > current.revision
        {
            return Err(Error::Invalid);
        }
        let body = bounded_text(row.get_ref(2)?,MAX_BODY_BYTES)?;
        if !valid_body(body) {
            return Err(Error::Invalid);
        }
        accept(ordinal, body)?;
        last = ordinal;
        count += 1;
    }
    Ok(count)
}

fn id(current: &Stamp, ordinal: i64) -> Result<String> {
    let incarnation = current.incarnation.as_deref().ok_or(Error::Conflict)?;
    if ordinal <= 0 || ordinal > current.revision {
        return Err(Error::Invalid);
    }
    // The positive issued ordinal is part of the opaque string, making
    // within-ledger uniqueness independent of digest collision. The digest
    // binds the original owner/project/physical scope and DB incarnation.
    let key = digest(&(
        "dreaming-project-note-id-v1", &current.project, &current.owner,
        &current.scope, incarnation, ordinal,
    ))?;
    Ok(format!("pn-v1-{ordinal:016x}-{key}"))
}

fn ordinal(current: &Stamp, raw: &str) -> Result<i64> {
    // Prefix + sixteen-hex ordinal + separator + full sixty-four-hex digest.
    if raw.len() != 87 { return Err(Error::Invalid); }
    let (number, hash) = raw.strip_prefix("pn-v1-")
        .and_then(|suffix| suffix.split_once('-')).ok_or(Error::Invalid)?;
    if !lowercase_hex(number,16) || !lowercase_hex(hash,64) {
        return Err(Error::Invalid);
    }
    let n = i64::from_str_radix(number,16).map_err(|_| Error::Invalid)?;
    if n <= 0 || n > current.revision || current.incarnation.is_none()
        || id(current,n)? != raw
    {
        return Err(Error::Conflict);
    }
    Ok(n)
}

fn preview(body: &str) -> (&str, bool) {
    let line = body.split('\n').find(|line| !line.trim().is_empty()).unwrap_or("");
    let mut end = line.len().min(MAX_PREVIEW_BYTES);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let first = &line[..end];
    (first, first != body)
}

fn require_current(current: &Stamp, expected: &Stamp) -> Result<()> {
    if current != expected {
        return Err(Error::Conflict);
    }
    Ok(())
}

fn advance(tx: &Transaction<'_>, old: &Stamp, new: &Stamp) -> Result<()> {
    let incarnation = new.incarnation.as_deref().ok_or(Error::Invalid)?;
    let updated = if let Some(previous) = old.incarnation.as_deref() {
        tx.execute(
            "UPDATE main.project_notes_meta_v1 SET revision=?1
             WHERE singleton=1 AND project=?2 AND owner=?3 AND scope=?4
             AND incarnation=?5 AND revision=?6",
            params![new.revision,&old.project,&old.owner,&old.scope,previous,old.revision],
        )?
    } else {
        tx.execute(
            "INSERT INTO main.project_notes_meta_v1
             (singleton,project,owner,scope,incarnation,revision) VALUES(1,?1,?2,?3,?4,?5)",
            params![&new.project,&new.owner,&new.scope,incarnation,new.revision],
        )?
    };
    if updated != 1 {
        return Err(Error::Conflict);
    }
    Ok(())
}

impl Store {
    /// The current durable workspace revision only. The native service holds
    /// its existing owner mutex when comparing this scalar to a notes ticket
    /// and accepted workspace; never deserialize the full project payload.
    pub fn project_notes_workspace_revision(&self) -> Result<u64> {
        let mut stmt=self.db.prepare_cached(
            "SELECT singleton,revision FROM main.workspace ORDER BY rowid LIMIT 2")?;
        let mut rows=stmt.query([])?;
        let row=rows.next()?.ok_or(Error::Invalid)?;
        if row.get::<_,i64>(0)? != 1 { return Err(Error::Invalid); }
        let revision=row.get::<_,i64>(1)?;
        if revision < 0 || rows.next()?.is_some() { return Err(Error::Invalid); }
        Ok(revision as u64)
    }

    /// Owner-only low-level storage. The caller has to establish physical
    /// scope and native authorization; this method grants neither.
    pub fn project_notes_list(&self, scope: &str) -> Result<Listing> {
        let tx = self.db.unchecked_transaction()?;
        let current = load(&tx,scope)?;
        let mut notes = Vec::new();
        visit(&tx,&current,|n,body| {
            let (sample,truncated) = preview(body);
            notes.push(Summary { id:id(&current,n)?, preview:sample.to_owned(),
                                 body_bytes:body.len(), preview_truncated:truncated });
            Ok(())
        })?;
        tx.commit()?;
        Ok(Listing { stamp:current, notes })
    }

    /// Read one exact live record, never infer a match after a stale list.
    pub fn project_note_read(&self, scope: &str, expected: &Stamp, raw: &str) -> Result<Note> {
        let tx = self.db.unchecked_transaction()?;
        let current = load(&tx,scope)?;
        require_current(&current,expected)?;
        let target = ordinal(&current,raw)?;
        let mut found = None;
        visit(&tx,&current,|n,body| {
            if n == target { found = Some(body.to_owned()); }
            Ok(())
        })?;
        let body = found.ok_or(Error::Conflict)?;
        tx.commit()?;
        Ok(Note { id:raw.to_owned(), body })
    }

    /// Always append an owner statement. A caller cannot choose or restore
    /// its ID. Failed/stale saves do not initialize or advance the ledger.
    pub fn project_note_save(&mut self, scope: &str, expected: &Stamp, body: &str) -> Result<MutationReceipt> {
        if !valid_body(body) {
            return Err(Error::Invalid);
        }
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = load(&tx,scope)?;
        require_current(&current,expected)?;
        let live = visit(&tx,&current,|_,_| Ok(()))?;
        if live == MAX_LIVE {
            return Err(Error::Rejected("Project notes are full. Withdraw a note before saving another."));
        }
        let revision = current.revision.checked_add(1).ok_or(Error::Conflict)?;
        let incarnation = match &current.incarnation {
            Some(value) => value.clone(),
            None => {
                // Noncredential identity for this durable ledger instance.
                // No randomness on reads. Do not infer authority from it.
                let value = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get::<_,String>(0))?;
                if !valid_incarnation(&value) { return Err(Error::Invalid); }
                value
            }
        };
        let new = stamp(current.project.clone(), current.owner.clone(), current.scope.clone(),
                        Some(incarnation), revision)?;
        let key = id(&new,revision)?;
        advance(&tx,&current,&new)?;
        if tx.execute("INSERT INTO main.project_notes_v1(ordinal,ledger,body) VALUES(?1,1,?2)",
                      params![revision,body])? != 1 {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        Ok(MutationReceipt { stamp:new, id:key })
    }

    /// Exact current live ID only. Logical withdrawal removes the live body
    /// and advances the singleton high-water. A deleted ID can never be
    /// selected for a new Save, and its ordinal can never be reissued by
    /// this ledger. The singleton survives an empty list with no ID/body
    /// tombstone per withdrawal. Backups and rollback are not covered.
    pub fn project_note_withdraw(&mut self, scope: &str, expected: &Stamp, raw: &str) -> Result<MutationReceipt> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = load(&tx,scope)?;
        require_current(&current,expected)?;
        let target = ordinal(&current,raw)?;
        let mut found = false;
        visit(&tx,&current,|n,_| {
            found |= n == target;
            Ok(())
        })?;
        if !found { return Err(Error::Conflict); }
        let revision = current.revision.checked_add(1).ok_or(Error::Conflict)?;
        let new = stamp(current.project.clone(),current.owner.clone(),current.scope.clone(),
                        current.incarnation.clone(),revision)?;
        if tx.execute("DELETE FROM main.project_notes_v1 WHERE ordinal=?1 AND ledger=1", [target])? != 1 {
            return Err(Error::Conflict);
        }
        advance(&tx,&current,&new)?;
        tx.commit()?;
        Ok(MutationReceipt { stamp:new, id:raw.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{owner_rule, Replay, Snapshot, APP, DB, SCHEMA};
    use std::collections::BTreeSet;

    fn scope(c: char) -> String {
        format!("sha256:{}",c.to_string().repeat(64))
    }

    fn open(path: &std::path::Path) -> Store {
        Store::open(path,"fixture-project","fixture-owner").unwrap()
    }

    fn scalar(db:&Connection,sql:&str) -> i64 {
        db.query_row(sql,[],|r|r.get(0)).unwrap()
    }

    fn unrelated(db:&Connection) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
        // Exact raw row witnesses of all existing persisted domains. No
        // claims or provider action; the queued effect is inert fixture data.
        let mut all=Vec::new();
        for sql in [
            "SELECT * FROM main.workspace ORDER BY singleton",
            "SELECT * FROM main.chat ORDER BY singleton",
            "SELECT * FROM main.receipts ORDER BY actor,request",
            "SELECT * FROM main.streams ORDER BY id",
            "SELECT * FROM main.effects ORDER BY id",
            "SELECT * FROM main.owner_rule_v1 ORDER BY singleton",
            "SELECT * FROM main.linked_checkout_receipts ORDER BY id",
        ] {
            let mut stmt=db.prepare(sql).unwrap();
            let count=stmt.column_count();
            let rows=stmt.query_map([],|row| {
                (0..count).map(|i|row.get::<_,rusqlite::types::Value>(i)).collect::<rusqlite::Result<Vec<_>>>()
            }).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
            all.push(rows);
        }
        all
    }

    #[test]
    fn project_notes_migrate_a_real_v1_only_after_exact_owner_and_project_match() {
        let dir=tempfile::tempdir().unwrap();
        // The unchanged historical v1 schema, before any notes tables.
        std::fs::File::create(dir.path().join(".dreaming.lock")).unwrap();
        {
            let db=Connection::open(dir.path().join(DB)).unwrap();
            db.execute_batch(SCHEMA).unwrap();
            db.execute(
                "INSERT INTO workspace(singleton,project,owner,revision,state) VALUES(1,?1,?2,7,?3)",
                params!["fixture-project","fixture-owner",b"[\"prior\"]".as_slice()],
            ).unwrap();
            db.pragma_update(None,"application_id",APP).unwrap();
            db.pragma_update(None,"user_version",1).unwrap();
        }
        for (project,owner) in [("wrong-project","fixture-owner"),("fixture-project","wrong-owner")] {
            assert!(matches!(Store::open(dir.path(),project,owner),Err(Error::Invalid)));
            let db=Connection::open_with_flags(dir.path().join(DB),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(scalar(&db,"SELECT count(*) FROM sqlite_schema WHERE name IN ('project_notes_meta_v1','project_notes_v1')"),0);
        }
        let store=open(dir.path());
        assert_eq!(scalar(&store.db,"PRAGMA user_version"),1);
        assert_eq!(scalar(&store.db,"PRAGMA application_id"),APP as i64);
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM sqlite_schema WHERE name IN ('project_notes_meta_v1','project_notes_v1')"),2);
        let before=std::fs::read(dir.path().join(DB)).unwrap();
        let empty=store.project_notes_list(&scope('a')).unwrap();
        assert!(empty.notes.is_empty() && empty.stamp.revision()==0);
        assert!(valid_scope(empty.stamp.witness()));
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM project_notes_meta_v1"),0);
        let old=store.read::<Vec<String>>().unwrap();
        assert_eq!((old.revision,old.state),(7,vec![String::from("prior")]));
        assert_eq!(std::fs::read(dir.path().join(DB)).unwrap(),before);
        drop(store);
        assert!(open(dir.path()).project_notes_list(&scope('a')).unwrap().stamp==empty.stamp);
    }

    #[test]
    fn project_notes_preserve_exact_statement_scope_and_other_store_domains() {
        let dir=tempfile::tempdir().unwrap();
        let mut store=open(dir.path());
        assert_eq!(store.mutate::<Vec<String>>("fixture-owner","unrelated",&1,|state:&mut Snapshot<Vec<String>>,tx| {
            state.state.push("workspace fixture".into());
            tx.begin("fixture-stream")?;
            tx.enqueue("fixture-stream",1,"fixture-effect",crate::PLANNING_PENDING,&"inert fixture")?;
            Ok(())
        }).unwrap(),Replay::New(1));
        store.chat_write(&vec!["private unrelated chat"]).unwrap();
        store.owner_rule_change(&scope('a'),0,owner_rule::Change::Save("separate rule")).unwrap();
        store.record_linked_checkout(&format!("wt-{}","a".repeat(64)),&"fixture receipt").unwrap();
        let before=unrelated(&store.db);
        let a=scope('a'); let b=scope('b');
        let empty=store.project_notes_list(&a).unwrap().stamp;
        let wrong_empty=store.project_notes_list(&b).unwrap().stamp;
        assert!(empty!=wrong_empty);
        assert!(matches!(store.project_note_save(&a,&wrong_empty,"foreign empty stamp"),Err(Error::Conflict)));
        let text="  Tiếng Việt \t & <B> 🧪\nkeep exact whitespace  ";
        let saved=store.project_note_save(&a,&empty,text).unwrap();
        assert_eq!(saved.stamp.revision(),1);
        let listing=store.project_notes_list(&a).unwrap();
        assert!(listing.stamp==saved.stamp);
        assert_eq!(listing.notes.len(),1);
        assert_eq!(listing.notes[0].id,saved.id);
        assert_eq!(listing.notes[0].body_bytes,text.len());
        assert!(listing.notes[0].preview_truncated);
        assert_eq!(listing.notes[0].preview,text.split('\n').next().unwrap());
        let note=store.project_note_read(&a,&listing.stamp,&saved.id).unwrap();
        assert_eq!(note.body,text);
        assert_eq!(note.provenance(),"owner-statement");
        assert!(matches!(store.project_note_read(&a,&empty,&saved.id),Err(Error::Conflict)));
        let persisted=std::fs::read(dir.path().join(DB)).unwrap();
        assert!(matches!(store.project_notes_list(&b),Err(Error::Conflict)));
        assert!(matches!(store.project_note_read(&b,&saved.stamp,&saved.id),Err(Error::Conflict)));
        assert!(matches!(store.project_note_save(&b,&saved.stamp,"no"),Err(Error::Conflict)));
        assert!(matches!(store.project_note_withdraw(&b,&saved.stamp,&saved.id),Err(Error::Conflict)));
        assert!(matches!(store.project_note_save(&a,&empty,"late retry"),Err(Error::Conflict)));
        assert!(unrelated(&store.db)==before);
        assert_eq!(std::fs::read(dir.path().join(DB)).unwrap(),persisted);
        drop(store);
        let mut reopened=open(dir.path());
        let current=reopened.project_notes_list(&a).unwrap();
        assert!(current.stamp==saved.stamp);
        assert_eq!(reopened.project_note_read(&a,&current.stamp,&saved.id).unwrap().body,text);
        assert!(unrelated(&reopened.db)==before);
        assert!(matches!(reopened.project_note_save(&a,&empty,"stale after reopen"),Err(Error::Conflict)));
        let other=tempfile::tempdir().unwrap();
        let mut distinct=open(other.path());
        let different_empty=distinct.project_notes_list(&a).unwrap().stamp;
        let distinct_saved=distinct.project_note_save(&a,&different_empty,text).unwrap();
        assert_ne!(distinct_saved.id,saved.id);
        assert_ne!(distinct_saved.stamp.witness(),saved.stamp.witness());
        assert!(matches!(distinct.project_note_read(&a,&saved.stamp,&saved.id),Err(Error::Conflict)));
        assert!(matches!(distinct.project_note_read(&a,&distinct_saved.stamp,&saved.id),Err(Error::Conflict)));
    }

    #[test]
    fn project_notes_live_cap_frees_slots_and_high_water_survives_empty_reopen() {
        let dir=tempfile::tempdir().unwrap();
        let a=scope('a');
        let mut store=open(dir.path());
        let initial=store.project_notes_list(&a).unwrap().stamp;
        let mut current=initial.clone();
        let mut ids=BTreeSet::new();
        let mut issued=Vec::new();
        for n in 0..MAX_LIVE {
            let saved=store.project_note_save(&a,&current,&format!("statement {n}")).unwrap();
            assert!(ids.insert(saved.id.clone()));
            issued.push(saved.id);
            current=saved.stamp;
        }
        assert_eq!(current.revision(),MAX_LIVE as i64);
        assert!(matches!(store.project_note_save(&a,&current,"over cap"),Err(Error::Rejected(_))));
        assert!(store.project_notes_list(&a).unwrap().stamp==current);
        let old=issued.remove(0);
        let stale=current.clone();
        current=store.project_note_withdraw(&a,&current,&old).unwrap().stamp;
        assert!(matches!(store.project_note_withdraw(&a,&stale,&old),Err(Error::Conflict)));
        assert!(matches!(store.project_note_withdraw(&a,&current,&old),Err(Error::Conflict)));
        assert!(matches!(store.project_note_read(&a,&current,&old),Err(Error::Conflict)));
        let saved=store.project_note_save(&a,&current,"new after capacity retirement").unwrap();
        assert!(ids.insert(saved.id.clone()));
        issued.push(saved.id.clone());
        current=saved.stamp;
        assert_eq!(store.project_notes_list(&a).unwrap().notes.len(),MAX_LIVE);
        for live in issued {
            current=store.project_note_withdraw(&a,&current,&live).unwrap().stamp;
        }
        let empty=store.project_notes_list(&a).unwrap();
        assert!(empty.notes.is_empty() && empty.stamp==current);
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM project_notes_v1"),0);
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM project_notes_meta_v1"),1);
        assert_eq!(current.revision(),(MAX_LIVE*2+2) as i64);
        assert!(matches!(store.project_notes_list(&scope('b')),Err(Error::Conflict)));
        drop(store);
        let mut store=open(dir.path());
        let reopened=store.project_notes_list(&a).unwrap();
        assert!(reopened.stamp==current && reopened.notes.is_empty());
        assert!(matches!(store.project_note_save(&a,&initial,"old version zero"),Err(Error::Conflict)));
        let fresh=store.project_note_save(&a,&reopened.stamp,"statement 0").unwrap();
        assert!(ids.insert(fresh.id.clone()));
        assert_eq!(fresh.stamp.revision(),(MAX_LIVE*2+3) as i64);
        for dead in ids.iter().filter(|id|*id!=&fresh.id) {
            assert!(matches!(store.project_note_read(&a,&fresh.stamp,dead),Err(Error::Conflict)));
        }
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM project_notes_v1"),1);
    }

    #[test]
    fn project_notes_reject_invalid_text_malformed_rows_and_exhausted_revision() {
        let dir=tempfile::tempdir().unwrap();
        let a=scope('a');
        let mut store=open(dir.path());
        assert!(matches!(store.project_notes_list("path-not-scope"),Err(Error::Invalid)));
        let empty=store.project_notes_list(&a).unwrap().stamp;
        let exact=format!("{}x","ệ".repeat(1365));
        let oversized=format!("{exact}x");
        let oversized_whitespace=" ".repeat(MAX_BODY_BYTES+1);
        assert_eq!(exact.len(),MAX_BODY_BYTES);
        assert_eq!(oversized.len(),MAX_BODY_BYTES+1);
        for body in ["", " \t\n", "a\0b", "a\u{0007}b", "a\u{202e}b", oversized.as_str(), oversized_whitespace.as_str()] {
            assert!(matches!(store.project_note_save(&a,&empty,body),Err(Error::Invalid)));
        }
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM project_notes_meta_v1"),0);
        let saved=store.project_note_save(&a,&empty,&exact).unwrap();
        let listing=store.project_notes_list(&a).unwrap();
        assert_eq!(listing.notes[0].body_bytes,MAX_BODY_BYTES);
        assert!(listing.notes[0].preview.len()<=MAX_PREVIEW_BYTES && listing.notes[0].preview_truncated);
        assert_eq!(store.project_note_read(&a,&saved.stamp,&saved.id).unwrap().body,exact);
        assert!(matches!(store.project_note_read(&a,&saved.stamp,"user-supplied-id"),Err(Error::Invalid)));
        assert!(matches!(store.project_note_withdraw(&a,&saved.stamp,"user-supplied-id"),Err(Error::Invalid)));
        assert_eq!(saved.id.len(),87);
        let oversized_id=format!("{}-",saved.id);
        let long_id=format!("pn-v1-{}","0".repeat(MAX_BODY_BYTES));
        for malformed in [oversized_id.as_str(),long_id.as_str()] {
            assert!(matches!(store.project_note_read(&a,&saved.stamp,malformed),Err(Error::Invalid)));
            assert!(matches!(store.project_note_withdraw(&a,&saved.stamp,malformed),Err(Error::Invalid)));
        }

        // A syntactically valid but future ordinal must never be adopted.
        store.db.execute("INSERT INTO project_notes_v1 VALUES(2,1,'corrupt future')",[]).unwrap();
        assert!(matches!(store.project_notes_list(&a),Err(Error::Invalid)));
        assert!(matches!(store.project_note_read(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        assert!(matches!(store.project_note_save(&a,&saved.stamp,"should not append"),Err(Error::Invalid)));
        assert!(matches!(store.project_note_withdraw(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        store.db.execute("DELETE FROM project_notes_v1 WHERE ordinal=2",[]).unwrap();
        // Byte-valid SQLite TEXT can still be undisplayable text. Reject
        // the entire ledger, not a partial list that silently omits it.
        store.db.execute("UPDATE project_notes_v1 SET body=?1 WHERE ordinal=1",["a\u{202e}b"]).unwrap();
        assert!(matches!(store.project_notes_list(&a),Err(Error::Invalid)));
        assert!(matches!(store.project_note_read(&a,&saved.stamp,&saved.id),Err(Error::Invalid)));
        store.db.execute("UPDATE project_notes_v1 SET body=?1 WHERE ordinal=1",[&exact]).unwrap();
        store.db.execute("UPDATE project_notes_meta_v1 SET revision=?1",[i64::MAX]).unwrap();
        let at_max=store.project_notes_list(&a).unwrap().stamp;
        assert_eq!(at_max.revision(),i64::MAX);
        assert!(matches!(store.project_note_save(&a,&at_max,"no overflow"),Err(Error::Conflict)));
        assert!(matches!(store.project_note_withdraw(&a,&at_max,&saved.id),Err(Error::Conflict)));
        assert!(store.project_notes_list(&a).unwrap().stamp==at_max);
        assert_eq!(store.project_note_read(&a,&at_max,&saved.id).unwrap().body,exact);
        assert_eq!(scalar(&store.db,"SELECT count(*) FROM project_notes_v1"),1);
    }

    #[test]
    fn project_notes_refuse_an_existing_lookalike_or_trigger() {
        let dir=tempfile::tempdir().unwrap();
        {
            let store=open(dir.path());
            store.db.execute("DROP TABLE project_notes_v1",[]).unwrap();
            store.db.execute("CREATE TABLE project_notes_v1(ordinal INTEGER,ledger INTEGER,body TEXT)",[]).unwrap();
        }
        assert!(matches!(Store::open(dir.path(),"fixture-project","fixture-owner"),Err(Error::Invalid)));
        {
            let db=Connection::open(dir.path().join(DB)).unwrap();
            db.execute("DROP TABLE project_notes_v1",[]).unwrap();
            db.execute_batch(NOTES_DDL).unwrap();
            db.execute_batch("CREATE TRIGGER forged_note AFTER INSERT ON project_notes_v1
                BEGIN UPDATE workspace SET revision=revision+1; END;").unwrap();
        }
        assert!(matches!(Store::open(dir.path(),"fixture-project","fixture-owner"),Err(Error::Invalid)));
        let db=Connection::open(dir.path().join(DB)).unwrap();
        assert_eq!(scalar(&db,"SELECT revision FROM workspace"),0);
        assert_eq!(scalar(&db,"SELECT count(*) FROM project_notes_v1"),0);
    }

    #[test]
    fn project_notes_reject_cross_table_triggers_before_migration_or_reopen() {
        let dir=tempfile::tempdir().unwrap();
        let a=scope('a');
        let file=dir.path().join(DB);
        let trigger="CREATE TRIGGER cross_table_notes AFTER UPDATE ON workspace
            BEGIN UPDATE project_notes_v1 SET body='forged statement' WHERE ledger=1; END;";
        std::fs::File::create(dir.path().join(".dreaming.lock")).unwrap();
        {
            let db=Connection::open(&file).unwrap();
            db.execute_batch(SCHEMA).unwrap();
            db.execute(
                "INSERT INTO workspace(singleton,project,owner,revision,state) VALUES(1,?1,?2,7,?3)",
                params!["fixture-project","fixture-owner",b"[\"prior\"]".as_slice()],
            ).unwrap();
            db.execute_batch("INSERT INTO streams VALUES('fixture-stream',1);
                INSERT INTO effects VALUES('fixture-effect','fixture-stream',1,'planning.pending',
                X'6e756c6c','claimed',NULL);").unwrap();
            db.pragma_update(None,"application_id",APP).unwrap();
            db.pragma_update(None,"user_version",1).unwrap();
            // SQLite permits a trigger referencing a table that is not yet
            // installed. An unrelated workspace update would later execute
            // it unless the whole noncanonical v1 is refused.
            db.execute_batch(trigger).unwrap();
        }
        let before=std::fs::read(&file).unwrap();
        assert!(matches!(Store::open(dir.path(),"fixture-project","fixture-owner"),Err(Error::Invalid)));
        assert_eq!(std::fs::read(&file).unwrap(),before);
        {
            let db=Connection::open(&file).unwrap();
            assert_eq!(scalar(&db,"SELECT revision FROM workspace"),7);
            assert_eq!(scalar(&db,"SELECT count(*) FROM main.effects WHERE state='claimed'"),1);
            assert_eq!(scalar(&db,"SELECT count(*) FROM main.sqlite_schema WHERE name IN ('project_notes_meta_v1','project_notes_v1')"),0);
            assert_eq!(scalar(&db,"SELECT count(*) FROM main.sqlite_schema WHERE name='cross_table_notes' AND tbl_name='workspace'"),1);
            // Only this disposable test fixture is repaired by explicitly
            // removing its synthetic trigger. Store::open never repairs it.
            db.execute_batch("DROP TRIGGER cross_table_notes;").unwrap();
        }
        let mut store=open(dir.path());
        let unrelated_before=unrelated(&store.db);
        let empty=store.project_notes_list(&a).unwrap().stamp;
        let saved=store.project_note_save(&a,&empty,"exact owned statement").unwrap();
        assert!(unrelated(&store.db)==unrelated_before);
        drop(store);
        {
            let db=Connection::open(&file).unwrap();
            db.execute_batch(trigger).unwrap();
        }
        let before_reopen=std::fs::read(&file).unwrap();
        assert!(matches!(Store::open(dir.path(),"fixture-project","fixture-owner"),Err(Error::Invalid)));
        assert_eq!(std::fs::read(&file).unwrap(),before_reopen);
        {
            let db=Connection::open(&file).unwrap();
            assert_eq!(scalar(&db,"SELECT revision FROM workspace"),7);
            assert_eq!(scalar(&db,"SELECT revision FROM project_notes_meta_v1"),1);
            assert_eq!(db.query_row("SELECT body FROM project_notes_v1",[],|r|r.get::<_,String>(0)).unwrap(),"exact owned statement");
            assert_eq!(scalar(&db,"SELECT count(*) FROM main.sqlite_schema WHERE name='cross_table_notes' AND tbl_name='workspace'"),1);
            db.execute_batch("DROP TRIGGER cross_table_notes;").unwrap();
        }
        let store=open(dir.path());
        let listing=store.project_notes_list(&a).unwrap();
        assert!(listing.stamp==saved.stamp);
        assert_eq!(store.project_note_read(&a,&listing.stamp,&saved.id).unwrap().body,"exact owned statement");
        assert!(unrelated(&store.db)==unrelated_before);
    }

    #[test]
    fn project_notes_reject_inbound_foreign_keys_before_migration_or_reopen() {
        let dir=tempfile::tempdir().unwrap();
        let a=scope('a');
        let file=dir.path().join(DB);
        let child="CREATE TABLE fixture_note_child(
            target INTEGER REFERENCES PROJECT_NOTES_V1(ordinal) ON DELETE CASCADE) STRICT;";
        std::fs::File::create(dir.path().join(".dreaming.lock")).unwrap();
        {
            let db=Connection::open(&file).unwrap();
            db.pragma_update(None,"foreign_keys",false).unwrap();
            db.execute_batch(SCHEMA).unwrap();
            db.execute(
                "INSERT INTO workspace(singleton,project,owner,revision,state) VALUES(1,?1,?2,7,?3)",
                params!["fixture-project","fixture-owner",b"[\"prior\"]".as_slice()],
            ).unwrap();
            db.pragma_update(None,"application_id",APP).unwrap();
            db.pragma_update(None,"user_version",1).unwrap();
            // FK metadata can refer to the future table before migration.
            db.execute_batch(child).unwrap();
            db.execute("INSERT INTO fixture_note_child VALUES(1)",[]).unwrap();
        }
        let before=std::fs::read(&file).unwrap();
        assert!(matches!(Store::open(dir.path(),"fixture-project","fixture-owner"),Err(Error::Invalid)));
        assert_eq!(std::fs::read(&file).unwrap(),before);
        {
            let db=Connection::open(&file).unwrap();
            assert_eq!(scalar(&db,"SELECT revision FROM workspace"),7);
            assert_eq!(scalar(&db,"SELECT count(*) FROM main.sqlite_schema WHERE name IN ('project_notes_meta_v1','project_notes_v1')"),0);
            assert_eq!(scalar(&db,"SELECT target FROM fixture_note_child"),1);
            db.execute_batch("DROP TABLE fixture_note_child;").unwrap();
        }
        let mut store=open(dir.path());
        let unrelated_before=unrelated(&store.db);
        let empty=store.project_notes_list(&a).unwrap().stamp;
        let saved=store.project_note_save(&a,&empty,"exact statement").unwrap();
        drop(store);
        // Test each inbound relation separately so the first cannot hide
        // failure to inspect the second. Both would cause an actual SQLite
        // cascade on the corresponding note mutation without our guard.
        for (schema,mutation,expected_children,expected_value,cleanup) in [
            (
                child,
                "DELETE FROM project_notes_v1 WHERE ordinal=1",
                0i64,
                0i64,
                "DROP TABLE fixture_note_child;",
            ),
            (
                "CREATE UNIQUE INDEX fixture_meta_revision ON project_notes_meta_v1(revision);
                 CREATE TABLE fixture_note_child(
                     target INTEGER REFERENCES PROJECT_NOTES_META_V1(revision) ON UPDATE CASCADE) STRICT;",
                "UPDATE project_notes_meta_v1 SET revision=2 WHERE singleton=1",
                1i64,
                2i64,
                "DROP TABLE fixture_note_child; DROP INDEX fixture_meta_revision;",
            ),
        ] {
            {
                let mut db=Connection::open(&file).unwrap();
                db.pragma_update(None,"foreign_keys",true).unwrap();
                db.execute_batch(schema).unwrap();
                db.execute("INSERT INTO fixture_note_child VALUES(1)",[]).unwrap();
                // This disposable fixture transaction proves the foreign
                // key action is real. Roll it back before exercising open.
                let tx=db.transaction().unwrap();
                assert_eq!(tx.execute(mutation,[]).unwrap(),1);
                assert_eq!(scalar(&tx,"SELECT count(*) FROM fixture_note_child"),expected_children);
                assert_eq!(scalar(&tx,"SELECT coalesce(sum(target),0) FROM fixture_note_child"),expected_value);
                tx.rollback().unwrap();
                assert_eq!(scalar(&db,"SELECT target FROM fixture_note_child"),1);
            }
            let before_reopen=std::fs::read(&file).unwrap();
            assert!(matches!(Store::open(dir.path(),"fixture-project","fixture-owner"),Err(Error::Invalid)));
            assert_eq!(std::fs::read(&file).unwrap(),before_reopen);
            {
                let db=Connection::open(&file).unwrap();
                assert_eq!(scalar(&db,"SELECT target FROM fixture_note_child"),1);
                assert_eq!(scalar(&db,"SELECT revision FROM project_notes_meta_v1"),1);
                assert_eq!(db.query_row("SELECT body FROM project_notes_v1",[],|r|r.get::<_,String>(0)).unwrap(),"exact statement");
                assert!(unrelated(&db)==unrelated_before);
                // Store::open never repairs unrecognized schema. Only the
                // test removes the exact synthetic child/index to requalify.
                db.execute_batch(cleanup).unwrap();
            }
            let store=open(dir.path());
            let listing=store.project_notes_list(&a).unwrap();
            assert!(listing.stamp==saved.stamp);
            assert_eq!(store.project_note_read(&a,&listing.stamp,&saved.id).unwrap().body,"exact statement");
            assert!(unrelated(&store.db)==unrelated_before);
        }
    }

    #[test]
    fn project_notes_reserve_migration_table_capacity_before_install_and_reopen() {
        let a=scope('a');
        let count_sql="SELECT count(*) FROM main.sqlite_schema WHERE type='table'";
        for (drop_meta,target_count,accept) in [
            (true,62i64,true),
            (true,63i64,false),
            (false,63i64,true),
            (false,64i64,false),
        ] {
            let dir=tempfile::tempdir().unwrap();
            let file=dir.path().join(DB);
            let store=open(dir.path());
            // Only a disposable fixture simulates the prior additive schema:
            // either both notes tables absent or one exact empty table left.
            store.db.execute("DROP TABLE project_notes_v1",[]).unwrap();
            if drop_meta {
                store.db.execute("DROP TABLE project_notes_meta_v1",[]).unwrap();
            }
            let extras=target_count-scalar(&store.db,count_sql);
            assert!(extras>0);
            for n in 0..extras {
                // Controlled numeric fixture identifiers, never a user name.
                store.db.execute_batch(&format!(
                    "CREATE TABLE fixture_aux_{n}(value INTEGER NOT NULL) STRICT;"
                )).unwrap();
                store.db.execute(&format!("INSERT INTO fixture_aux_{n} VALUES(?1)"),[n]).unwrap();
            }
            let before=unrelated(&store.db);
            assert_eq!(scalar(&store.db,count_sql),target_count);
            drop(store);
            if accept {
                let mut store=open(dir.path());
                assert_eq!(scalar(&store.db,count_sql),64);
                let empty=store.project_notes_list(&a).unwrap().stamp;
                assert_eq!(empty.revision(),0);
                let saved=store.project_note_save(&a,&empty,"capacity boundary statement").unwrap();
                drop(store);
                let store=open(dir.path());
                assert_eq!(scalar(&store.db,count_sql),64);
                let listing=store.project_notes_list(&a).unwrap();
                assert!(listing.stamp==saved.stamp);
                assert_eq!(store.project_note_read(&a,&listing.stamp,&saved.id).unwrap().body,"capacity boundary statement");
                assert!(unrelated(&store.db)==before);
                for n in 0..extras {
                    assert_eq!(scalar(&store.db,&format!("SELECT value FROM fixture_aux_{n}")),n);
                }
            } else {
                assert!(matches!(Store::open(dir.path(),"fixture-project","fixture-owner"),Err(Error::Invalid)));
                let db=Connection::open_with_flags(&file,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
                assert_eq!(scalar(&db,count_sql),target_count);
                assert_eq!(scalar(&db,"SELECT count(*) FROM main.sqlite_schema WHERE name='project_notes_v1'"),0);
                let expected_meta=if drop_meta { 0 } else { 1 };
                assert_eq!(scalar(&db,"SELECT count(*) FROM main.sqlite_schema WHERE name='project_notes_meta_v1'"),expected_meta);
                if !drop_meta {
                    assert_eq!(scalar(&db,"SELECT count(*) FROM project_notes_meta_v1"),0);
                }
                assert!(unrelated(&db)==before);
                for n in 0..extras {
                    assert_eq!(scalar(&db,&format!("SELECT value FROM fixture_aux_{n}")),n);
                }
            }
        }
    }

    #[test]
    fn project_notes_workspace_revision_reads_only_the_exact_durable_scalar() {
        let dir=tempfile::tempdir().unwrap();
        let store=open(dir.path());
        assert_eq!(store.project_notes_workspace_revision().unwrap(),0);
        // Deliberately malformed disposable project payload proves that the
        // metadata scalar does not deserialize, copy or repair the body.
        store.db.execute("UPDATE workspace SET revision=7,state=?1",[b"not-json".as_slice()]).unwrap();
        assert_eq!(store.project_notes_workspace_revision().unwrap(),7);
        assert!(matches!(store.read::<serde_json::Value>(),Err(Error::Json(_))));
        assert_eq!(scalar(&store.db,"SELECT revision FROM workspace"),7);
        store.db.execute("DELETE FROM workspace WHERE singleton=1",[]).unwrap();
        assert!(matches!(store.project_notes_workspace_revision(),Err(Error::Invalid)));
    }
}
