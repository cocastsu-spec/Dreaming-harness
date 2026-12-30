//! Team07 regression oracle for the documented archive no-overwrite contract.
//! An occupied restore target must retain its own distinct bytes even when
//! rollback reports an error. All paths are disposable synthetic fixtures.
use dreaming_store::archive::{migrate, rollback};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::tempdir;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn no_sidecars(path: &Path) {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        assert!(matches!(
            fs::symlink_metadata(PathBuf::from(name)),
            Err(err) if err.kind() == ErrorKind::NotFound
        ));
    }
}

fn source_fixture(root: &Path) -> PathBuf {
    let source = root.join("t3.snapshot.sqlite3");
    {
        // Minimal standalone schema accepted by the actual archive index,
        // based on the existing archive integration fixture. The extension
        // bytes are deliberately unrelated to the filtered JSON history.
        let db = Connection::open(&source).unwrap();
        db.execute_batch(
            "CREATE TABLE slp_missions(project_id TEXT, mission_id TEXT,stable_owner_id TEXT,objective TEXT,version INTEGER,generation INTEGER,status TEXT);
             CREATE TABLE slp_tasks(project_id TEXT, mission_id TEXT,task_id TEXT,current_attempt_id TEXT,status TEXT);
             INSERT INTO slp_missions VALUES('p','m','owner','Synthetic goal',5,3,'STOPPED');
             INSERT INTO slp_tasks VALUES('p','m','t','attempt/2','accepted');
             CREATE TABLE future_extension(bytes BLOB);
             INSERT INTO future_extension VALUES(X'ff00aaff');",
        ).unwrap();
    }
    no_sidecars(&source);
    source
}

#[test]
fn rollback_occupied_destination_preserves_distinct_original_bytes() {
    let root = tempdir().unwrap();
    let source = source_fixture(root.path());
    let source_bytes = fs::read(&source).unwrap();
    assert!(source_bytes.starts_with(b"SQLite format 3\0"));
    let source_digest = digest(&source_bytes);

    let archive = root.path().join("complete-archive");
    let history = migrate(&source, &archive, &source_digest, "p", "owner").unwrap();
    assert_eq!(history.missions.len(), 1);
    let backup = archive.join("original.sqlite3");
    let history_path = archive.join("history.v1.json");
    let complete_path = archive.join("COMPLETE.v1");
    let backup_bytes = fs::read(&backup).unwrap();
    let history_bytes = fs::read(&history_path).unwrap();
    let marker_bytes = fs::read(&complete_path).unwrap();
    assert_eq!(backup_bytes, source_bytes);
    assert_eq!(digest(&backup_bytes), source_digest);
    no_sidecars(&backup);

    // The old identical-source retry could not distinguish a destructive
    // overwrite followed by Err. Here the existing bytes are independently
    // chosen, nonempty, and explicitly unequal to the verified SQLite backup.
    let occupied_dir = root.path().join("occupied");
    fs::create_dir(&occupied_dir).unwrap();
    let occupied = occupied_dir.join("restored.snapshot.sqlite3");
    let sentinel = b"Team07 pre-existing destination\0\xff distinct bytes";
    {
        let mut file = File::options().write(true).create_new(true).open(&occupied).unwrap();
        file.write_all(sentinel).unwrap();
        file.sync_all().unwrap();
    }
    assert!(occupied.symlink_metadata().unwrap().is_file());
    no_sidecars(&occupied);
    let occupied_before = fs::read(&occupied).unwrap();
    assert_eq!(occupied_before.as_slice(), sentinel);
    assert_ne!(occupied_before, backup_bytes);
    let occupied_digest = digest(&occupied_before);
    assert_ne!(occupied_digest, source_digest);

    // Contract is refusal plus preservation, not a specific OS error code.
    assert!(rollback(&archive, &occupied, &source_digest).is_err());
    let occupied_after = fs::read(&occupied).unwrap();
    assert_eq!(occupied_after, occupied_before);
    assert_eq!(digest(&occupied_after), occupied_digest);
    no_sidecars(&occupied);
    assert_eq!(fs::read(&source).unwrap(), source_bytes);
    assert_eq!(fs::read(&backup).unwrap(), backup_bytes);
    assert_eq!(fs::read(&history_path).unwrap(), history_bytes);
    assert_eq!(fs::read(&complete_path).unwrap(), marker_bytes);

    // Separate fresh sibling with the required basename proves that this
    // same archive/digest is usable, not an earlier invalid-input refusal.
    // Never retry or remove the occupied destination.
    let fresh_dir = root.path().join("fresh");
    fs::create_dir(&fresh_dir).unwrap();
    let fresh = fresh_dir.join("restored.snapshot.sqlite3");
    assert!(matches!(fresh.symlink_metadata(), Err(err) if err.kind() == ErrorKind::NotFound));
    no_sidecars(&fresh);
    rollback(&archive, &fresh, &source_digest).unwrap();
    let restored = fs::read(&fresh).unwrap();
    assert_eq!(restored, source_bytes);
    assert_eq!(digest(&restored), source_digest);
    assert_eq!(fs::read(&occupied).unwrap(), occupied_before);
    assert_eq!(digest(&fs::read(&occupied).unwrap()), occupied_digest);
    assert_eq!(fs::read(&source).unwrap(), source_bytes);
    assert_eq!(fs::read(&backup).unwrap(), backup_bytes);
    assert_eq!(fs::read(&history_path).unwrap(), history_bytes);
    assert_eq!(fs::read(&complete_path).unwrap(), marker_bytes);
    no_sidecars(&source);
    no_sidecars(&backup);
    no_sidecars(&occupied);
    no_sidecars(&fresh);
}
