use dreaming_store::archive::{migrate, rollback, History};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::tempdir;
fn fixture(root: &Path, reviews: bool) -> (PathBuf, String) {
    let file = root.join("t3.snapshot.sqlite3");
    {
        let db = Connection::open(&file).unwrap();
        db.execute_batch("CREATE TABLE slp_missions(project_id TEXT, mission_id TEXT,stable_owner_id TEXT,objective TEXT,version INTEGER,generation INTEGER,status TEXT);
        CREATE TABLE slp_tasks(project_id TEXT, mission_id TEXT,task_id TEXT,current_attempt_id TEXT,status TEXT);
        INSERT INTO slp_missions VALUES('p','n%3A🚀','owner','Goal',5,3,'RUNNING'),('p','hidden','other','Private',2,1,'DRAFT'),('other','n%3A🚀','owner','Other project',1,1,'STOPPED');
        INSERT INTO slp_tasks VALUES('p','n%3A🚀','t','attempt/2','accepted'),('other','n%3A🚀','other-task','1','hidden');
        CREATE TABLE future_extension(bytes BLOB);
        INSERT INTO future_extension VALUES(X'ff00aaff');").unwrap();
        if reviews {
            db.execute_batch("CREATE TABLE slp_mission_review_attempts(project_id TEXT, mission_id TEXT,task_id TEXT,review_decision_json TEXT,acceptance_json TEXT);
            INSERT INTO slp_mission_review_attempts VALUES('p','n%3A🚀','t','{}',NULL),('p','n%3A🚀','t','{}','{}'),('other','n%3A🚀','t','{}','{}');").unwrap();
        }
    }
    let digest = format!("{:x}", Sha256::digest(fs::read(&file).unwrap()));
    (file, digest)
}

#[test]
fn migrates_owner_scoped_history_but_restores_full_original_bytes() {
    let root = tempdir().unwrap();
    let (file, digest) = fixture(root.path(), true);
    let archive = root.path().join("new archive");
    let h = migrate(&file, &archive, &digest, "p", "owner").unwrap();
    assert_eq!(h.missions.len(), 1);
    let m = &h.missions[0];
    assert_eq!(m.id, "n%3A🚀");
    assert_eq!(m.generation, 3);
    assert!(m.reconciliation_required);
    assert_eq!(m.tasks.len(), 1);
    assert_eq!(m.tasks[0].review_decisions, Some(2));
    assert_eq!(m.tasks[0].accepted_attempts, Some(1));
    assert_eq!(m.tasks[0].attempt_id, "attempt/2");
    let data = fs::read(archive.join("history.v1.json")).unwrap();
    assert_eq!(serde_json::from_slice::<History>(&data).unwrap(), h);
    assert!(!String::from_utf8(data).unwrap().contains("Private"));
    let out = root.path().join("restored.snapshot.sqlite3");
    rollback(&archive, &out, &digest).unwrap();
    assert_eq!(fs::read(&out).unwrap(), fs::read(&file).unwrap());
    assert!(rollback(&archive, &out, &digest).is_err());
    assert!(migrate(&file, &archive, &digest, "p", "owner").is_err());
}

#[test]
fn a_pre_review_export_does_not_invent_zero_counts() {
    let root = tempdir().unwrap();
    let (file, digest) = fixture(root.path(), false);
    let h = migrate(&file, &root.path().join("archive"), &digest, "p", "owner").unwrap();
    assert_eq!(h.missions[0].tasks[0].review_decisions, None);
    assert_eq!(h.missions[0].tasks[0].accepted_attempts, None);
}

#[test]
fn rejects_wrong_digest_scope_and_partial_or_tampered_backup() {
    let root = tempdir().unwrap();
    let (file, digest) = fixture(root.path(), true);
    let archive = root.path().join("archive");
    let out = root.path().join("restored.snapshot.sqlite3");
    assert!(migrate(&file, &archive, "wrong", "p", "owner").is_err());
    assert!(!archive.exists());
    assert!(migrate(&file, &archive, &digest, "none", "owner").is_err());
    assert!(rollback(&archive, &out, &digest).is_err());
    assert!(!out.exists());
    let ok = root.path().join("good");
    migrate(&file, &ok, &digest, "p", "owner").unwrap();
    fs::write(ok.join("original.sqlite3"), "broken").unwrap();
    assert!(rollback(&ok, &out, &digest).is_err());
    assert!(!out.exists());
}
#[test]
fn refuses_live_names_symlinks_or_sqlite_sidecars() {
    let root = tempdir().unwrap();
    let (file, digest) = fixture(root.path(), true);
    let archive = root.path().join("archive");
    let live = root.path().join("state.sqlite");
    fs::copy(&file, &live).unwrap();
    assert!(migrate(&live, &archive, &digest, "p", "owner").is_err());
    fs::write(root.path().join("t3.snapshot.sqlite3-wal"), "unknown").unwrap();
    assert!(migrate(&file, &archive, &digest, "p", "owner").is_err());
    #[cfg(unix)]
    {
        let p = tempdir().unwrap();
        let link = p.path().join("t3.snapshot.sqlite3");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(migrate(&link, &archive, &digest, "p", "owner").is_err());
    }
    assert!(!archive.exists());
}

// Exercise the actual T3 DDL (including WAL header) without opening a user's DB.
fn install(db: &Connection, source: &str, table: &str) {
    let start = format!("CREATE TABLE {table} (");
    let (_, tail) = source.split_once(&start).unwrap();
    let (definition, _) = tail.split_once('\x60').unwrap();
    db.execute_batch(&format!("{start}{definition}")).unwrap();
}

#[test]
fn t3_wal_snapshot_is_sealed_and_completion_is_not_raw_status() {
    let root = tempdir().unwrap();
    let src = root.path().join("t3.snapshot.sqlite3");
    let backup = root.path().join("archive");
    let db = Connection::open(&src).unwrap();
    db.execute_batch("PRAGMA journal_mode=wal; PRAGMA foreign_keys=OFF;")
        .unwrap();
    let core = include_str!("../../../../apps/server/src/persistence/Migrations/120_SlpCore.ts");
    let review =
        include_str!("../../../../apps/server/src/persistence/Migrations/122_SlpMissionReview.ts");
    let authority =
        include_str!("../../../../apps/server/src/persistence/Migrations/134_SlpRoleAuthority.ts");
    for name in ["slp_missions", "slp_tasks"] {
        install(&db, core, name);
    }
    for name in ["slp_mission_review_attempts", "slp_mission_completions"] {
        install(&db, review, name);
    }
    install(&db, authority, "slp_task_lineages");
    db.execute_batch(
        "INSERT INTO slp_missions VALUES ('p','m%3A🚀','owner','synthetic','{}',2,0,'RUNNING');
        INSERT INTO slp_tasks VALUES ('p','m%3A🚀','task','attempt','BLOCKED');
        INSERT INTO slp_task_lineages VALUES ('lineage','p','m%3A🚀','task',6);
        INSERT INTO slp_mission_completions VALUES ('p','m%3A🚀','operation','{}','{}');",
    )
    .unwrap();
    drop(db);
    let raw = fs::read(&src).unwrap();
    let digest = format!("{:x}", Sha256::digest(&raw));
    let history = migrate(&src, &backup, &digest, "p", "owner").unwrap();
    let m = &history.missions[0];
    assert_eq!(m.raw_status, "RUNNING");
    assert_eq!(m.completion_recorded, Some(true));
    assert!(!m.reconciliation_required);
    assert_eq!(m.tasks[0].consumed_review_rounds, Some(6));
    assert_eq!(m.tasks[0].review_decisions, Some(0));
    assert_eq!(fs::read_dir(&backup).unwrap().count(), 3);
    assert_eq!(fs::read(&src).unwrap(), raw);
    let out = root.path().join("restored.snapshot.sqlite3");
    rollback(&backup, &out, &digest).unwrap();
    assert_eq!(fs::read(out).unwrap(), raw);
}

#[test]
fn no_restore_published_beside_any_existing_sidecar() {
    let root = tempdir().unwrap();
    let (file, digest) = fixture(root.path(), true);
    let archive = root.path().join("archive");
    migrate(&file, &archive, &digest, "p", "owner").unwrap();
    for suffix in ["-wal", "-shm", "-journal"] {
        let dir = tempdir().unwrap();
        let dest = dir.path().join("restored.snapshot.sqlite3");
        let pending = dir
            .path()
            .join(format!("restored.snapshot.sqlite3{suffix}"));
        fs::write(&pending, b"existing").unwrap();
        assert!(rollback(&archive, &dest, &digest).is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read(pending).unwrap(), b"existing");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
