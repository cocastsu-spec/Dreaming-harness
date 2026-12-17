//! Real local Git fixtures through the product's private embedded transport.
//! Linux only; no live provider, browser, remote or user repository.
#![cfg(all(feature = "desktop", target_os = "linux"))]

use axum::http::{header, Request};
use dreaming_server::{
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};
use tempfile::TempDir;
use tokio::sync::Mutex;

// The native scanner intentionally admits one inspection per process.
static SCANNER: Mutex<()> = Mutex::const_new(());
const GIT: &str = "/usr/bin/git";
const CHANGE_ROUTE: &str = "dreaming://localhost/api/v1/chat/changes";

struct Fixture {
    temp: TempDir,
    repo: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().canonicalize().unwrap().join("fixture λ");
        fs::create_dir(&repo).unwrap();
        Self { temp, repo }
    }

    fn init(&self, branch: &str) {
        self.git(&[
            "init",
            "--quiet",
            "--template=",
            "--object-format=sha1",
            "-b",
            branch,
        ]);
    }

    fn git(&self, args: &[&str]) -> Vec<u8> {
        let out = Command::new(GIT)
            .current_dir(&self.repo)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--no-optional-locks",
                "-c",
                "user.name=Workspace fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "Git fixture {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        fs::write(self.repo.join(path), bytes).unwrap();
    }

    fn host(&self) -> Embedded {
        let data = self.temp.path().join("data");
        let app = Embedded::new(
            Service::open(&data, &self.repo).unwrap(),
            [b"test asset"; 5],
        )
        .unwrap()
        .with_local_status();
        assert!(app.set_status_access(true));
        app
    }
}

async fn read_chat(host: &Embedded) -> Value {
    let request = Request::get("dreaming://localhost/api/v1/chat")
        .header("x-dreaming-view", "workspace")
        .body(vec![])
        .unwrap();
    let response = host.handle(WINDOW, request).await;
    assert_eq!(response.status(), 200);
    serde_json::from_slice(response.body()).unwrap()
}

async fn query(host: &Embedded) -> Value {
    let chat = read_chat(host).await;
    assert_eq!(chat["workspaceStatusSupported"], true);
    assert_eq!(chat["workspaceWriteAvailable"], false);
    assert!(chat["workspaceStatusScope"].is_string());
    json!({
        "projectId": chat["projectId"],
        "expectedRevision": 0,
        "expectedStatusScope": chat["workspaceStatusScope"]
    })
}

fn request(query: &Value) -> Request<Vec<u8>> {
    Request::post(CHANGE_ROUTE)
        .header("x-dreaming-view", "workspace")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(query).unwrap())
        .unwrap()
}

async fn status(host: &Embedded, query: &Value) -> Value {
    let reply = host.handle(WINDOW, request(query)).await;
    assert_eq!(
        reply.status(),
        200,
        "{}",
        String::from_utf8_lossy(reply.body())
    );
    assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!reply.headers().contains_key(header::SET_COOKIE));
    let result: Value = serde_json::from_slice(reply.body()).unwrap();
    assert_eq!(result["projectId"], query["projectId"]);
    assert_eq!(result["revision"], query["expectedRevision"]);
    assert_eq!(result["workspaceStatusScope"], query["expectedStatusScope"]);
    result
}

fn summary(result: &Value, kind: &str, branch: Option<&str>, dirty: bool) {
    assert_eq!(
        result["changes"]["repository"],
        json!({"headKind":kind, "branch":branch, "dirty":dirty})
    );
}

