//! Detached transaction experiment. Never registered outside cfg(test).
//! The chat row + receipt are synthetic record shapes, NOT native History or launch receipts.
//! No launch, host callback, physical-root authorization, route or migration.
use super::{schema_guard as guard, Error, Replay, Result, Snapshot, Store};
use rusqlite::{params, Connection, TransactionBehavior::Immediate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const CHAT: &str = "CREATE TABLE chat (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                state BLOB NOT NULL
            ) STRICT";
const BOX: &str = "CREATE TABLE direct_outbox_v1 (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    revision INTEGER NOT NULL CHECK(revision>0),
    state BLOB NOT NULL CHECK(length(state) BETWEEN 1 AND 8192)
) STRICT";
const PROJECT: &str = "fixture-project";
const OWNER: &str = "fixture-owner";
const MAX_LIVE: usize = 4;
const MAX_DONE: usize = 8; // Fixture bound only. Never evict a receipt to admit a fresh request.
type Hash = [u8; 32];
fn hash(bytes: &[u8]) -> Hash { Sha256::digest(bytes).into() }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Row { id: String, thread: String, text: String }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ChatReceipt { request: String, digest: Hash, row: String, at: i64 }
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Chat { rows: Vec<Row>, receipts: Vec<ChatReceipt> }
fn original() -> Chat {
    Chat { rows: vec![Row { id:"recorded-1".into(),thread:"thread-0".into(),text:"seed".into() }],
        receipts: vec![] }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    key: String, thread: String, predecessor: String, session: String,
    route: String, model: String, effort: String, text: String,
    chat_at_review: Hash,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Done { key: String, digest: Hash, at: i64 }

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger { pending: Vec<Intent>, consumed: Vec<Done> }

impl Ledger {
    fn valid(&self, revision: i64) -> Result<()> {
        if self.pending.len() > MAX_LIVE || self.consumed.len() > MAX_DONE || revision < 1 {
            return Err(Error::Invalid);
        }
        let mut keys = std::collections::BTreeSet::new();
        let mut threads = std::collections::BTreeSet::new();
        for p in &self.pending {
            if !keys.insert(&p.key) || !threads.insert(&p.thread)
                || [&p.key, &p.thread, &p.predecessor, &p.session, &p.route, &p.model,
                    &p.effort, &p.text].iter().any(|s| s.trim().is_empty() || s.len() > 128)
            { return Err(Error::Invalid); }
        }
        for d in &self.consumed {
            if d.key.trim().is_empty() || d.key.len() > 128 || !keys.insert(&d.key)
                || !(1..=revision).contains(&d.at) { return Err(Error::Invalid); }
        }
        Ok(())
    }
}

fn schema(db: &Connection, allow_absent: bool) -> Result<bool> {
    guard::reject_main_triggers(db)?;
    if guard::workspace_identity(db)? != (PROJECT.into(), OWNER.into())
        || guard::schema_matches(db, "chat", CHAT)? != Some(true)
    { return Err(Error::Invalid); }
    let present = match guard::schema_matches(db, "direct_outbox_v1", BOX)? {
        Some(true) => true, None if allow_absent => false, _ => return Err(Error::Invalid),
    };
    let n = guard::inspect_main_foreign_keys(db, |edge| {
        if ["direct_outbox_v1", "chat"].iter().any(|s| edge.target.eq_ignore_ascii_case(s)) {
            Err(Error::Invalid)
        } else { Ok(()) }
    })?;
    guard::projected_capacity(n, usize::from(!present))?;
    Ok(present)
}

fn install_fixture(s: &mut Store, seed: &Ledger) -> Result<()> {
    let tx = s.db.transaction_with_behavior(Immediate)?;
    if schema(&tx, true)? { return Err(Error::Conflict); } // never reset an existing singleton
    seed.valid(1)?;
    guard::install_table(&tx, "direct_outbox_v1", BOX)?;
    tx.execute("INSERT INTO main.direct_outbox_v1 VALUES(1,1,?1)", [serde_json::to_vec(seed)?])?;
    tx.commit()?;
    Ok(())
}

fn stored(db: &Connection) -> Result<(i64, Ledger)> {
    let mut q = db.prepare("SELECT singleton,revision,state FROM main.direct_outbox_v1 LIMIT 2")?;
    let mut rows = q.query([])?;
    let row = rows.next()?.ok_or(Error::Invalid)?;
    let rev = row.get::<_, i64>(1)?;
    if row.get::<_, i64>(0)? != 1 { return Err(Error::Invalid); }
    let rusqlite::types::ValueRef::Blob(bytes) = row.get_ref(2)? else { return Err(Error::Invalid); };
    if !(1..=8192).contains(&bytes.len()) { return Err(Error::Invalid); }
    let ledger: Ledger = serde_json::from_slice(bytes)?;
    ledger.valid(rev)?;
    if rows.next()?.is_some() { return Err(Error::Invalid); }
    Ok((rev, ledger))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Order { ChatFirst, BoxFirst }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cut { None, AfterFirst, AfterBoth }
#[derive(PartialEq, Debug)]
enum Applied { New(i64), Duplicate(i64) }

fn consume(s: &mut Store, p: &Intent, expected: i64, order: Order, cut: Cut) -> Result<Applied> {
    let tx = s.db.transaction_with_behavior(Immediate)?;
    schema(&tx, false)?;
    let (rev, mut ledger) = stored(&tx)?;
    // Fixed synthetic scope only. This is a request equality digest, not a bearer grant.
    let digest = hash(&serde_json::to_vec(&("dispatch-model-v1", PROJECT, OWNER, expected, p))?);
    if let Some(saved) = ledger.consumed.iter().find(|d| d.key == p.key) {
        return if saved.digest == digest { Ok(Applied::Duplicate(saved.at)) } else { Err(Error::Conflict) };
    }
    if expected != rev || ledger.consumed.len() == MAX_DONE { return Err(Error::Conflict); }
    let index = ledger.pending.iter().position(|i| i == p).ok_or(Error::Conflict)?;
    let next = rev.checked_add(1).ok_or(Error::Invalid)?;
    // Tiny isolated fixture: conservatively bind the whole previous chat snapshot. A real
    // native terminal predecessor must be validated under the native lock, not inferred here.
    let old: Vec<u8> = tx.query_row(
        "SELECT state FROM main.chat WHERE singleton=1 AND length(state) BETWEEN 1 AND 8192",
        [], |r| r.get(0))?;
    if hash(&old) != p.chat_at_review { return Err(Error::Conflict); }
    let mut chat: Chat = serde_json::from_slice(&old)?;
    let row = format!("out:{}",p.key);
    if chat.rows.iter().any(|r| r.id == row) || chat.receipts.iter().any(|r| r.request == p.key) {
        return Err(Error::Conflict);
    }
    chat.rows.push(Row { id:row.clone(),thread:p.thread.clone(),text:p.text.clone() });
    chat.receipts.push(ChatReceipt { request:p.key.clone(),digest,row,at:next });
    let chat = serde_json::to_vec(&chat)?;
    ledger.pending.remove(index);
    ledger.consumed.push(Done { key: p.key.clone(), digest, at: next });
    ledger.valid(next)?;
    let out = serde_json::to_vec(&ledger)?;
    if out.len() > 8192 || chat.len() > 8192 { return Err(Error::Invalid); }
    for step in 0..2 {
        let n = if (step == 0) == (order == Order::ChatFirst) {
            tx.execute("INSERT INTO main.chat(singleton,state) VALUES(1,?1)
                ON CONFLICT(singleton) DO UPDATE SET state=excluded.state", [&chat])?
        } else {
            tx.execute("UPDATE main.direct_outbox_v1 SET state=?1,revision=?2
                WHERE singleton=1 AND revision=?3", params![&out, next, rev])?
        };
        if n != 1 { return Err(Error::Conflict); }
        if (step == 0 && cut == Cut::AfterFirst) || (step == 1 && cut == Cut::AfterBoth) {
            return Err(Error::Rejected("modeled before commit")); // rollback via transaction Drop
        }
    }
    tx.commit()?;
    Ok(Applied::New(next))
}

fn intent(i: usize) -> Intent {
    Intent { key: format!("k-{i}"), thread: format!("thread-{i}"), predecessor: "recorded-1".into(),
        session: "session-1".into(), route: "local-fixture".into(), model: "fixture".into(),
        effort: "low".into(), text: format!("unsent {i}"), chat_at_review: hash(&serde_json::to_vec(&original()).unwrap()) }
}

fn open(path: &std::path::Path) -> Store { Store::open(path, PROJECT, OWNER).unwrap() }

fn fresh() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open(dir.path());
    s.chat_write(&original()).unwrap();
    assert_eq!(s.mutate("fixture", "one", &1, |snap: &mut Snapshot<Vec<String>>, _| {
        snap.state.push("unchanged".into()); Ok(())
    }).unwrap(), Replay::New(1));
    (dir, s)
}

fn pending(n: usize) -> Ledger {
    Ledger { pending: (0..n).map(intent).collect(), consumed: vec![] }
}

#[derive(Debug, PartialEq)]
struct Image {
    chat: Vec<u8>, out: (i64,Vec<u8>), workspace: (i64,Vec<u8>),
    receipts: Vec<(String,String,Vec<u8>,i64)>,
}
fn image(db: &Connection) -> Image {
    let mut q = db.prepare("SELECT actor,request,digest,revision FROM main.receipts ORDER BY rowid").unwrap();
    Image {
        chat: db.query_row("SELECT state FROM main.chat WHERE singleton=1", [], |r| r.get(0)).unwrap(),
        out: db.query_row("SELECT revision,state FROM main.direct_outbox_v1 WHERE singleton=1", [],
            |r| Ok((r.get(0)?,r.get(1)?))).unwrap(),
        workspace: db.query_row("SELECT revision,state FROM main.workspace WHERE singleton=1", [],
            |r| Ok((r.get(0)?,r.get(1)?))).unwrap(),
        receipts: q.query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
            .collect::<rusqlite::Result<_>>().unwrap(),
    }
}

#[test]
fn rollback_all_cuts_in_both_write_orders_and_reopen() {
    for order in [Order::ChatFirst, Order::BoxFirst] {
        for cut in [Cut::AfterFirst, Cut::AfterBoth] {
            let (dir, mut s) = fresh();
            install_fixture(&mut s, &pending(1)).unwrap();
            let before = image(&s.db);
            assert!(matches!(consume(&mut s, &intent(0), 1, order, cut),
                Err(Error::Rejected("modeled before commit"))));
            assert_eq!(image(&s.db), before);
            drop(s);
            let reopened = open(dir.path());
            assert_eq!(image(&reopened.db), before, "{order:?}/{cut:?}");
        }
    }
}

#[test]
fn committed_pair_reopens_and_consumed_replay_is_not_a_second_write() {
    for order in [Order::ChatFirst, Order::BoxFirst] {
        let (dir, mut s) = fresh();
        install_fixture(&mut s, &pending(2)).unwrap();
        let before = image(&s.db);
        assert_eq!(consume(&mut s,&intent(0),1,order,Cut::None).unwrap(), Applied::New(2));
        let after = image(&s.db);
        let mut expected = original();
        expected.rows.push(Row {id:"out:k-0".into(),thread:"thread-0".into(),text:"unsent 0".into()});
        let expected_digest=hash(&serde_json::to_vec(&("dispatch-model-v1",PROJECT,OWNER,1,&intent(0))).unwrap());
        expected.receipts.push(ChatReceipt {request:"k-0".into(),digest:expected_digest,row:"out:k-0".into(),at:2});
        assert_eq!(after.chat, serde_json::to_vec(&expected).unwrap());
        assert_eq!(after.workspace,before.workspace);
        assert_eq!(after.receipts,before.receipts);
        let (rev, ledger) = stored(&s.db).unwrap();
        assert_eq!(rev, 2);
        assert_eq!(ledger.pending, vec![intent(1)]);
        assert_eq!(ledger.consumed.len(), 1);
        assert_eq!(ledger.consumed[0].key, "k-0");
        assert_eq!((ledger.consumed[0].digest,ledger.consumed[0].at),(expected_digest,2));
        drop(s);
        let mut s = open(dir.path());
        assert_eq!(image(&s.db), after);
        assert_eq!(consume(&mut s,&intent(0),1,order,Cut::None).unwrap(), Applied::Duplicate(2));
        let mut changed = intent(0); changed.effort = "different".into();
        assert!(matches!(consume(&mut s,&changed,1,order,Cut::None), Err(Error::Conflict)));
        assert!(matches!(consume(&mut s,&intent(0),2,order,Cut::None), Err(Error::Conflict)));
        assert_eq!(image(&s.db), after);
    }
}

#[test]
fn prefeature_store_read_write_preserves_distinct_ledger_but_invalidates_anchor() {
    let (dir, mut s) = fresh();
    install_fixture(&mut s, &pending(1)).unwrap();
    let before = image(&s.db);
    drop(s);
    let mut old = open(dir.path()); // Actual unchanged Store methods, not a separate release binary.
    assert_eq!(old.chat_read::<Chat>().unwrap(), original());
    assert_eq!(old.read::<Vec<String>>().unwrap().state, ["unchanged"]);
    let mut legacy=original();
    legacy.rows.push(Row{id:"old-write".into(),thread:"thread-0".into(),text:"separate old write".into()});
    old.chat_write(&legacy).unwrap();
    drop(old);
    let mut s = open(dir.path());
    let changed = image(&s.db);
    assert_eq!(changed.chat, serde_json::to_vec(&legacy).unwrap());
    assert_eq!(changed.out, before.out);
    assert_eq!(changed.workspace, before.workspace);
    assert_eq!(changed.receipts, before.receipts);
    assert!(matches!(consume(&mut s,&intent(0),1,Order::ChatFirst,Cut::None), Err(Error::Conflict)));
    assert_eq!(image(&s.db),changed);
}

#[test]
fn enforces_four_per_project_one_per_thread_and_refuses_overflow() {
    let (_dir, mut s) = fresh();
    assert!(matches!(install_fixture(&mut s,&pending(5)),Err(Error::Invalid)));
    let mut dup = pending(2);
    dup.pending[1].thread = dup.pending[0].thread.clone();
    assert!(matches!(install_fixture(&mut s,&dup),Err(Error::Invalid)));
    assert_eq!(guard::schema_matches(&s.db,"direct_outbox_v1",BOX).unwrap(),None);
    let mut full = pending(4);
    full.consumed = (0..MAX_DONE).map(|i| Done {key:format!("old-{i}"),digest:[0;32],at:1}).collect();
    install_fixture(&mut s,&full).unwrap();
    let before=image(&s.db);
    assert!(matches!(consume(&mut s,&intent(0),1,Order::ChatFirst,Cut::None),Err(Error::Conflict)));
    assert_eq!(image(&s.db),before);
}

#[test]
fn rejects_lookalikes_empty_singleton_inbound_edges_and_main_triggers() {
    for setup in [
        "CREATE TABLE direct_outbox_v1(singleton INTEGER PRIMARY KEY,state BLOB) STRICT",
        "ALTER TABLE main.chat ADD COLUMN spare TEXT",
        "CREATE TABLE extra(x INTEGER REFERENCES CHAT(singleton))",
        "CREATE TABLE extra(x INTEGER REFERENCES DIRECT_OUTBOX_V1(singleton))",
        "CREATE TRIGGER extra AFTER INSERT ON main.chat BEGIN SELECT 1; END",
    ] {
        let (_dir, mut s) = fresh();
        s.db.execute_batch(setup).unwrap();
        assert!(matches!(install_fixture(&mut s,&pending(1)),Err(Error::Invalid)), "{setup}");
        assert_eq!(s.chat_read::<Chat>().unwrap(), original());
    }
    let (_dir,mut s)=fresh();
    s.db.execute_batch(BOX).unwrap(); // Present but empty cannot mean a fresh ledger.
    assert!(matches!(consume(&mut s,&intent(0),1,Order::ChatFirst,Cut::None),Err(Error::Invalid)));
    assert!(matches!(install_fixture(&mut s,&pending(1)),Err(Error::Conflict)));
}

#[test]
fn capacity_reserves_the_optional_table_for_an_unchanged_store_reopen() {
    for spare in [0usize,1] {
        let (dir,mut s)=fresh();
        let n:usize=s.db.query_row("SELECT COUNT(*) FROM main.sqlite_schema WHERE type='table'",
            [], |r| r.get(0)).unwrap();
        assert!(n < 63);
        for i in n..(64-spare) { // bounded fixture-only names, never caller SQL
            s.db.execute_batch(&format!("CREATE TABLE filler_{i}(x INTEGER) STRICT")).unwrap();
        }
        if spare == 0 {
            assert!(matches!(install_fixture(&mut s,&pending(1)),Err(Error::Invalid)));
            assert_eq!(guard::schema_matches(&s.db,"direct_outbox_v1",BOX).unwrap(),None);
        } else {
            install_fixture(&mut s,&pending(1)).unwrap();
            let before=image(&s.db);
            drop(s);
            assert_eq!(image(&open(dir.path()).db),before);
        }
    }
}
