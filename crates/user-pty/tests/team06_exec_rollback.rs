#![cfg(target_os = "linux")]
// Team06 leaf qualification only. New Rust fixture; no copied donor implementation.
use dreaming_slp::checkout::Inventory;
use dreaming_user_pty::{InputEnd, OwnerTerminals, PtyRead, PtySize, TerminalSessionId};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::{Duration, Instant};
use std::{env, fs};

struct Fixture {
    _root: tempfile::TempDir,
    git: PathBuf,
    primary: PathBuf,
    linked: PathBuf,
    program: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let git = Path::new("/usr/bin/git").canonicalize().unwrap();
        let f = Self {
            _root: temp,
            git,
            primary: root.join("primary"),
            linked: root.join("linked tree"),
            program: root.join("fixed-fixture"),
        };
        fs::create_dir(&f.primary).unwrap();
        // Clone only our fixed test executable; no PATH lookup, shell, or provider.
        fs::copy(env::current_exe().unwrap(), &f.program).unwrap();
        f.mode(0o700);
        f.git(&["init", "--template=", "-qb", "main"]);
        f.git(&["commit", "--allow-empty", "-qm", "fixture"]);
        f.git(&["worktree", "add", "-qb", "linked", f.linked.to_str().unwrap()]);
        fs::write(f.primary.join("terminal-fixture-id"), b"A").unwrap();
        fs::write(f.linked.join("terminal-fixture-id"), b"B").unwrap();
        f
    }

    fn mode(&self, mode: u32) {
        // This touches only our private fixture executable, never the project/checkout.
        fs::set_permissions(&self.program, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn git(&self, arguments: &[&str]) {
        let status = Command::new(&self.git)
            .current_dir(&self.primary)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"])
            .args(arguments)
            .status()
            .unwrap();
        assert!(status.success());
    }
}

fn fds() -> BTreeMap<u32, PathBuf> {
    // Collect names while the iterator is alive; resolve symlinks afterwards.
    // The iterator's own fd vanishes, rather than appearing in the snapshot.
    let entries: Vec<_> = fs::read_dir("/proc/self/fd")
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.into_iter().filter_map(|entry| {
        match fs::read_link(&entry) {
            Ok(target) => Some((
                entry.file_name().unwrap().to_str().unwrap().parse().unwrap(),
                target,
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => panic!("read own fd: {e}"),
        }
    }).collect()
}

fn children() -> BTreeSet<u32> {
    // This runner does not expose /proc/thread-self/children. Read only
    // procfs stat metadata and retain this test process's direct child IDs.
    // A known live B child must be present, so an empty view cannot pass.
    fs::read_dir("/proc").unwrap().filter_map(|entry| {
        let e = entry.unwrap();
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        let stat = match fs::read(e.path().join("stat")) {
            Ok(stat) => stat,
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied) => return None,
            Err(e) => panic!("read process metadata: {e}"),
        };
        // comm can contain spaces and ')'; start immediately after its last ')'.
        let tail = stat.get(stat.iter().rposition(|b| *b == b')')? + 1..)?;
        let ppid: u32 = std::str::from_utf8(tail).ok()?.split_whitespace().nth(1)?.parse().ok()?;
        (ppid == process::id()).then_some(pid)
    }).collect()
}

fn start(owner: &mut OwnerTerminals, worktree: &str) -> TerminalSessionId {
    let pending = owner.preview_worktree(worktree).unwrap();
    owner.start_from_native_action(pending, PtySize::default()).unwrap()
}

fn expect(owner: &mut OwnerTerminals, id: &TerminalSessionId, prefix: &str) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut output = Vec::new();
    while Instant::now() < deadline {
        match owner.read(id, 2048, deadline).unwrap() {
            PtyRead::Bytes(bytes) => {
                output.extend(bytes);
                assert!(output.len() < 8192);
                for line in output.split_inclusive(|b| *b == b'\n').filter(|s| s.ends_with(b"\n")) {
                    if let Some(pid) = std::str::from_utf8(line).unwrap().trim_end().strip_prefix(prefix) {
                        return pid.parse().unwrap();
                    }
                }
            }
            PtyRead::TimedOut => (),
            PtyRead::Eof => panic!("fixture closed before {prefix}"),
        }
    }
    panic!("no exact fixture marker {prefix}");
}

fn ping(owner: &mut OwnerTerminals, id: &TerminalSessionId, prefix: &str, pid: u32) {
    let receipt = owner.input(id, b"ping\n", Instant::now() + Duration::from_secs(2)).unwrap();
    assert_eq!((receipt.accepted, receipt.end), (5, InputEnd::Complete));
    assert_eq!(expect(owner, id, prefix), pid);
}

#[test]
fn exec_eacces_rolls_back_new_pty_while_live_neighbor_survives() {
    let f = Fixture::new();
    let inventory = serde_json::to_value(Inventory::inspect(&f.git, &f.primary).unwrap()).unwrap();
    let a = inventory["primary"]["id"].as_str().unwrap();
    let b = inventory["linked"][0]["id"].as_str().unwrap();
    assert_ne!(a, b);
    let baseline_fds = fds();
    let baseline_children = children();
    let mut owner = OwnerTerminals::new(
        f.git.clone(), f.primary.clone(), f.program.clone(),
        ["--ignored", "--exact", "fixed_native_child", "--nocapture"].into_iter().map(Into::into).collect()
    ).unwrap();

    let live_b = start(&mut owner, b);
    let b_pid = expect(&mut owner, &live_b, "READY:B:");
    ping(&mut owner, &live_b, "ACK:B:", b_pid);
    let b_fds = fds();
    let b_children = children();
    assert!(b_children.contains(&b_pid) && !baseline_children.contains(&b_pid));

    f.mode(0o600);
    // Repeat after independently minted real previews: never retry one consumed intent.
    for attempt in 1..=4 {
        let pending = owner.preview_worktree(a).unwrap();
        let error = owner.start_from_native_action(pending, PtySize::default()).err().expect("EACCES");
        assert_eq!(error.raw_os_error(), Some(libc::EACCES));
        assert_eq!(fds(), b_fds, "owned descriptors changed after failing exec");
        assert_eq!(children(), b_children, "failed exec left an owned child");
        ping(&mut owner, &live_b, "ACK:B:", b_pid);
        println!("OBS denial={attempt} errno=EACCES owner_fds_identical=yes direct_children_identical=yes neighbor_same_pid_ack=yes");
    }
    f.mode(0o700);

    let admitted_a = start(&mut owner, a);
    let a_pid = expect(&mut owner, &admitted_a, "READY:A:");
    assert_ne!(a_pid, b_pid);
    ping(&mut owner, &admitted_a, "ACK:A:", a_pid);
    assert!(owner.close(&admitted_a).unwrap().is_some());
    assert!(!children().contains(&a_pid));
    assert_eq!(owner.activate(&admitted_a).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    owner.activate(&live_b).unwrap();
    ping(&mut owner, &live_b, "ACK:B:", b_pid);
    assert!(owner.close(&live_b).unwrap().is_some());
    for id in [&admitted_a, &live_b] {
        assert_eq!(owner.activate(id).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(owner.close(id).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(owner.input(id, b"ping\n", Instant::now() + Duration::from_secs(1))
            .unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
    assert_eq!(children(), baseline_children);
    assert_eq!(fds(), baseline_fds);
    println!("OBS fresh_a_native_start=yes a_and_b_confirmed_exited=yes stale_ids_denied=yes initial_fd_and_child_sets_restored=yes");
}

#[test]
#[ignore = "only through the fixed PTY host"]
fn fixed_native_child() {
    assert_eq!(unsafe { libc::isatty(0) }, 1);
    assert_eq!(unsafe { libc::isatty(1) }, 1);
    let mark = fs::read_to_string("terminal-fixture-id").unwrap();
    assert!(mark == "A" || mark == "B");
    let pid = process::id();
    println!("\nREADY:{mark}:{pid}");
    io::stdout().flush().unwrap();
    for line in io::stdin().lock().lines() {
        assert_eq!(line.unwrap(), "ping");
        println!("ACK:{mark}:{pid}");
        io::stdout().flush().unwrap();
    }
}
