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
fn status_observes_directory_replaced_by_a_regular_file_without_writes() {
    let (project, scratch) = setup();
    let root = project.path();
    fs::create_dir(root.join("area")).unwrap();
    fs::write(root.join("area/notes.txt"), b"nested fixture\n").unwrap();
    git(root, &["add", "--", "area/notes.txt"]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=QA",
            "commit",
            "-qm",
            "nested fixture",
        ],
    );
    // Setup changes only this disposable fixture. Leave the index staged at
    // the committed nested path; the replacement is still untracked.
    fs::remove_file(root.join("area/notes.txt")).unwrap();
    fs::remove_dir(root.join("area")).unwrap();
    fs::write(root.join("area"), b"replacement fixture\n").unwrap();

    let snapshot = || {
        [
            ".git/HEAD",
            ".git/refs/heads/fixture-main",
            ".git/index",
            "README.md",
            "price.py",
            "old",
            "area",
        ]
        .map(|path| fs::read(root.join(path)).unwrap())
    };
    let before = snapshot();
    let oracle = Command::new("/usr/bin/git")
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "")
        .current_dir(root)
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=all",
            "--",
        ])
        .output()
        .unwrap();
    assert!(oracle.status.success() && oracle.stderr.is_empty());
    assert_eq!(oracle.stdout, b" D area/notes.txt\0?? area\0");
    assert_eq!(snapshot(), before);

    let view = inspect(root, scratch.path()).unwrap();
    assert_eq!(
        view,
        json!({
            "files": [
                {"path": "area/notes.txt", "index": "unchanged", "worktree": "deleted"},
                {"path": "area", "index": "unchanged", "worktree": "untracked"}
            ],
            "omitted": 0,
            "repository": {"headKind": "attached", "branch": "fixture-main", "dirty": true}
        })
    );
    assert_eq!(snapshot(), before);
    assert!(root.join("area").is_file());
    assert!(!root.join(".git/index.lock").exists());
    assert!(scratch.path().read_dir().unwrap().next().is_none());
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

fn policy_value(key: &str, value: &[u8]) -> Option<String> {
    let mut raw = format!("{key}\n").into_bytes();
    raw.extend_from_slice(value);
    raw.push(0);
    super::git::Git::policy_text(&raw)
}

#[test]
fn status_policy_canonicalizes_only_allowed_ascii_booleans() {
    let keys = ["core.autocrlf", "core.filemode", "core.ignorecase", "core.symlinks"];
    for key in keys {
        for (canonical, values) in [
            ("true", ["true", "TrUe", "yes", "YES", "on", "ON", "1"]),
            ("false", ["false", "FaLsE", "no", "NO", "off", "oFf", "0"]),
        ] {
            for value in values {
                assert_eq!(
                    policy_value(key, value.as_bytes()).unwrap(),
                    format!("[core]\n bare = false\n {} = {canonical}\n", &key[5..])
                );
            }
        }
        // An implicit value is already emitted by the old parser as true.
        assert_eq!(
            super::git::Git::policy_text(format!("{key}\0").as_bytes()).unwrap(),
            format!("[core]\n bare = false\n {} = true\n", &key[5..])
        );
    }
    assert_eq!(
        policy_value("core.autocrlf", b"input").unwrap(),
        "[core]\n bare = false\n autocrlf = input\n"
    );
    assert_eq!(
        super::git::Git::policy_text(
            b"core.filemode\nYES\0core.filemode\nOff\0core.untrackedcache\non\0"
        ).unwrap(),
        "[core]\n bare = false\n filemode = true\n filemode = false\n"
    );
}

