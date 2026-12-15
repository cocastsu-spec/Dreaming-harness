use super::*;
use dreaming_store::Store;
use std::os::unix::fs::{symlink, PermissionsExt};
use tempfile::TempDir;

struct Case {
    _temp: TempDir,
    data: PathBuf,
    project: PathBuf,
    slot: PathBuf,
    pid: String,
}
impl Case {
    fn setup() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let data = root.join("data");
        let project = root.join("dự án");
        fs::create_dir(&project).unwrap();
        let pid = format!("sha256:{:x}", Sha256::digest(project.to_str().unwrap()));
        let route = "a".repeat(64);
        let slot = data.join(LEGACY).join(&route);
        let mut store = Store::open(&data, &pid, "local-owner").unwrap();
        store
            .chat_write(&serde_json::json!({"threads":[{
                "provider":"codex","mode":"read-only","model":"fixture",
                "cockpitPin":{"execution":"native_codex","instanceId":format!("sha256:{route}"),
                "requested":"fixture","effective":"fixture"}
            }]}))
            .unwrap();
        drop(store);
        fs::create_dir_all(&slot).unwrap();
        for p in [&data, &project, &slot, slot.parent().unwrap()] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        }
        for n in [DB, LOCK] {
            fs::set_permissions(data.join(n), fs::Permissions::from_mode(0o600)).unwrap();
        }
        Self {
            _temp: tmp,
            data,
            project,
            slot,
            pid,
        }
    }
    fn lock(&self) -> Locked {
        Locked::open(&self.data, &self.project).unwrap()
    }
    fn store(&self) -> std::result::Result<Store, dreaming_store::Error> {
        Store::open(&self.data, &self.pid, "local-owner")
    }
}

#[test]
fn plan_is_read_only_and_archive_then_rollback_preserves_originals() {
    let c = Case::setup();
    let db = fs::read(c.data.join(DB)).unwrap();
    assert!(c.store().is_err());
    let before = id(&c.slot, true, false).unwrap();
    let proof = c.lock().inspect(None).unwrap();
    assert!(c.slot.exists());
    assert_eq!(fs::read(c.data.join(DB)).unwrap(), db);
    let l = c.lock();
    assert!(Locked::open(&c.data, &c.project).is_err());
    l.apply(&proof, false).unwrap();
    assert!(!c.slot.exists() && l.archive(&proof).unwrap().is_dir());
    assert!(l.apply(&proof, false).is_err());
    drop(l);
    let copied = c.lock();
    copied.apply(&proof, true).unwrap();
    assert_eq!(id(&c.slot, true, false).unwrap(), before);
    assert_eq!(fs::read(c.data.join(DB)).unwrap(), db);
    drop(copied);
    assert!(c.store().is_err());
    c.lock().apply(&proof, false).unwrap();
    drop(c.store().unwrap());
}
#[test]
fn never_inspect_or_move_nonempty_state_even_after_an_earlier_good_plan() {
    let c = Case::setup();
    let proof = c.lock().inspect(None).unwrap();
    let marker = c.slot.join("unknown");
    fs::write(&marker, b"synthetic").unwrap();
    let l = c.lock();
    assert!(l.inspect(None).is_err() && l.apply(&proof, false).is_err());
    assert!(marker.is_file() && !l.archive(&proof).unwrap().exists());
}
#[test]
fn unknown_sidecar_unmatched_slot_or_link_are_not_repaired() {
    for i in 0..6 {
        let c = Case::setup();
        let p = c.lock().inspect(None).unwrap();
        match i {
            0 => fs::write(c.data.join("dreaming.sqlite3-journal"), b"").unwrap(),
            1 => fs::create_dir(c.slot.with_file_name("b".repeat(64))).unwrap(),
            2 => symlink(&c.project, c.slot.with_file_name("b".repeat(64))).unwrap(),
            3 => fs::hard_link(c.data.join(DB), c.project.join("alias")).unwrap(),
            4 => fs::create_dir(c.data.join("not-an-instance")).unwrap(),
            _ => {
                fs::rename(&c.slot, c.project.join("old")).unwrap();
                symlink(c.project.join("old"), &c.slot).unwrap();
            }
        }
        let l = c.lock();
        assert!(l.inspect(None).is_err() && l.apply(&p, false).is_err());
        assert!(!l.archive(&p).unwrap().exists());
    }
}
#[test]
fn no_replace_either_way_and_no_change_of_project_or_slot_identity() {
    let c = Case::setup();
    let l = c.lock();
    let p = l.inspect(None).unwrap();
    let target = l.archive(&p).unwrap();
    fs::create_dir(&target).unwrap();
    assert!(l.apply(&p, false).is_err() && c.slot.is_dir() && target.is_dir());
    fs::rename(&target, c.project.join("taken")).unwrap();
    fs::rename(&c.slot, c.project.join("prior")).unwrap();
    fs::create_dir(&c.slot).unwrap();
    fs::set_permissions(&c.slot, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(l.apply(&p, false).is_err());
    let updated = l.inspect(None).unwrap();
    l.apply(&updated, false).unwrap();
    fs::create_dir(c.data.join(LEGACY)).unwrap();
    assert!(l.apply(&updated, true).is_err());
    assert!(l.archive(&updated).unwrap().is_dir());
    drop(l);
    let other = c.project.join("taken");
    assert!(Locked::open(&c.data, &other)
        .unwrap()
        .inspect(Some(&updated))
        .is_err());
}
#[test]
fn wal_header_is_refused_without_creating_sidecars_during_plan_or_apply() {
    let c = Case::setup();
    let p = c.lock().inspect(None).unwrap();
    let path = c.data.join(DB);
    {
        let db = Connection::open(&path).unwrap();
        let mode: String = db
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }
    let original = fs::read(&path).unwrap();
    assert_eq!(&original[18..20], &[2, 2]);
    let entries = names(&c.data, 3).unwrap();
    let l = c.lock();
    assert!(l.inspect(None).is_err());
    assert_eq!(entries, names(&c.data, 3).unwrap());
    assert!(l.apply(&p, false).is_err());
    assert_eq!(entries, names(&c.data, 3).unwrap());
    assert_eq!(original, fs::read(&path).unwrap());
    assert!(c.slot.is_dir() && !l.archive(&p).unwrap().exists());
}
