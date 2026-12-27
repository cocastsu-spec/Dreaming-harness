//! The profile picker lists eligible committed checkouts, not every Git row.
#![cfg(target_os = "linux")]

use dreaming_slp::checkout::{LinkedOptions, ReadError};
use std::{env, fs, process::Command};

#[test]
fn unborn_linked_row_does_not_hide_committed_profile_option_or_enable_create() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let repo = root.join("main");
    let data = root.join("data");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&data).unwrap();
    let git = env::split_paths(&env::var_os("PATH").unwrap())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(&git)
            .current_dir(&repo)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--no-optional-locks",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "fixture Git command failed: {args:?}");
        out.stdout
    };
    let options = |create| LinkedOptions::inspect(&git, &repo, &data, create);
    run(&["init", "--template=", "-q", "-b", "main"]);
    // An unborn primary remains unsupported.
    assert_eq!(options(None).err(), Some(ReadError::Git));
    run(&["commit", "-qm", "seed", "--allow-empty"]);
    run(&["worktree", "add", "-qb", "normal", "../normal", "HEAD"]);
    let baseline = serde_json::to_value(options(None).unwrap()).unwrap();
    assert_eq!(baseline["canCreateWorktree"], true);
    assert_eq!(baseline["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(baseline["worktrees"][0]["label"], "normal");

    // The seed commit is empty. Register a detached checkout using the
    // ordinary worktree interface, then attach its own HEAD to a branch
    // which has never existed. No ref deletion or hand-written metadata.
    run(&["worktree", "add", "-q", "--detach", "../future", "HEAD"]);
    run(&["-C", "../future", "symbolic-ref", "HEAD", "refs/heads/future"]);
    let snapshot = || {
        (
            run(&["worktree", "list", "--porcelain", "-z"]),
            run(&["show-ref"]),
            fs::read(repo.join(".git/HEAD")).unwrap(),
            fs::read(repo.join(".git/index")).unwrap(),
            fs::read_dir(&root)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>(),
        )
    };
    let before = snapshot();
    let raw = std::str::from_utf8(&before.0).unwrap();
    assert!(
        raw.split("\0\0").any(|row| {
            row.split('\0').any(|f| f == "branch refs/heads/future")
                && row.split('\0').any(|f| {
                    f.strip_prefix("HEAD ").is_some_and(|h| {
                        matches!(h.len(), 40 | 64) && h.bytes().all(|b| b == b'0')
                    })
                })
        }),
        "fixture Git must report an attached unborn worktree with all-zero HEAD"
    );
    assert!(
        !std::str::from_utf8(&before.1)
            .unwrap()
            .lines()
            .any(|line| line.ends_with(" refs/heads/future")),
        "fixture unexpectedly created the future branch ref"
    );
    let after = serde_json::to_value(options(None).unwrap()).unwrap();
    assert_eq!(after["worktrees"], baseline["worktrees"]);
    assert_eq!(after["canCreateWorktree"], false);
    assert!(after["createdWorktree"].is_null());
    assert_eq!(
        options(Some("00000000-0000-4000-8000-000000000048")).err(),
        Some(ReadError::Git)
    );
    assert_eq!(snapshot(), before);
}


#[test]
fn profile_worktree_display_labels_distinguish_real_admitted_synthetic_refs() {
    use std::collections::{BTreeMap, BTreeSet};
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let repo = root.join("main");
    let data = root.join("data");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&data).unwrap();
    let git = env::split_paths(&env::var_os("PATH").unwrap())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(&git)
            .current_dir(&repo)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--no-optional-locks",
                "-c", "user.name=Fixture",
                "-c", "user.email=fixture@example.invalid",
                "-c", "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "fixture Git command failed: {args:?}");
        out.stdout
    };
    run(&["init", "--template=", "-q", "-b", "main"]);
    fs::write(repo.join("sample"), b"synthetic fixture").unwrap();
    run(&["add", "sample"]);
    run(&["commit", "-qm", "seed"]);
    // Each ref path component stays well under the ordinary filesystem
    // component bound even though the full display caption exceeds 256.
    let long = format!("{}/{}/{}", "x".repeat(100), "y".repeat(100), "z".repeat(90));
    let refs = [
        "team/topic".to_owned(),
        "team/\u{202e}topic".to_owned(),
        "team/topic·worktree-1".to_owned(),
        "ordinary".to_owned(),
        "\u{202e}".to_owned(),
        "\u{2066}".to_owned(),
        format!("{long}-one"),
        format!("{long}-two"),
    ];
    let mut expected = BTreeMap::new();
    for (i, name) in refs.iter().enumerate() {
        run(&["check-ref-format", "--branch", name]);
        let relative = format!("../linked-{i}");
        run(&["worktree", "add", "-qb", name, &relative, "HEAD"]);
        let path = root.join(format!("linked-{i}")).canonicalize().unwrap();
        expected.insert(path, Some(name.as_str()));
    }
    run(&["worktree", "add", "-q", "--detach", "../detached", "HEAD"]);
    expected.insert(root.join("detached").canonicalize().unwrap(), None);
    let snapshot = || {
        (
            run(&["worktree", "list", "--porcelain", "-z"]),
            run(&["show-ref"]),
            fs::read(repo.join(".git/HEAD")).unwrap(),
            fs::read(repo.join(".git/index")).unwrap(),
            fs::read(repo.join("sample")).unwrap(),
            run(&["status", "--porcelain=v1", "-z"]),
            expected.keys().map(|path| (
                fs::read(path.join(".git")).unwrap(),
                fs::read(path.join("sample")).unwrap(),
                run(&["-C", path.to_str().unwrap(), "status", "--porcelain=v1", "-z"]),
            )).collect::<Vec<_>>(),
            fs::read_dir(&root).unwrap().map(|entry| entry.unwrap().file_name())
                .collect::<BTreeSet<_>>(),
        )
    };
    let before = snapshot();
    let raw = std::str::from_utf8(&before.0).unwrap();
    let inspect = || serde_json::to_value(LinkedOptions::inspect(&git, &repo, &data, None).unwrap()).unwrap();
    let result = inspect();
    assert_eq!(result, inspect());
    assert_eq!(result["canCreateWorktree"], true);
    assert!(result["createdWorktree"].is_null());
    let rows = result["worktrees"].as_array().unwrap();
    assert_eq!(rows.len(), expected.len());
    let mut labels = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for (record, row) in raw.split("\0\0").filter(|r| !r.is_empty()).skip(1).zip(rows) {
        let mut fields = record.split('\0');
        let path = std::path::Path::new(fields.next().unwrap().strip_prefix("worktree ").unwrap())
            .canonicalize().unwrap();
        let head = fields.next().unwrap().strip_prefix("HEAD ").unwrap();
        let kind = fields.next().unwrap();
        let id = format!("wt-{}", &dreaming_slp::sha256(
            format!("{}\0{}", repo.to_str().unwrap(), path.to_str().unwrap()).as_bytes()
        )[7..]);
        assert_eq!(row["id"], id.as_str());
        assert!(seen.insert(path.clone()));
        let label = row["label"].as_str().unwrap();
        assert!(labels.insert(label));
        assert!(!label.is_empty() && label.chars().count() <= 256);
        assert!(!label.chars().any(|c| c.is_control() || matches!(c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')));
        assert!(!label.contains(root.to_str().unwrap()));
        match expected.get(&path).unwrap() {
            Some(name) => {
                assert_eq!(kind, format!("branch refs/heads/{name}"));
                match *name {
                    "ordinary" | "team/topic·worktree-1" => assert_eq!(label, *name),
                    "team/topic" | "team/\u{202e}topic" => {
                        assert!(label.starts_with("team/topic·worktree-"));
                        assert_ne!(label, "team/topic·worktree-1");
                    }
                    "\u{202e}" | "\u{2066}" => assert!(label.starts_with("Unnamed branch·worktree-")),
                    _ => {
                        assert!(label.starts_with(&long[..200]));
                        assert!(label.contains("·worktree-"));
                    }
                }
            }
            None => {
                assert_eq!(kind, "detached");
                assert_eq!(label, format!("Detached {} · {}", &head[..8], &id[3..9]));
            }
        }
    }
    assert_eq!(seen.len(), rows.len());
    assert_eq!(snapshot(), before);
}