#[test]
fn status_policy_refuses_malformed_scalars_and_preserves_existing_denials() {
    for key in ["core.autocrlf", "core.filemode", "core.ignorecase", "core.symlinks"] {
        for invalid in [
            b"".as_slice(), b" true", b"false ", b"+1", b"-1", b"01", b"00", b"2",
            b"-0", b"truthy", b"Input", b"yes\n fsmonitor = true", b"on\r",
            b"tr\0ue", b"true\0\0", "truе".as_bytes(), "ＴＲＵＥ".as_bytes(), b"\xff",
        ] {
            assert!(policy_value(key, invalid).is_none(), "{key}: {invalid:?}");
        }
    }
    for key in ["core.filemode", "core.ignorecase", "core.symlinks"] {
        assert!(policy_value(key, b"input").is_none());
    }
    for invalid in [b"no".as_slice(), b"off", b"0", b"FALSE", b"true", b"input"] {
        assert!(policy_value("core.bare", invalid).is_none());
    }
    assert_eq!(
        policy_value("core.bare", b"false").unwrap(),
        "[core]\n bare = false\n"
    );
    assert!(policy_value("core.repositoryformatversion", b"1").is_none());
    for key in [
        "include.path", "includeif.gitdir.path", "filter.fixture.clean",
        "extensions.partialclone", "submodule.fixture.path", "core.worktree",
        "core.hookspath", "core.fsmonitor", "core.attributesfile", "core.excludesfile",
        "core.sparsecheckout", "core.splitindex",
    ] {
        assert!(policy_value(key, b"no").is_none());
    }
    // A lookalike key must not become an allowed scalar; unrelated keys remain ignored.
    assert_eq!(
        policy_value("core.filemodeextra", b"yes").unwrap(),
        "[core]\n bare = false\n"
    );
    assert!(super::git::Git::policy_text(b"core.filemode\ntrue").is_none());
    assert!(super::git::Git::policy_text(
        b"core.filemode\nyes\0core.fsmonitor\nno\0"
    ).is_none());
}

#[test]
#[cfg(target_os = "linux")]
fn inspect_read_only_status_agrees_for_boolean_spellings() {
    let (p, d) = setup();
    let root = p.path();
    fs::write(root.join("price.py"), "changed\n").unwrap();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    let keys = ["core.autocrlf", "core.filemode", "core.ignorecase", "core.symlinks"];
    let snapshot = || {
        [
            ".git/HEAD", ".git/refs/heads/fixture-main", ".git/index", ".git/config",
            "README.md", "price.py", "old", "new.txt",
        ].map(|path| fs::read(root.join(path)).unwrap())
    };
    for values in [
        ["false", "true", "false", "true"],
        ["No", "YES", "oFf", "ON"],
        ["0", "1", "0", "1"],
        ["FaLsE", "TrUe", "FALSE", "TRUE"],
    ] {
        // External config edits are fixture setup, not part of the read.
        for (key, value) in keys.into_iter().zip(values) {
            git(root, &["config", "--local", "--replace-all", key, value]);
        }
        let before = snapshot();
        assert_eq!(
            inspect(root, d.path()).unwrap(),
            json!({
                "files": [
                    {"path":"price.py","index":"unchanged","worktree":"modified"},
                    {"path":"new.txt","index":"unchanged","worktree":"untracked"}
                ],
                "omitted": 0,
                "repository": {"headKind":"attached","branch":"fixture-main","dirty":true}
            })
        );
        assert_eq!(snapshot(), before);
        assert!(!root.join(".git/index.lock").exists());
        assert!(d.path().read_dir().unwrap().next().is_none());
    }
}


// The synthetic metadata cases exercise the optional projection only; the
// Linux fixture below separately goes through the actual inspect entry point.
fn mode_tree(mode: &str, oid: &str, path: &str) -> Vec<u8> {
    format!("{mode} blob {oid}\t{path}\0").into_bytes()
}

fn mode_index(mode: &str, oid: &str, path: &str) -> Vec<u8> {
    format!("H {mode} {oid} 0\t{path}\0").into_bytes()
}

fn mode_metadata(head: Vec<u8>, index: Vec<u8>) -> Option<repository::StagedModeMetadata> {
    repository::StagedModeMetadata::new(
        head,
        index,
        std::time::Instant::now() + std::time::Duration::from_secs(5),
    )
}

#[test]
fn staged_mode_only_requires_exact_path_oid_regular_mode_and_raw_m() {
    let oid = "a".repeat(40);
    let other = "b".repeat(40);
    let names = [
        "added", "conflict", "deleted", "edited", "missing", "plus", "same-mode",
        "type", "unstaged",
    ];
    let mut head = Vec::new();
    let mut index = Vec::new();
    for path in names {
        let removal = path == "missing";
        head.extend(mode_tree(if removal { "100755" } else { "100644" }, &oid, path));
        index.extend(mode_index(
            if removal || path == "same-mode" { "100644" } else { "100755" },
            if matches!(path, "edited" | "same-mode") { &other } else { &oid },
            path,
        ));
    }
    // Deliberately use observation order rather than metadata merge order.
    // A mode direction on MM/MD describes only the index relative to HEAD.
    let raw = b"MM plus\0MD missing\0M  edited\0M  same-mode\0T  type\0A  added\0D  deleted\0UU conflict\0 M unstaged\0";
    let metadata = mode_metadata(head, index).unwrap();
    let before = report(raw).unwrap();
    let mut annotated = report_with_modes(raw, Some(&metadata)).unwrap();
    let files = annotated["files"].as_array_mut().unwrap();
    assert_eq!(files[0]["stagedModeOnly"], "executableBitAdded");
    assert_eq!(files[1]["stagedModeOnly"], "executableBitRemoved");
    for file in &files[2..] {
        assert!(file.get("stagedModeOnly").is_none());
    }
    for file in files {
        file.as_object_mut().unwrap().remove("stagedModeOnly");
    }
    assert_eq!(annotated, before);
}

