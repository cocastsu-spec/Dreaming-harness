//! Offline qualification, not a product API. Only the parent test creates a scratch venue.
#![cfg(target_os = "linux")]

use dreaming_store::{Error, Replay, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::UNIX_EPOCH,
};

const OWNER: &str = "qualification:synthetic-owner";
const SOURCE: &str = "fixture:observation-17";
const BODY: &str = "Quan sát tổng hợp đã đối chiếu.";
const WORKER: &str = "TEAM04_RESTART_WORKER";
type Res<T> = Result<T, Error>;

// The same physical evidence class as embedded/owner_rules.rs, not its rule key or table.
// Fail closed on unknown birth time. This is a Linux local filesystem qualification only.
fn root_id(file: &File) -> Res<String> {
    let m = file.metadata()?;
    let born = m
        .created()?
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Invalid)?;
    if !m.is_dir() || m.ino() == 0 || born.is_zero() {
        return Err(Error::Invalid);
    }
    let evidence = format!(
        "team04-qualification:observation:v1:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        born.as_secs(),
        born.subsec_nanos()
    );
    Ok(format!("obs-v1:{:x}", Sha256::digest(evidence.as_bytes())))
}

struct Host {
    project: PathBuf,
    held: File,
    scope: String,
    db: PathBuf,
}
impl Host {
    fn open(scratch: &Path) -> Res<Self> {
        let project = scratch.join("project");
        let held = File::open(&project)?;
        let scope = root_id(&held)?;
        let host = Self {
            project,
            held,
            scope,
            db: scratch.join("observation-only-store"),
        };
        host.check()?;
        Ok(host)
    }
    fn check(&self) -> Res<()> {
        if self.project.canonicalize()? != self.project
            || root_id(&self.held)? != self.scope
            || root_id(&File::open(&self.project)?)? != self.scope
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    fn store(&self) -> Res<Store> {
        self.check()?;
        Store::open(&self.db, &self.scope, OWNER)
    }
}

// Exactly one synthetic observation, not a rule, prompt, grant or imported string.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
enum Ledger {
    #[default]
    Empty,
    Approved {
        source: String,
        source_revision: u64,
        expires: u64,
        body: String,
    },
    Withdrawn,
}

// Data standing in for a fresh, trusted source decision, not evidence of product auth.
#[derive(Copy, Clone)]
struct SourceView {
    revision: u64,
    available: bool,
    now: u64,
}
const LIVE: SourceView = SourceView {
    revision: 7,
    available: true,
    now: 11,
};
const UNTIL: u64 = 20;

#[derive(Copy, Clone, Serialize, PartialEq, Eq)]
enum Change {
    Approve,
    Withdraw,
}

// A fixture-only stand-in for one explicit local choice. Deliberately not Clone,
// Serialize or Deserialize. It borrows this exact host and includes reviewed version.
struct Choice<'a> {
    host: &'a Host,
    change: Change,
    expected: u64,
}
fn apply(host: &Host, consent: Option<Choice<'_>>, request: &str, src: SourceView) -> Res<Replay> {
    let c = consent.ok_or(Error::Rejected("missing explicit confirmation"))?;
    if !std::ptr::eq(c.host, host) {
        return Err(Error::Conflict);
    }
    if c.change == Change::Approve
        && (!src.available || src.revision != LIVE.revision || src.now >= UNTIL)
    {
        return Err(Error::Conflict);
    }
    let mut db = host.store()?;
    // The immutable preview is the only possible body/source, even on retry.
    let envelope = (
        &host.scope,
        OWNER,
        c.change,
        c.expected,
        SOURCE,
        LIVE.revision,
        UNTIL,
        BODY,
    );
    let answer = db.mutate::<Ledger>(OWNER, request, &envelope, |snap, _| {
        host.check()?;
        if snap.revision != c.expected {
            return Err(Error::Conflict);
        }
        snap.state = match (&snap.state, c.change) {
            (Ledger::Empty, Change::Approve) => Ledger::Approved {
                source: SOURCE.into(),
                source_revision: LIVE.revision,
                expires: UNTIL,
                body: BODY.into(),
            },
            (Ledger::Approved { .. }, Change::Withdraw) => Ledger::Withdrawn,
            _ => return Err(Error::Conflict),
        };
        Ok(())
    })?;
    host.check()?;
    Ok(answer) // a revision receipt, never the body
}

fn inspect(host: &Host, view: SourceView) -> Res<Option<String>> {
    host.check()?;
    if !host.db.try_exists()? {
        return Ok(None);
    }
    let state = host.store()?.read::<Ledger>()?;
    let out = match state.state {
        Ledger::Approved {
            source,
            source_revision,
            expires,
            body,
        } if view.available
            && source == SOURCE
            && source_revision == view.revision
            && view.now < expires =>
        {
            Some(body)
        }
        _ => None,
    };
    host.check()?;
    Ok(out)
}

fn choice(host: &Host, change: Change, expected: u64) -> Option<Choice<'_>> {
    Some(Choice {
        host,
        change,
        expected,
    })
}

