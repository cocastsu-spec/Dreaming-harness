#![cfg(target_os = "linux")]

use dreaming_slp::checkout::Inventory;
use dreaming_user_pty::*;
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::{self, Command},
    thread,
    time::{Duration, Instant},
};

struct Repo {
    _temp: tempfile::TempDir,
    git: PathBuf,
    main: PathBuf,
    child: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let git = env::split_paths(&env::var_os("PATH").unwrap())
            .map(|p| p.join("git"))
            .find(|p| p.is_file())
            .unwrap()
            .canonicalize()
            .unwrap();
        let repo = Self {
            _temp: temp,
            git,
            main: root.join("main"),
            child: root.join("child worktree ư"),
        };
        fs::create_dir(&repo.main).unwrap();
        repo.run(&["init", "--template=", "-qb", "main"]);
        repo.run(&["commit", "--allow-empty", "-qm", "fixture"]);
        repo.run(&[
            "worktree",
            "add",
            "-qb",
            "child",
            repo.child.to_str().unwrap(),
        ]);
        fs::write(repo.main.join("local-marker"), "PRIMARY").unwrap();
        fs::write(repo.child.join("local-marker"), "LINKED").unwrap();
        repo
    }
    fn run(&self, args: &[&str]) {
        let status = Command::new(&self.git)
            .current_dir(&self.main)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }
    fn ids(&self) -> (String, String) {
        let rows =
            serde_json::to_value(Inventory::inspect(&self.git, &self.main).unwrap()).unwrap();
        (
            rows["primary"]["id"].as_str().unwrap().to_owned(),
            rows["linked"][0]["id"].as_str().unwrap().to_owned(),
        )
    }
    fn owner(&self) -> OwnerTerminals {
        OwnerTerminals::new(
            self.git.clone(),
            self.main.clone(),
            env::current_exe().unwrap().canonicalize().unwrap(),
            ["--ignored", "--exact", "local_fixture", "--nocapture"]
                .into_iter()
                .map(Into::into)
                .collect(),
        )
        .unwrap()
    }
}

fn start(owner: &mut OwnerTerminals, id: &str) -> TerminalSessionId {
    let pending = owner.preview_worktree(id).unwrap();
    owner
        .start_from_native_action(pending, PtySize::default())
        .unwrap()
}

fn receive(owner: &mut OwnerTerminals, id: &TerminalSessionId, marker: &str) -> String {
    let at = Instant::now() + Duration::from_secs(3);
    let mut out = Vec::new();
    while Instant::now() < at {
        match owner.read(id, 1024, at).unwrap() {
            PtyRead::Bytes(bytes) => out.extend(bytes),
            PtyRead::TimedOut => {}
            PtyRead::Eof => panic!("fixture ended without marker"),
        }
        assert!(out.len() < 8192);
        if let Some(line) = String::from_utf8_lossy(&out)
            .lines()
            .find(|line| line.contains(marker))
        {
            // Only a whole marker line is valid, never a prefix or an echo.
            if out.ends_with(b"\n") {
                return line.to_owned();
            }
        }
    }
    panic!("marker absent: {}", String::from_utf8_lossy(&out))
}

fn pid(line: &str) -> u32 {
    line.split(':').next_back().unwrap().parse().unwrap()
}

fn gone(pid: u32) {
    let status = format!("/proc/{pid}");
    let due = Instant::now() + Duration::from_secs(3);
    while Path::new(&status).exists() && Instant::now() < due {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!Path::new(&status).exists());
}

fn send(owner: &mut OwnerTerminals, id: &TerminalSessionId) -> io::Result<InputReceipt> {
    owner.input(id, b"ping\n", Instant::now() + Duration::from_secs(2))
}

#[test]
fn real_switch_keeps_two_original_ptys_and_foreign_input_does_not_close_them() {
    let repo = Repo::new();
    let (primary, linked) = repo.ids();
    let mut window = repo.owner();
    let mut foreign = repo.owner();
    let preview = foreign.preview_worktree(&linked).unwrap();
    assert!(window
        .start_from_native_action(preview, PtySize::default())
        .is_err());

    let p = start(&mut window, &primary);
    let p_pid = pid(&receive(&mut window, &p, "READY:PRIMARY:"));
    let l = start(&mut window, &linked);
    let l_pid = pid(&receive(&mut window, &l, "READY:LINKED:"));
    assert_ne!(p_pid, l_pid);
    assert!(send(&mut window, &p).is_err());
    assert!(send(&mut foreign, &l).is_err());
    assert!(foreign.close(&l).is_err());
    assert_eq!(send(&mut window, &l).unwrap().end, InputEnd::Complete);
    assert_eq!(pid(&receive(&mut window, &l, "ACK:LINKED:")), l_pid);

    window.activate(&p).unwrap();
    assert!(send(&mut window, &l).is_err());
    assert_eq!(send(&mut window, &p).unwrap().end, InputEnd::Complete);
    assert_eq!(pid(&receive(&mut window, &p, "ACK:PRIMARY:")), p_pid);
    assert!(window.close(&l).unwrap().is_some());
    gone(l_pid);
    assert!(window.activate(&l).is_err());
    send(&mut window, &p).unwrap();
    assert_eq!(pid(&receive(&mut window, &p, "ACK:PRIMARY:")), p_pid);
    drop(window);
    gone(p_pid);
}

