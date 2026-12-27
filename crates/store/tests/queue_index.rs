//! The v1 additive queue index must not change authority, FIFO or receipts.
use dreaming_store::{Error, Replay, Store};
use rusqlite::Connection;

#[test]
fn queue_index_reopens_v1_without_changing_fences_fifo_or_receipts() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("dreaming.sqlite3");
    {
        let mut s = Store::open(root.path(), "project", "owner").unwrap();
        assert_eq!(
            s.mutate::<()>("owner", "seed", &1, |_, tx| {
                for (id, stream, kind) in [
                    ("stale", "first", "roles"),
                    ("next", "second", "roles"),
                    ("cancel", "third", "other"),
                    ("tail", "fourth", "roles"),
                ] {
                    tx.begin(stream)?;
                    tx.enqueue(stream, 1, id, kind, &id)?;
                }
                Ok(())
            })
            .unwrap(),
            Replay::New(1),
        );
        assert_eq!(s.next_queued("roles").unwrap().unwrap().0, "stale");
        s.dispatch("stale", |receipt| assert_eq!(receipt.stream, "first"))
            .unwrap();
    }
    // Mimic the old schema and ensure a foreign owner cannot build the index.
    let sqlite = Connection::open(&db).unwrap();
    sqlite
        .execute("DROP INDEX effects_queued_kind", [])
        .unwrap();
    assert!(matches!(
        Store::open(root.path(), "project", "wrong-owner"),
        Err(Error::Invalid)
    ));
    let queue_indexes = || -> i64 {
        sqlite
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='effects_queued_kind'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(queue_indexes(), 0);
    {
        let mut s = Store::open(root.path(), "project", "owner").unwrap();
        assert_eq!(queue_indexes(), 1);
        assert_eq!(s.next_queued("roles").unwrap().unwrap().0, "next");
        assert_eq!(s.next_queued("other").unwrap().unwrap().0, "cancel");
        assert_eq!(s.outstanding("first").unwrap(), vec!["stale"]);
        assert_eq!(
            s.mutate::<()>("owner", "seed", &1, |_, _| panic!("duplicate ran"))
                .unwrap(),
            Replay::Duplicate(1)
        );
        assert_eq!(
            s.mutate::<()>("owner", "fence", &2, |_, tx| {
                assert!(!tx.fence("first", 1)?);
                assert!(tx.fence("third", 1)?);
                assert!(!tx.settle("first", "stale", 1, "receipt")?);
                assert!(tx.quiet("first")?);
                Ok(())
            })
            .unwrap(),
            Replay::New(2)
        );
        assert!(s.dispatch("cancel", |_| panic!("cancelled ran")).is_err());
        assert!(s.next_queued("other").unwrap().is_none());
        s.dispatch("next", |_| ()).unwrap();
        assert_eq!(s.next_queued("roles").unwrap().unwrap().0, "tail");
    }
    let again = Store::open(root.path(), "project", "owner").unwrap();
    assert_eq!(queue_indexes(), 1);
    assert_eq!(again.outstanding("second").unwrap(), vec!["next"]);
    assert_eq!(again.read::<()>().unwrap().revision, 2);
}

// Inspect only this disposable fixture through an independent read-only
// connection. Compare the complete workspace/stream/effect/receipt rows;
// do not count a queue head or lack of visible output as a write witness.
fn quiet_readback_snapshot(path: &std::path::Path) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    [
        "SELECT * FROM workspace ORDER BY singleton",
        "SELECT * FROM streams ORDER BY id",
        "SELECT id,stream,generation,kind,payload,receipt,state FROM effects ORDER BY id",
        "SELECT * FROM receipts ORDER BY actor,request",
    ].into_iter().map(|sql| {
        let mut stmt = db.prepare(sql).unwrap();
        let columns = stmt.column_count();
        let rows = stmt.query_map([], |row| {
            (0..columns).map(|index| row.get(index)).collect::<rusqlite::Result<Vec<rusqlite::types::Value>>>()
        }).unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
    }).collect()
}