#[test]
fn staged_mode_only_does_not_annotate_hidden_or_over_cap_display_rows() {
    let oid = "a".repeat(40);
    let mut head = mode_tree("100644", &oid, ".env");
    let mut index = mode_index("100755", &oid, ".env");
    let mut raw = b"M  .env\0".to_vec();
    for n in 0..65 {
        let path = format!("file-{n:02}");
        head.extend(mode_tree("100644", &oid, &path));
        index.extend(mode_index("100755", &oid, &path));
        raw.extend_from_slice(format!("M  {path}\0").as_bytes());
    }
    let metadata = mode_metadata(head, index).unwrap();
    let mut result = report_with_modes(&raw, Some(&metadata)).unwrap();
    assert_eq!(result["omitted"], 2);
    let files = result["files"].as_array_mut().unwrap();
    assert_eq!(files.len(), 64);
    for (n, file) in files.iter_mut().enumerate() {
        assert_eq!(file["path"], format!("file-{n:02}"));
        assert_eq!(file["stagedModeOnly"], "executableBitAdded");
        file.as_object_mut().unwrap().remove("stagedModeOnly");
    }
    assert_eq!(result, report(&raw).unwrap());
    assert!(!result.to_string().contains(".env"));
    assert!(!result.to_string().contains("file-64"));
}

#[test]
fn staged_mode_only_malformed_metadata_tail_or_ambiguity_omits_all_optionals() {
    let oid = "a".repeat(40);
    let upper = "A".repeat(40);
    let zero = "0".repeat(40);
    let head = mode_tree("100644", &oid, "a");
    let index = mode_index("100755", &oid, "a");
    let raw = b"M  a\0";
    let before = report(raw).unwrap();
    let check = |h, i| {
        let metadata = mode_metadata(h, i).unwrap();
        assert_eq!(report_with_modes(raw, Some(&metadata)).unwrap(), before);
    };
    // Even after the requested path was found, validate both full tails.
    for bad in [
        b"bad\0".to_vec(),
        b"\0".to_vec(),
        mode_tree("100644", &oid, "a"),
        mode_tree("100644", &oid, "A"),
        mode_tree("100644", &upper, "z"),
        mode_tree("100644", &zero, "z"),
        mode_tree("120000", &oid, "z"),
        format!("100644 tree {oid}\tz\0").into_bytes(),
        format!("100644 blob  {oid}\tz\0").into_bytes(),
        mode_tree("100644", &oid, ""),
        mode_tree("100644", &oid, "z/../hidden"),
    ] {
        let mut stream = head.clone();
        stream.extend(bad);
        check(stream, index.clone());
    }
    for bad in [
        b"bad\0".to_vec(),
        b"\0".to_vec(),
        mode_index("100755", &oid, "a"),
        mode_index("100755", &oid, "A"),
        mode_index("100755", &upper, "z"),
        mode_index("100755", &zero, "z"),
        format!("H 100755 {oid} 1\tz\0").into_bytes(),
        format!("M 100755 {oid} 0\tz\0").into_bytes(),
        format!("h 100755 {oid} 0\tz\0").into_bytes(),
        format!("H 100755 {oid} 00\tz\0").into_bytes(),
        mode_index("160000", &oid, "z"),
    ] {
        let mut stream = index.clone();
        stream.extend(bad);
        check(head.clone(), stream);
    }
    let mut truncated = head.clone();
    truncated.pop();
    check(truncated, index.clone());
    let mut truncated = index.clone();
    truncated.pop();
    check(head.clone(), truncated);
    check(head.clone(), mode_index("100755", &oid, "A"));
    check(mode_tree("100644", &oid, "A"), index.clone());
    // Exact raw path and literal stage-0 evidence are required.
    check(Vec::new(), index.clone());
    check(head, Vec::new());

    // A valid direction for a may be provisional when b contradicts its
    // own raw X=M: identical regular mode and OID in HEAD and index.
    let raw = b"M  a\0M  b\0";
    let mut head = mode_tree("100644", &oid, "a");
    head.extend(mode_tree("100644", &oid, "b"));
    let mut index = mode_index("100755", &oid, "a");
    index.extend(mode_index("100644", &oid, "b"));
    let metadata = mode_metadata(head, index).unwrap();
    assert_eq!(
        report_with_modes(raw, Some(&metadata)).unwrap(),
        report(raw).unwrap()
    );
}