#[test]
fn rebind_kills_sessions_rejects_pending_and_revoke_is_permanent() {
    let repo = Repo::new();
    let (primary, linked) = repo.ids();
    let mut window = repo.owner();
    let p = start(&mut window, &primary);
    let first = pid(&receive(&mut window, &p, "READY:PRIMARY:"));
    let superseded = window.preview_worktree(&primary).unwrap();
    let pending = window.preview_worktree(&linked).unwrap();
    assert_eq!(
        window
            .start_from_native_action(superseded, PtySize::default())
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(window.rebind(repo.main.clone()).closed, 1);
    gone(first);
    assert!(window
        .start_from_native_action(pending, PtySize::default())
        .is_err());
    assert!(send(&mut window, &p).is_err());

    let l = start(&mut window, &linked);
    let second = pid(&receive(&mut window, &l, "READY:LINKED:"));
    let pending = window.preview_worktree(&primary).unwrap();
    assert_eq!(window.revoke().closed, 1);
    gone(second);
    assert!(send(&mut window, &l).is_err());
    assert_eq!(window.rebind(repo.main.clone()).closed, 0);
    assert!(window.preview_worktree(&primary).is_err());
    assert!(window
        .start_from_native_action(pending, PtySize::default())
        .is_err());
}

#[test]
fn locked_worktree_is_fenced_before_any_input() {
    let repo = Repo::new();
    let (_, linked) = repo.ids();
    let mut window = repo.owner();
    let l = start(&mut window, &linked);
    let child = pid(&receive(&mut window, &l, "READY:LINKED:"));
    repo.run(&["worktree", "lock", repo.child.to_str().unwrap()]);
    assert!(send(&mut window, &l).is_err());
    gone(child);
    assert!(window.activate(&l).is_err());
}

fn check_cwd(window: &mut OwnerTerminals, id: &TerminalSessionId, expected: &Path, pid: u32) {
    let result = window
        .input(id, b"where\n", Instant::now() + Duration::from_secs(2))
        .unwrap();
    assert_eq!((result.accepted, result.end), (6, InputEnd::Complete));
    assert_eq!(
        receive(window, id, "CWD:"),
        format!("CWD:{}:{pid}", expected.display())
    );
}

// Registration can change legitimately while a PTY is open. The old handle
// must not follow the directory; only a new, explicit selection may use it.
#[test]
fn moving_running_linked_worktree_retires_only_its_old_session() {
    let repo = Repo::new();
    let (primary, linked) = repo.ids();
    let mut window = repo.owner();
    let b = start(&mut window, &primary);
    let b_pid = pid(&receive(&mut window, &b, "READY:PRIMARY:"));
    let old_a = start(&mut window, &linked);
    let old_pid = pid(&receive(&mut window, &old_a, "READY:LINKED:"));
    assert_ne!(b_pid, old_pid);
    let old_preview = window.preview_worktree(&linked).unwrap();
    // An accepted write to the old process is not a permit to read after move.
    assert_eq!(send(&mut window, &old_a).unwrap().end, InputEnd::Complete);
    let moved = repo.child.with_file_name("moved worktree ư");
    repo.run(&[
        "worktree",
        "move",
        "--",
        repo.child.to_str().unwrap(),
        moved.to_str().unwrap(),
    ]);
    assert!(!repo.child.exists() && moved.is_dir());

    assert_eq!(
        window
            .read(&old_a, 1024, Instant::now() + Duration::from_secs(1))
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied,
    );
    gone(old_pid);
    assert_eq!(
        window
            .start_from_native_action(old_preview, PtySize::default())
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(send(&mut window, &old_a).is_err());

    window.activate(&b).unwrap();
    check_cwd(&mut window, &b, &repo.main, b_pid);
    let (_, fresh_linked) = repo.ids();
    let fresh_a = start(&mut window, &fresh_linked);
    let fresh_pid = pid(&receive(&mut window, &fresh_a, "READY:LINKED:"));
    assert!(send(&mut window, &old_a).is_err());
    check_cwd(&mut window, &fresh_a, &moved, fresh_pid);
    assert!(window.close(&fresh_a).unwrap().is_some());
    gone(fresh_pid);
    window.activate(&b).unwrap();
    assert_eq!(send(&mut window, &b).unwrap().end, InputEnd::Complete);
    assert_eq!(
        receive(&mut window, &b, "ACK:PRIMARY:"),
        format!("ACK:PRIMARY:{b_pid}")
    );
    assert!(window.close(&b).unwrap().is_some());
    gone(b_pid);
}

#[test]
#[ignore = "only spawned through the fixed test host"]
fn local_fixture() {
    if unsafe { libc::isatty(0) } != 1 {
        return;
    }
    let marker = fs::read_to_string("local-marker").unwrap();
    assert!(matches!(marker.as_str(), "PRIMARY" | "LINKED"));
    let pid = process::id();
    println!("READY:{marker}:{pid}");
    for line in io::stdin().lock().lines() {
        match line.as_deref() {
            Ok("ping") => println!("ACK:{marker}:{pid}"),
            Ok("where") => println!("CWD:{}:{pid}", env::current_dir().unwrap().display()),
            _ => break,
        }
        io::stdout().flush().unwrap();
    }
}