#[test]
fn quiet_at_revision_requires_exact_workspace_and_stream_with_no_unsettled_effects() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("dreaming.sqlite3");
    let mut s = Store::open(root.path(), "project", "owner").unwrap();
    let before = quiet_readback_snapshot(&path);
    assert_eq!(s.read::<serde_json::Value>().unwrap().revision, 0);
    assert!(!s.quiet_at_revision("missing", 1, 0).unwrap());
    assert!(matches!(s.quiet_at_revision("", 1, 0), Err(Error::Invalid)));
    assert!(matches!(s.quiet_at_revision("invalid\0id", 1, 0), Err(Error::Invalid)));
    assert!(!s.quiet_at_revision("missing", 0, 0).unwrap());
    assert!(!s.quiet_at_revision("missing", i64::MAX as u64 + 1, 0).unwrap());
    assert!(!s.quiet_at_revision("missing", 1, i64::MAX as u64 + 1).unwrap());
    assert_eq!(quiet_readback_snapshot(&path), before);

    assert_eq!(s.mutate("owner", "seed-quiet", &1, |snap: &mut dreaming_store::Snapshot<serde_json::Value>, tx| {
        snap.state = serde_json::json!({"fixture":"unchanged by readback"});
        tx.begin("quiet")?;
        for (stream, effect, kind) in [
            ("queued", "wait", "native.slp.step.v1"),
            ("claimed", "claim", "native.slp.step.v1"),
            ("uncertain", "lost", "native.slp.step.v1"),
            ("settled", "done", "native.slp.step.v1"),
            ("cancelled", "cancel", "native.slp.step.v1"),
            // Local planning is nonterminal for its own stream even
            // though it is excluded from native scheduler hints.
            ("other", "other-pending", dreaming_store::PLANNING_PENDING),
        ] {
            tx.begin(stream)?;
            tx.enqueue(stream, 1, effect, kind, &effect)?;
        }
        assert!(tx.quiet("quiet")?);
        assert!(!tx.quiet("missing")?);
        assert!(!tx.quiet("other")?);
        Ok(())
    }).unwrap(), Replay::New(1));
    let before = quiet_readback_snapshot(&path);
    assert!(s.quiet_at_revision("quiet", 1, 1).unwrap());
    assert!(!s.quiet_at_revision("quiet", 2, 1).unwrap());
    assert!(!s.quiet_at_revision("quiet", 1, 0).unwrap());
    assert!(!s.quiet_at_revision("quiet", 1, 2).unwrap());
    for stream in ["queued", "claimed", "uncertain", "settled", "cancelled", "other", "missing"] {
        assert!(!s.quiet_at_revision(stream, 1, 1).unwrap());
    }
    assert_eq!(s.next_queued("native.slp.step.v1").unwrap().unwrap().1, "queued");
    assert!(s.outstanding("queued").unwrap().is_empty());
    assert!(!s.quiet_at_revision("queued", 1, 1).unwrap());
    assert_eq!(quiet_readback_snapshot(&path), before);

    for id in ["claim", "lost", "done"] {
        s.dispatch(id, |_| ()).unwrap();
    }
    // Dispatch changes queued to claimed without a workspace revision bump.
    assert_eq!(s.read::<serde_json::Value>().unwrap().revision, 1);
    let before = quiet_readback_snapshot(&path);
    for stream in ["claimed", "uncertain", "settled"] {
        assert!(!s.quiet_at_revision(stream, 1, 1).unwrap());
    }
    assert!(s.quiet_at_revision("quiet", 1, 1).unwrap());
    assert_eq!(quiet_readback_snapshot(&path), before);

    assert_eq!(s.mutate::<serde_json::Value>("owner", "terminal", &2, |_, tx| {
        assert!(tx.settle("settled", "done", 1, "confirmed-receipt")?);
        assert!(tx.quiet("settled")?);
        assert!(tx.fence("cancelled", 1)?);
        assert!(tx.quiet("cancelled")?);
        assert!(!tx.quiet("claimed")?);
        assert!(!tx.quiet("queued")?);
        Ok(())
    }).unwrap(), Replay::New(2));
    let before = quiet_readback_snapshot(&path);
    assert!(s.quiet_at_revision("settled", 1, 2).unwrap());
    assert!(s.quiet_at_revision("cancelled", 2, 2).unwrap());
    assert!(!s.quiet_at_revision("cancelled", 1, 2).unwrap());
    assert!(s.quiet_at_revision("quiet", 1, 2).unwrap());
    assert!(!s.quiet_at_revision("quiet", 1, 1).unwrap());
    for stream in ["other", "queued", "claimed", "uncertain"] {
        assert!(!s.quiet_at_revision(stream, 1, 2).unwrap());
    }
    assert_eq!(quiet_readback_snapshot(&path), before);

    drop(s);
    let mut s = Store::open(root.path(), "project", "owner").unwrap();
    let before = quiet_readback_snapshot(&path);
    assert_eq!(s.read::<serde_json::Value>().unwrap().revision, 2);
    // Reopen actually converts the outstanding claims to uncertain.
    for id in ["claim", "lost"] {
        use rusqlite::types::Value::Text;
        let row = before[2].iter().find(|row| row[0] == Text(id.into())).unwrap();
        assert_eq!(row[6], Text("uncertain".into()));
    }
    assert!(!s.quiet_at_revision("claimed", 1, 2).unwrap());
    assert!(!s.quiet_at_revision("uncertain", 1, 2).unwrap());
    assert!(s.quiet_at_revision("settled", 1, 2).unwrap());
    assert!(s.quiet_at_revision("cancelled", 2, 2).unwrap());
    assert_eq!(quiet_readback_snapshot(&path), before);

    assert_eq!(s.mutate::<serde_json::Value>("owner", "reconcile-fixture", &3, |_, tx| {
        assert!(tx.settle("uncertain", "lost", 1, "confirmed-recovery")?);
        assert!(tx.quiet("uncertain")?);
        Ok(())
    }).unwrap(), Replay::New(3));
    let before = quiet_readback_snapshot(&path);
    assert!(s.quiet_at_revision("uncertain", 1, 3).unwrap());
    assert!(!s.quiet_at_revision("quiet", 1, 2).unwrap());
    assert!(s.quiet_at_revision("quiet", 1, 3).unwrap());
    for stream in ["claimed", "queued", "other"] {
        assert!(!s.quiet_at_revision(stream, 1, 3).unwrap());
    }
    assert_eq!(quiet_readback_snapshot(&path), before);
}
