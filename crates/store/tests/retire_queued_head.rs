//! Exact queue retirement through the public Store mutation + scheduler APIs.
//! Read-only SQLite observations verify that neither neighboring effects nor
//! stream generations change. All fixtures use disposable owner-scoped DBs.
use dreaming_store::{Error, Replay, Store, PLANNING_PENDING};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

const NATIVE_STEP: &str = "native.slp.step.v1";
const OTHER_KIND: &str = "independent.fixture";
const STREAM: &str = "mission/β%3A";
const SIBLING: &str = "mission/sibling";
const HEAD: &str = "head";
const OWNER: &str = "owner";

#[derive(Debug, Eq, PartialEq)]
struct Effect {
    id: String,
    stream: String,
    generation: u64,
    kind: String,
    payload: Vec<u8>,
    state: String,
    receipt: Option<String>,
}

fn database(path: &Path) -> Connection {
    Connection::open_with_flags(
        path.join("dreaming.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

fn effects(path: &Path) -> Vec<Effect> {
    let db = database(path);
    let mut stmt = db
        .prepare(
            "SELECT id,stream,generation,kind,payload,state,receipt FROM effects ORDER BY rowid",
        )
        .unwrap();
    stmt.query_map([], |row| {
        Ok(Effect {
            id: row.get(0)?,
            stream: row.get(1)?,
            generation: row.get(2)?,
            kind: row.get(3)?,
            payload: row.get(4)?,
            state: row.get(5)?,
            receipt: row.get(6)?,
        })
    })
    .unwrap()
    .collect::<Result<Vec<_>, _>>()
    .unwrap()
}

fn streams(path: &Path) -> Vec<(String, u64)> {
    let db = database(path);
    let mut stmt = db
        .prepare("SELECT id,generation FROM streams ORDER BY id")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn store(path: &Path) -> Store {
    Store::open(path, "fixture-project", OWNER).unwrap()
}

fn seed(db: &mut Store) {
    assert_eq!(
        db.mutate::<Vec<String>>(OWNER, "seed", &"seed", |_, tx| {
            tx.begin(STREAM)?;
            tx.begin(SIBLING)?;
            tx.enqueue(STREAM, 1, "marker", PLANNING_PENDING, &3_u64)?;
            tx.enqueue(STREAM, 1, HEAD, NATIVE_STEP, &9_u64)?;
            tx.enqueue(SIBLING, 1, "other-kind", OTHER_KIND, &10_u64)?;
            tx.enqueue(SIBLING, 1, "next", NATIVE_STEP, &11_u64)?;
            tx.enqueue(STREAM, 1, "tail", NATIVE_STEP, &12_u64)
        })
        .unwrap(),
        Replay::New(1)
    );
}

fn retire(
    db: &mut Store,
    request: &str,
    stream: &str,
    generation: u64,
    id: &str,
    kind: &str,
    payload: &u64,
) -> Result<Replay, Error> {
    db.mutate::<Vec<String>>(
        OWNER,
        request,
        &(stream, generation, id, kind, payload),
        |snapshot, tx| {
            tx.retire_queued_head(stream, generation, id, kind, payload)?;
            snapshot.state.push(id.to_owned());
            Ok(())
        },
    )
}

fn check_head(db: &Store, id: &str, stream: &str) {
    assert_eq!(
        db.next_queued(NATIVE_STEP).unwrap(),
        Some((id.to_owned(), stream.to_owned()))
    );
}

#[test]
fn only_exact_current_fifo_head_retires_no_other_row_or_stream_changes() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store(temp.path());
    seed(&mut db);
    let mut expected = effects(temp.path());
    let generations = streams(temp.path());

    assert_eq!(
        retire(&mut db, "expire", STREAM, 1, HEAD, NATIVE_STEP, &9_u64).unwrap(),
        Replay::New(2)
    );
    check_head(&db, "next", SIBLING);
    assert_eq!(
        db.next_queued(OTHER_KIND).unwrap(),
        Some(("other-kind".into(), SIBLING.into()))
    );
    expected
        .iter_mut()
        .find(|row| row.id == HEAD)
        .unwrap()
        .state = "cancelled".into();
    assert_eq!(effects(temp.path()), expected);
    assert_eq!(streams(temp.path()), generations);
    assert!(db.outstanding(STREAM).unwrap().is_empty());
    assert!(db.outstanding(SIBLING).unwrap().is_empty());
    let view = db.read::<Vec<String>>().unwrap();
    assert_eq!(
        (view.revision, view.state.as_slice()),
        (2, &[HEAD.to_owned()][..])
    );
    assert!(matches!(
        db.dispatch(HEAD, |_| panic!("retired row reached handoff")),
        Err(Error::Conflict)
    ));
    db.dispatch("next", |claim| {
        assert_eq!(
            (claim.id.as_str(), claim.stream.as_str()),
            ("next", SIBLING)
        );
        assert_eq!(claim.generation, 1);
        assert_eq!(claim.kind, NATIVE_STEP);
        assert_eq!(claim.payload, 11_u64);
    })
    .unwrap();
    check_head(&db, "tail", STREAM);
}

#[test]
fn wrong_identity_revision_and_nonhead_leave_the_queue_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store(temp.path());
    seed(&mut db);
    let exact_rows = effects(temp.path());
    let exact_streams = streams(temp.path());

    for (stream, generation, id, kind, revision) in [
        (STREAM, 1, "unknown-id", NATIVE_STEP, 9),
        (SIBLING, 1, HEAD, NATIVE_STEP, 9),
        (STREAM, 1, HEAD, OTHER_KIND, 9),
        (STREAM, 2, HEAD, NATIVE_STEP, 9),
        (STREAM, 1, HEAD, NATIVE_STEP, 8),
        (SIBLING, 1, "next", NATIVE_STEP, 11),
        (STREAM, 1, "tail", NATIVE_STEP, 12),
    ] {
        assert!(matches!(
            retire(&mut db, "try", stream, generation, id, kind, &revision),
            Err(Error::Conflict)
        ));
        check_head(&db, HEAD, STREAM);
        assert!(db.fresh_request(OWNER, "try", 1).unwrap());
    }

    assert!(matches!(
        retire(
            &mut db,
            "try",
            STREAM,
            1,
            "marker",
            PLANNING_PENDING,
            &3_u64
        ),
        Err(Error::Invalid | Error::Conflict)
    ));
    for (stream, id) in [("", HEAD), (STREAM, "\0")] {
        assert!(matches!(
            retire(&mut db, "try", stream, 1, id, NATIVE_STEP, &9_u64),
            Err(Error::Invalid)
        ));
    }
    assert!(db.next_queued(PLANNING_PENDING).unwrap().is_none());
    assert_eq!(effects(temp.path()), exact_rows);
    assert_eq!(streams(temp.path()), exact_streams);
    let view = db.read::<Vec<String>>().unwrap();
    assert_eq!(view.revision, 1);
    assert!(view.state.is_empty());
}

#[test]
fn numerically_equal_noncanonical_payload_does_not_match_exact_revision_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store(temp.path());
    db.mutate::<Vec<String>>(OWNER, "seed", &"payload", |_, tx| {
        tx.begin(STREAM)?;
        tx.enqueue(STREAM, 1, HEAD, NATIVE_STEP, &5.0_f64)?;
        tx.enqueue(STREAM, 1, "exact", NATIVE_STEP, &5_u64)
    })
    .unwrap();
    let exact_rows = effects(temp.path());
    assert_eq!(exact_rows[0].payload, b"5.0");
    assert_eq!(exact_rows[1].payload, b"5");
    assert!(matches!(
        retire(&mut db, "expire", STREAM, 1, HEAD, NATIVE_STEP, &5_u64),
        Err(Error::Conflict)
    ));
    check_head(&db, HEAD, STREAM);
    assert_eq!(effects(temp.path()), exact_rows);

    // A normal dispatch still sees the actual 5.0 payload; it remains
    // claimed until terminal settlement, then the byte-exact row is eligible.
    db.dispatch(HEAD, |claim| {
        assert_eq!(claim.payload.as_f64(), Some(5.0));
        assert_eq!(claim.payload.as_u64(), None);
    })
    .unwrap();
    assert!(db.next_queued(NATIVE_STEP).unwrap().is_none());
    db.mutate::<Vec<String>>(OWNER, "finish", &HEAD, |_, tx| {
        assert!(tx.settle(STREAM, HEAD, 1, "terminal observation fixture")?);
        Ok(())
    })
    .unwrap();
    check_head(&db, "exact", STREAM);
    assert_eq!(
        retire(&mut db, "expire", STREAM, 1, "exact", NATIVE_STEP, &5_u64).unwrap(),
        Replay::New(3)
    );
}
#[test]
fn live_claim_and_restart_uncertainty_block_retirement_on_that_stream() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store(temp.path());
    seed(&mut db);
    db.dispatch(HEAD, |claim| assert_eq!(claim.id, HEAD))
        .unwrap();
    for state in ["claimed", "uncertain"] {
        let exact_rows = effects(temp.path());
        assert_eq!(
            exact_rows.iter().find(|row| row.id == HEAD).unwrap().state,
            state
        );
        assert_eq!(db.outstanding(STREAM).unwrap(), [HEAD]);
        check_head(&db, "next", SIBLING);
        assert!(matches!(
            retire(&mut db, "claimed", STREAM, 1, HEAD, NATIVE_STEP, &9_u64),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            retire(
                &mut db,
                "behind-claim",
                STREAM,
                1,
                "tail",
                NATIVE_STEP,
                &12_u64
            ),
            Err(Error::Conflict)
        ));
        assert_eq!(effects(temp.path()), exact_rows);
        if state == "claimed" {
            drop(db);
            db = store(temp.path());
        }
    }

    // An uncertain row cannot be cancelled to make a later row eligible;
    // skipping its whole stream still leaves another exact FIFO head runnable.
    assert_eq!(
        retire(&mut db, "sibling", SIBLING, 1, "next", NATIVE_STEP, &11_u64).unwrap(),
        Replay::New(2)
    );
    assert!(db.next_queued(NATIVE_STEP).unwrap().is_none());
    assert_eq!(db.outstanding(STREAM).unwrap(), [HEAD]);
    let before_fence = streams(temp.path());
    db.mutate::<Vec<String>>(OWNER, "stop", &1_u64, |_, tx| {
        assert!(!tx.fence(STREAM, 1)?);
        tx.enqueue(STREAM, 2, "current", NATIVE_STEP, &13_u64)
    })
    .unwrap();
    assert_ne!(streams(temp.path()), before_fence);
    assert!(db.next_queued(NATIVE_STEP).unwrap().is_none());
    assert!(matches!(
        retire(&mut db, "old", STREAM, 1, HEAD, NATIVE_STEP, &9_u64),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        retire(&mut db, "new", STREAM, 2, "current", NATIVE_STEP, &13_u64),
        Err(Error::Conflict)
    ));
    assert_eq!(db.outstanding(STREAM).unwrap(), [HEAD]);

    // Only the separate terminal-observation operation can discharge the old
    // claim. Its result is stale even when that discharges the fence.
    db.mutate::<Vec<String>>(OWNER, "settle", &HEAD, |_, tx| {
        assert!(!tx.settle(STREAM, HEAD, 1, "terminal observation fixture")?);
        Ok(())
    })
    .unwrap();
    check_head(&db, "current", STREAM);
    assert!(matches!(
        retire(&mut db, "new", STREAM, 1, "current", NATIVE_STEP, &13_u64),
        Err(Error::Conflict)
    ));
    assert_eq!(
        retire(&mut db, "new", STREAM, 2, "current", NATIVE_STEP, &13_u64).unwrap(),
        Replay::New(5)
    );
    assert!(db.next_queued(NATIVE_STEP).unwrap().is_none());
}

