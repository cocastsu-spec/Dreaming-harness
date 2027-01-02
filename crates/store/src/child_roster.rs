//! Private C1 owner-reviewed child plans. No host route, provider, process,
//! grant, queue or Start. The caller must independently prove current
//! native owner/project/physical parent custody; this scope is only a
//! negative equality witness. Read/list never install the optional tables.
//! All future production Create/Cancel calls must first commit the separate
//! pending singleton and consume its move-only witness in the exact mutation
//! transaction. Pending persists until independently accepted positive Ack.
mod pending;
use super::{schema_guard as guard, Error, Result, Store};
use rusqlite::{params, types::ValueRef, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub const PAGE: usize = 32;
pub const MAX_CHILDREN: u64 = 10_000;
pub const MAX_RECEIPTS: u64 = 20_000;
const MAX_TITLE: usize = 512;
const MAX_OBJECTIVE: usize = 4096;
const MAX_PROFILE_ID: usize = 128;
const MAX_CATALOG: usize = 256;
const MAX_TEMP: usize = 64;
const CHILD: &str = "child_roster_v1";
const RECEIPT: &str = "child_roster_receipts_v1";
const INDEX: &str = "child_roster_scope_parent_seq_v1";
const CHILD_AUTO: &str = "sqlite_autoindex_child_roster_v1_1";
const RECEIPT_AUTO: &str = "sqlite_autoindex_child_roster_receipts_v1_1";
const CHILD_DDL: &str = "CREATE TABLE child_roster_v1 (
    seq INTEGER PRIMARY KEY CHECK(seq BETWEEN 1 AND 20000),
    child_id TEXT NOT NULL UNIQUE CHECK(length(child_id)=64),
    scope TEXT NOT NULL CHECK(length(scope)=64),
    parent_thread TEXT NOT NULL CHECK(length(parent_thread)=64),
    origin_turn TEXT NOT NULL CHECK(length(origin_turn)=64),
    generation INTEGER NOT NULL CHECK(generation=1),
    revision INTEGER NOT NULL CHECK(revision BETWEEN seq AND 20000),
    phase TEXT NOT NULL CHECK(phase IN ('planned','cancelled')),
    title TEXT NOT NULL CHECK(length(CAST(title AS BLOB)) BETWEEN 1 AND 512),
    profile_id TEXT NOT NULL CHECK(length(CAST(profile_id AS BLOB)) BETWEEN 1 AND 128),
    profile_version TEXT NOT NULL CHECK(length(profile_version) BETWEEN 1 AND 20),
    profile_digest TEXT NOT NULL CHECK(length(profile_digest)=71),
    objective BLOB NOT NULL CHECK(length(objective) BETWEEN 1 AND 4096),
    CHECK((phase='planned' AND revision=seq) OR (phase='cancelled' AND revision>seq))
) STRICT";
const RECEIPT_DDL: &str = "CREATE TABLE child_roster_receipts_v1 (
    seq INTEGER PRIMARY KEY CHECK(seq BETWEEN 1 AND 20000),
    request TEXT NOT NULL UNIQUE CHECK(length(request)=64),
    scope TEXT NOT NULL CHECK(length(scope)=64),
    parent_thread TEXT NOT NULL CHECK(length(parent_thread)=64),
    child_id TEXT NOT NULL CHECK(length(child_id)=64),
    action TEXT NOT NULL CHECK(action IN ('create','cancel')),
    digest BLOB NOT NULL CHECK(length(digest)=32)
) STRICT";
const INDEX_DDL: &str = "CREATE INDEX child_roster_scope_parent_seq_v1 ON child_roster_v1(scope,parent_thread,seq DESC)";

