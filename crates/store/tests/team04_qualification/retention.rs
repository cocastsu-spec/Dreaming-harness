//! Synthetic qualification, no product hooks. Physical root and Store lease come from the
//! parent prototype; this sibling store is private to the scenario and has its own schema.
use super::*;
use std::collections::BTreeMap;

const CASE: &str = "TEAM04_RETENTION_STEP";
#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, Serialize, Deserialize)]
enum Id {
    Boundary,
    Jump,
    Withdraw,
    Source,
    Control,
}
impl Id {
    fn seed(self) -> (u64, &'static str) {
        match self {
            Id::Boundary => (20, "synthetic:boundary"),
            Id::Jump => (40, "synthetic:jump"),
            Id::Withdraw => (200, "synthetic:withdraw"),
            Id::Source => (200, "synthetic:source"),
            Id::Control => (200, "synthetic:control"),
        }
    }
}
const SOURCE_REV: u64 = 7;
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Cell {
    Live { until: u64, body: String },
    Expired,
    OwnerWithdrawn,
    SourceRevoked,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Records {
    floor: Option<u64>,
    entries: BTreeMap<Id, Cell>,
}
// An exact, host-scoped fixture input. These are *not* serialized product credentials.
#[derive(Clone, Copy, Serialize)]
enum Action {
    Confirm,
    Withdraw,
    SourceRevoke,
}
struct Decision<'a> {
    host: &'a Host,
    id: Id,
    action: Action,
    expected: u64,
    source_rev: u64,
}
struct SourceStatus {
    id: Id,
    revision: u64,
    available: bool,
}
fn present(id: Id) -> SourceStatus {
    SourceStatus {
        id,
        revision: SOURCE_REV,
        available: true,
    }
}
fn store(h: &Host) -> Res<Store> {
    h.check()?;
    Store::open(
        &h.db.with_file_name("retention-only-store"),
        &h.scope,
        OWNER,
    )
}
fn advance(state: &mut Records, now: u64) -> Res<()> {
    if state.floor.is_some_and(|floor| now < floor) {
        return Err(Error::Rejected("clock rollback"));
    }
    state.floor = Some(now);
    for row in state.entries.values_mut() {
        if matches!(row, Cell::Live { until, .. } if now >= *until) {
            *row = Cell::Expired;
        }
    }
    Ok(())
}
fn decide(h: &Host, request: &str, d: Decision<'_>, now: Option<u64>) -> Res<Replay> {
    if !std::ptr::eq(h, d.host) || d.source_rev != SOURCE_REV {
        return Err(Error::Conflict);
    }
    let mut s = store(h)?;
    let envelope = (&h.scope, d.id, d.action, d.expected, d.source_rev, now);
    let receipt = s.mutate::<Records>(OWNER, request, &envelope, |snap, _| {
        h.check()?;
        if snap.revision != d.expected {
            return Err(Error::Conflict);
        }
        match d.action {
            Action::Confirm => {
                let now = now.ok_or(Error::Rejected("clock unavailable"))?;
                let (until, body) = d.id.seed();
                if now >= until || snap.state.entries.contains_key(&d.id) {
                    return Err(Error::Conflict);
                }
                advance(&mut snap.state, now)?;
                snap.state.entries.insert(
                    d.id,
                    Cell::Live {
                        until,
                        body: body.into(),
                    },
                );
            }
            Action::Withdraw | Action::SourceRevoke => {
                // Negative evidence is deliberately independent of the clock. Only the exact
                // reviewed observation can be retired. Never replace a terminal denial with Live.
                let row = snap.state.entries.get_mut(&d.id).ok_or(Error::Conflict)?;
                if matches!(row, Cell::Live { .. } | Cell::Expired) {
                    *row = match d.action {
                        Action::Withdraw => Cell::OwnerWithdrawn,
                        _ => Cell::SourceRevoked,
                    };
                }
            }
        }
        Ok(())
    })?;
    h.check()?;
    Ok(receipt) // replay is a revision-only receipt, not a cached body
}

