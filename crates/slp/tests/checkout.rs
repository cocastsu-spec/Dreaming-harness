//! Real Git in disposable local directories. No network, existing workspace
//! mutation, live model, automatic task approval or role emulation claim.
use dreaming_slp::{checkout::*, sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Repo {
    root: PathBuf,
    main: PathBuf,
    git: PathBuf,
    base: String,
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Repo {
    fn new() -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let root = env::temp_dir().canonicalize().unwrap().join(format!(
            "dreaming proof %3A 目录 {}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let git = env::split_paths(&env::var_os("PATH").unwrap())
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(if cfg!(windows) { "git.exe" } else { "git" }))
            .find(|path| path.is_file())
            .unwrap()
            .canonicalize()
            .unwrap();
        fs::create_dir(&root).unwrap();
        let main = root.join("registered");
        fs::create_dir(&main).unwrap();
        let mut repo = Self {
            root,
            main,
            git,
            base: String::new(),
        };
        repo.run(&repo.main, &["init", "--template=", "-q", "-b", "main"]);
        repo.base = repo.commit(&repo.main, "seed", b"base\n");
        repo
    }
    fn raw(&self, dir: &Path, args: &[&str]) -> Vec<u8> {
        let mut cmd = Command::new(&self.git);
        cmd.current_dir(dir)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.autocrlf=false",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args);
        #[cfg(windows)]
        if let Some(root) = env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "Git fixture command failed: {args:?}");
        out.stdout
    }
    fn run(&self, dir: &Path, args: &[&str]) -> String {
        String::from_utf8(self.raw(dir, args))
            .unwrap()
            .trim_end()
            .into()
    }
    fn tree(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        self.run(
            &self.main,
            &[
                "worktree",
                "add",
                "-qb",
                name,
                &git_worktree_arg(&path).unwrap(),
                &self.base,
            ],
        );
        path
    }
    fn commit(&self, dir: &Path, name: &str, body: &[u8]) -> String {
        fs::write(dir.join(name), body).unwrap();
        self.run(dir, &["add", "--", name]);
        self.run(dir, &["commit", "-qm", "fixture"]);
        self.run(dir, &["rev-parse", "HEAD"])
    }
    fn scope<'a>(&'a self, path: &'a Path, branch: &'a str) -> Checkout<'a> {
        Checkout {
            executable: &self.git,
            repository: &self.main,
            worktree: path,
            branch: Some(branch),
            mission_id: "mission%3A",
            generation: 1,
            actor: "author",
            intent_id: "i-1",
        }
    }
}

