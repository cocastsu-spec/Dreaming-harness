//! Only Repo::new scratch repositories. No real workspace, shell or provider.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::Stdio,
    time::{Duration, Instant},
};

fn registration(repo: &Repo, branch: &str, lease: &str) -> Registration {
    Registration {
        owner: "owner".into(),
        project_id: "p".into(),
        task: "task-1".into(),
        generation: 2,
        worktree_id: format!("tree-{branch}"),
        lease_id: lease.into(),
        expires: Instant::now() + Duration::from_secs(60),
        executable: repo.git.clone(),
        repository: repo.main.clone(),
        worktree: repo.root.join(branch),
        branch: Some(branch.into()),
        head: repo.base.clone(),
    }
}

#[test]
fn independent_worktrees_with_scope_fence_and_exact_release() {
    let repo = Repo::new();
    repo.tree("a");
    repo.tree("b");
    let mut held = Custody::acquire(registration(&repo, "a", "l1")).unwrap();
    let mut peer = registration(&repo, "b", "l2");
    peer.task = "task-2".into();
    let mut other = Custody::acquire(peer).unwrap();
    assert_eq!(held.repository(), repo.main);
    assert_eq!(held.worktree_id(), "tree-a");
    assert_ne!(held.receipt(), other.receipt());
    for (owner, project, task, generation) in [
        ("wrong", "p", "task-1", 2),
        ("owner", "q", "task-1", 2),
        ("owner", "p", "task-2", 2),
        ("owner", "p", "task-1", 1),
    ] {
        assert!(!held.live(owner, project, task, generation));
        assert_eq!(
            held.verify(owner, project, task, generation),
            Err(CustodyError::Scope)
        );
        assert_eq!(
            held.release(owner, project, task, generation),
            Err(CustodyError::Scope)
        );
    }
    let mut alias = registration(&repo, "a", "contender");
    alias.worktree_id = "alias".into();
    alias.task = "other".into();
    assert_eq!(Custody::acquire(alias).err(), Some(CustodyError::Busy));
    assert!(held.live("owner", "p", "task-1", 2));
    held.verify("owner", "p", "task-1", 2).unwrap();
    held.release("owner", "p", "task-1", 2).unwrap();
    assert!(!held.live("owner", "p", "task-1", 2));
    assert_eq!(
        held.release("owner", "p", "task-1", 2),
        Err(CustodyError::Scope)
    );
    assert!(other.live("owner", "p", "task-2", 2));
    other.release("owner", "p", "task-2", 2).unwrap();
    let mut other_owner = registration(&repo, "a", "other");
    other_owner.owner = "wrong".into();
    assert_eq!(
        Custody::acquire(other_owner).err(),
        Some(CustodyError::Scope)
    );
    let mut stale = registration(&repo, "a", "older");
    stale.generation = 1;
    assert_eq!(Custody::acquire(stale).err(), Some(CustodyError::Scope));
    assert_eq!(
        Custody::acquire(registration(&repo, "a", "l1")).err(),
        Some(CustodyError::Scope)
    );
}

#[test]
fn registered_commit_and_clean_snapshot_are_verified_while_held() {
    let repo = Repo::new();
    let a = repo.tree("a");
    let mut foreign = registration(&repo, "a", "lease");
    let other = Repo::new();
    foreign.repository = other.main.clone();
    assert_eq!(Custody::acquire(foreign).err(), Some(CustodyError::Scope));
    let mut wrong_branch = registration(&repo, "a", "lease");
    wrong_branch.branch = None;
    assert_eq!(
        Custody::acquire(wrong_branch).err(),
        Some(CustodyError::Git(ReadError::Changed))
    );
    let mut expired = registration(&repo, "a", "lease");
    expired.expires = Instant::now();
    assert_eq!(Custody::acquire(expired).err(), Some(CustodyError::Expired));
    fs::write(a.join("notes"), b"preserve me").unwrap();
    assert_eq!(
        Custody::acquire(registration(&repo, "a", "lease")).err(),
        Some(CustodyError::Git(ReadError::Dirty))
    );
    assert_eq!(fs::read(a.join("notes")).unwrap(), b"preserve me");
    let new_head = repo.commit(&a, "notes", b"preserve me");
    let mut new = registration(&repo, "a", "live");
    new.head = new_head;
    let mut held = Custody::acquire(new).unwrap();
    fs::write(a.join("notes"), b"uncommitted").unwrap();
    assert_eq!(
        held.verify("owner", "p", "task-1", 2),
        Err(CustodyError::Git(ReadError::Dirty))
    );
    assert_eq!(fs::read(a.join("notes")).unwrap(), b"uncommitted");
    repo.commit(&a, "notes", b"uncommitted");
    assert_eq!(
        held.verify("owner", "p", "task-1", 2),
        Err(CustodyError::Git(ReadError::Changed))
    );
    held.release("owner", "p", "task-1", 2).unwrap();
}