// Only current, explicitly inspected observations may be returned. A successful probe is not
// a pure Store read: it may atomically advance a durable lower bound and retire expired rows.
fn inspect_current(h: &Host, id: Id, view: SourceStatus, tick: Option<u64>) -> Res<Option<String>> {
    h.check()?;
    let now = tick.ok_or(Error::Rejected("clock unavailable"))?;
    if view.id != id || view.revision != SOURCE_REV || !view.available {
        return Ok(None);
    }
    if !h.db.with_file_name("retention-only-store").try_exists()? {
        return Ok(None);
    }
    let mut s = store(h)?;
    let current = s.read::<Records>()?;
    match current.state.floor {
        Some(floor) if now < floor => return Err(Error::Rejected("clock rollback")),
        Some(floor) if now == floor => {}
        _ => {
            let request = format!("clock-{now}");
            // Distinct local actor; lookup never emits a receipt's historical payload.
            let receipt =
                s.mutate::<Records>("fixture-clock", &request, &(&h.scope, now), |snap, _| {
                    h.check()?;
                    advance(&mut snap.state, now)
                })?;
            if !matches!(receipt, Replay::New(_)) {
                return Err(Error::Conflict);
            }
        }
    }
    let state = s.read::<Records>()?.state;
    if state.floor != Some(now) {
        return Err(Error::Conflict);
    }
    let out = match state.entries.get(&id) {
        Some(Cell::Live { until, body }) if now < *until => Some(body.clone()),
        _ => None,
    };
    h.check()?;
    Ok(out)
}