type Hash = [u8; 32];
fn hash(b: &[u8]) -> Hash { Sha256::digest(b).into() }
fn hex(raw: &[u8]) -> String { raw.iter().map(|b| format!("{b:02x}")).collect() }
fn id(v: &str) -> bool {
    v.len()==64 && v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn digest(v: &str) -> bool { v.strip_prefix("sha256:").is_some_and(id) }
fn text(v: &str, cap: usize, multiline: bool) -> bool {
    !v.trim().is_empty() && v.len()<=cap && !v.chars().any(|c|
        (c.is_control() && !(multiline && matches!(c,'\t'|'\n')))
        || matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
}
fn title(v: &str) -> bool { text(v,MAX_TITLE,false) && v.chars().count()<=120 }
fn profile_version(v: &str) -> bool {
    v.len()<=20 && v.parse::<u64>().is_ok_and(|n| n>0 && n.to_string()==v)
}
fn bounded_number(v: i64, cap: u64) -> Result<u64> {
    u64::try_from(v).ok().filter(|n| *n>0 && *n<=cap).ok_or(Error::Invalid)
}

/// Not serde, not an authorization object. The native owner supplies its
/// already independently checked physical directory identity. A copied or
/// changed-root database is not implicitly rebound to a different roster.
pub struct Scope { project: String, owner: String, digest: String }
impl Scope {
    pub fn new(project: &str, owner: &str, physical: &str) -> Result<Self> {
        if ![project,owner,physical].iter().all(|v| !v.trim().is_empty() && v.len()<=4096 && !v.contains('\0')) {
            return Err(Error::Invalid);
        }
        Ok(Self {project:project.into(),owner:owner.into(),
            digest:hex(&hash(&serde_json::to_vec(&("child-roster-scope-v1",project,owner,physical))?))})
    }
    fn check(&self,db:&Connection) -> Result<()> {
        let (project,owner)=guard::workspace_identity(db)?;
        if project!=self.project || owner!=self.owner { return Err(Error::Conflict); }
        Ok(())
    }
}

fn relevant(s:&str)->bool {
    pending::relevant(s) || [CHILD,RECEIPT,INDEX,CHILD_AUTO,RECEIPT_AUTO].iter().any(|n|s.eq_ignore_ascii_case(n))
}
fn catalog(db:&Connection,temp:bool)->Result<usize> {
    let mut stmt=db.prepare(if temp {
        "SELECT type,name,tbl_name FROM temp.sqlite_schema LIMIT 65"
    } else {"SELECT type,name,tbl_name FROM main.sqlite_schema LIMIT 257"})?;
    let mut rows=stmt.query([])?;
    let mut count=0;
    let cap=if temp {MAX_TEMP}else{MAX_CATALOG};
    while let Some(row)=rows.next()? {
        if count==cap{return Err(Error::Invalid);}
        count+=1;
        let kind=guard::bounded_text(row.get_ref(0)?,16)?;
        let name=guard::bounded_text(row.get_ref(1)?,4096)?;
        let table=guard::bounded_text(row.get_ref(2)?,4096)?;
        if !matches!(kind,"table"|"index"|"view") || name.is_empty() || table.is_empty()
            || name.contains('\0') || table.contains('\0') {return Err(Error::Invalid);}
        // The shared bounded FK inspector uses this exact table-valued
        // pragma. Reject any main/TEMP catalog shadow before invoking it.
        if name.eq_ignore_ascii_case("pragma_foreign_key_list")
            || table.eq_ignore_ascii_case("pragma_foreign_key_list") {return Err(Error::Invalid);}
        if !relevant(name) && !relevant(table) {continue;}
        if temp{return Err(Error::Invalid);}
        if !matches!((kind,name,table),
            ("table",CHILD,CHILD)|("table",RECEIPT,RECEIPT)
            |("table",pending::NAME,pending::NAME)
            |("index",INDEX,CHILD)|("index",CHILD_AUTO,CHILD)|("index",RECEIPT_AUTO,RECEIPT))
        {return Err(Error::Invalid);}
    }
    Ok(count)
}
fn schema(db:&Connection)->Result<bool> {
    let mut stmt=db.prepare("PRAGMA database_list")?;
    let mut rows=stmt.query([])?;
    let (mut main,mut temp)=(false,false);
    while let Some(row)=rows.next()? {
        match (row.get::<_,i64>(0)?, guard::bounded_text(row.get_ref(1)?,16)?) {
            (0,"main") if !main=>main=true,(1,"temp") if !temp=>temp=true,
            _=>return Err(Error::Invalid),
        }
    }
    if !main{return Err(Error::Invalid);}
    drop(rows);drop(stmt);
    let objects=catalog(db,false)?;catalog(db,true)?;guard::reject_main_triggers(db)?;
    let child=guard::schema_matches(db,CHILD,CHILD_DDL)?;
    let receipt=guard::schema_matches(db,RECEIPT,RECEIPT_DDL)?;
    let mut s=db.prepare("SELECT type,sql FROM main.sqlite_schema WHERE name=?1 LIMIT 2")?;
    let mut both=s.query([INDEX])?;
    let index=if let Some(row)=both.next()? {
        let good=guard::bounded_text(row.get_ref(0)?,16)?=="index"
            && guard::bounded_text(row.get_ref(1)?,4096)?==INDEX_DDL;
        if both.next()?.is_some(){return Err(Error::Invalid);}Some(good)
    } else {None};
    let present=match(child,receipt,index){
        (None,None,None)=>false,(Some(true),Some(true),Some(true))=>true,_=>return Err(Error::Invalid),
    };
    let auto_indexes: i64=db.query_row("SELECT count(*) FROM main.sqlite_schema WHERE type='index'
        AND ((name=?1 AND tbl_name=?2) OR (name=?3 AND tbl_name=?4)) AND sql IS NULL",
        params![CHILD_AUTO,CHILD,RECEIPT_AUTO,RECEIPT],|r|r.get(0))?;
    if auto_indexes!=(if present{2}else{0}) {return Err(Error::Invalid);}
    let tables=guard::inspect_main_foreign_keys(db,|edge|{
        if relevant(edge.source)||relevant(edge.target){Err(Error::Invalid)}else{Ok(())}
    })?;
    // Pending is intentionally independent of the all-or-none roster
    // table/table/index group: first Prepare may install only the singleton.
    let pending_present=match guard::schema_matches(db,pending::NAME,pending::DDL)? {
        None=>false,Some(true)=>true,Some(false)=>return Err(Error::Invalid),
    };
    let (missing_tables,missing_objects)=pending::projected_missing(present,pending_present);
    guard::projected_capacity(tables,missing_tables)?;
    if objects.checked_add(missing_objects).is_none_or(|n|n>MAX_CATALOG){return Err(Error::Invalid);}
    Ok(present)
}
fn install(tx:&Transaction<'_>)->Result<()> {
    guard::install_table(tx,CHILD,CHILD_DDL)?;guard::install_table(tx,RECEIPT,RECEIPT_DDL)?;
    tx.execute_batch(INDEX_DDL)?;
    if !schema(tx)? {return Err(Error::Invalid);}
    Ok(())
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Stamp { Absent, Current(u64) }
impl Stamp {
    fn val(self)->Result<u64> {
        match self {Self::Absent=>Ok(0),Self::Current(n) if (1..=MAX_RECEIPTS).contains(&n)=>Ok(n),_=>Err(Error::Invalid)}
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Cursor { pub stamp:Stamp, pub before:u64 }

fn state(db:&Connection,scope:&Scope)->Result<Stamp> {
    scope.check(db)?;
    if !schema(db)? {return Ok(Stamp::Absent);}
    // Check every receipt's stable scope, not just the newest row. The
    // PK/count/min/max proof makes the bounded 1..=20,000 ledger continuous;
    // an interior foreign receipt cannot hide behind an unrelated parent.
    // Read metadata only, never request/digest payload or objective bytes.
    let (count,min,max,scoped):(i64,Option<i64>,Option<i64>,i64)=db.query_row(
        "SELECT count(*),min(seq),max(seq),coalesce(sum(
            typeof(scope)='text' AND length(CAST(scope AS BLOB))=64 AND scope=?1),0)
         FROM (SELECT seq,scope FROM main.child_roster_receipts_v1 LIMIT 20001)",
        [&scope.digest],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let count=bounded_number(count,MAX_RECEIPTS)?;
    if min!=Some(1){return Err(Error::Invalid);}
    let high=bounded_number(max.ok_or(Error::Invalid)?,MAX_RECEIPTS)?;
    if count!=high{return Err(Error::Invalid);}
    if u64::try_from(scoped).ok()!=Some(count){return Err(Error::Conflict);}
    let first:Option<i64>=db.query_row("SELECT min(seq) FROM main.child_roster_v1",[],|r|r.get(0))?;
    if first!=Some(1){return Err(Error::Invalid);}
    let foreign:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.child_roster_v1 WHERE scope<?1 LIMIT 1)
        OR EXISTS(SELECT 1 FROM main.child_roster_v1 WHERE scope>?1 LIMIT 1)",
        [&scope.digest],|r|r.get(0))?;
    if foreign{return Err(Error::Conflict);}
    Ok(Stamp::Current(high))
}
fn current(stamp:Stamp,expected:Stamp)->Result<u64>{
    let n=expected.val()?;
    if stamp!=expected{return Err(Error::Conflict);}
    Ok(n)
}
// Mutations alone count bounded metadata and reserve every future Cancel.
// No lifetime eviction or sequence reset can invalidate historical replays.
fn capacity(db:&Connection,stamp:Stamp,creating:bool)->Result<u64>{
    let n=stamp.val()?;
    if n==0 {return if creating{Ok(1)}else{Err(Error::Conflict)};}
    let (count,cancelled):(i64,i64)=db.query_row("SELECT count(*),coalesce(sum(phase='cancelled'),0)
        FROM (SELECT phase FROM main.child_roster_v1 LIMIT 10001)",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let count=bounded_number(count,MAX_CHILDREN)?;
    let cancelled=u64::try_from(cancelled).ok().filter(|v|*v<=count).ok_or(Error::Invalid)?;
    // state() has already verified the exact bounded receipt cardinality
    // and global scope inside this same owner's transaction.
    reserve(count,cancelled,n,creating)
}
fn reserve(count:u64,cancelled:u64,n:u64,creating:bool)->Result<u64>{
    if count==0||count>MAX_CHILDREN||cancelled>count||count+cancelled!=n||n+count-cancelled>MAX_RECEIPTS{
        return Err(Error::Invalid);
    }
    if creating && (count==MAX_CHILDREN || n+count-cancelled+2>MAX_RECEIPTS){return Err(Error::Conflict);}
    n.checked_add(1).filter(|n|*n<=MAX_RECEIPTS).ok_or(Error::Conflict)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Phase { Planned, Cancelled }
#[derive(Clone,PartialEq,Eq)]
pub struct Summary {
    pub child_id:String,pub origin_turn:String,pub sequence:u64,pub revision:u64,
    pub title:String,pub profile_id:String,pub profile_version:String,pub phase:Phase,
}
pub struct Detail {
    pub row:Summary,pub objective:String,
    /// Global reserve currently permits the terminal cancellation; this
    /// is only a low-level presentation result, never host authorization.
    pub cancel_possible:bool,
    /// Internal planning digest; the host must omit it from the UI reply.
    pub profile_digest:String,
}
pub struct Listing {
    pub stamp:Stamp,pub rows:Vec<Summary>,pub next:Option<Cursor>,
    /// Exact current global receipt/child reservation, not a launch or a
    /// host grant. A future Create still compares current state in its tx.
    pub create_possible:bool,
}
#[derive(Serialize)]
pub struct Spec {
    pub title:String,pub objective:String,pub profile_id:String,pub profile_version:String,
    /// Tagged, planning-only digest of the selected stored profile. Not a
    /// ManifestPin, provider route, grants, or proof of a launch.
    pub profile_digest:String,
}
impl Spec {
    fn valid(&self)->bool {
        title(&self.title)&&text(&self.objective,MAX_OBJECTIVE,true)
            && text(&self.profile_id,MAX_PROFILE_ID,false)&&profile_version(&self.profile_version)
            && digest(&self.profile_digest)
    }
}

fn by_id(db:&Connection,child:&str)->Result<u64>{
    if !id(child){return Err(Error::Invalid);}
    let seq=db.query_row("SELECT seq FROM main.child_roster_v1 WHERE child_id=?1",[child],|r|r.get::<_,i64>(0))
        .optional()?.ok_or(Error::Conflict)?;
    bounded_number(seq,MAX_RECEIPTS)
}
fn summary(db:&Connection,scope:&Scope,parent:&str,seq:u64,stamp:Stamp)->Result<Summary>{
    // Separate metadata-only admission before selecting actual strings.
    let safe:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.child_roster_v1
        WHERE seq=?1 AND scope=?2 AND parent_thread=?3
        AND typeof(child_id)='text' AND length(CAST(child_id AS BLOB))=64
        AND typeof(origin_turn)='text' AND length(CAST(origin_turn AS BLOB))=64
        AND typeof(title)='text' AND length(CAST(title AS BLOB)) BETWEEN 1 AND 512
        AND typeof(profile_id)='text' AND length(CAST(profile_id AS BLOB)) BETWEEN 1 AND 128
        AND typeof(profile_version)='text' AND length(CAST(profile_version AS BLOB)) BETWEEN 1 AND 20
        AND typeof(phase)='text' AND length(CAST(phase AS BLOB)) BETWEEN 1 AND 9)",
        params![seq,scope.digest,parent],|r|r.get(0))?;
    if !safe{return Err(Error::Conflict);}
    let mut stmt=db.prepare("SELECT child_id,origin_turn,revision,generation,phase,title,profile_id,profile_version
        FROM main.child_roster_v1 WHERE seq=?1 AND scope=?2 AND parent_thread=?3")?;
    let mut rows=stmt.query(params![seq,scope.digest,parent])?;
    let row=rows.next()?.ok_or(Error::Conflict)?;
    let child=guard::bounded_text(row.get_ref(0)?,64)?;
    let turn=guard::bounded_text(row.get_ref(1)?,64)?;
    let revision=bounded_number(row.get(2)?,MAX_RECEIPTS)?;
    let phase=match guard::bounded_text(row.get_ref(4)?,9)? {
        "planned" if seq==revision=>Phase::Planned,"cancelled" if seq<revision=>Phase::Cancelled,
        _=>return Err(Error::Invalid),
    };
    let heading=guard::bounded_text(row.get_ref(5)?,MAX_TITLE)?;
    let profile=guard::bounded_text(row.get_ref(6)?,MAX_PROFILE_ID)?;
    let version=guard::bounded_text(row.get_ref(7)?,20)?;
    if row.get::<_,i64>(3)?!=1 || !id(child)||!id(turn)||!title(heading)
        || !text(profile,MAX_PROFILE_ID,false)||!profile_version(version)||revision>stamp.val()?
        || (phase==Phase::Planned && stamp.val()?==MAX_RECEIPTS)
    {return Err(Error::Invalid);}
    let out=Summary{child_id:child.into(),origin_turn:turn.into(),sequence:seq,revision,
        title:heading.into(),profile_id:profile.into(),profile_version:version.into(),phase};
    if rows.next()?.is_some(){return Err(Error::Invalid);}
    drop(rows);drop(stmt);
    // A phase is not accepted from an arbitrary row alone. The immutable
    // create ordinal and cancelled revision must each resolve their own
    // exact matching bounded receipt in the same read/owner transaction.
    if !receipt_custody(db,scope,parent,&out.child_id,seq,"create")?
        || (phase==Phase::Cancelled && !receipt_custody(db,scope,parent,&out.child_id,revision,"cancel")?)
    {return Err(Error::Invalid);}
    Ok(out)
}
fn receipt_custody(db:&Connection,scope:&Scope,parent:&str,child:&str,seq:u64,action:&str)->Result<bool>{
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.child_roster_receipts_v1
        WHERE seq=?1 AND scope=?2 AND parent_thread=?3 AND child_id=?4 AND action=?5
        AND typeof(request)='text' AND length(CAST(request AS BLOB))=64
        AND request NOT GLOB '*[^0-9a-f]*' AND typeof(digest)='blob' AND length(digest)=32)",
        params![seq,scope.digest,parent,child,action],|r|r.get(0))?)
}
fn detail(db:&Connection,scope:&Scope,parent:&str,seq:u64,stamp:Stamp)->Result<Detail>{
    let row=summary(db,scope,parent,seq,stamp)?;
    let size=db.query_row("SELECT length(objective) FROM main.child_roster_v1 WHERE seq=?1
        AND typeof(objective)='blob' AND length(objective) BETWEEN 1 AND 4096
        AND typeof(profile_digest)='text' AND length(CAST(profile_digest AS BLOB))=71",
        [seq],|r|r.get::<_,i64>(0)).optional()?.ok_or(Error::Invalid)?;
    let mut stmt=db.prepare("SELECT objective,profile_digest FROM main.child_roster_v1 WHERE seq=?1")?;
    let mut rows=stmt.query([seq])?;let item=rows.next()?.ok_or(Error::Invalid)?;
    let objective=match item.get_ref(0)?{
        ValueRef::Blob(raw) if raw.len()==usize::try_from(size).map_err(|_|Error::Invalid)? && raw.len()<=MAX_OBJECTIVE =>
            std::str::from_utf8(raw).map_err(|_|Error::Invalid)?,
        _=>return Err(Error::Invalid),
    };
    let planning=guard::bounded_text(item.get_ref(1)?,71)?;
    if !text(objective,MAX_OBJECTIVE,true)||!digest(planning){return Err(Error::Invalid);}
    let (objective,profile_digest)=(objective.to_owned(),planning.to_owned());
    if rows.next()?.is_some(){return Err(Error::Invalid);}
    drop(rows);drop(stmt);
    let cancel_possible=if row.phase==Phase::Planned{capacity(db,stamp,false)?;true}else{false};
    Ok(Detail{row,objective,profile_digest,cancel_possible})
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum Action { Create, Cancel }
impl Action {fn label(self)->&'static str{match self {Self::Create=>"create",Self::Cancel=>"cancel"}}}
pub struct Receipt { pub child_id:String,pub revision:u64,pub duplicate:bool }
fn replay(db:&Connection,scope:&Scope,parent:&str,request:&str,action:Action,want:Hash,stamp:Stamp)->Result<Option<Receipt>>{
    if stamp==Stamp::Absent{return Ok(None);}
    let seq=db.query_row("SELECT seq FROM main.child_roster_receipts_v1 WHERE request=?1",[request],|r|r.get::<_,i64>(0)).optional()?;
    let Some(seq)=seq else{return Ok(None);};
    let revision=bounded_number(seq,MAX_RECEIPTS)?;
    let safe:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.child_roster_receipts_v1
        WHERE seq=?1 AND scope=?2 AND parent_thread=?3 AND action=?4
        AND typeof(digest)='blob' AND length(digest)=32
        AND typeof(child_id)='text' AND length(CAST(child_id AS BLOB))=64)",
        params![revision,scope.digest,parent,action.label()],|r|r.get(0))?;
    if !safe{return Err(Error::Conflict);}
    let mut stmt=db.prepare("SELECT digest,child_id FROM main.child_roster_receipts_v1 WHERE seq=?1")?;
    let mut rows=stmt.query([revision])?;let row=rows.next()?.ok_or(Error::Invalid)?;
    let matches=matches!(row.get_ref(0)?,ValueRef::Blob(b) if b==want.as_slice());
    let child=guard::bounded_text(row.get_ref(1)?,64)?;
    if !matches||!id(child){return Err(Error::Conflict);}
    let child=child.to_owned();if rows.next()?.is_some(){return Err(Error::Invalid);}
    drop(rows);drop(stmt);
    let row=summary(db,scope,parent,by_id(db,&child)?,stamp)?;
    if (match action{Action::Create=>row.sequence!=revision,Action::Cancel=>row.phase!=Phase::Cancelled||row.revision!=revision}){
        return Err(Error::Invalid);
    }
    Ok(Some(Receipt{child_id:child,revision,duplicate:true}))
}
fn record(tx:&Transaction<'_>,scope:&Scope,parent:&str,request:&str,action:Action,child:&str,revision:u64,witness:Hash)->Result<()>{
    if tx.execute("INSERT INTO main.child_roster_receipts_v1(seq,request,scope,parent_thread,child_id,action,digest)
        VALUES(?1,?2,?3,?4,?5,?6,?7)",params![revision,request,scope.digest,parent,child,action.label(),witness.as_slice()])?!=1{
        return Err(Error::Conflict);
    }Ok(())
}


