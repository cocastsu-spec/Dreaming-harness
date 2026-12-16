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