fn run(h: &Host, step: &str) {
    use Id::*;
    let revision = || store(h).unwrap().read::<Records>().unwrap().revision;
    let see = |id, t| inspect_current(h, id, present(id), t);
    let invoke = |id, action, expected, request, t| {
        decide(
            h,
            request,
            Decision {
                host: h,
                id,
                action,
                expected,
                source_rev: SOURCE_REV,
            },
            t,
        )
    };
    match step {
        "seed" => {
            assert_eq!(see(Boundary, Some(8)).unwrap(), None);
            for (rev, (id, key)) in [
                (Boundary, "save-boundary"),
                (Jump, "save-jump"),
                (Withdraw, "save-withdraw"),
                (Source, "save-source"),
                (Control, "save-control"),
            ]
            .into_iter()
            .enumerate()
            {
                assert_eq!(
                    invoke(id, Action::Confirm, rev as u64, key, Some(10)).unwrap(),
                    Replay::New(rev as u64 + 1)
                );
            }
        }
        "predeadline" => {
            assert_eq!(
                see(Boundary, Some(19)).unwrap().as_deref(),
                Some(Boundary.seed().1)
            );
            let rev = revision();
            assert!(matches!(
                see(Boundary, None),
                Err(Error::Rejected("clock unavailable"))
            ));
            assert!(matches!(
                see(Boundary, Some(18)),
                Err(Error::Rejected("clock rollback"))
            ));
            assert_eq!(revision(), rev);
        }
        "restart-rollback" => {
            let rev = revision();
            assert!(matches!(
                see(Boundary, Some(10)),
                Err(Error::Rejected("clock rollback"))
            ));
            assert_eq!(
                see(Boundary, Some(19)).unwrap().as_deref(),
                Some(Boundary.seed().1)
            );
            assert_eq!(revision(), rev);
            assert_eq!(
                inspect_current(h, Boundary, present(Control), Some(19)).unwrap(),
                None
            );
            for status in [
                SourceStatus {
                    available: false,
                    ..present(Boundary)
                },
                SourceStatus {
                    revision: 8,
                    ..present(Boundary)
                },
            ] {
                assert_eq!(
                    inspect_current(h, Boundary, status, Some(19)).unwrap(),
                    None
                );
            }
        }
        "boundary" => {
            assert_eq!(see(Boundary, Some(20)).unwrap(), None);
            assert_eq!(
                see(Control, Some(20)).unwrap().as_deref(),
                Some(Control.seed().1)
            );
            assert_eq!(
                store(h).unwrap().read::<Records>().unwrap().state.entries[&Boundary],
                Cell::Expired
            );
        }
        "deny-after-restart" => {
            assert!(matches!(
                see(Boundary, Some(19)),
                Err(Error::Rejected("clock rollback"))
            ));
            assert_eq!(see(Boundary, Some(20)).unwrap(), None);
            let bad = Decision {
                host: h,
                id: Source,
                action: Action::SourceRevoke,
                expected: revision(),
                source_rev: 8,
            };
            assert!(matches!(
                decide(h, "wrong-source-version", bad, None),
                Err(Error::Conflict)
            ));
            let other = Host::open(h.project.parent().unwrap()).unwrap();
            let foreign = Decision {
                host: &other,
                id: Withdraw,
                action: Action::Withdraw,
                expected: revision(),
                source_rev: SOURCE_REV,
            };
            assert!(matches!(
                decide(h, "wrong-session", foreign, None),
                Err(Error::Conflict)
            ));
            assert_eq!(
                see(Source, Some(20)).unwrap().as_deref(),
                Some(Source.seed().1)
            );
            invoke(Withdraw, Action::Withdraw, revision(), "withdraw", None).unwrap();
            invoke(
                Source,
                Action::SourceRevoke,
                revision(),
                "sourcerevoke",
                Some(12),
            )
            .unwrap();
        }
        "jump-and-replay" => {
            assert!(matches!(
                see(Withdraw, Some(10)),
                Err(Error::Rejected("clock rollback"))
            ));
            // Even after source availability returns, its per-version tombstone is terminal.
            for id in [Boundary, Withdraw, Source] {
                assert_eq!(see(id, Some(20)).unwrap(), None);
            }
            assert_eq!(see(Jump, Some(20)).unwrap().as_deref(), Some(Jump.seed().1));
            for (rev, (id, key)) in [
                (0, (Boundary, "save-boundary")),
                (2, (Withdraw, "save-withdraw")),
                (3, (Source, "save-source")),
            ] {
                let v = revision();
                assert_eq!(
                    invoke(id, Action::Confirm, rev, key, Some(10)).unwrap(),
                    Replay::Duplicate(rev + 1)
                );
                assert_eq!(v, revision());
                assert!(matches!(
                    invoke(id, Action::Confirm, v, "fresh-confirm", Some(20)),
                    Err(Error::Conflict)
                ));
                assert_eq!(see(id, Some(20)).unwrap(), None);
            }
            assert_eq!(
                see(Control, Some(100)).unwrap().as_deref(),
                Some(Control.seed().1)
            );
        }
        "audit-reopen" => {
            assert!(matches!(
                see(Jump, Some(39)),
                Err(Error::Rejected("clock rollback"))
            ));
            for id in [Boundary, Jump, Withdraw, Source] {
                assert_eq!(see(id, Some(100)).unwrap(), None);
            }
            assert_eq!(
                see(Control, Some(100)).unwrap().as_deref(),
                Some(Control.seed().1)
            );
            let records = store(h).unwrap().read::<Records>().unwrap().state;
            assert_eq!(records.floor, Some(100));
            assert_eq!(records.entries[&Boundary], Cell::Expired);
            assert_eq!(records.entries[&Jump], Cell::Expired);
            assert_eq!(records.entries[&Withdraw], Cell::OwnerWithdrawn);
            assert_eq!(records.entries[&Source], Cell::SourceRevoked);
        }
        _ => panic!("unrecognized synthetic step"),
    }
}
#[test]
#[ignore = "child of retention_clock_and_withdrawal only"]
fn worker() {
    let Some(step) = std::env::var_os(CASE) else {
        return;
    };
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(
        cwd.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(cwd
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("team04-retention-"));
    assert_eq!(cwd.metadata().unwrap().permissions().mode() & 0o077, 0);
    let step = step.to_str().unwrap();
    let host = Host::open(&cwd).unwrap();
    run(&host, step);
    println!("RETENTION_OK {step}");
}
#[test]
fn retention_clock_and_withdrawal() {
    let tmp = tempfile::Builder::new()
        .prefix("team04-retention-")
        .tempdir()
        .unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(root.join("project")).unwrap();
    for step in [
        "seed",
        "predeadline",
        "restart-rollback",
        "boundary",
        "deny-after-restart",
        "jump-and-replay",
        "audit-reopen",
    ] {
        let run = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "retention::worker", "--ignored", "--nocapture"])
            .env_clear()
            .env("TMPDIR", root.parent().unwrap())
            .env(CASE, step)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "failed {step}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(String::from_utf8_lossy(&run.stdout)
            .lines()
            .any(|l| l == format!("RETENTION_OK {step}")));
        println!("PASS retention, fresh process: {step}");
    }
    let db = rusqlite::Connection::open_with_flags(
        root.join("retention-only-store/dreaming.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (rev, raw): (u64, Vec<u8>) = db
        .query_row("SELECT revision,state FROM workspace", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    let state: Records = serde_json::from_slice(&raw).unwrap();
    assert_eq!(state.floor, Some(100));
    let json = String::from_utf8(raw).unwrap();
    for id in [Id::Boundary, Id::Jump, Id::Withdraw, Id::Source] {
        assert!(!json.contains(id.seed().1));
    }
    assert!(json.contains(Id::Control.seed().1));
    assert_eq!(rev, 10); // 5 explicit seeds + 3 forward time samples + 2 explicit denials.
    for table in [
        "chat",
        "owner_rule_v1",
        "effects",
        "streams",
        "linked_checkout_receipts",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(fs::read_dir(root.join("project")).unwrap().count(), 0);
    assert!(!root.join("observation-only-store").exists());
    println!("PASS durable audit: floor 100; 2 expired, 1 withdrawn, 1 source-revoked, 1 live control; no product records");
}