#[test]
fn caller_failure_rolls_back_retirement_document_and_request_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store(temp.path());
    seed(&mut db);
    let exact_rows = effects(temp.path());
    let envelope = &(STREAM, 1_u64, HEAD, NATIVE_STEP, &9_u64);
    let error = db.mutate::<Vec<String>>(OWNER, "expire", envelope, |view, tx| {
        tx.retire_queued_head(STREAM, 1, HEAD, NATIVE_STEP, &9_u64)?;
        view.state.push("discard me".into());
        Err(Error::Rejected("test transaction abort"))
    });
    assert!(matches!(
        error,
        Err(Error::Rejected("test transaction abort"))
    ));
    assert!(db.fresh_request(OWNER, "expire", 1).unwrap());
    assert_eq!(effects(temp.path()), exact_rows);
    drop(db);

    let mut db = store(temp.path());
    check_head(&db, HEAD, STREAM);
    let view = db.read::<Vec<String>>().unwrap();
    assert_eq!(view.revision, 1);
    assert!(view.state.is_empty());
    assert_eq!(
        retire(&mut db, "expire", STREAM, 1, HEAD, NATIVE_STEP, &9_u64).unwrap(),
        Replay::New(2)
    );
}

#[test]
fn exact_replay_returns_original_revision_without_a_second_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = store(temp.path());
    seed(&mut db);
    assert_eq!(
        retire(&mut db, "expire", STREAM, 1, HEAD, NATIVE_STEP, &9_u64).unwrap(),
        Replay::New(2)
    );
    let exact_rows = effects(temp.path());
    let exact_streams = streams(temp.path());
    drop(db);

    let mut db = store(temp.path());
    let same = &(STREAM, 1_u64, HEAD, NATIVE_STEP, &9_u64);
    assert_eq!(
        db.mutate::<Vec<String>>(OWNER, "expire", same, |_, _| panic!("replayed retirement"))
            .unwrap(),
        Replay::Duplicate(2)
    );
    let changed = &(SIBLING, 1_u64, "next", NATIVE_STEP, &11_u64);
    assert!(matches!(
        db.mutate::<Vec<String>>(OWNER, "expire", changed, |_, _| panic!("rebound receipt")),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        retire(
            &mut db,
            "second-request",
            STREAM,
            1,
            HEAD,
            NATIVE_STEP,
            &9_u64
        ),
        Err(Error::Conflict)
    ));
    check_head(&db, "next", SIBLING);
    assert_eq!(effects(temp.path()), exact_rows);
    assert_eq!(streams(temp.path()), exact_streams);
    let view = db.read::<Vec<String>>().unwrap();
    assert_eq!(view.revision, 2);
    assert_eq!(view.state, [HEAD]);
}