// The only mutation bodies. Extracted verbatim from frozen C1 V2 except
// &tx -> tx and removal of inner open/commit. Production callers exist
// only through pending::apply_prepared's one owned Immediate transaction.
fn create_tx(tx:&Transaction<'_>,scope:&Scope,parent:&str,origin:&str,expected:Stamp,request:&str,spec:&Spec)->Result<Receipt>{
        if !id(parent)||!id(origin)||!id(request)||!spec.valid(){return Err(Error::Invalid);}
        let witness=hash(&serde_json::to_vec(&("child-roster-create-v1",&scope.digest,parent,origin,expected.val()?,request,spec))?);
        let stamp=state(tx,scope)?;
        if let Some(old)=replay(tx,scope,parent,request,Action::Create,witness,stamp)?{return Ok(old);}
        current(stamp,expected)?;
        let revision=capacity(tx,stamp,true)?;
        if stamp==Stamp::Absent{install(tx)?;}
        let child:String=tx.query_row("SELECT lower(hex(randomblob(32)))",[],|r|r.get(0))?;
        if !id(&child)||child.bytes().all(|b|b==b'0'){return Err(Error::Invalid);}
        if tx.execute("INSERT INTO main.child_roster_v1(seq,child_id,scope,parent_thread,origin_turn,generation,revision,
            phase,title,profile_id,profile_version,profile_digest,objective)
            VALUES(?1,?2,?3,?4,?5,1,?1,'planned',?6,?7,?8,?9,?10)",
            params![revision,child,scope.digest,parent,origin,spec.title,spec.profile_id,spec.profile_version,spec.profile_digest,spec.objective.as_bytes()])?!=1
        {return Err(Error::Conflict);}
        record(tx,scope,parent,request,Action::Create,&child,revision,witness)?;
        Ok(Receipt{child_id:child,revision,duplicate:false})
}

fn cancel_tx(tx:&Transaction<'_>,scope:&Scope,parent:&str,expected:Stamp,child:&str,expected_row:u64,request:&str)->Result<Receipt>{
        if !id(parent)||!id(child)||!id(request)||expected_row==0||expected_row>MAX_RECEIPTS{return Err(Error::Invalid);}
        let witness=hash(&serde_json::to_vec(&("child-roster-cancel-v1",&scope.digest,parent,expected.val()?,child,expected_row,request))?);
        let stamp=state(tx,scope)?;
        if let Some(old)=replay(tx,scope,parent,request,Action::Cancel,witness,stamp)?{return Ok(old);}
        if current(stamp,expected)?==0{return Err(Error::Conflict);}
        let seq=by_id(tx,child)?;let row=summary(tx,scope,parent,seq,stamp)?;
        if row.phase!=Phase::Planned||row.revision!=expected_row{return Err(Error::Conflict);}
        let revision=capacity(tx,stamp,false)?;
        if tx.execute("UPDATE main.child_roster_v1 SET phase='cancelled',revision=?1
            WHERE seq=?2 AND scope=?3 AND parent_thread=?4 AND revision=?5 AND generation=1 AND phase='planned'",
            params![revision,seq,scope.digest,parent,expected_row])?!=1{return Err(Error::Conflict);}
        record(tx,scope,parent,request,Action::Cancel,child,revision,witness)?;
        Ok(Receipt{child_id:child.into(),revision,duplicate:false})
}

