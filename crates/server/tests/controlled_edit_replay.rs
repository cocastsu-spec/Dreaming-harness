//! Independent replay of the exact terminal Diff receipt from Embedded.
//! Only the fixed invoice fixture may enter the Git replay. This test has
//! no product apply endpoint and never runs a live model or edits user files.
#![cfg(all(feature = "desktop", target_os = "linux"))]

use axum::http::{header, Request};
use dreaming_server::{
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Command, Output, Stdio},
    time::Duration,
};

const SEED: &[(&str, &str)] = &[
    ("pricing.py", include_str!("controlled_edit/pricing.py")),
    ("check.py", include_str!("controlled_edit/check.py")),
    ("suite.json", "[\"basic.json\", \"bulk.json\"]\n"),
    ("basic.json", "[\"1.25\", 2, 250]\n"),
    ("bulk.json", "[\"0.025\", 3, 8]\n"),
];
const CHANGED: &[&str] = &["pricing.py", "suite.json", "tie.json"];

fn output(cwd: &Path, bin: &str, flags: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(bin)
        .current_dir(cwd)
        .env_clear()
        .env("HOME", cwd.parent().unwrap())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

fn git(cwd: &Path, flags: &[&str], stdin: &[u8], expected: i32) -> Vec<u8> {
    let out = output(cwd, "/usr/bin/git", flags, stdin);
    assert_eq!(
        out.status.code(),
        Some(expected),
        "Git {flags:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn init(cwd: &Path) {
    fs::create_dir(cwd).unwrap();
    for (path, text) in SEED {
        fs::write(cwd.join(path), text).unwrap();
    }
    git(cwd, &["init", "-q", "--template="], b"", 0);
    git(cwd, &["add", "--", "."], b"", 0);
    git(
        cwd,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "Seed",
        ],
        b"",
        0,
    );
}

fn manifest(cwd: &Path) -> BTreeMap<String, (bool, Vec<u8>)> {
    fs::read_dir(cwd)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name() != ".git")
        .map(|entry| {
            let metadata = fs::symlink_metadata(entry.path()).unwrap();
            assert!(metadata.is_file() && metadata.nlink() == 1);
            let executable = metadata.mode() & 0o111 != 0;
            (
                entry.file_name().into_string().unwrap(),
                (executable, fs::read(entry.path()).unwrap()),
            )
        })
        .collect()
}

fn check(cwd: &Path, code: i32, stdout: &str) {
    let out = output(
        cwd,
        "/usr/bin/python3",
        &["-I", "-B", "-S", "check.py"],
        b"",
    );
    assert_eq!(out.status.code(), Some(code));
    assert_eq!(out.stdout, stdout.as_bytes());
    assert!(out.stderr.is_empty());
}

async fn request(app: &Embedded, path: &str, data: Option<Value>) -> Value {
    let uri = format!("dreaming://localhost/api/v1/{path}");
    let req = match data {
        Some(value) => Request::post(uri)
            .header(header::ORIGIN, ORIGIN)
            .header("x-dreaming-view", "workspace")
            .header(header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&value).unwrap()),
        None => Request::get(uri)
            .header("x-dreaming-view", "workspace")
            .body(Vec::new()),
    }
    .unwrap();
    let reply = app.handle(WINDOW, req).await;
    assert_eq!(reply.status(), 200, "{path}");
    serde_json::from_slice(reply.body()).unwrap()
}