#[tokio::test]
async fn attached_status_preserves_git_layers_and_never_reads_out_diff_content() {
    let _only = SCANNER.lock().await;
    let f = Fixture::new();
    f.init("main");
    f.write("mix λ.txt", b"committed example line\n");
    f.write("delete.txt", b"removed example line\n");
    f.write(".gitignore", b"ignored.log\n");
    f.git(&["add", "--all"]);
    f.git(&["commit", "--quiet", "-m", "base"]);
    f.git(&["switch", "--quiet", "-c", "topic/β-notes"]);
    f.write("branch-only.txt", b"base branch comparison text\n");
    f.git(&["add", "--", "branch-only.txt"]);
    f.git(&["commit", "--quiet", "-m", "branch-only change"]);

    f.write("mix λ.txt", b"staged example line\n");
    f.write("added.txt", b"new staged file\n");
    fs::remove_file(f.repo.join("delete.txt")).unwrap();
    f.git(&["add", "--all"]);
    f.write("mix λ.txt", b"unstaged example line\n");
    f.write("new.txt", b"untracked example line\n");
    f.write("ignored.log", b"ignored example line\n");
    f.write(".env", b"not a real secret\n");

    // Real Git oracles are deliberately independent from the status scanner.
    let porcelain = f.git(&["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    let rows: Vec<_> = String::from_utf8(porcelain)
        .unwrap()
        .split_terminator('\0')
        .map(str::to_owned)
        .collect();
    assert_eq!(rows.len(), 5);
    for line in [
        "A  added.txt",
        "D  delete.txt",
        "MM mix λ.txt",
        "?? .env",
        "?? new.txt",
    ] {
        assert!(
            rows.iter().any(|row| row == line),
            "{rows:?}: missing {line}"
        );
    }
    let staged_diff = String::from_utf8(f.git(&["diff", "--cached", "--", "mix λ.txt"])).unwrap();
    let worktree_diff = String::from_utf8(f.git(&["diff", "--", "mix λ.txt"])).unwrap();
    assert!(
        staged_diff.contains("-committed example line")
            && staged_diff.contains("+staged example line")
    );
    assert!(
        worktree_diff.contains("-staged example line")
            && worktree_diff.contains("+unstaged example line")
    );
    assert_eq!(
        f.git(&["diff", "--name-only", "main...HEAD"]),
        b"branch-only.txt\n"
    );

    let app = f.host();
    let expected_chat = read_chat(&app).await;
    let payload = query(&app).await;
    let index = fs::read(f.repo.join(".git/index")).unwrap();
    let head = fs::read(f.repo.join(".git/HEAD")).unwrap();
    let refs = f.git(&["show-ref", "--head"]);
    let result = status(&app, &payload).await;
    let files = result["changes"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    for (path, staged, working) in [
        ("added.txt", "added", "unchanged"),
        ("delete.txt", "deleted", "unchanged"),
        ("mix λ.txt", "modified", "modified"),
        ("new.txt", "unchanged", "untracked"),
    ] {
        assert!(
            files.contains(&json!({"path":path,"index":staged,"worktree":working})),
            "{files:?}"
        );
    }
    assert_eq!(result["changes"]["omitted"], 1);
    let rendered = result.to_string();
    for absent in [
        "branch-only.txt",
        "ignored.log",
        ".env",
        "example line",
        f.repo.to_str().unwrap(),
    ] {
        assert!(!rendered.contains(absent), "unexpected exposure: {absent}");
    }
    assert_eq!(fs::read(f.repo.join(".git/index")).unwrap(), index);
    assert_eq!(fs::read(f.repo.join(".git/HEAD")).unwrap(), head);
    assert_eq!(f.git(&["show-ref", "--head"]), refs);
    assert_eq!(
        fs::read(f.repo.join("mix λ.txt")).unwrap(),
        b"unstaged example line\n"
    );
    assert_eq!(read_chat(&app).await, expected_chat);
    summary(&result, "attached", Some("topic/β-notes"), true);
}

#[tokio::test]
async fn reports_unborn_then_attached_and_detached_even_with_no_visible_change() {
    let _only = SCANNER.lock().await;
    let f = Fixture::new();
    f.init("first");
    let app = f.host();
    let mut payload = query(&app).await;

    let unborn = status(&app, &payload).await;
    assert_eq!(unborn["changes"]["files"], json!([]));
    assert!(!f.repo.join(".git/index").exists());
    f.write("seed.txt", b"real first index\n");
    f.git(&["add", "--", "seed.txt"]);
    let staged = status(&app, &payload).await;
    assert_eq!(
        staged["changes"]["files"],
        json!([
            {"path":"seed.txt","index":"added","worktree":"unchanged"}
        ])
    );
    f.git(&["commit", "--quiet", "-m", "first commit"]);
    f.git(&["pack-refs", "--all"]);
    let attached = status(&app, &payload).await;
    assert_eq!(attached["changes"]["files"], json!([]));
    assert!(attached["checkId"].is_string());
    payload["previousCheck"] = attached["checkId"].clone();
    f.git(&["switch", "--quiet", "--detach", "HEAD"]);
    assert!(f.git(&["branch", "--show-current"]).is_empty());
    let detached = status(&app, &payload).await;
    assert_eq!(detached["changes"]["files"], json!([]));
    assert!(
        detached["comparison"].is_null(),
        "branch/orientation changed at same commit"
    );
    summary(&unborn, "unborn", Some("first"), false);
    summary(&staged, "unborn", Some("first"), true);
    summary(&attached, "attached", Some("first"), false);
    summary(&detached, "detached", None, false);
}

#[tokio::test]
async fn all_omitted_still_dirty_and_unavailable_is_not_clean() {
    let _only = SCANNER.lock().await;
    let f = Fixture::new();
    let app = f.host();
    let payload = query(&app).await;
    assert_eq!(app.handle(WINDOW, request(&payload)).await.status(), 422);
    f.init("main");
    f.write("seed.txt", b"plain synthetic project file\n");
    f.git(&["add", "--", "seed.txt"]);
    f.git(&["commit", "--quiet", "-m", "seed"]);
    f.write(".env", b"ordinary private fixture\n");
    assert_eq!(f.git(&["status", "--porcelain=v1", "-z"]), b"?? .env\0");
    let result = status(&app, &payload).await;
    assert_eq!(result["changes"]["files"], json!([]));
    assert_eq!(result["changes"]["omitted"], 1);
    assert!(!result.to_string().contains(".env"));
    assert_eq!(
        app.handle("other-window", request(&payload)).await.status(),
        403
    );
    assert!(app.set_status_access(false));
    assert_eq!(app.handle(WINDOW, request(&payload)).await.status(), 409);
    summary(&result, "attached", Some("main"), true);
}
