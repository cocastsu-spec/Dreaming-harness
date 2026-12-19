use super::*;
#[cfg(target_os = "linux")]
use std::{fs, process::Command};

#[cfg(target_os = "linux")]
fn git(root: &Path, args: &[&str]) {
    let status = Command::new("/usr/bin/git")
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(root)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success());
}
#[cfg(target_os = "linux")]
fn setup() -> (tempfile::TempDir, tempfile::TempDir) {
    let p = tempfile::tempdir().unwrap();
    let root = p.path();
    git(root, &["init", "-q", "--template=", "-b", "fixture-main"]);
    for f in ["README.md", "price.py", "old"] {
        fs::write(root.join(f), "initial\n").unwrap();
    }
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=QA",
            "commit",
            "-qm",
            "seed",
        ],
    );
    (p, tempfile::tempdir().unwrap())
}

#[test]
#[cfg(target_os = "linux")]
fn measured_staged_unstaged_and_untracked_without_writes() {
    let (p, d) = setup();
    let root = p.path();
    assert_eq!(
        inspect(root, d.path()).unwrap(),
        json!({
            "files": [], "omitted": 0,
            "repository": {"headKind": "attached", "branch": "fixture-main", "dirty": false}
        })
    );
    fs::write(root.join("price.py"), "staged\n").unwrap();
    git(root, &["add", "price.py"]);
    fs::write(root.join("price.py"), "edited again\n").unwrap();
    fs::remove_file(root.join("old")).unwrap();
    fs::write(root.join("new β.json"), "private material").unwrap();
    fs::write(root.join(".env"), "private material").unwrap();
    let idx = root.join(".git/index");
    let before = fs::read(&idx).unwrap();
    let view = inspect(root, d.path()).unwrap();
    assert_eq!(
        view,
        json!({"files":[
        {"path":"old","index":"unchanged","worktree":"deleted"},
        {"path":"price.py","index":"modified","worktree":"modified"},
        {"path":"new β.json","index":"unchanged","worktree":"untracked"}
        ],"omitted":1,
          "repository": {"headKind": "attached", "branch": "fixture-main", "dirty": true}
        })
    );
    assert_eq!(before, fs::read(&idx).unwrap());
    assert!(!root.join(".git/index.lock").exists());
}

#[test]
#[cfg(target_os = "linux")]
fn reports_branch_kind_without_changing_source_head_index_or_files() {
    let (p, d) = setup();
    let root = p.path();
    let original = |path: &str| fs::read(root.join(path)).unwrap();
    let view = || {
        let before = (
            original(".git/HEAD"),
            original(".git/index"),
            original("README.md"),
        );
        let view = inspect(root, d.path()).unwrap();
        assert_eq!(
            before,
            (
                original(".git/HEAD"),
                original(".git/index"),
                original("README.md")
            )
        );
        assert!(!root.join(".git/index.lock").exists());
        assert!(!d.path().read_dir().unwrap().any(|e| e.is_ok()));
        view
    };

    assert_eq!(
        view()["repository"],
        json!({
            "headKind": "attached", "branch": "fixture-main", "dirty": false
        })
    );
    git(root, &["switch", "-qc", "nested/feature"]);
    assert_eq!(
        view()["repository"],
        json!({
            "headKind": "attached", "branch": "nested/feature", "dirty": false
        })
    );
    git(root, &["switch", "--detach", "-q", "HEAD"]);
    assert_eq!(
        view()["repository"],
        json!({
            "headKind": "detached", "branch": null, "dirty": false
        })
    );

    // One local-only label is withheld; the raw status still reports dirt.
    git(root, &["switch", "-qc", "internal/token-review"]);
    fs::write(root.join(".env"), "fixture-only").unwrap();
    assert_eq!(
        view(),
        json!({
            "files": [], "omitted": 1,
            "repository": {"headKind": "attached", "branch": null, "dirty": true}
        })
    );
}