async fn receipt(root: &Path, project: &Path) -> String {
    let hashes: BTreeMap<_, _> = SEED
        .iter()
        .map(|(path, content)| {
            (
                *path,
                dreaming_slp::sha256(content.as_bytes())[7..].to_owned(),
            )
        })
        .collect();
    let source = include_str!("controlled_edit/actor.py").replace(
        "__OWNED_FIXTURE__",
        &json!([project.metadata().unwrap().ino(), hashes, {}]).to_string(),
    );
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let actor = bin.join("actor");
    fs::write(&actor, source).unwrap();
    fs::set_permissions(&actor, fs::Permissions::from_mode(0o700)).unwrap();
    let home = root.join("isolated");
    fs::create_dir(&home).unwrap();
    // This test has its own process and one test case.
    std::env::set_var("CODEX_HOME", home);
    std::env::set_var("DREAMING_CODEX_BIN", actor);
    for key in [
        "DREAMING_CLAUDE_BIN",
        "DREAMING_COCKPIT_GRANT",
        "DREAMING_PEER_BIN",
        "DREAMING_TERMINAL_BIN",
    ] {
        std::env::remove_var(key);
    }

    let app = Embedded::new(
        Service::open(&root.join("data"), project).unwrap(),
        [b"asset"; 5],
    )
    .unwrap();
    assert!(app.set_project_edits(true));
    let snapshot = request(&app, "chat", None).await;
    let scope = snapshot["editScopeV1"].as_str().unwrap();
    let response = request(
        &app,
        "chat/send",
        Some(json!({
            "projectId": snapshot["projectId"], "requestId": "fixture-replay",
            "mode": "workspace-write", "provider": "codex",
            "prompt": "Respect the rounding convention. Fix the invoice total and add a regression.",
            "expectedEditV1": {"scope": scope, "previousTurnId": null}
        })),
    )
    .await;
    let selected = response["selectedThreadId"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(16), async {
        loop {
            let snapshot = request(&app, "chat", None).await;
            let thread = &snapshot["threads"][0];
            assert_eq!(thread["id"], selected);
            assert_ne!(thread["status"], "failed", "{thread}");
            if thread["status"] == "completed" {
                let mut found = thread["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|message| message["role"] == "tool")
                    .filter_map(|message| message["text"].as_str()?.strip_prefix("Diff\n"));
                let patch = found.next().expect("terminal Diff receipt");
                assert!(found.next().is_none());
                assert!(!patch.contains("[truncated]"));
                assert!(patch.ends_with('\n'));
                return patch.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn terminal_diff_replays_and_reverses_in_a_separate_repo() {
    const RED: &str = "PASS basic.json: 250 cents\nFAIL bulk.json: expected 8 cents, got 6\n";
    const GREEN: &str =
        "PASS basic.json: 250 cents\nPASS bulk.json: 8 cents\nPASS tie.json: 62 cents\n";
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let source = root.join("Dreaming demo β");
    let replay = root.join("replay");
    init(&source);
    init(&replay);
    let before = manifest(&replay);
    assert_eq!(manifest(&source), before);
    check(&replay, 1, RED);
    let head = git(&replay, &["rev-parse", "HEAD"], b"", 0);
    let tree = git(&replay, &["write-tree"], b"", 0);

    let receipt = receipt(&root, &source).await;
    let patch = receipt.as_bytes();
    let after = manifest(&source);
    assert_eq!(
        after
            .keys()
            .filter(|name| before.get(*name) != after.get(*name))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        CHANGED
    );
    for name in before.keys() {
        assert!(after.contains_key(name));
    }
    // Validate the exact receipt before applying only its three fixture paths.
    git(&replay, &["apply", "--index", "--check", "-"], patch, 0);
    assert_eq!(manifest(&replay), before);
    let numstat = git(&replay, &["apply", "--numstat", "-z", "-"], patch, 0);
    let mut paths = Vec::new();
    for row in numstat
        .strip_suffix(b"\0")
        .unwrap()
        .split(|byte| *byte == 0)
    {
        let path = row.splitn(3, |byte| *byte == b'\t').nth(2).unwrap();
        paths.push(std::str::from_utf8(path).unwrap());
    }
    paths.sort_unstable();
    assert_eq!(paths, CHANGED);

    // Use the exact received bytes. Check, apply, compare every file, and
    // reverse. No hunk repair, shell, --reject, --unsafe-paths or three-way.
    git(&replay, &["apply", "--index", "-"], patch, 0);
    assert_eq!(manifest(&replay), after);
    check(&replay, 0, GREEN);
    git(
        &replay,
        &["apply", "--reverse", "--index", "--check", "-"],
        patch,
        0,
    );
    git(&replay, &["apply", "--reverse", "--index", "-"], patch, 0);
    assert_eq!(manifest(&replay), before);
    check(&replay, 1, RED);
    assert_eq!(git(&replay, &["write-tree"], b"", 0), tree);
    assert_eq!(git(&replay, &["rev-parse", "HEAD"], b"", 0), head);
    assert!(git(&replay, &["status", "--porcelain"], b"", 0).is_empty());

    // On the same disposable replay repo, a pre-existing new-file path makes
    // Git refuse the entire patch; the two earlier file hunks must not land.
    fs::write(replay.join("tie.json"), "reviewer draft\n").unwrap();
    git(&replay, &["add", "--", "tie.json"], b"", 0);
    let conflict = manifest(&replay);
    let staged = fs::read(replay.join(".git/index")).unwrap();
    git(&replay, &["apply", "--index", "-"], patch, 1);
    assert_eq!(manifest(&replay), conflict);
    assert_eq!(fs::read(replay.join(".git/index")).unwrap(), staged);
    assert_eq!(manifest(&source), after);

    println!(
        "{}",
        json!({
            "evidence":"fixture-terminal-diff-replay", "nativeModel":false,
            "diffSha256":dreaming_slp::sha256(patch), "files":paths,
            "pythonExits":[1,0,1], "sameBytesAndGitModes":true, "restoredSeedAndIndex":true,
            "conflictingApplyExit":1, "conflictLeftTreeAndIndexUnchanged":true
        })
    );
}