// Used only by the parent test executable in a private, newly-created tempdir.
// No network, service, provider, external config, project traversal or file import.
#[test]
#[ignore = "invoked only as a child of restart_scope_and_withdrawal"]
fn qualification_worker() {
    let Some(case) = std::env::var_os(WORKER) else {
        return;
    };
    let scratch = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(
        scratch.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(scratch
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("team04-obs-probe-"));
    assert_eq!(scratch.metadata().unwrap().permissions().mode() & 0o077, 0);
    let host = Host::open(&scratch).unwrap();
    let case = case.to_str().unwrap();
    match case {
        "unconfirmed" => {
            assert!(inspect(&host, LIVE).unwrap().is_none());
            assert!(matches!(
                apply(&host, None, "missing", LIVE),
                Err(Error::Rejected(_))
            ));
            let other = Host::open(&scratch).unwrap();
            assert!(matches!(
                apply(
                    &host,
                    choice(&other, Change::Approve, 0),
                    "other-host",
                    LIVE
                ),
                Err(Error::Conflict)
            ));
            let past = SourceView { now: UNTIL, ..LIVE };
            assert!(matches!(
                apply(&host, choice(&host, Change::Approve, 0), "expired", past),
                Err(Error::Conflict)
            ));
            assert!(!host.db.exists());
        }
        "confirm" => assert_eq!(
            apply(&host, choice(&host, Change::Approve, 0), "save-1", LIVE).unwrap(),
            Replay::New(1)
        ),
        "inspect" => {
            assert_eq!(inspect(&host, LIVE).unwrap().as_deref(), Some(BODY));
            for denied in [
                SourceView { now: UNTIL, ..LIVE },
                SourceView {
                    available: false,
                    ..LIVE
                },
                SourceView {
                    revision: 8,
                    ..LIVE
                },
            ] {
                assert!(inspect(&host, denied).unwrap().is_none());
            }
        }
        "replaced" => {
            assert!(matches!(inspect(&host, LIVE), Err(Error::Invalid)));
            assert!(matches!(
                apply(&host, choice(&host, Change::Withdraw, 1), "foreign", LIVE),
                Err(Error::Invalid)
            ));
        }
        "withdraw" => {
            assert!(matches!(
                apply(&host, choice(&host, Change::Withdraw, 0), "stale", LIVE),
                Err(Error::Conflict)
            ));
            assert_eq!(
                apply(&host, choice(&host, Change::Withdraw, 1), "forget-1", LIVE).unwrap(),
                Replay::New(2)
            );
        }
        "tombstone" => {
            assert!(inspect(&host, LIVE).unwrap().is_none());
            // Old transaction replay returns only its old receipt, not its effect/body.
            assert_eq!(
                apply(&host, choice(&host, Change::Approve, 0), "save-1", LIVE).unwrap(),
                Replay::Duplicate(1)
            );
            assert!(matches!(
                apply(&host, choice(&host, Change::Approve, 0), "new-old", LIVE),
                Err(Error::Conflict)
            ));
            assert!(matches!(
                apply(&host, choice(&host, Change::Approve, 2), "new-new", LIVE),
                Err(Error::Conflict)
            ));
            let s = host.store().unwrap().read::<Ledger>().unwrap();
            assert_eq!((s.revision, s.state), (2, Ledger::Withdrawn));
            assert!(inspect(&host, LIVE).unwrap().is_none());
        }
        _ => panic!("unknown synthetic case"),
    }
    println!("TEAM04_OK {case}");
}

fn child(cwd: &Path, case: &str) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "qualification_worker",
            "--ignored",
            "--nocapture",
        ])
        .env_clear()
        .env("TMPDIR", cwd.parent().unwrap())
        .env(WORKER, case)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "child {case} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l == format!("TEAM04_OK {case}")));
    println!("PASS new process: {case}");
}

#[test]
fn restart_scope_and_withdrawal() {
    let temp = tempfile::Builder::new()
        .prefix("team04-obs-probe-")
        .tempdir()
        .unwrap();
    let base = temp.path().canonicalize().unwrap();
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
    let root = base.join("project");
    fs::create_dir(&root).unwrap();
    let first = root_id(&File::open(&root).unwrap()).unwrap();
    child(&base, "unconfirmed");
    child(&base, "confirm");
    child(&base, "inspect");
    // Different actual inode at identical pathname; old object deliberately remains alive.
    let original = base.join("original");
    fs::rename(&root, &original).unwrap();
    fs::create_dir(&root).unwrap();
    assert_ne!(root_id(&File::open(&root).unwrap()).unwrap(), first);
    child(&base, "replaced");
    fs::rename(&root, base.join("replacement")).unwrap();
    fs::rename(&original, &root).unwrap();
    assert_eq!(root_id(&File::open(&root).unwrap()).unwrap(), first);
    child(&base, "inspect");
    child(&base, "withdraw");
    child(&base, "tombstone");
    // Query durable tables independently after every worker has exited.
    let db = rusqlite::Connection::open_with_flags(
        base.join("observation-only-store/dreaming.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (revision, state): (u64, Vec<u8>) = db
        .query_row("SELECT revision,state FROM workspace", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(revision, 2);
    assert_eq!(
        serde_json::from_slice::<Ledger>(&state).unwrap(),
        Ledger::Withdrawn
    );
    for table in [
        "chat",
        "owner_rule_v1",
        "effects",
        "streams",
        "linked_checkout_receipts",
    ] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "unexpected {table} record");
    }
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    assert_eq!(fs::read_dir(base.join("replacement")).unwrap().count(), 0);
    println!("PASS read-only SQLite audit: tombstone v2; no chat/rules/effects; no project files");
}

#[path = "team04_qualification/retention.rs"]
mod retention;