#[test]
fn suppress_unsafe_labels_coalesce_replacements_and_bound_the_view() {
    let mut input =
        b"D  one\0?? one\0?? bad\nname\0?? .env.production\0?? ../a\0?? /root\0?? a.pem\0".to_vec();
    for i in 0..64 {
        input.extend(format!("?? src/{i}.rs\0").as_bytes());
    }
    let view = report(&input).unwrap();
    assert_eq!(view["files"].as_array().unwrap().len(), 64);
    assert_eq!(
        view["files"][0],
        json!({"index":"deleted","worktree":"untracked","path":"one"})
    );
    assert_eq!(view["omitted"], 6);
    for bad in [
        b"?? name".as_slice(),
        b"\0",
        b" M a\0\0 M b\0",
        b"?? a\0?? a\0",
        b"R  old\0new\0",
    ] {
        assert!(report(bad).is_none());
    }
    assert_eq!(
        report(b"UU demo\0").unwrap()["files"][0]["index"],
        "conflict"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn cannot_run_project_callback_or_follow_external_metadata() {
    use std::os::unix::fs::symlink;
    let (p, d) = setup();
    let root = p.path();
    let config = root.join(".git/config");
    let original = fs::read_to_string(&config).unwrap();
    let attrs = root.join(".gitattributes");
    fs::write(&attrs, "*.py filter=sentinel\n").unwrap();
    fs::write(root.join("price.py"), "changed\n").unwrap();
    let flag = root.join("should-not-run");
    for extra in [
        "[filter \"sentinel\"]\n clean = touch should-not-run\n",
        "[core]\n fsmonitor = touch should-not-run\n",
        "[include]\n path = ../ignored\n",
        "[extensions]\n partialClone = origin\n",
    ] {
        fs::write(&config, format!("{original}\n{extra}")).unwrap();
        assert!(inspect(root, d.path()).is_err());
        assert!(!flag.exists());
    }
    fs::write(&config, &original).unwrap();
    let alt = root.join(".git/objects/info/alternates");
    fs::create_dir_all(alt.parent().unwrap()).unwrap();
    fs::write(&alt, b"").unwrap();
    assert!(inspect(root, d.path()).is_err());
    fs::remove_file(alt).unwrap();
    fs::remove_file(root.join("price.py")).unwrap();
    symlink(d.path(), root.join("price.py")).unwrap();
    assert!(inspect(root, d.path()).is_err());
    assert!(fs::read_dir(d.path()).unwrap().next().is_none());
}

#[test]
#[cfg(target_os = "linux")]
fn ordinary_unborn_and_ignored_are_not_partial_checks() {
    let p = tempfile::tempdir().unwrap();
    let d = tempfile::tempdir().unwrap();
    let root = p.path();
    assert!(inspect(root, d.path()).is_err());
    git(root, &["init", "-q", "--template=", "-b", "feature/new"]);
    let empty = inspect(root, d.path()).unwrap();
    assert_eq!(
        empty["repository"],
        json!({
            "headKind": "unborn", "branch": "feature/new", "dirty": false
        })
    );
    fs::write(root.join(".gitignore"), "ignore.txt\n").unwrap();
    fs::write(root.join("ignore.txt"), "skip\n").unwrap();
    let result = inspect(root, d.path()).unwrap();
    assert_eq!(result["files"].as_array().unwrap().len(), 1);
    assert_eq!(result["files"][0]["path"], ".gitignore");
    assert_eq!(
        result["repository"],
        json!({
            "headKind": "unborn", "branch": "feature/new", "dirty": true
        })
    );
    assert!(!root.join(".git/index").exists());
    git(root, &["add", ".gitignore"]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=QA",
            "commit",
            "-qm",
            "ignore",
        ],
    );
    let ignored_only = inspect(root, d.path()).unwrap();
    assert_eq!(
        ignored_only,
        json!({
            "files": [], "omitted": 0,
            "repository": {"headKind": "attached", "branch": "feature/new", "dirty": false}
        })
    );
}

#[cfg(target_os = "linux")]
#[test]
fn metadata_gone_on_success_and_failure() {
    let (p, _) = setup();
    let scratch = tempfile::tempdir().unwrap();
    let read = || {
        let result = repository::read(p.path(), Path::new("/usr/bin/git"), scratch.path());
        assert!(
            fs::read_dir(scratch.path()).unwrap().next().is_none(),
            "retained observation metadata"
        );
        result
    };
    assert!(read().is_some());
    fs::write(p.path().join(".git/config"), "[include]\npath = nowhere\n").unwrap();
    assert!(read().is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn valid_packed_refs_are_supported_and_damaged_ones_never_report_clean() {
    let (p, d) = setup();
    let root = p.path();
    git(root, &["pack-refs", "--all", "--prune"]);
    let file = root.join(".git/packed-refs");
    let ok = fs::read_to_string(&file).unwrap();
    let entry = ok.lines().find(|line| !line.starts_with('#')).unwrap();
    let (hash, name) = entry.split_once(' ').unwrap();
    assert_eq!(
        inspect(root, d.path()).unwrap(),
        json!({
            "files": [], "omitted": 0,
            "repository": {"headKind": "attached", "branch": "fixture-main", "dirty": false}
        })
    );
    for bad in [
        format!("damaged {name}\n"),
        format!("{ok}{entry}\n"),
        format!("{} {name}\n", "0".repeat(40)),
        format!("{hash} refs/heads/bad..branch\n"),
        format!("{entry}\n^malformed\n"),
        format!("{entry}\n{hash} refs/heads/cut-off"),
    ] {
        fs::write(&file, bad).unwrap();
        assert!(
            inspect(root, d.path()).is_err(),
            "damaged refs must not be shown as a fresh worktree"
        );
    }
}

#[test]
#[cfg(target_os = "linux")]
fn identity_tracks_branch_and_tip_not_working_or_index_edits() {
    fn host_only<T: Send + Sync + Eq>() {}
    host_only::<Identity>();
    let (p, _) = setup();
    let root = p.path();
    let original = identity(root).unwrap();
    fs::write(root.join("price.py"), b"edited").unwrap();
    assert!(identity(root).unwrap() == original);
    git(root, &["add", "price.py"]);
    assert!(identity(root).unwrap() == original);

    git(root, &["switch", "-qc", "other-branch"]);
    let branch = identity(root).unwrap();
    assert!(branch != original);
    git(
        root,
        &[
            "-c",
            "user.name=QA",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "advance",
        ],
    );
    let tip = identity(root).unwrap();
    assert!(branch != tip);

    let config = root.join(".git/config");
    let mut bytes = fs::read(&config).unwrap();
    bytes.extend(b"\n# same inode, changed config\n");
    fs::write(&config, bytes).unwrap();
    assert!(identity(root).unwrap() != tip);
}

#[test]
#[cfg(target_os = "linux")]
fn identity_rejects_lexical_reuse_of_metadata_or_linked_root() {
    use std::os::unix::fs::symlink;
    let (p, _) = setup();
    let root = p.path();
    let git = root.join(".git");
    for component in ["objects", "refs", "config", "HEAD", ""] {
        let before = identity(root).unwrap();
        let path = git.join(component);
        let moved = root.join(format!("saved-{component}"));
        fs::rename(&path, &moved).unwrap();
        if moved.is_dir() {
            // The directory itself changes, but its entire contents do not.
            fs::create_dir(&path).unwrap();
            for child in fs::read_dir(&moved).unwrap() {
                let child = child.unwrap();
                fs::rename(child.path(), path.join(child.file_name())).unwrap();
            }
        } else {
            fs::copy(&moved, &path).unwrap();
        }
        assert!(identity(root).unwrap() != before, "reused {component}");
    }
    let moved = root.join("actual-git");
    fs::rename(&git, &moved).unwrap();
    symlink(&moved, &git).unwrap();
    assert!(identity(root).is_none());
}

#[test]
#[cfg(target_os = "linux")]
fn identity_requires_stable_canonical_metadata_even_for_detached_head() {
    let (p, _) = setup();
    let root = p.path();
    let current = identity(root).unwrap();
    git(root, &["switch", "--detach", "-q", "HEAD"]);
    let detached = identity(root).unwrap();
    assert!(current != detached);
    assert!(identity(root).unwrap() == detached);
    fs::write(root.join(".git/HEAD.lock"), b"").unwrap();
    assert!(identity(root).is_none());
}

#[test]
fn keep_every_unmerged_index_state_without_disclosing_filtered_paths() {
    for xy in ["DD", "AU", "UD", "UA", "DU", "AA", "UU"] {
        let raw = format!("{xy} conflict.rs\0{xy} .env\0");
        assert_eq!(
            report(raw.as_bytes()).unwrap(),
            json!({
                "files":[{"path":"conflict.rs","index":"conflict","worktree":"conflict","conflict":xy}],
                "omitted":1
            })
        );
    }
    for invalid in [b"UM name\0", b"MU name\0", b"U  name\0", b" U name\0"] {
        assert!(report(invalid).is_none());
    }
}

#[test]
#[cfg(target_os = "linux")]
fn preserve_real_unmerged_states_through_merge_and_rebase() {
    for rebase in [false, true] {
        let (p, d) = setup();
        let root = p.path();
        git(root, &["config", "user.email", "test@example.invalid"]);
        git(root, &["config", "user.name", "QA"]);
        git(root, &["switch", "-qc", "track-a"]);
        for path in ["README.md", ".env", "both.md"] {
            fs::write(root.join(path), "private-side-a\n").unwrap();
        }
        git(root, &["rm", "-q", "old"]);
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "left"]);
        git(root, &["switch", "-qc", "track-b", "HEAD^"]);
        for path in ["README.md", ".env", "both.md", "old"] {
            fs::write(root.join(path), "private-side-b\n").unwrap();
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "right"]);
        let result = Command::new("/usr/bin/git")
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(root)
            .args([if rebase { "rebase" } else { "merge" }, "track-a"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        let read = |p: &str| fs::read(root.join(p)).unwrap();
        let before = (read(".git/index"), read(".git/HEAD"), read("README.md"));
        let view = inspect(root, d.path()).unwrap();
        assert_eq!(view["omitted"], 1);
        let files = view["files"].as_array().unwrap();
        assert_eq!(files.len(), 3);
        for (path, xy) in [
            ("README.md", "UU"),
            ("both.md", "AA"),
            ("old", if rebase { "DU" } else { "UD" }),
        ] {
            let row = files.iter().find(|r| r["path"] == path).unwrap();
            assert_eq!(row["conflict"], xy);
        }
        assert!(!view.to_string().contains("private-side") && !view.to_string().contains(".env"));
        assert_eq!(
            before,
            (read(".git/index"), read(".git/HEAD"), read("README.md"))
        );
        assert!(!root.join(".git/index.lock").exists());
    }
}

#[test]
#[cfg(target_os = "linux")]
fn identical_index_replacement_during_status_rejects_only_that_observation() {
    use std::os::unix::fs::PermissionsExt;
    let (project, scratch) = setup();
    let wrapper_dir = tempfile::tempdir().unwrap();
    let wrapper = wrapper_dir.path().join("fixture-git");
    // Perform a normal atomic replacement in the disposable fixture, between
    // snapshots. Only the test supplies a wrapper; production resolves system Git.
    fs::write(
        &wrapper,
        b"#!/bin/sh\nset -eu\nfor arg do\n if [ \"$arg\" = status ]; then\n  i=\"$GIT_WORK_TREE/.git/index\"\n  /bin/cp -- \"$i\" \"$i.fixture-new\"\n  /bin/mv -- \"$i.fixture-new\" \"$i\"\n fi\ndone\nexec /usr/bin/git \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let root = project.path();
    let index = root.join(".git/index");
    let original = fs::read(&index).unwrap();
    let pin = same_file::Handle::from_path(&index).unwrap();
    let scan = |git: &Path| repository::read(root, git, scratch.path());
    assert!(scan(Path::new("/usr/bin/git")).is_some());
    assert!(scan(&wrapper).is_none());
    assert_ne!(pin, same_file::Handle::from_path(&index).unwrap());
    assert_eq!(original, fs::read(&index).unwrap());
    assert!(scratch.path().read_dir().unwrap().next().is_none());
    assert!(scan(Path::new("/usr/bin/git")).is_some());
}