#[test]
fn staged_mode_only_caps_retained_capacity_and_omits_on_deadline() {
    use std::time::Instant;
    let oid = "a".repeat(40);
    let head = mode_tree("100644", &oid, "a");
    let index = mode_index("100755", &oid, "a");
    let raw = b"M  a\0";
    let before = report(raw).unwrap();
    let mut over_capacity = Vec::with_capacity(256 * 1024 + 1);
    over_capacity.extend(&head);
    assert!(over_capacity.len() < 256 * 1024);
    assert!(mode_metadata(over_capacity, index.clone()).is_none());
    let mut over_capacity = Vec::with_capacity(256 * 1024 + 1);
    over_capacity.extend(&index);
    assert!(mode_metadata(head.clone(), over_capacity).is_none());
    assert!(mode_metadata(vec![0; 256 * 1024 + 1], index.clone()).is_none());
    let metadata = repository::StagedModeMetadata::new(head, index, Instant::now()).unwrap();
    assert_eq!(report_with_modes(raw, Some(&metadata)).unwrap(), before);
}

#[cfg(target_os = "linux")]
#[test]
fn inspect_staged_mode_only_both_directions_despite_ordinary_unstaged_edits() {
    use std::os::unix::fs::PermissionsExt;
    let (project, scratch) = setup();
    let root = project.path();
    git(root, &["config", "core.filemode", "true"]);
    // Start one tracked path executable at HEAD, the other two nonexec.
    for name in ["README.md", "price.py", "old"] {
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o644)).unwrap();
        git(root, &["update-index", "--chmod=-x", "--", name]);
    }
    git(root, &["update-index", "--chmod=+x", "--", "old"]);
    git(root, &[
        "-c", "user.email=test@example.invalid", "-c", "user.name=QA",
        "commit", "-qm", "known executable baseline",
    ]);
    git(root, &["update-index", "--chmod=+x", "--", "README.md"]);
    git(root, &["update-index", "--chmod=-x", "--", "old"]);

    // The actual worktree bytes may differ or be absent; only the staged
    // metadata is compared. Another file has both a mode and blob change.
    fs::write(root.join("README.md"), b"ordinary unstaged text\n").unwrap();
    fs::remove_file(root.join("old")).unwrap();
    fs::write(root.join("price.py"), b"staged replacement\n").unwrap();
    fs::set_permissions(root.join("price.py"), fs::Permissions::from_mode(0o755)).unwrap();
    git(root, &["add", "--", "price.py"]);

    let snapshot = || {
        [".git/HEAD", ".git/refs/heads/fixture-main", ".git/index",
         ".git/config", "README.md", "price.py"].map(|path| {
            let path = root.join(path);
            (fs::read(&path).unwrap(), fs::metadata(path).unwrap().permissions().mode())
         })
    };
    let before = snapshot();
    let view = inspect(root, scratch.path()).unwrap();
    assert_eq!(view, json!({
        "files": [
            {"path":"README.md","index":"modified","worktree":"modified",
             "stagedModeOnly":"executableBitAdded"},
            {"path":"old","index":"modified","worktree":"deleted",
             "stagedModeOnly":"executableBitRemoved"},
            {"path":"price.py","index":"modified","worktree":"unchanged"}
        ],
        "omitted":0,
        "repository":{"headKind":"attached","branch":"fixture-main","dirty":true}
    }));
    assert_eq!(snapshot(), before);
    assert!(!root.join("old").exists());
    assert!(!root.join(".git/index.lock").exists());
    assert!(scratch.path().read_dir().unwrap().next().is_none());
}