#[test]
fn git_target_preserves_canonical_parent_and_rejects_ambiguous_paths() {
    let repo = Repo::new();
    let dest = repo.root.join("linked λ %3A");
    let arg = git_worktree_arg(&dest).unwrap();
    let rendered = Path::new(&arg);
    assert_eq!(
        rendered.parent().unwrap().canonicalize().unwrap(),
        repo.root
    );
    assert_eq!(rendered.file_name(), dest.file_name());
    assert_eq!(
        git_worktree_arg(Path::new("../alternate")),
        Err(ReadError::Scope)
    );
    #[cfg(windows)]
    {
        assert!(!arg.starts_with(r"\\?\"));
        assert_eq!(
            git_worktree_arg(&repo.root.join("name.")),
            Err(ReadError::Scope)
        );
        assert_eq!(
            git_worktree_arg(Path::new(r"\\.\C:\device")),
            Err(ReadError::Scope)
        );
    }
}

#[test]
fn captures_the_legacy_binary_patch_and_never_cleans_user_changes() {
    let repo = Repo::new();
    let worker = repo.tree("worker");
    let commit = repo.commit(&worker, "binary λ", b"\0\xff\r\n");
    let mut scope = repo.scope(&worker, "worker");
    let index = repo.run(&worker, &["rev-parse", "--git-path", "index"]);
    let before = fs::read(&index).unwrap();
    let proof = scope.capture(&repo.base, &commit).unwrap();
    assert_eq!(proof.parents, std::slice::from_ref(&repo.base));
    let patch = repo.raw(
        &repo.main,
        &[
            "diff",
            "--binary",
            "--full-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &repo.base,
            &commit,
            "--",
        ],
    );
    assert_eq!(proof.patch(), patch);
    let tree = repo.run(&worker, &["rev-parse", "HEAD^{tree}"]);
    let manifest = format!(
        r#"{{"schemaVersion":1,"baseCommit":"{}","commit":"{}","tree":"{}","patchDigest":"{}"}}"#,
        repo.base,
        commit,
        tree,
        sha256(&patch)
    );
    assert_eq!(proof.artifact.digest, sha256(manifest.as_bytes()));
    assert_eq!(fs::read(&index).unwrap(), before);
    scope.actor = "different";
    assert_ne!(
        scope.capture(&repo.base, &commit).unwrap().receipt,
        proof.receipt
    );
    scope.branch = Some("wrong");
    assert_eq!(
        scope.capture(&repo.base, &commit).err(),
        Some(ReadError::Changed)
    );
    scope.branch = Some("worker");
    assert_eq!(
        scope.capture(&repo.base, "HEAD").err(),
        Some(ReadError::Scope)
    );
    assert_eq!(
        scope.capture(&repo.base, &repo.base).err(),
        Some(ReadError::Changed)
    );
    fs::write(worker.join("keep me"), "owned").unwrap();
    assert_eq!(
        scope.capture(&repo.base, &commit).err(),
        Some(ReadError::Dirty)
    );
    assert_eq!(fs::read(worker.join("keep me")).unwrap(), b"owned");
    repo.run(&worker, &["add", "keep me"]);
    assert_eq!(
        scope.capture(&repo.base, &commit).err(),
        Some(ReadError::Dirty)
    );
    assert_eq!(fs::read(worker.join("keep me")).unwrap(), b"owned");
}

#[test]
fn staging_proves_both_accepted_heads_and_rejects_a_stale_digest_or_unmerged_head() {
    let repo = Repo::new();
    let left = repo.tree("left");
    let right = repo.tree("right");
    let stage = repo.tree("stage");
    let a = repo.commit(&left, "Left", b"A\n");
    let b = repo.commit(&right, "Right", b"B\n");
    let first = repo.scope(&left, "left").capture(&repo.base, &a).unwrap();
    let second = repo.scope(&right, "right").capture(&repo.base, &b).unwrap();
    let pins = BTreeMap::from([
        (
            "a".to_string(),
            Accepted {
                base_commit: &repo.base,
                artifact: &first.artifact,
            },
        ),
        (
            "b".to_string(),
            Accepted {
                base_commit: &repo.base,
                artifact: &second.artifact,
            },
        ),
    ]);
    let scope = repo.scope(&stage, "stage");
    repo.run(&stage, &["merge", "--no-ff", "-qm", "left", &a]);
    let only_left = repo.run(&stage, &["rev-parse", "HEAD"]);
    assert_eq!(
        scope.staging(&repo.base, &only_left, &pins).err(),
        Some(ReadError::MissingInput)
    );
    repo.run(&stage, &["merge", "--no-ff", "-qm", "right", &b]);
    let head = repo.run(&stage, &["rev-parse", "HEAD"]);
    let merged = scope.staging(&repo.base, &head, &pins).unwrap();
    assert_eq!(merged.parents, [only_left, b]);
    assert_eq!(merged.artifact.commit, head);
    assert_eq!(fs::read(stage.join("Left")).unwrap(), b"A\n");
    assert_eq!(fs::read(stage.join("Right")).unwrap(), b"B\n");
    let mut stale = first.artifact.clone();
    stale.digest = sha256(b"stale");
    let bad = BTreeMap::from([(
        "a".to_string(),
        Accepted {
            base_commit: &repo.base,
            artifact: &stale,
        },
    )]);
    assert_eq!(
        scope.staging(&repo.base, &head, &bad).err(),
        Some(ReadError::Changed)
    );
    assert_eq!(
        scope.staging(&repo.base, &head, &BTreeMap::new()).err(),
        Some(ReadError::MissingInput)
    );
    let other = Repo::new();
    assert_eq!(
        other
            .scope(&stage, "stage")
            .capture(&repo.base, &head)
            .err(),
        Some(ReadError::Scope)
    );
}

#[test]
fn detached_review_is_explicit_and_content_filter_configuration_is_refused() {
    let repo = Repo::new();
    let writer = repo.tree("writer");
    let head = repo.commit(&writer, "file", b"native bytes\n");
    let tree = repo.root.join("independent");
    repo.run(
        &repo.main,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &git_worktree_arg(&tree).unwrap(),
            &head,
        ],
    );
    let mut review = repo.scope(&tree, "writer");
    assert_eq!(
        review.capture(&repo.base, &head).err(),
        Some(ReadError::Changed)
    );
    review.branch = None;
    assert_eq!(
        review.capture(&repo.base, &head).unwrap().artifact,
        repo.scope(&writer, "writer")
            .capture(&repo.base, &head)
            .unwrap()
            .artifact
    );
    repo.run(&repo.main, &["config", "filter.sample.required", "false"]);
    assert_eq!(
        review.capture(&repo.base, &head).err(),
        Some(ReadError::Unsupported)
    );
}

#[path = "checkout/custody.rs"]
mod custody;
#[path = "checkout/turn_grant.rs"]
mod turn_grant;

fn merge_target<'a>(repo: &'a Repo, data: &'a Path) -> (mission::Repository<'a>, mission::Tree) {
    fs::create_dir(data).unwrap();
    let broker = mission::Repository {
        root: &repo.main,
        executable: &repo.git,
        data,
    };
    let tree = broker
        .tree(&format!("slp-{}", "b".repeat(64)), &repo.base, true)
        .unwrap();
    (broker, tree)
}

