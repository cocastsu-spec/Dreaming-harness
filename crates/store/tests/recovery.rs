use dreaming_store::{Error, Replay, Store};
use serde_json::{json, Value};
use tempfile::tempdir;

const STREAM: &str = "work/ 目录:%f";
fn begin(db: &mut Store) {
    let result = db
        .mutate::<Value>("owner", "r-1", &"create", |s, tx| {
            assert_eq!(s.revision, 0);
            s.state = json!({"mission":STREAM,"generation":1,"rounds":4});
            tx.begin(STREAM)?;
            tx.enqueue(STREAM, 1, "e", "lead.plan", &s.state)
        })
        .unwrap();
    assert_eq!(result, Replay::New(1));
}
#[test]
fn retry_replays_receipt_but_never_reapplies_transition() {
    let p = tempdir().unwrap();
    let mut db = Store::open(p.path(), "p", "owner").unwrap();
    begin(&mut db);
    drop(db);
    let mut db = Store::open(p.path(), "p", "owner").unwrap();
    assert_eq!(db.read::<Value>().unwrap().state["rounds"], 4);
    assert_eq!(
        db.mutate::<Value>("owner", "r-1", &"create", |_, _| panic!())
            .unwrap(),
        Replay::Duplicate(1)
    );
    assert!(matches!(
        db.mutate::<Value>("owner", "r-1", &"change", |_, _| panic!()),
        Err(Error::Conflict)
    ));
    assert_eq!(
        db.mutate::<Value>("other", "r-1", &"separate", |_, _| Ok(()))
            .unwrap(),
        Replay::New(2)
    );
}
#[test]
fn failed_operation_rolls_back_state_enqueues_streams_and_request_ids() {
    let p = tempdir().unwrap();
    let mut db = Store::open(p.path(), "p", "o").unwrap();
    assert!(db
        .mutate::<Value>("owner", "r-1", &"create", |s, tx| {
            s.state = json!("dirty");
            tx.begin(STREAM)?;
            tx.enqueue(STREAM, 1, "e", "lead.plan", &s.state)?;
            Err(Error::Conflict)
        })
        .is_err());
    assert!(db.read::<Value>().unwrap().state.is_null());
    assert!(db.dispatch("e", |_| panic!()).is_err());
    begin(&mut db);
}

#[test]
fn stop_cancels_queued_and_blocks_old_generation_even_after_restart() {
    let p = tempdir().unwrap();
    let mut db = Store::open(p.path(), "p", "o").unwrap();
    begin(&mut db);
    db.mutate::<Value>("owner", "stop", &"stop", |s, tx| {
        assert!(tx.fence(STREAM, 1)?);
        s.state["generation"] = json!(2);
        Ok(())
    })
    .unwrap();
    drop(db);
    let mut db = Store::open(p.path(), "p", "o").unwrap();
    assert!(db.dispatch("e", |_| panic!()).is_err());
    assert!(db
        .mutate::<Value>("owner", "late", &"late", |_, tx| tx
            .enqueue(STREAM, 1, "e2", "launch", &"late"))
        .is_err());
    assert_eq!(db.read::<Value>().unwrap().state["generation"], 2);
}
#[test]
fn ambiguous_handoff_is_not_retried_and_late_result_cannot_advance_work() {
    let p = tempdir().unwrap();
    let mut db = Store::open(p.path(), "p", "o").unwrap();
    begin(&mut db);
    db.dispatch("e", |claim| assert_eq!(claim.payload["mission"], STREAM))
        .unwrap();
    assert!(db.dispatch("e", |_| panic!()).is_err());
    drop(db);
    let mut db = Store::open(p.path(), "p", "o").unwrap();
    assert_eq!(db.outstanding(STREAM).unwrap(), ["e"]);
    assert!(db.dispatch("e", |_| panic!()).is_err());
    db.mutate::<Value>("owner", "stop", &"stop", |s, tx| {
        assert!(!tx.fence(STREAM, 1)?);
        s.state["generation"] = json!(2);
        Ok(())
    })
    .unwrap();
    assert!(db
        .mutate::<Value>("trusted", "false", &"done", |_, tx| tx
            .settle("else", "e", 1, "receipt")
            .map(drop))
        .is_err());
    db.mutate::<Value>("trusted", "complete", &"done", |_, tx| {
        assert!(!tx.settle(STREAM, "e", 1, "receipt")?);
        assert!(tx.quiet(STREAM)?);
        Ok(())
    })
    .unwrap();
    assert!(db.outstanding(STREAM).unwrap().is_empty());
}
#[test]
fn refuses_shared_foreign_or_future_schema() {
    let p = tempdir().unwrap();
    let db = Store::open(p.path(), "p", "o").unwrap();
    assert!(Store::open(p.path(), "p", "o").is_err());
    drop(db);
    assert!(Store::open(p.path(), "p", "other").is_err());
    assert!(Store::open(p.path(), "other", "o").is_err());
    rusqlite::Connection::open(p.path().join("dreaming.sqlite3"))
        .unwrap()
        .execute_batch("PRAGMA user_version=77")
        .unwrap();
    assert!(Store::open(p.path(), "p", "o").is_err());
    let foreign = tempdir().unwrap();
    let file = foreign.path().join("database.db");
    std::fs::write(&file, b"private").unwrap();
    assert!(Store::open(foreign.path(), "p", "o").is_err());
    assert_eq!(std::fs::read(file).unwrap(), b"private");
    assert_eq!(std::fs::read_dir(foreign.path()).unwrap().count(), 1);
}
#[test]
#[cfg(unix)]
fn rejects_links_to_outside_data() {
    let tree = tempdir().unwrap();
    let data = tempdir().unwrap();
    let file = tree.path().join("var");
    std::fs::write(&file, b"private").unwrap();
    std::os::unix::fs::symlink(&file, data.path().join(".dreaming.lock")).unwrap();
    assert!(Store::open(data.path(), "p", "o").is_err());
    assert_eq!(std::fs::read(file).unwrap(), b"private");
}

