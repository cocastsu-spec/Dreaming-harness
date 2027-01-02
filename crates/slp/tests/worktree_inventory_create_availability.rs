//! A sibling without a first commit is visible, but prevents new creation.
#![cfg(target_os = "linux")]

use dreaming_slp::checkout::Inventory;
use serde_json::Value;
use std::{env, fs, process::Command};

fn linked<'a>(report: &'a Value, branch: &str) -> &'a Value {
    report["linked"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["branch"] == branch)
        .unwrap()
}

#[test]
fn inventory_create_follows_unborn_sibling_through_its_first_commit() {
    let scratch = tempfile::tempdir().unwrap();
    let repo = scratch.path().canonicalize().unwrap().join("main");
    fs::create_dir(&repo).unwrap();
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
        assert!(out.status.success(), "fixture Git failed: {args:?}");
        out.stdout
    };
    let observe = || {
        let snapshot = || {
            (
                run(&["worktree", "list", "--porcelain", "-z"]),
                run(&["show-ref"]),
                fs::read(repo.join(".git/HEAD")).unwrap(),
                fs::read(repo.join(".git/index")).unwrap(),
            )
        };
        let before = snapshot();
        let report = serde_json::to_value(Inventory::inspect(&git, &repo).unwrap()).unwrap();
        assert_eq!(before, snapshot());
        report
    };
    run(&["init", "--template=", "-q", "-b", "main"]);
    run(&["commit", "--allow-empty", "-qm", "seed"]);
    run(&["worktree", "add", "-qb", "normal", "../normal", "HEAD"]);
    let initial = observe();
    assert_eq!(initial["canCreateWorktree"], true);
    assert_eq!(initial["linked"].as_array().unwrap().len(), 1);
    assert!(linked(&initial, "normal")["head"].is_string());

    // The seed commit is empty. Register a detached checkout using the
    // ordinary worktree interface, then attach its own HEAD to a branch
    // which has never existed. No ref deletion or hand-written metadata.
    run(&["worktree", "add", "-q", "--detach", "../future", "HEAD"]);
    run(&["-C", "../future", "symbolic-ref", "HEAD", "refs/heads/future"]);
    let raw = run(&["worktree", "list", "--porcelain", "-z"]);
    let raw = std::str::from_utf8(&raw).unwrap();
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
    let refs = run(&["show-ref"]);
    assert!(
        !std::str::from_utf8(&refs)
            .unwrap()
            .lines()
            .any(|line| line.ends_with(" refs/heads/future")),
        "fixture unexpectedly created the future branch ref"
    );
    let waiting = observe();
    assert_eq!(waiting["canCreateWorktree"], false);
    assert_eq!(waiting["localBases"]["available"], false);
    assert!(waiting["localBases"]["branches"].as_array().unwrap().is_empty());
    assert_eq!(waiting["linked"].as_array().unwrap().len(), 2);
    assert_eq!(linked(&waiting, "normal"), linked(&initial, "normal"));
    assert!(linked(&waiting, "future")["head"].is_null());

    run(&["-C", "../future", "commit", "--allow-empty", "-qm", "first"]);
    let ready = observe();
    let first = String::from_utf8(run(&["rev-parse", "refs/heads/future"])).unwrap();
    assert_eq!(ready["canCreateWorktree"], true);
    assert_eq!(ready["localBases"]["available"], true);
    assert_eq!(ready["linked"].as_array().unwrap().len(), 2);
    assert_eq!(linked(&ready, "normal"), linked(&initial, "normal"));
    assert_eq!(linked(&ready, "future")["id"], linked(&waiting, "future")["id"]);
    assert_eq!(linked(&ready, "future")["head"], first.trim_end());
}