#[test]
fn mission_worktree_rechecks_late_prohibited_config_before_creation() {
    let repo = Repo::new();
    let data = repo.root.join("data");
    fs::create_dir(&data).unwrap();
    let broker = mission::Repository {
        root: &repo.main,
        executable: &repo.git,
        data: &data,
    };
    let admitted_head = broker.head().unwrap();
    assert_eq!(admitted_head, repo.base);

    // This is only a benign Boolean key. No filter command is configured,
    // and the fixture never launches a configured filter or touches live Git.
    repo.run(
        &repo.main,
        &["config", "--local", "filter.fixture.required", "false"],
    );
    let id = format!("slp-{}", "d".repeat(64));
    let branch = format!("dreaming/slp-{}", "d".repeat(32));
    let target = repo.root.join(format!("dreaming-slp-{}", "d".repeat(32)));
    assert_eq!(
        target.symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    let snapshot = || {
        (
            repo.raw(
                &repo.main,
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            ),
            repo.raw(&repo.main, &["worktree", "list", "--porcelain", "-z"]),
            repo.raw(&repo.main, &["rev-parse", "--verify", "HEAD"]),
            repo.raw(&repo.main, &["rev-parse", "HEAD^{tree}"]),
            fs::read(repo.main.join(".git/HEAD")).unwrap(),
            fs::read(repo.main.join(".git/index")).unwrap(),
            fs::read(repo.main.join("seed")).unwrap(),
            fs::read(repo.main.join(".git/config")).unwrap(),
        )
    };
    let before = snapshot();
    assert_eq!(
        broker.tree(&id, &admitted_head, true).err(),
        Some(ReadError::Unsupported)
    );
    assert_eq!(snapshot(), before);
    assert_eq!(
        target.symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );

    // With the prohibited fixture key removed, the original admitted
    // commit can create this exact tree, without a new admission or reset.
    repo.run(
        &repo.main,
        &["config", "--local", "--unset", "filter.fixture.required"],
    );
    let tree = broker.tree(&id, &admitted_head, true).unwrap();
    assert_eq!(tree.path, target);
    assert_eq!(tree.branch, branch);
    assert_eq!(repo.run(&tree.path, &["rev-parse", "HEAD"]), admitted_head);
    assert_eq!(fs::read(tree.path.join("seed")).unwrap(), b"base\n");
    assert_eq!(repo.run(&repo.main, &["rev-parse", "HEAD"]), repo.base);
}

#[test]
fn later_conflict_or_invalid_input_never_installs_the_first_merge() {
    let repo = Repo::new();
    let left = repo.commit(&repo.tree("left"), "seed", b"left\n");
    let right = repo.commit(&repo.tree("right"), "seed", b"right\n");
    let data = repo.root.join("data");
    let (broker, tree) = merge_target(&repo, &data);
    let index = repo.run(&tree.path, &["rev-parse", "--git-path", "index"]);
    let before = fs::read(&index).unwrap();
    for (last, error) in [(right, ReadError::Git), ("HEAD".into(), ReadError::Scope)] {
        assert_eq!(broker.merge(&tree, &[left.clone(), last]), Err(error));
        assert_eq!(repo.run(&tree.path, &["rev-parse", "HEAD"]), repo.base);
        assert_eq!(fs::read(&index).unwrap(), before);
        assert_eq!(fs::read(tree.path.join("seed")).unwrap(), b"base\n");
        let marker = repo.run(&tree.path, &["rev-parse", "--git-path", "MERGE_HEAD"]);
        assert!(!Path::new(&marker).exists());
    }
}

#[test]
fn clean_merge_keeps_ordered_parents_and_skips_duplicate_ancestors() {
    let repo = Repo::new();
    let left = repo.commit(&repo.tree("left"), "left", b"left\n");
    let right = repo.commit(&repo.tree("right"), "right", b"right\n");
    let data = repo.root.join("data");
    let (broker, tree) = merge_target(&repo, &data);
    let head = broker
        .merge(&tree, &[left.clone(), right.clone(), left.clone()])
        .unwrap();
    let proof = repo
        .scope(&tree.path, &tree.branch)
        .capture(&repo.base, &head)
        .unwrap();
    assert_eq!(proof.parents[1], right);
    assert_eq!(repo.run(&tree.path, &["rev-parse", "HEAD^1^2"]), left);
    assert_eq!(repo.run(&tree.path, &["rev-parse", "HEAD^1^1"]), repo.base);
    assert_eq!(
        repo.run(&tree.path, &["log", "-1", "--format=%an <%ae> %s"]),
        "Dreaming SLP <slp@localhost> Integrate verified SLP input"
    );
    assert_eq!(fs::read(tree.path.join("left")).unwrap(), b"left\n");
    assert_eq!(fs::read(tree.path.join("right")).unwrap(), b"right\n");
    assert_eq!(repo.run(&repo.main, &["rev-parse", "HEAD"]), repo.base);
}

#[test]
fn merge_rechecks_dirty_worktree_index_and_clean_head_change_after_registration() {
    let repo = Repo::new();
    let input = repo.commit(&repo.tree("input"), "incoming", b"input\n");
    let data = repo.root.join("data");
    let (broker, tree) = merge_target(&repo, &data);
    let attempt = || broker.merge(&tree, std::slice::from_ref(&input));
    fs::write(tree.path.join("seed"), b"mine\n").unwrap();
    assert_eq!(attempt(), Err(ReadError::Dirty));
    repo.run(&tree.path, &["add", "seed"]);
    assert_eq!(attempt(), Err(ReadError::Dirty));
    let other = repo.commit(&tree.path, "seed", b"mine\n");
    assert_eq!(attempt(), Err(ReadError::Changed));
    assert_eq!(repo.run(&tree.path, &["rev-parse", "HEAD"]), other);
    assert_eq!(fs::read(tree.path.join("seed")).unwrap(), b"mine\n");
    assert!(!tree.path.join("incoming").exists());
}

#[test]
fn merge_does_not_overwrite_local_ignored_files() {
    let repo = Repo::new();
    let input = repo.commit(&repo.tree("input"), "local", b"incoming\n");
    let data = repo.root.join("data");
    let (broker, tree) = merge_target(&repo, &data);
    fs::create_dir_all(repo.main.join(".git/info")).unwrap();
    fs::write(repo.main.join(".git/info/exclude"), b"local\n").unwrap();
    fs::write(tree.path.join("local"), b"mine\n").unwrap();
    assert_eq!(broker.merge(&tree, &[input]), Err(ReadError::Git));
    assert_eq!(repo.run(&tree.path, &["rev-parse", "HEAD"]), repo.base);
    assert_eq!(fs::read(tree.path.join("local")).unwrap(), b"mine\n");
}

#[test]
fn mission_edits_preserve_crlf_without_accepting_lone_carriage_returns() {
    let repo = Repo::new();
    repo.commit(&repo.main, "invalid.txt", b"one\rtwo\n");
    let base = repo.commit(&repo.main, "sample.txt", b"seed\r\nsecond\r\n");
    let data = repo.root.join("data");
    fs::create_dir(&data).unwrap();
    let broker = mission::Repository {
        root: &repo.main,
        executable: &repo.git,
        data: &data,
    };
    let allowed = "tracked:sample.txt";
    assert_eq!(
        broker.files(&base, ["tracked:invalid.txt"].into_iter()),
        Err(ReadError::Unsupported)
    );
    let before = broker.files(&base, [allowed].into_iter()).unwrap();
    let tree = broker
        .tree(&format!("slp-{}", "a".repeat(64)), &base, true)
        .unwrap();
    let edits = |body: &str| BTreeMap::from([("sample.txt".to_owned(), body.to_owned())]);
    assert_eq!(
        broker.edit(&tree, &base, &before, &edits("wrong\rline\n")),
        Err(ReadError::Scope)
    );
    let head = broker
        .edit(&tree, &base, &before, &edits("first\nsecond\r\nthird\n"))
        .unwrap();
    assert_eq!(
        repo.raw(&tree.path, &["show", "HEAD:sample.txt"]),
        b"first\r\nsecond\r\nthird\r\n"
    );
    assert_eq!(
        repo.raw(&repo.main, &["show", "HEAD:sample.txt"]),
        b"seed\r\nsecond\r\n"
    );
    let check = repo
        .scope(&tree.path, &tree.branch)
        .capture(&base, &head)
        .unwrap();
    let criterion = dreaming_slp::Criterion {
        id: "one".into(),
        oracle: allowed.into(),
        expected: "third".into(),
    };
    broker
        .check(
            &base,
            &check.artifact,
            &criterion,
            &broker.files(&head, [allowed].into_iter()).unwrap(),
        )
        .unwrap();
}

fn assert_merge_preserves_locked_tree(lock: &str) {
    let repo = Repo::new();
    let input = repo.commit(&repo.tree("input"), "seed", b"incoming\n");
    let data = repo.root.join("data");
    let (broker, tree) = merge_target(&repo, &data);
    let branch_lock = format!("refs/heads/{}.lock", tree.branch);
    let git_path = |name: &str| {
        PathBuf::from(repo.run(
            &tree.path,
            &["rev-parse", "--path-format=absolute", "--git-path", name],
        ))
    };
    let path = git_path(if lock == "branch" { &branch_lock } else { lock });
    let index = git_path("index");
    let before = fs::read(&index).unwrap();
    fs::write(&path, b"held\n").unwrap();
    assert_eq!(
        broker.merge(&tree, std::slice::from_ref(&input)),
        Err(ReadError::Git)
    );
    // Inspect the index before running any command which might refresh it.
    let same_index = fs::read(&index).unwrap() == before;
    let same_bytes = fs::read(tree.path.join("seed")).unwrap() == b"base\n";
    let same_head = repo.run(&tree.path, &["rev-parse", "HEAD"]) == repo.base;
    assert_eq!((same_index, same_bytes, same_head), (true, true, true));
    assert_eq!(fs::read(&path).unwrap(), b"held\n");
    assert!(!git_path("MERGE_HEAD").exists());
    assert_eq!(fs::read(repo.main.join("seed")).unwrap(), b"base\n");
    assert_eq!(repo.run(&repo.main, &["rev-parse", "HEAD"]), repo.base);
    // Only the test owner releases its own lock. The same input then succeeds.
    fs::remove_file(path).unwrap();
    let installed = broker.merge(&tree, &[input]).unwrap();
    assert_eq!(repo.run(&tree.path, &["rev-parse", "HEAD"]), installed);
    assert_eq!(fs::read(tree.path.join("seed")).unwrap(), b"incoming\n");
}

#[test]
fn merge_preserves_prelocked_branch() {
    assert_merge_preserves_locked_tree("branch");
}

#[test]
fn merge_preserves_prelocked_private_head() {
    assert_merge_preserves_locked_tree("HEAD.lock");
}

#[test]
fn merge_preserves_prelocked_private_index() {
    assert_merge_preserves_locked_tree("index.lock");
}

#[path = "checkout/coordination_evidence.rs"]
mod coordination_evidence;

#[cfg(target_os = "linux")]
#[path = "checkout/local_worktree_selection.rs"]
mod local_worktree_selection;

#[cfg(target_os = "linux")]
#[test]
fn named_base_id_cannot_cross_repos_with_identical_branch_and_oid() {
    let a = Repo::new();
    let b = Repo::new();
    let name = "fixture/shared";
    let oid = a.base.as_str();

    // Import the actual seed commit bytes into B without a remote. The fixture
    // seed tree already exists in B; do not rely on two commit times matching.
    let seed = b.root.join("seed-commit");
    fs::write(&seed, a.raw(&a.main, &["cat-file", "commit", oid])).unwrap();
    assert_eq!(
        b.run(
            &b.main,
            &["hash-object", "-t", "commit", "-w", "--", seed.to_str().unwrap()],
        ),
        oid
    );
    for repo in [&a, &b] {
        repo.run(&repo.main, &["branch", name, oid]);
        assert_eq!(
            repo.run(&repo.main, &["rev-parse", "refs/heads/fixture/shared"]),
            oid
        );
    }

    let id_for = |repo: &Repo| {
        let inventory = Inventory::inspect(&repo.git, &repo.main).unwrap();
        let inventory = serde_json::to_value(inventory).unwrap();
        assert_eq!(inventory["canCreateWorktree"], true);
        let row = inventory["localBases"]["branches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["label"] == name)
            .unwrap();
        assert_eq!(row["commit"], oid);
        row["id"].as_str().unwrap().to_owned()
    };
    let a_id = id_for(&a);
    let b_id = id_for(&b);
    assert_ne!(a_id, b_id);

    let data = b.root.join("test-data");
    fs::create_dir(&data).unwrap();
    let capture = |repo: &Repo| {
        (
            repo.raw(&repo.main, &["for-each-ref"]),
            repo.raw(&repo.main, &["worktree", "list", "--porcelain", "-z"]),
            fs::read(repo.main.join(".git/HEAD")).unwrap(),
            fs::read(repo.main.join(".git/index")).unwrap(),
            fs::read(repo.main.join("seed")).unwrap(),
            fs::read_dir(&repo.root)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>(),
        )
    };
    let before = (capture(&a), capture(&b));

    assert_eq!(
        LinkedOptions::inspect_from(
            &b.git,
            &b.main,
            &data,
            Some("00000000-0000-4000-8000-000000000047"),
            Some(oid),
            Some(&a_id),
        )
        .err(),
        Some(ReadError::Changed)
    );
    assert_eq!((capture(&a), capture(&b)), before);
}