#[test]
fn local_planning_markers_never_reach_handoff_or_obscure_a_real_claim() {
    let p = tempdir().unwrap();
    let open = || Store::open(p.path(), "p", "owner").unwrap();
    let mut db = open();
    db.mutate::<Value>("owner", "create", &"both", |_, tx| {
        tx.begin(STREAM)?;
        let payload = json!({"mission_id":STREAM,"generation":1,"kind":"lead.plan"});
        // The marker uses the original on-disk spelling, not a new constant.
        tx.enqueue(STREAM, 1, "marker", "planning.pending", &payload)?;
        tx.enqueue(STREAM, 1, "real", "lead.plan", &payload)
    })
    .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            db.dispatch("marker", |_| panic!("inert marker reached handoff")),
            Err(Error::Conflict)
        ));
        assert!(db.outstanding(STREAM).unwrap().is_empty());
        drop(db);
        db = open();
    }
    db.dispatch("real", |claim| {
        assert_eq!(claim.kind, "lead.plan");
        assert_eq!(claim.stream, STREAM);
        assert_eq!(claim.generation, 1);
    })
    .unwrap();
    drop(db);
    let mut db = open();
    assert_eq!(db.outstanding(STREAM).unwrap(), ["real"]);
    db.mutate::<Value>("owner", "stop", &"stop", |_, tx| {
        assert!(!tx.fence(STREAM, 1)?);
        Ok(())
    })
    .unwrap();
    for id in ["marker", "real"] {
        assert!(db.dispatch(id, |_| panic!("fenced")).is_err());
    }
    assert_eq!(db.outstanding(STREAM).unwrap(), ["real"]);
}

#[test]
fn chat_upgrades_v1_in_place_and_preserves_workspace_and_distinct_native_ids() {
    let p = tempdir().unwrap();
    let open = || Store::open(p.path(), "p", "owner").unwrap();
    let mut db = open();
    begin(&mut db);
    drop(db);
    let file = p.path().join("dreaming.sqlite3");
    let connection = || rusqlite::Connection::open(&file).unwrap();
    connection().execute_batch("DROP TABLE chat").unwrap();
    assert!(Store::open(p.path(), "foreign", "owner").is_err());
    assert!(connection().prepare("SELECT * FROM chat").is_err());
    let mut db = open();
    assert!(db.chat_read::<Value>().unwrap().is_null());
    db.chat_write(&json!({"thread":"run%3A1","state":"sending"}))
        .unwrap();
    let state = json!({"threads":["run%3A1","run:1"],"state":"interrupted"});
    db.chat_write(&state).unwrap();
    drop(db);
    let db = open();
    assert_eq!(db.chat_read::<Value>().unwrap(), state);
    assert_eq!(db.read::<Value>().unwrap().revision, 1);
    assert_eq!(db.read::<Value>().unwrap().state["mission"], STREAM);
    drop(db);
    connection()
        .execute_batch("UPDATE chat SET state=x'00'")
        .unwrap();
    assert!(open().chat_read::<Value>().is_err());
}

#[test]
fn private_skill_files_survive_restart_and_unrelated_files_are_refused() {
    let p = tempdir().unwrap();
    let open = || Store::open(p.path(), "p", "owner");
    drop(open().unwrap());
    let skills = p.path().join("skills");
    std::fs::create_dir(&skills).unwrap();
    let file = skills.join(format!("{}.md", "a".repeat(64)));
    std::fs::write(&file, "plain text").unwrap();
    drop(open().unwrap());
    std::fs::write(skills.join("unrelated.txt"), "untouched").unwrap();
    assert!(matches!(open(), Err(Error::Invalid)));
    assert_eq!(std::fs::read(&file).unwrap(), b"plain text");
}