/// Opaque per-attempt value. No Clone, Serialize, raw digest or constructor.
/// The native actor must independently prove its current owner/root scope.
pub struct PreparedMutation(pending::Prepared);
pub struct ConfirmedReceipt(pending::Confirmed);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum RecoveredAction { Create, Cancel }
/// Bounded inert correlation for an explicitly reviewed historical receipt.
/// Never a reusable mutation ticket, authority, or proof of noncommit.
/// Only the independently authorized native owner may use this selector.
pub struct HistoricalSelector {
    request: String,
    action: RecoveredAction,
    historical_revision: u64,
    known_child: Option<String>,
}
impl HistoricalSelector {
    /// Create may not yet know its resulting child. Cancel must know the
    /// exact original nonzero child; the old planned revision is derived
    /// from the immutable stored row, never supplied by the renderer.
    pub fn new(request:&str,action:RecoveredAction,historical_revision:u64,
        known_child:Option<&str>)->Result<Self>
    {
        if !pending::valid_historical(request,action,historical_revision,known_child) {
            return Err(Error::Invalid);
        }
        Ok(Self {request:request.into(),action,historical_revision,
            known_child:known_child.map(str::to_owned)})
    }
    fn operation(&self)->Action {
        match self.action {RecoveredAction::Create=>Action::Create,RecoveredAction::Cancel=>Action::Cancel}
    }
}
pub enum PendingRecovery {
    NoPending, // not proof of an absent/rolled-back original operation
    OtherParent,
    Unknown,
    Confirmed(ConfirmedReceipt),
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PendingAck { Removed, AlreadyAbsent }
impl ConfirmedReceipt {
    pub fn action(&self)->RecoveredAction {
        match self.0.operation() {Action::Create=>RecoveredAction::Create,Action::Cancel=>RecoveredAction::Cancel}
    }
    // Trusted host correlation only; don't expose original raw body/digest.
    pub fn request(&self)->&str {self.0.request()}
    pub fn child_id(&self)->&str {self.0.child()}
    pub fn historical_revision(&self)->u64 {self.0.historical_revision()}
    pub fn current_stamp(&self)->Stamp {self.0.current_stamp()}
}

impl Store {
    pub fn child_roster_list(&self,scope:&Scope,parent:&str,before:Option<Cursor>)->Result<Listing>{
        if !id(parent){return Err(Error::Invalid);}
        let tx=self.db.unchecked_transaction()?;
        let (stamp,blocked)=pending::read_stamp_and_pending(&tx,scope)?;
        if stamp==Stamp::Absent{
            if before.is_some(){return Err(Error::Conflict);}
            return Ok(Listing{stamp,rows:Vec::new(),next:None,create_possible:!blocked});
        }
        let bound=if let Some(cursor)=before{
            current(stamp,cursor.stamp)?;
            if cursor.before<=1||cursor.before>stamp.val()?{return Err(Error::Invalid);}
            summary(&tx,scope,parent,cursor.before,stamp)?;
            cursor.before
        }else{MAX_RECEIPTS+1};
        let mut stmt=tx.prepare("SELECT seq FROM main.child_roster_v1
            WHERE scope=?1 AND parent_thread=?2 AND seq<?3 ORDER BY seq DESC LIMIT 33")?;
        let mut ids=stmt.query(params![scope.digest,parent,bound])?;
        let mut sequences=Vec::new();
        while let Some(row)=ids.next()?{
            sequences.push(bounded_number(row.get(0)?,MAX_RECEIPTS)?);
        }
        drop(ids);drop(stmt);
        if sequences.len()>PAGE+1||!sequences.windows(2).all(|w|w[0]>w[1]){return Err(Error::Invalid);}
        // Validate every returned metadata row, including the lookahead.
        let mut rows=sequences.iter().map(|seq|summary(&tx,scope,parent,*seq,stamp)).collect::<Result<Vec<_>>>()?;
        let next=if rows.len()>PAGE{
            rows.pop();Some(Cursor{stamp,before:rows.last().ok_or(Error::Invalid)?.sequence})
        }else{None};
        let create_possible=match capacity(&tx,stamp,true){
            Ok(_)=>true,Err(Error::Conflict)=>false,Err(e)=>return Err(e),
        };
        Ok(Listing{stamp,rows,next,create_possible:create_possible&&!blocked})
    }
    pub fn child_roster_read(&self,scope:&Scope,parent:&str,expected:Stamp,child:&str)->Result<Detail>{
        if !id(parent)||!id(child){return Err(Error::Invalid);}
        let tx=self.db.unchecked_transaction()?;let (stamp,blocked)=pending::read_stamp_and_pending(&tx,scope)?;
        if current(stamp,expected)?==0{return Err(Error::Conflict);}
        let mut value=detail(&tx,scope,parent,by_id(&tx,child)?,stamp)?;
        if blocked{value.cancel_possible=false;}
        Ok(value)
    }
    /// Prepare and apply remain separate so the native owner can revalidate
    /// the held physical scope between the durable intent and the effect.
    /// A PreparedMutation is correlation only; it never grants authority.
    pub fn child_roster_prepare_create(&mut self,scope:&Scope,parent:&str,origin:&str,
        expected:Stamp,request:&str,spec:&Spec)->Result<PreparedMutation>
    {
        let original=pending::Original::Create{parent,origin,expected,request,spec};
        pending::prepare(self,scope,&original).map(PreparedMutation)
    }
    pub fn child_roster_apply_create(&mut self,scope:&Scope,parent:&str,origin:&str,
        expected:Stamp,request:&str,spec:&Spec,prepared:PreparedMutation)->Result<Receipt>
    {
        let original=pending::Original::Create{parent,origin,expected,request,spec};
        pending::apply_prepared(self,scope,&original,prepared.0,
            |tx|create_tx(tx,scope,parent,origin,expected,request,spec))
    }
    pub fn child_roster_prepare_cancel(&mut self,scope:&Scope,parent:&str,expected:Stamp,
        child:&str,expected_row:u64,request:&str)->Result<PreparedMutation>
    {
        let original=pending::Original::Cancel{parent,expected,request,child,expected_row};
        pending::prepare(self,scope,&original).map(PreparedMutation)
    }
    pub fn child_roster_apply_cancel(&mut self,scope:&Scope,parent:&str,expected:Stamp,
        child:&str,expected_row:u64,request:&str,prepared:PreparedMutation)->Result<Receipt>
    {
        let original=pending::Original::Cancel{parent,expected,request,child,expected_row};
        pending::apply_prepared(self,scope,&original,prepared.0,
            |tx|cancel_tx(tx,scope,parent,expected,child,expected_row,request))
    }
    pub fn child_roster_reconcile(&mut self,scope:&Scope,current_parent:&str)->Result<PendingRecovery>{
        Ok(match pending::reconcile(self,scope,current_parent)? {
            pending::Recovery::NoPending=>PendingRecovery::NoPending,
            pending::Recovery::OtherParent=>PendingRecovery::OtherParent,
            pending::Recovery::Unknown=>PendingRecovery::Unknown,
            pending::Recovery::Confirmed(x)=>PendingRecovery::Confirmed(ConfirmedReceipt(x)),
        })
    }
    /// Read-only reproof of one consumed original request when native
    /// receipt memory was lost. This is not historical enumeration, replay,
    /// Prepare, Ack or a declaration that an absent receipt did not commit.
    /// Native code must reauthorize physical owner, parent and review scope.
    pub fn child_roster_recheck_receipt(&mut self,scope:&Scope,current_parent:&str,
        selector:&HistoricalSelector)->Result<PendingRecovery>
    {
        Ok(match pending::recheck_historical(self,scope,current_parent,selector)? {
            pending::Recovery::NoPending=>PendingRecovery::NoPending,
            pending::Recovery::OtherParent=>PendingRecovery::OtherParent,
            pending::Recovery::Unknown=>PendingRecovery::Unknown,
            pending::Recovery::Confirmed(x)=>PendingRecovery::Confirmed(ConfirmedReceipt(x)),
        })
    }
    /// Read-only recheck using a retained actual opaque positive receipt.
    /// The current stamp is refreshed, never inferred from absence or Ack.
    pub fn child_roster_recheck_accepted(&mut self,scope:&Scope,current_parent:&str,
        accepted:&ConfirmedReceipt)->Result<PendingRecovery>
    {
        Ok(match pending::recheck_accepted(self,scope,current_parent,&accepted.0)? {
            pending::Recovery::NoPending=>PendingRecovery::NoPending,
            pending::Recovery::OtherParent=>PendingRecovery::OtherParent,
            pending::Recovery::Unknown=>PendingRecovery::Unknown,
            pending::Recovery::Confirmed(x)=>PendingRecovery::Confirmed(ConfirmedReceipt(x)),
        })
    }
    // Only the current native owner may supply its actually accepted
    // positive witness; never construct this from a renderer nonce/digest.
    pub fn child_roster_acknowledge(&mut self,scope:&Scope,current_parent:&str,
        accepted:&ConfirmedReceipt)->Result<PendingAck>
    {
        Ok(match pending::acknowledge(self,scope,current_parent,&accepted.0)? {
            pending::Ack::Removed=>PendingAck::Removed,
            pending::Ack::AlreadyAbsent=>PendingAck::AlreadyAbsent,
        })
    }

    // Frozen V2 tests and the pending leaf's detached receipt fixtures use
    // these old low-level APIs ONLY in the Store unit-test compilation.
    // They deliberately do not prove the integrated production barrier.
    // Neither method exists in a normal Store dependency/shipping build.
    #[cfg(test)]
    fn child_roster_create(&mut self,scope:&Scope,parent:&str,origin:&str,expected:Stamp,
        request:&str,spec:&Spec)->Result<Receipt>
    {
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result=create_tx(&tx,scope,parent,origin,expected,request,spec)?;
        if !result.duplicate{tx.commit()?;}
        Ok(result)
    }
    #[cfg(test)]
    fn child_roster_cancel(&mut self,scope:&Scope,parent:&str,expected:Stamp,child:&str,
        expected_row:u64,request:&str)->Result<Receipt>
    {
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result=cancel_tx(&tx,scope,parent,expected,child,expected_row,request)?;
        if !result.duplicate{tx.commit()?;}
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(n:u64)->String{format!("{n:064x}")}
    fn scope()->Scope{Scope::new("project","owner","held-root").unwrap()}
    fn spec()->Spec{Spec{title:"Kiểm tra β".into(),objective:"Lưu cục việc\nKhông gọi model.".into(),
        profile_id:"engineer".into(),profile_version:"7".into(),profile_digest:format!("sha256:{}","a".repeat(64))}}
    fn fresh()->(tempfile::TempDir,Store){let dir=tempfile::tempdir().unwrap();let store=Store::open(dir.path(),"project","owner").unwrap();(dir,store)}
    #[test]
    fn absent_list_never_installs_and_create_replays_exact_scope_only(){
        let (_dir,mut s)=fresh();let scope=scope();let p=key(9);
        assert_eq!(s.child_roster_list(&scope,&p,None).unwrap().stamp,Stamp::Absent);
        assert_eq!(guard::schema_matches(&s.db,CHILD,CHILD_DDL).unwrap(),None);
        let a=s.child_roster_create(&scope,&p,&key(8),Stamp::Absent,&key(1),&spec()).unwrap();
        assert_eq!(a.revision,1);assert!(!a.duplicate);
        let replay=s.child_roster_create(&scope,&p,&key(8),Stamp::Absent,&key(1),&spec()).unwrap();
        assert!(replay.duplicate&&replay.child_id==a.child_id);
        assert!(s.child_roster_create(&scope,&key(7),&key(8),Stamp::Absent,&key(1),&spec()).is_err());
        let mut changed=spec();changed.objective="different".into();
        assert!(s.child_roster_create(&scope,&p,&key(8),Stamp::Absent,&key(1),&changed).is_err());
        assert!(s.child_roster_list(&Scope::new("project","owner","different-root").unwrap(),&p,None).is_err());
        assert_eq!(s.child_roster_list(&scope,&p,None).unwrap().rows.len(),1);
    }
    #[test]
    fn cancel_is_one_terminal_receipt_and_keeps_original_origin(){
        let (dir,mut s)=fresh();let scope=scope();let p=key(9);
        let a=s.child_roster_create(&scope,&p,&key(8),Stamp::Absent,&key(1),&spec()).unwrap();
        let c=s.child_roster_cancel(&scope,&p,Stamp::Current(1),&a.child_id,1,&key(2)).unwrap();
        assert_eq!(c.revision,2);assert!(!c.duplicate);
        assert!(s.child_roster_cancel(&scope,&p,Stamp::Current(1),&a.child_id,1,&key(2)).unwrap().duplicate);
        assert!(s.child_roster_cancel(&scope,&p,Stamp::Current(2),&a.child_id,2,&key(3)).is_err());
        drop(s);let s=Store::open(dir.path(),"project","owner").unwrap();
        let row=s.child_roster_read(&scope,&p,Stamp::Current(2),&a.child_id).unwrap();
        assert_eq!(row.row.phase,Phase::Cancelled);assert_eq!(row.row.origin_turn,key(8));
        assert_eq!(row.row.sequence,1);assert_eq!(row.row.revision,2);assert_eq!(row.objective,spec().objective);
    }
    #[test]
    fn exact_keyset_pages_and_current_stamp_never_skip_or_read_other_parent(){
        let (_dir,mut s)=fresh();let scope=scope();let p=key(9);let mut stamp=Stamp::Absent;
        for n in 1..=34{
            let parent=if n==34{key(7)}else{p.clone()};
            let a=s.child_roster_create(&scope,&parent,&key(8),stamp,&key(n),&spec()).unwrap();
            stamp=Stamp::Current(a.revision);
        }
        let first=s.child_roster_list(&scope,&p,None).unwrap();
        assert_eq!(first.rows.len(),32);assert_eq!(first.rows[0].sequence,33);
        let next=first.next.unwrap();let second=s.child_roster_list(&scope,&p,Some(next)).unwrap();
        assert_eq!(second.rows.len(),1);assert_eq!(second.rows[0].sequence,1);assert!(second.next.is_none());
        assert!(s.child_roster_list(&scope,&key(7),Some(next)).is_err());
        let a=s.child_roster_create(&scope,&p,&key(6),stamp,&key(35),&spec()).unwrap();
        assert_eq!(a.revision,35);assert!(s.child_roster_list(&scope,&p,Some(next)).is_err());
    }
    #[test]
    fn capacity_always_reserves_each_future_cancel_without_eviction(){
        assert!(reserve(MAX_CHILDREN,0,MAX_CHILDREN,true).is_err());
        assert_eq!(reserve(MAX_CHILDREN,0,MAX_CHILDREN,false).unwrap(),MAX_CHILDREN+1);
        assert_eq!(reserve(MAX_CHILDREN,MAX_CHILDREN-1,MAX_RECEIPTS-1,false).unwrap(),MAX_RECEIPTS);
        assert!(reserve(MAX_CHILDREN,MAX_CHILDREN,MAX_RECEIPTS,true).is_err());
        assert!(reserve(MAX_CHILDREN,MAX_CHILDREN,MAX_RECEIPTS,false).is_err());
        assert!(reserve(1,0,2,false).is_err());
    }
    #[test]
    fn interior_foreign_receipt_across_parents_blocks_any_read_or_new_mutation(){
        let (_dir,mut s)=fresh();let scope=scope();
        let pa=key(91);let pb=key(92);let pc=key(93);let pd=key(94);
        let a=s.child_roster_create(&scope,&pa,&key(81),Stamp::Absent,&key(1),&spec()).unwrap();
        let b=s.child_roster_create(&scope,&pb,&key(82),Stamp::Current(1),&key(2),&spec()).unwrap();
        s.child_roster_create(&scope,&pc,&key(83),Stamp::Current(2),&key(3),&spec()).unwrap();
        assert!(s.child_roster_list(&scope,&pa,None).is_ok());
        let foreign="f".repeat(64);assert_ne!(foreign,scope.digest);
        assert_eq!(s.db.execute("UPDATE main.child_roster_receipts_v1 SET scope=?1 WHERE seq=2",[&foreign]).unwrap(),1);
        assert!(matches!(s.child_roster_list(&scope,&pa,None),Err(Error::Conflict)));
        assert!(matches!(s.child_roster_read(&scope,&pb,Stamp::Current(3),&b.child_id),Err(Error::Conflict)));
        assert!(matches!(s.child_roster_create(&scope,&pd,&key(84),Stamp::Current(3),&key(4),&spec()),Err(Error::Conflict)));
        assert!(matches!(s.child_roster_cancel(&scope,&pa,Stamp::Current(3),&a.child_id,1,&key(5)),Err(Error::Conflict)));
        let (children,receipts):(i64,i64)=s.db.query_row("SELECT
            (SELECT count(*) FROM main.child_roster_v1),(SELECT count(*) FROM main.child_roster_receipts_v1)",
            [],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!((children,receipts),(3,3));
    }
    #[test]
    fn malformed_optional_schema_and_oversized_detail_fail_closed(){
        let (_dir,mut s)=fresh();let scope=scope();let p=key(9);
        s.db.execute_batch("CREATE TEMP TABLE child_roster_v1(other TEXT)").unwrap();
        assert!(s.child_roster_list(&scope,&p,None).is_err());s.db.execute_batch("DROP TABLE temp.child_roster_v1").unwrap();
        let a=s.child_roster_create(&scope,&p,&key(8),Stamp::Absent,&key(1),&spec()).unwrap();
        s.db.execute_batch("PRAGMA ignore_check_constraints=ON;UPDATE main.child_roster_v1 SET objective=zeroblob(4097);PRAGMA ignore_check_constraints=OFF").unwrap();
        // List never reads objective; explicit detail denies before fetching.
        assert_eq!(s.child_roster_list(&scope,&p,None).unwrap().rows.len(),1);
        assert!(s.child_roster_read(&scope,&p,Stamp::Current(1),&a.child_id).is_err());
        s.db.execute_batch("CREATE TRIGGER bad AFTER UPDATE ON child_roster_v1 BEGIN SELECT 1; END").unwrap();
        assert!(s.child_roster_cancel(&scope,&p,Stamp::Current(1),&a.child_id,1,&key(2)).is_err());
    }
    // The following integration-source tests exercise the actual non-test
    // Store API and the extracted SQL helpers, never the old fixture bypass.
    fn seed_ancillary(s:&mut Store) {
        s.chat_write(&vec!["fixture-chat"]).unwrap();
        assert_eq!(s.mutate("fixture","seed",&1,|snapshot:&mut crate::Snapshot<Vec<String>>,_|{
            snapshot.state.push("unchanged".into());Ok(())
        }).unwrap(),crate::Replay::New(1));
    }
    fn ancillary(s:&Store)->((i64,Option<Vec<u8>>),Option<Vec<u8>>,Vec<(String,String,Vec<u8>,i64)>){
        let workspace=s.db.query_row("SELECT revision,state FROM main.workspace",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        let chat=s.db.query_row("SELECT state FROM main.chat WHERE singleton=1",[],|r|r.get(0)).optional().unwrap();
        let mut q=s.db.prepare("SELECT actor,request,digest,revision FROM main.receipts ORDER BY rowid").unwrap();
        let rows=q.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))
            .unwrap().collect::<rusqlite::Result<_>>().unwrap();
        (workspace,chat,rows)
    }
    fn pending_rows(s:&Store)->i64{
        match guard::schema_matches(&s.db,pending::NAME,pending::DDL).unwrap(){
            None=>0,Some(true)=>s.db.query_row("SELECT count(*) FROM main.child_roster_pending_v1",[],|r|r.get(0)).unwrap(),
            _=>panic!("pending schema"),
        }
    }
    fn roster_counts(s:&Store)->(i64,i64){
        match guard::schema_matches(&s.db,CHILD,CHILD_DDL).unwrap(){
            None=>(0,0),Some(true)=>s.db.query_row("SELECT
                (SELECT count(*) FROM main.child_roster_v1),(SELECT count(*) FROM main.child_roster_receipts_v1)",
                [],|r|Ok((r.get(0)?,r.get(1)?))).unwrap(),
            _=>panic!("roster schema"),
        }
    }
    fn accepted(s:&mut Store,scope:&Scope,parent:&str)->ConfirmedReceipt{
        match s.child_roster_reconcile(scope,parent).unwrap(){
            PendingRecovery::Confirmed(x)=>x,_=>panic!("positive receipt expected"),
        }
    }
    fn production_create(s:&mut Store,scope:&Scope,parent:&str,origin:&str,expected:Stamp,
        request:&str,spec:&Spec)->Receipt
    {
        let prepared=s.child_roster_prepare_create(scope,parent,origin,expected,request,spec).unwrap();
        s.child_roster_apply_create(scope,parent,origin,expected,request,spec,prepared).unwrap()
    }
    fn clear_positive(s:&mut Store,scope:&Scope,parent:&str)->ConfirmedReceipt{
        let x=accepted(s,scope,parent);
        assert_eq!(s.child_roster_acknowledge(scope,parent,&x).unwrap(),PendingAck::Removed);
        x
    }

    #[test]
    fn production_prepare_apply_create_reopen_positive_ack_exact_one_commit(){
        let (dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        seed_ancillary(&mut s);let before=ancillary(&s);
        let list=s.child_roster_list(&sc,&p,None).unwrap();
        assert_eq!(list.stamp,Stamp::Absent);assert!(list.create_possible);
        assert_eq!(guard::schema_matches(&s.db,pending::NAME,pending::DDL).unwrap(),None);
        let prepared=s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&req,&sp).unwrap();
        assert_eq!(pending_rows(&s),1);assert_eq!(roster_counts(&s),(0,0));
        assert_eq!(guard::schema_matches(&s.db,CHILD,CHILD_DDL).unwrap(),None);
        assert!(!s.child_roster_list(&sc,&p,None).unwrap().create_possible);
        assert!(!s.child_roster_list(&sc,&key(7),None).unwrap().create_possible);
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
        let r=s.child_roster_apply_create(&sc,&p,&o,Stamp::Absent,&req,&sp,prepared).unwrap();
        assert_eq!(r.revision,1);assert!(!r.duplicate);
        assert_eq!(roster_counts(&s),(1,1));assert_eq!(pending_rows(&s),1);
        assert!(!s.child_roster_list(&sc,&p,None).unwrap().create_possible);
        let detail=s.child_roster_read(&sc,&p,Stamp::Current(1),&r.child_id).unwrap();
        assert_eq!(detail.objective,sp.objective);assert_eq!(detail.row.origin_turn,o);
        assert_eq!(detail.row.phase,Phase::Planned);assert!(!detail.cancel_possible);
        assert!(s.child_roster_prepare_create(&sc,&key(7),&o,Stamp::Current(1),&key(2),&sp).is_err());
        assert_eq!(ancillary(&s),before);
        drop(s);let mut s=Store::open(dir.path(),"project","owner").unwrap();
        let x=accepted(&mut s,&sc,&p);
        assert_eq!(x.action(),RecoveredAction::Create);assert_eq!(x.request(),req);
        assert_eq!(x.child_id(),r.child_id);assert_eq!(x.historical_revision(),1);
        assert_eq!(x.current_stamp(),Stamp::Current(1));
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&x).unwrap(),PendingAck::Removed);
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&x).unwrap(),PendingAck::AlreadyAbsent);
        assert_eq!(pending_rows(&s),0);assert_eq!(roster_counts(&s),(1,1));
        assert!(s.child_roster_list(&sc,&p,None).unwrap().create_possible);
        assert!(s.child_roster_read(&sc,&p,Stamp::Current(1),&r.child_id).unwrap().cancel_possible);
        assert_eq!(ancillary(&s),before);
    }

    #[test]
    fn production_cancel_apply_keeps_exact_child_and_immutable_origin_until_ack(){
        let (dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let sp=spec();
        seed_ancillary(&mut s);let before=ancillary(&s);
        let r=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);
        clear_positive(&mut s,&sc,&p);
        let prepared=s.child_roster_prepare_cancel(&sc,&p,Stamp::Current(1),&r.child_id,1,&b).unwrap();
        assert!(!s.child_roster_read(&sc,&p,Stamp::Current(1),&r.child_id).unwrap().cancel_possible);
        assert_eq!(roster_counts(&s),(1,1));assert_eq!(pending_rows(&s),1);
        let c=s.child_roster_apply_cancel(&sc,&p,Stamp::Current(1),&r.child_id,1,&b,prepared).unwrap();
        assert_eq!(c.child_id,r.child_id);assert_eq!(c.revision,2);assert!(!c.duplicate);
        assert_eq!(roster_counts(&s),(1,2));assert_eq!(pending_rows(&s),1);
        let detail=s.child_roster_read(&sc,&p,Stamp::Current(2),&r.child_id).unwrap();
        assert_eq!(detail.row.phase,Phase::Cancelled);assert_eq!(detail.row.origin_turn,o);
        assert_eq!(detail.row.sequence,1);assert_eq!(detail.row.revision,2);
        assert_eq!(detail.objective,sp.objective);assert!(!detail.cancel_possible);
        drop(s);let mut s=Store::open(dir.path(),"project","owner").unwrap();
        let x=accepted(&mut s,&sc,&p);
        assert_eq!(x.action(),RecoveredAction::Cancel);assert_eq!(x.request(),b);
        assert_eq!(x.child_id(),r.child_id);assert_eq!(x.historical_revision(),2);
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&x).unwrap(),PendingAck::Removed);
        assert_eq!(roster_counts(&s),(1,2));assert_eq!(pending_rows(&s),0);
        assert!(s.child_roster_prepare_cancel(&sc,&p,Stamp::Current(2),&r.child_id,2,&key(3)).is_err());
        assert_eq!(ancillary(&s),before);
    }

    #[test]
    fn production_actual_sql_create_and_cancel_rollbacks_keep_committed_prepare_unknown(){
        let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let sp=spec();
        let (dir,mut s)=fresh();seed_ancillary(&mut s);let before=ancillary(&s);
        let prepared=s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&a,&sp).unwrap();
        let original=pending::Original::Create{parent:&p,origin:&o,expected:Stamp::Absent,request:&a,spec:&sp};
        // Actual existing Create SQL executes in the wrapper's transaction.
        // Controlled fault after both row/receipt writes but before commit.
        assert!(pending::apply_prepared(&mut s,&sc,&original,prepared.0,|tx|{
            let r=create_tx(tx,&sc,&p,&o,Stamp::Absent,&a,&sp)?;
            assert_eq!(r.revision,1);assert!(!r.duplicate);
            assert_eq!(state(tx,&sc)?,Stamp::Current(1));
            assert_eq!(tx.query_row("SELECT count(*) FROM main.child_roster_receipts_v1",[],|r|r.get::<_,i64>(0))?,1);
            Err(Error::Conflict)
        }).is_err());
        assert_eq!(guard::schema_matches(&s.db,CHILD,CHILD_DDL).unwrap(),None);
        assert_eq!(guard::schema_matches(&s.db,RECEIPT,RECEIPT_DDL).unwrap(),None);
        assert_eq!(roster_counts(&s),(0,0));assert_eq!(pending_rows(&s),1);
        drop(s);let mut s=Store::open(dir.path(),"project","owner").unwrap();
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
        assert!(s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&a,&sp).is_err());
        assert_eq!(ancillary(&s),before);

        let (dir2,mut s)=fresh();seed_ancillary(&mut s);let before=ancillary(&s);
        let r=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);clear_positive(&mut s,&sc,&p);
        let prepared=s.child_roster_prepare_cancel(&sc,&p,Stamp::Current(1),&r.child_id,1,&b).unwrap();
        let original=pending::Original::Cancel{parent:&p,expected:Stamp::Current(1),request:&b,child:&r.child_id,expected_row:1};
        assert!(pending::apply_prepared(&mut s,&sc,&original,prepared.0,|tx|{
            let c=cancel_tx(tx,&sc,&p,Stamp::Current(1),&r.child_id,1,&b)?;
            assert_eq!(c.revision,2);assert_eq!(state(tx,&sc)?,Stamp::Current(2));
            assert_eq!(summary(tx,&sc,&p,by_id(tx,&r.child_id)?,Stamp::Current(2))?.phase,Phase::Cancelled);
            Err(Error::Conflict)
        }).is_err());
        assert_eq!(roster_counts(&s),(1,1));assert_eq!(pending_rows(&s),1);
        drop(s);let mut s=Store::open(dir2.path(),"project","owner").unwrap();
        let row=s.child_roster_read(&sc,&p,Stamp::Current(1),&r.child_id).unwrap();
        assert_eq!(row.row.phase,Phase::Planned);assert_eq!(row.row.revision,1);
        assert!(!row.cancel_possible);assert_eq!(row.objective,sp.objective);
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
        assert!(s.child_roster_prepare_cancel(&sc,&p,Stamp::Current(1),&r.child_id,1,&b).is_err());
        assert_eq!(ancillary(&s),before);
    }

    #[test]
    fn production_prepared_drop_reopen_blocks_all_same_project_parents_only(){
        let (dir,mut s)=fresh();let sc=scope();let p=key(9);let other=key(7);let o=key(8);let req=key(1);let sp=spec();
        let prepared=s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&req,&sp).unwrap();
        drop(prepared);drop(s);
        let mut s=Store::open(dir.path(),"project","owner").unwrap();
        assert_eq!(pending_rows(&s),1);assert_eq!(roster_counts(&s),(0,0));
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
        assert!(matches!(s.child_roster_reconcile(&sc,&other).unwrap(),PendingRecovery::OtherParent));
        assert!(!s.child_roster_list(&sc,&other,None).unwrap().create_possible);
        assert!(s.child_roster_prepare_create(&sc,&other,&o,Stamp::Absent,&key(2),&sp).is_err());
        let foreign=Scope::new("project","owner","different physical root").unwrap();
        assert!(s.child_roster_list(&foreign,&p,None).is_err());
        assert!(s.child_roster_reconcile(&foreign,&p).is_err());
        // Independent project Store has no copy/lease of the old DB.
        let separate=tempfile::tempdir().unwrap();
        let mut other_store=Store::open(separate.path(),"other-project","owner").unwrap();
        let other_scope=Scope::new("other-project","owner","other-root").unwrap();
        assert!(other_store.child_roster_list(&other_scope,&p,None).unwrap().create_possible);
        let r=production_create(&mut other_store,&other_scope,&p,&o,Stamp::Absent,&req,&sp);
        assert_eq!(r.revision,1);assert_eq!(pending_rows(&s),1);
    }

    #[test]
    fn production_prepared_wrong_original_or_scope_never_creates_roster(){
        let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let (_dir,mut s)=fresh();let prepared=s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&req,&sp).unwrap();
        let mut wrong=spec();wrong.objective.push('!');
        assert!(s.child_roster_apply_create(&sc,&p,&o,Stamp::Absent,&req,&wrong,prepared).is_err());
        assert_eq!(roster_counts(&s),(0,0));assert_eq!(pending_rows(&s),1);
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
        let (_dir2,mut s)=fresh();let prepared=s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&req,&sp).unwrap();
        let foreign=Scope::new("project","owner","different physical root").unwrap();
        assert!(s.child_roster_apply_create(&foreign,&p,&o,Stamp::Absent,&req,&sp,prepared).is_err());
        assert_eq!(roster_counts(&s),(0,0));assert_eq!(pending_rows(&s),1);
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
    }

    #[test]
    fn production_post_prepare_capacity_drift_denies_apply_and_never_installs_roster(){
        let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let tables:usize=s.db.query_row("SELECT count(*) FROM main.sqlite_schema WHERE type='table'",[],|r|r.get(0)).unwrap();
        for i in tables..61{s.db.execute_batch(&format!("CREATE TABLE fixture_before_{i}(x INTEGER) STRICT")).unwrap();}
        let prepared=s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&req,&sp).unwrap();
        assert_eq!(pending_rows(&s),1);
        // Another synthetic owned domain used one table between the two txs.
        s.db.execute_batch("CREATE TABLE fixture_after_prepare(x INTEGER) STRICT").unwrap();
        assert!(s.child_roster_apply_create(&sc,&p,&o,Stamp::Absent,&req,&sp,prepared).is_err());
        assert_eq!(roster_counts(&s),(0,0));assert_eq!(pending_rows(&s),1);
        assert_eq!(guard::schema_matches(&s.db,CHILD,CHILD_DDL).unwrap(),None);
        // Restore only the independent synthetic capacity; no pending repair.
        s.db.execute_batch("DROP TABLE fixture_after_prepare").unwrap();
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
    }

    #[test]
    fn production_positive_ack_reproves_receipt_and_never_deletes_new_pending(){
        let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let sp=spec();
        let (_dir,mut s)=fresh();production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);
        let x=clear_positive(&mut s,&sc,&p);
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&x).unwrap(),PendingAck::AlreadyAbsent);
        let prepared=s.child_roster_prepare_create(&sc,&p,&o,Stamp::Current(1),&b,&sp).unwrap();
        assert!(s.child_roster_acknowledge(&sc,&p,&x).is_err());
        assert_eq!(pending_rows(&s),1);drop(prepared);
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::Unknown));
        let (_dir2,mut s)=fresh();production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);
        let x=clear_positive(&mut s,&sc,&p);
        s.db.execute("UPDATE main.child_roster_receipts_v1 SET digest=zeroblob(32) WHERE request=?1",[&a]).unwrap();
        assert!(s.child_roster_acknowledge(&sc,&p,&x).is_err());
        assert_eq!(pending_rows(&s),0);assert_eq!(roster_counts(&s),(1,1));
    }

    // All reproof fixtures use actual production Prepare/Apply/Ack for
    // their target receipt. Raw SQL is used only for isolated corruption
    // or for the explicitly identified saturated-ledger background.
    type SqlImage=Vec<(String,Vec<Vec<rusqlite::types::Value>>)>;
    fn reproof_image(s:&Store)->SqlImage {
        let mut out=Vec::new();
        for (name,sql) in [
            ("sqlite_schema","SELECT type,name,tbl_name,rootpage,sql FROM main.sqlite_schema ORDER BY name"),
            ("sqlite_temp_schema","SELECT type,name,tbl_name,rootpage,sql FROM temp.sqlite_schema ORDER BY name"),
            (CHILD,"SELECT * FROM main.child_roster_v1 ORDER BY seq"),
            (RECEIPT,"SELECT * FROM main.child_roster_receipts_v1 ORDER BY seq"),
            (pending::NAME,"SELECT * FROM main.child_roster_pending_v1 ORDER BY slot"),
        ] {
            if name!="sqlite_schema" && name!="sqlite_temp_schema" {
                let exists:bool=s.db.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
                    [name],|r|r.get(0)).unwrap();
                if !exists {continue;}
            }
            let mut q=s.db.prepare(sql).unwrap();
            let width=q.column_count();
            let rows=q.query_map([],|r|(0..width).map(|i|r.get::<_,rusqlite::types::Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
            out.push((name.to_owned(),rows));
        }
        out
    }
    fn reproof_positive(result:Result<PendingRecovery>)->ConfirmedReceipt {
        match result.unwrap() {
            PendingRecovery::Confirmed(x)=>x,_=>panic!("exact historical proof expected"),
        }
    }
    fn no_positive(result:Result<PendingRecovery>) {
        assert!(!matches!(result,Ok(PendingRecovery::Confirmed(_))));
    }
    fn historical(request:&str,action:RecoveredAction,revision:u64,child:Option<&str>)->HistoricalSelector {
        HistoricalSelector::new(request,action,revision,child).unwrap()
    }
    fn check_positive(x:&ConfirmedReceipt,action:RecoveredAction,request:&str,child:&str,
        revision:u64,current:Stamp)
    {
        assert_eq!(x.action(),action);assert_eq!(x.request(),request);assert_eq!(x.child_id(),child);
        assert_eq!(x.historical_revision(),revision);assert_eq!(x.current_stamp(),current);
    }
    fn production_cancel(s:&mut Store,sc:&Scope,parent:&str,stamp:Stamp,child:&str,
        sequence:u64,request:&str)->Receipt
    {
        let prepared=s.child_roster_prepare_cancel(sc,parent,stamp,child,sequence,request).unwrap();
        s.child_roster_apply_cancel(sc,parent,stamp,child,sequence,request,prepared).unwrap()
    }

    #[test]
    fn historical_create_recheck_is_readonly_pending_then_after_actual_ack_and_reopen() {
        let (dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let want=historical(&req,RecoveredAction::Create,1,None);
        seed_ancillary(&mut s);let untouched=ancillary(&s);
        let empty=reproof_image(&s);
        assert!(matches!(s.child_roster_recheck_receipt(&sc,&p,&want).unwrap(),PendingRecovery::Unknown));
        assert_eq!(reproof_image(&s),empty); // no first-read DDL
        let r=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&req,&sp);
        let pending_image=reproof_image(&s);
        let first=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
        check_positive(&first,RecoveredAction::Create,&req,&r.child_id,1,Stamp::Current(1));
        // A pending Create contains no child; its optional known result
        // is only compared after positive immutable receipt proof.
        let wrong=historical(&req,RecoveredAction::Create,1,Some(&key(700)));
        assert!(matches!(s.child_roster_recheck_receipt(&sc,&p,&wrong).unwrap(),PendingRecovery::Unknown));
        let known=historical(&req,RecoveredAction::Create,1,Some(&r.child_id));
        let x=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&known));
        check_positive(&x,RecoveredAction::Create,&req,&r.child_id,1,Stamp::Current(1));
        let retained=reproof_positive(s.child_roster_recheck_accepted(&sc,&p,&first));
        check_positive(&retained,RecoveredAction::Create,&req,&r.child_id,1,Stamp::Current(1));
        assert_eq!(pending_rows(&s),1);assert_eq!(reproof_image(&s),pending_image);
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&retained).unwrap(),PendingAck::Removed);
        let settled=reproof_image(&s);
        let retained=reproof_positive(s.child_roster_recheck_accepted(&sc,&p,&first));
        check_positive(&retained,RecoveredAction::Create,&req,&r.child_id,1,Stamp::Current(1));
        assert_eq!(reproof_image(&s),settled);
        drop(first);drop(x);drop(retained);drop(s);
        let mut s=Store::open(dir.path(),"project","owner").unwrap(); // native witness lost
        assert!(matches!(s.child_roster_reconcile(&sc,&p).unwrap(),PendingRecovery::NoPending));
        for selector in [&want,&known,&want] {
            let x=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,selector));
            check_positive(&x,RecoveredAction::Create,&req,&r.child_id,1,Stamp::Current(1));
            assert_eq!(reproof_image(&s),settled);
            assert_eq!(s.child_roster_acknowledge(&sc,&p,&x).unwrap(),PendingAck::AlreadyAbsent);
        }
        assert!(matches!(s.child_roster_recheck_receipt(&sc,&p,&wrong).unwrap(),PendingRecovery::Unknown));
        assert!(s.child_roster_prepare_create(&sc,&p,&o,Stamp::Current(1),&req,&sp).is_err());
        assert_eq!(reproof_image(&s),settled);assert_eq!(ancillary(&s),untouched);
    }

    #[test]
    fn historical_cancel_and_original_create_survive_later_settled_receipt_with_distinct_stamps() {
        let (dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let c=key(3);let sp=spec();
        let made=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);
        let original=clear_positive(&mut s,&sc,&p);
        let stopped=production_cancel(&mut s,&sc,&p,Stamp::Current(1),&made.child_id,1,&b);
        assert_eq!(stopped.revision,2);
        let cancel=historical(&b,RecoveredAction::Cancel,2,Some(&made.child_id));
        let pending_image=reproof_image(&s);
        let x=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&cancel));
        check_positive(&x,RecoveredAction::Cancel,&b,&made.child_id,2,Stamp::Current(2));
        assert_eq!(reproof_image(&s),pending_image);
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&x).unwrap(),PendingAck::Removed);
        let mut different=spec();different.profile_version="8".into();different.profile_digest=format!("sha256:{}","b".repeat(64));
        production_create(&mut s,&sc,&p,&o,Stamp::Current(2),&c,&different);clear_positive(&mut s,&sc,&p);
        let settled=reproof_image(&s);
        let refreshed=reproof_positive(s.child_roster_recheck_accepted(&sc,&p,&original));
        check_positive(&refreshed,RecoveredAction::Create,&a,&made.child_id,1,Stamp::Current(3));
        let refreshed_cancel=reproof_positive(s.child_roster_recheck_accepted(&sc,&p,&x));
        check_positive(&refreshed_cancel,RecoveredAction::Cancel,&b,&made.child_id,2,Stamp::Current(3));
        assert_eq!(reproof_image(&s),settled);
        drop(original);drop(x);drop(refreshed);drop(refreshed_cancel);drop(s);
        let mut s=Store::open(dir.path(),"project","owner").unwrap();
        let create=historical(&a,RecoveredAction::Create,1,Some(&made.child_id));
        let first=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&create));
        let second=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&cancel));
        check_positive(&first,RecoveredAction::Create,&a,&made.child_id,1,Stamp::Current(3));
        check_positive(&second,RecoveredAction::Cancel,&b,&made.child_id,2,Stamp::Current(3));
        for wrong in [
            historical(&b,RecoveredAction::Create,2,None),
            historical(&a,RecoveredAction::Create,2,None),
            historical(&c,RecoveredAction::Cancel,3,Some(&made.child_id)),
        ] {
            assert!(matches!(s.child_roster_recheck_receipt(&sc,&p,&wrong).unwrap(),PendingRecovery::Unknown));
        }
        let detail=s.child_roster_read(&sc,&p,Stamp::Current(3),&made.child_id).unwrap();
        assert_eq!(detail.row.phase,Phase::Cancelled);assert_eq!(detail.row.sequence,1);
        assert_eq!(detail.row.revision,2);assert_eq!(detail.row.origin_turn,o);
        assert_eq!(detail.profile_digest,sp.profile_digest);assert_eq!(detail.objective,sp.objective);
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&second).unwrap(),PendingAck::AlreadyAbsent);
        assert_eq!(reproof_image(&s),settled);
    }

    #[test]
    fn historical_selector_rejects_invalid_identifiers_ordinals_and_unowned_scope() {
        let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let r=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&req,&sp);clear_positive(&mut s,&sc,&p);
        let before=reproof_image(&s);
        for bad_request in [String::new(),key(0),"A".repeat(64),"g".repeat(64),"a".repeat(65),format!("a\0{}","a".repeat(62))] {
            assert!(HistoricalSelector::new(&bad_request,RecoveredAction::Create,1,None).is_err());
        }
        for bad_child in [String::new(),key(0),"A".repeat(64),"a".repeat(65)] {
            assert!(HistoricalSelector::new(&req,RecoveredAction::Create,1,Some(&bad_child)).is_err());
            assert!(HistoricalSelector::new(&req,RecoveredAction::Cancel,2,Some(&bad_child)).is_err());
        }
        for revision in [0,MAX_RECEIPTS,MAX_RECEIPTS+1,u64::MAX] {
            assert!(HistoricalSelector::new(&req,RecoveredAction::Create,revision,None).is_err());
        }
        for revision in [0,1,MAX_RECEIPTS+1,u64::MAX] {
            assert!(HistoricalSelector::new(&req,RecoveredAction::Cancel,revision,Some(&r.child_id)).is_err());
        }
        assert!(HistoricalSelector::new(&req,RecoveredAction::Cancel,2,None).is_err());
        assert!(HistoricalSelector::new(&req,RecoveredAction::Create,MAX_RECEIPTS-1,None).is_ok());
        assert!(HistoricalSelector::new(&req,RecoveredAction::Cancel,MAX_RECEIPTS,Some(&r.child_id)).is_ok());
        for wrong in [
            historical(&key(99),RecoveredAction::Create,1,None),
            historical(&req,RecoveredAction::Create,2,None),
            historical(&req,RecoveredAction::Cancel,2,Some(&r.child_id)),
            historical(&req,RecoveredAction::Create,1,Some(&key(99))),
        ] {
            assert!(matches!(s.child_roster_recheck_receipt(&sc,&p,&wrong).unwrap(),PendingRecovery::Unknown));
        }
        let want=historical(&req,RecoveredAction::Create,1,None);
        assert!(matches!(s.child_roster_recheck_receipt(&sc,&key(7),&want).unwrap(),PendingRecovery::Unknown));
        assert!(s.child_roster_recheck_receipt(&sc,"malformed",&want).is_err());
        for bad in [
            Scope::new("project","owner","different-root").unwrap(),
            Scope::new("other-project","owner","held-root").unwrap(),
            Scope::new("project","other-owner","held-root").unwrap(),
        ] {
            assert!(s.child_roster_recheck_receipt(&bad,&p,&want).is_err());
        }
        let retained=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
        assert!(s.child_roster_recheck_accepted(&sc,&key(7),&retained).is_err());
        let foreign=Scope::new("project","owner","different-root").unwrap();
        assert!(s.child_roster_recheck_accepted(&foreign,&p,&retained).is_err());
        assert_eq!(reproof_image(&s),before);
    }

    #[test]
    fn historical_old_receipt_never_claims_or_acks_newer_pending_same_or_other_parent() {
        for foreign_parent in [false,true] {
            let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let other=key(7);let o=key(8);let a=key(1);let b=key(2);let sp=spec();
            let r=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);clear_positive(&mut s,&sc,&p);
            let want=historical(&a,RecoveredAction::Create,1,Some(&r.child_id));
            let retained=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
            let next=if foreign_parent{&other}else{&p};
            let mut prepared=Some(s.child_roster_prepare_create(&sc,next,&o,Stamp::Current(1),&b,&sp).unwrap());
            for committed in [false,true] {
                // A live new positive receipt is just as much a barrier as
                // a prepared-only row. Do not disclose foreign identity.
                let before=reproof_image(&s);
                let is_expected=|result:Result<PendingRecovery>|matches!((foreign_parent,result.unwrap()),
                    (false,PendingRecovery::Unknown)|(true,PendingRecovery::OtherParent));
                assert!(is_expected(s.child_roster_recheck_receipt(&sc,&p,&want)));
                assert!(is_expected(s.child_roster_recheck_accepted(&sc,&p,&retained)));
                assert!(s.child_roster_acknowledge(&sc,&p,&retained).is_err());
                assert_eq!(reproof_image(&s),before);
                if !committed {
                    // Move-only production token consumed exactly once.
                    // The new actual row stays pending after commit.
                    s.child_roster_apply_create(&sc,next,&o,Stamp::Current(1),&b,&sp,prepared.take().unwrap()).unwrap();
                }
            }
        }
    }

    #[test]
    fn historical_reproof_never_falls_back_to_old_receipt_when_pending_metadata_disagrees() {
        let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let sp=spec();
        let r=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);
        let want=historical(&a,RecoveredAction::Create,1,Some(&r.child_id));
        let retained=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
        // Fixture-only corrupt/superseding pending identity. An exact old
        // receipt still exists, but its historical lookup is NOT available
        // while any other pending identity owns this singleton.
        s.db.execute("UPDATE main.child_roster_pending_v1 SET request=?1 WHERE slot=1",[&b]).unwrap();
        let mismatch=reproof_image(&s);
        assert!(matches!(s.child_roster_recheck_receipt(&sc,&p,&want).unwrap(),PendingRecovery::Unknown));
        assert!(matches!(s.child_roster_recheck_accepted(&sc,&p,&retained).unwrap(),PendingRecovery::Unknown));
        assert_eq!(reproof_image(&s),mismatch);
        s.db.execute("UPDATE main.child_roster_pending_v1 SET request=?1,witness=zeroblob(32) WHERE slot=1",[&a]).unwrap();
        let corrupt=reproof_image(&s);
        no_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
        no_positive(s.child_roster_recheck_accepted(&sc,&p,&retained));
        assert_eq!(pending_rows(&s),1);assert_eq!(reproof_image(&s),corrupt);
    }

    #[test]
    fn historical_prepare_only_restart_stays_unknown_and_cannot_reissue() {
        let (dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
        let want=historical(&req,RecoveredAction::Create,1,None);
        drop(s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&req,&sp).unwrap());
        let pending_image=reproof_image(&s);drop(s);
        let mut s=Store::open(dir.path(),"project","owner").unwrap();
        assert!(matches!(s.child_roster_recheck_receipt(&sc,&p,&want).unwrap(),PendingRecovery::Unknown));
        assert!(matches!(s.child_roster_recheck_receipt(&sc,&key(7),&want).unwrap(),PendingRecovery::OtherParent));
        assert!(s.child_roster_prepare_create(&sc,&p,&o,Stamp::Absent,&req,&sp).is_err());
        assert_eq!(roster_counts(&s),(0,0));assert_eq!(pending_rows(&s),1);
        assert_eq!(reproof_image(&s),pending_image);
    }

    #[test]
    fn historical_reproof_refuses_inconsistent_create_rows_receipts_schema_and_caps_without_repair() {
        for sql in [
            "UPDATE main.child_roster_v1 SET objective=x'646966666572656e74'",
            "UPDATE main.child_roster_v1 SET title='different valid title'",
            "UPDATE main.child_roster_v1 SET profile_id='another-profile'",
            "UPDATE main.child_roster_v1 SET profile_version='8'",
            "UPDATE main.child_roster_v1 SET profile_digest='sha256:'||lower(hex(zeroblob(32)))",
            "UPDATE main.child_roster_v1 SET origin_turn=lower(hex(zeroblob(32)))",
            "UPDATE main.child_roster_receipts_v1 SET digest=zeroblob(32)",
            "UPDATE main.child_roster_receipts_v1 SET parent_thread=lower(hex(zeroblob(32)))",
            "UPDATE main.child_roster_receipts_v1 SET scope=lower(hex(zeroblob(32)))",
            "UPDATE main.child_roster_receipts_v1 SET action='cancel'",
            "UPDATE main.child_roster_receipts_v1 SET seq=2",
            "UPDATE main.child_roster_v1 SET child_id=lower(hex(zeroblob(32))); UPDATE main.child_roster_receipts_v1 SET child_id=lower(hex(zeroblob(32)))",
            "PRAGMA ignore_check_constraints=ON; UPDATE main.child_roster_receipts_v1 SET digest=zeroblob(4096); PRAGMA ignore_check_constraints=OFF",
            "PRAGMA ignore_check_constraints=ON; UPDATE main.child_roster_v1 SET objective=zeroblob(4097); PRAGMA ignore_check_constraints=OFF",
            "PRAGMA ignore_check_constraints=ON; UPDATE main.child_roster_receipts_v1 SET child_id='a'||char(0)||printf('%04096d',0); PRAGMA ignore_check_constraints=OFF",
            "CREATE TEMP TABLE child_roster_v1(alias TEXT)",
            "CREATE TRIGGER foreign_change AFTER UPDATE ON child_roster_v1 BEGIN SELECT 1; END",
        ] {
            let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let req=key(1);let sp=spec();
            production_create(&mut s,&sc,&p,&o,Stamp::Absent,&req,&sp);
            let retained=clear_positive(&mut s,&sc,&p);
            let want=historical(&req,RecoveredAction::Create,1,None);
            s.db.execute_batch(sql).unwrap();
            let corrupt=reproof_image(&s);
            no_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
            no_positive(s.child_roster_recheck_accepted(&sc,&p,&retained));
            assert_eq!(reproof_image(&s),corrupt,"{sql}");
        }
    }

    #[test]
    fn historical_cancel_reproof_checks_original_actual_child_sequence_not_renderer_guess() {
        let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let c=key(3);let sp=spec();
        let first=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);clear_positive(&mut s,&sc,&p);
        let second=production_create(&mut s,&sc,&p,&o,Stamp::Current(1),&b,&sp);clear_positive(&mut s,&sc,&p);
        production_cancel(&mut s,&sc,&p,Stamp::Current(2),&first.child_id,1,&c);
        let retained=clear_positive(&mut s,&sc,&p);
        let exact=historical(&c,RecoveredAction::Cancel,3,Some(&first.child_id));
        let wrong=historical(&c,RecoveredAction::Cancel,3,Some(&second.child_id));
        let x=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&exact));
        check_positive(&x,RecoveredAction::Cancel,&c,&first.child_id,3,Stamp::Current(3));
        no_positive(s.child_roster_recheck_receipt(&sc,&p,&wrong));
        // Same historical digest and ordinal with a different child and
        // its different original sequence; even the forged selector fails.
        s.db.execute("UPDATE main.child_roster_v1 SET phase='planned',revision=1 WHERE child_id=?1",[&first.child_id]).unwrap();
        s.db.execute("UPDATE main.child_roster_v1 SET phase='cancelled',revision=3 WHERE child_id=?1",[&second.child_id]).unwrap();
        s.db.execute("UPDATE main.child_roster_receipts_v1 SET child_id=?1 WHERE request=?2",params![second.child_id,c]).unwrap();
        let corrupt=reproof_image(&s);
        no_positive(s.child_roster_recheck_receipt(&sc,&p,&exact));
        no_positive(s.child_roster_recheck_receipt(&sc,&p,&wrong));
        no_positive(s.child_roster_recheck_accepted(&sc,&p,&retained));
        assert_eq!(reproof_image(&s),corrupt);
    }

    #[test]
    fn historical_reproof_rejects_inconsistent_global_cardinality_and_retained_stamp_regression() {
        let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let a=key(1);let b=key(2);let c=key(3);let sp=spec();
        let first=production_create(&mut s,&sc,&p,&o,Stamp::Absent,&a,&sp);clear_positive(&mut s,&sc,&p);
        production_cancel(&mut s,&sc,&p,Stamp::Current(1),&first.child_id,1,&b);clear_positive(&mut s,&sc,&p);
        let second=production_create(&mut s,&sc,&p,&o,Stamp::Current(2),&c,&sp);clear_positive(&mut s,&sc,&p);
        let want=historical(&a,RecoveredAction::Create,1,None);
        let retained=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
        assert_eq!(retained.current_stamp(),Stamp::Current(3));
        // The selected old cancelled row/receipts remain structurally
        // intact, but a separate live row disappears. Reject global drift.
        s.db.execute("DELETE FROM main.child_roster_v1 WHERE child_id=?1",[&second.child_id]).unwrap();
        let corrupt=reproof_image(&s);
        no_positive(s.child_roster_recheck_receipt(&sc,&p,&want));
        no_positive(s.child_roster_recheck_accepted(&sc,&p,&retained));
        assert_eq!(reproof_image(&s),corrupt);
        // A coherent lower snapshot cannot satisfy the retained stamp.
        s.db.execute("DELETE FROM main.child_roster_receipts_v1 WHERE seq=3",[]).unwrap();
        let lower=reproof_image(&s);
        assert!(matches!(s.child_roster_recheck_accepted(&sc,&p,&retained).unwrap(),PendingRecovery::Unknown));
        assert_eq!(reproof_image(&s),lower);
    }

    #[test]
    fn historical_reproof_accepts_actual_final_create_and_cancel_at_reserved_boundary() {
        let (_dir,mut s)=fresh();let sc=scope();let p=key(9);let o=key(8);let sp=spec();
        // Test-only background: efficiently materialize 9,999 canonical
        // already cancelled children and their two exact historical rows.
        // This does NOT claim 19,998 production operations have run.
        let tx=s.db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        install(&tx).unwrap();
        for i in 1..MAX_CHILDREN {
            let create=i*2-1;let cancel=i*2;let child=key(100_000+i);
            let a=key(create);let b=key(cancel);
            tx.execute("INSERT INTO main.child_roster_v1(seq,child_id,scope,parent_thread,origin_turn,generation,revision,
                phase,title,profile_id,profile_version,profile_digest,objective)
                VALUES(?1,?2,?3,?4,?5,1,?6,'cancelled',?7,?8,?9,?10,?11)",
                params![create,child,sc.digest,p,o,cancel,sp.title,sp.profile_id,sp.profile_version,sp.profile_digest,sp.objective.as_bytes()]).unwrap();
            let cw=hash(&serde_json::to_vec(&("child-roster-create-v1",&sc.digest,&p,&o,create-1,&a,&sp)).unwrap());
            let xw=hash(&serde_json::to_vec(&("child-roster-cancel-v1",&sc.digest,&p,cancel-1,&child,create,&b)).unwrap());
            record(&tx,&sc,&p,&a,Action::Create,&child,create,cw).unwrap();
            record(&tx,&sc,&p,&b,Action::Cancel,&child,cancel,xw).unwrap();
        }
        tx.commit().unwrap();
        // The two targeted operations are actual production APIs.
        let a=key(MAX_RECEIPTS-1);let b=key(MAX_RECEIPTS);
        let made=production_create(&mut s,&sc,&p,&o,Stamp::Current(MAX_RECEIPTS-2),&a,&sp);
        assert_eq!(made.revision,MAX_RECEIPTS-1);clear_positive(&mut s,&sc,&p);
        let stopped=production_cancel(&mut s,&sc,&p,Stamp::Current(MAX_RECEIPTS-1),&made.child_id,MAX_RECEIPTS-1,&b);
        assert_eq!(stopped.revision,MAX_RECEIPTS);clear_positive(&mut s,&sc,&p);
        let before=reproof_image(&s);
        let create=historical(&a,RecoveredAction::Create,MAX_RECEIPTS-1,None);
        let cancel=historical(&b,RecoveredAction::Cancel,MAX_RECEIPTS,Some(&made.child_id));
        let x=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&create));
        let y=reproof_positive(s.child_roster_recheck_receipt(&sc,&p,&cancel));
        check_positive(&x,RecoveredAction::Create,&a,&made.child_id,MAX_RECEIPTS-1,Stamp::Current(MAX_RECEIPTS));
        check_positive(&y,RecoveredAction::Cancel,&b,&made.child_id,MAX_RECEIPTS,Stamp::Current(MAX_RECEIPTS));
        assert_eq!(s.child_roster_acknowledge(&sc,&p,&y).unwrap(),PendingAck::AlreadyAbsent);
        assert_eq!(roster_counts(&s),(MAX_CHILDREN as i64,MAX_RECEIPTS as i64));
        assert_eq!(reproof_image(&s),before);
    }
}