#[test]
fn crash_cannot_auto_renew_or_retire_someone_elses_lease() {
    // The child exclusively creates the disposable fixture. No repository path
    // or executable is imported from a request. Exit without running drops.
    const CHILD: &str = "DREAMING_SYNTHETIC_CUSTODY_CHILD";
    const HEADER: &str = "custody-fixture:";
    if env::var_os(CHILD).is_some() {
        let repo = Repo::new();
        repo.tree("a");
        let held = Custody::acquire(registration(&repo, "a", "lease")).unwrap();
        let fields =
            serde_json::to_string(&(&repo.root, &repo.git, &repo.base, held.receipt())).unwrap();
        println!("{HEADER}{fields}");
        std::io::stdout().flush().unwrap();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        if line.trim() == "exit" {
            std::process::exit(0);
        }
        return;
    }
    let mut child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "custody::crash_cannot_auto_renew_or_retire_someone_elses_lease",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let fields = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .find_map(|line| line.split_once(HEADER).map(|(_, rest)| rest.to_owned()))
        .unwrap();
    let (root, git, base, receipt): (PathBuf, PathBuf, String, String) =
        serde_json::from_str(&fields).unwrap();
    assert_eq!(
        root.parent(),
        Some(env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("dreaming proof "));
    let repo = Repo {
        main: root.join("registered"),
        root,
        git,
        base,
    };
    let old = registration(&repo, "a", "lease");
    assert_eq!(old.expected_receipt().unwrap(), receipt);
    assert_eq!(
        Custody::acquire(registration(&repo, "a", "next")).err(),
        Some(CustodyError::Busy)
    );
    assert_eq!(Custody::reconcile(&old, &receipt), Err(CustodyError::Busy));
    child.stdin.take().unwrap().write_all(b"exit\n").unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(
        Custody::acquire(registration(&repo, "a", "next")).err(),
        Some(CustodyError::Uncertain)
    );
    assert_eq!(
        Custody::reconcile(&old, &sha256(b"unrelated")),
        Err(CustodyError::Scope)
    );
    let other = registration(&repo, "a", "next");
    assert_eq!(
        Custody::reconcile(&other, &receipt),
        Err(CustodyError::Scope)
    );
    Custody::reconcile(&old, &receipt).unwrap();
    assert_eq!(
        Custody::reconcile(&old, &receipt),
        Err(CustodyError::Uncertain)
    );
    let mut next = Custody::acquire(other).unwrap();
    assert_ne!(next.receipt(), receipt);
    next.release("owner", "p", "task-1", 2).unwrap();
}

#[test]
fn recovery_never_cleans_a_dirty_or_ambiguous_checkout() {
    let repo = Repo::new();
    let a = repo.tree("a");
    let held = Custody::acquire(registration(&repo, "a", "l1")).unwrap();
    let receipt = held.receipt().to_string();
    drop(held);
    fs::write(a.join("preserved"), b"private fixture").unwrap();
    assert_eq!(
        Custody::reconcile(&registration(&repo, "a", "l1"), &receipt),
        Err(CustodyError::Git(ReadError::Dirty))
    );
    assert_eq!(fs::read(a.join("preserved")).unwrap(), b"private fixture");

    let b = repo.tree("b");
    let admin = PathBuf::from(repo.run(&b, &["rev-parse", "--absolute-git-dir"]));
    let slot = admin.join("dreaming-custody-v1");
    fs::write(&slot, b"interrupted journal").unwrap();
    assert_eq!(
        Custody::acquire(registration(&repo, "b", "l2")).err(),
        Some(CustodyError::Uncertain)
    );
    assert_eq!(fs::read(&slot).unwrap(), b"interrupted journal");
}

#[cfg(unix)]
#[test]
fn refuses_replaced_or_redirected_slot() {
    use std::os::unix::fs::symlink;
    let repo = Repo::new();
    let a = repo.tree("a");
    let admin = PathBuf::from(repo.run(&a, &["rev-parse", "--absolute-git-dir"]));
    let slot = admin.join("dreaming-custody-v1");
    let mut held = Custody::acquire(registration(&repo, "a", "l1")).unwrap();
    let moved = admin.join("archived");
    fs::rename(&slot, &moved).unwrap();
    symlink(&moved, &slot).unwrap();
    assert!(!held.live("owner", "p", "task-1", 2));
    assert_eq!(
        held.release("owner", "p", "task-1", 2),
        Err(CustodyError::Uncertain)
    );
    assert_eq!(
        Custody::acquire(registration(&repo, "a", "l2")).err(),
        Some(CustodyError::Uncertain)
    );
}

#[test]
fn linked_registration_needs_a_reciprocal_git_identity_even_at_equal_head() {
    let repo = Repo::new();
    let a = repo.tree("a");
    let b = repo.tree("b");
    assert_eq!(
        repo.run(&a, &["rev-parse", "HEAD"]),
        repo.run(&b, &["rev-parse", "HEAD"])
    );
    fs::copy(b.join(".git"), a.join(".git")).unwrap();
    assert!(Custody::acquire(registration(&repo, "a", "first")).is_err());
    let mut actual = Custody::acquire(registration(&repo, "b", "peer")).unwrap();
    actual.release("owner", "p", "task-1", 2).unwrap();
}
