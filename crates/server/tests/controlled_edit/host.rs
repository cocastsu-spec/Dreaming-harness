//! End-to-end test for a fixed controller-owned project, never a live model.
//! The scripted actor executes two real, hard-coded local test runs. No
//! caller-provided roots, commands, binaries, Git remotes or provider homes.
use axum::http::{header, Request};
use dreaming_server::{
    embedded::{Embedded, ORIGIN, WINDOW},
    service::Service,
};
use serde_json::{json, Value};
use std::{env, fs, path::Path, process::Command, time::Duration};

const START: &str = include_str!("pricing.py");
const TEST: &str = include_str!("check.py");
const PROMPT: &str = "Fix the invoice total and add a regression.";
const INSTRUCTIONS: &str = "Respect the rounding convention.";
const INPUTS: &[(&str, &str)] = &[
    ("pricing.py", START),
    ("check.py", TEST),
    ("suite.json", "[\"basic.json\", \"bulk.json\"]\n"),
    ("basic.json", "[\"1.25\", 2, 250]\n"),
    ("bulk.json", "[\"0.025\", 3, 8]\n"),
];

fn git(project: &Path, args: &[&str]) -> String {
    let result = Command::new("/usr/bin/git")
        .args(args)
        .current_dir(project)
        .env_clear()
        .env("HOME", project.parent().unwrap())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "Local disposable Git operation failed"
    );
    String::from_utf8(result.stdout).unwrap()
}

fn seed(root: &Path, project: &Path) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    fs::create_dir(project).unwrap();
    let mut hashes = serde_json::Map::new();
    for (name, text) in INPUTS {
        fs::write(project.join(name), text).unwrap();
        hashes.insert(
            (*name).to_owned(),
            json!(&dreaming_slp::sha256(text.as_bytes())[7..]),
        );
    }
    git(project, &["init", "--quiet", "--template="]);
    git(project, &["add", "."]);
    git(
        project,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "Seed",
        ],
    );
    let owner = json!([project.metadata().unwrap().ino(), hashes]);
    let source = include_str!("actor.py").replace("__OWNED_FIXTURE__", &owner.to_string());
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let actor = bin.join("actor");
    fs::write(&actor, source).unwrap();
    fs::set_permissions(&actor, fs::Permissions::from_mode(0o700)).unwrap();
    let home = root.join("isolated");
    fs::create_dir(&home).unwrap();
    env::set_var("CODEX_HOME", home);
    env::set_var("DREAMING_CODEX_BIN", actor);
    for name in [
        "DREAMING_CLAUDE_BIN",
        "DREAMING_COCKPIT_GRANT",
        "DREAMING_PEER_BIN",
        "DREAMING_TERMINAL_BIN",
    ] {
        env::remove_var(name);
    }
}

fn clean(project: &Path) {
    assert_eq!(
        git(project, &["status", "--porcelain", "--untracked-files=all"]),
        ""
    );
    for (name, text) in INPUTS {
        assert_eq!(fs::read_to_string(project.join(name)).unwrap(), *text);
    }
}

fn inspect(project: &Path, outside: bool) -> Value {
    let status = git(
        project,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
    );
    let staged = git(project, &["diff", "--cached", "--name-only", "-z"]);
    if outside {
        assert_eq!(
            status,
            format!("AM {NOTE}\0 M pricing.py\0 M suite.json\0?? {PRIVATE}\0?? tie.json\0")
        );
        assert_eq!(staged, format!("{NOTE}\0"));
        assert_eq!(fs::read(project.join(NOTE)).unwrap(), b"QA only, edited\n");
        assert_eq!(
            fs::read(project.join(PRIVATE)).unwrap(),
            b"private-qa-only\n"
        );
    } else {
        assert_eq!(status, " M pricing.py\0 M suite.json\0?? tie.json\0");
        assert_eq!(staged, "");
    }
    assert_eq!(git(project, &["diff", "--check"]), "");
    let read = |name: &str| fs::read_to_string(project.join(name)).unwrap();
    assert_eq!(read("check.py"), TEST);
    for (file, text) in &INPUTS[3..] {
        assert_eq!(read(file), *text);
    }
    assert_eq!(
        read("suite.json"),
        "[\"basic.json\", \"bulk.json\", \"tie.json\"]\n"
    );
    assert_eq!(read("tie.json"), "[\"0.125\", 5, 62]\n");
    let fixed = "from decimal import Decimal, ROUND_HALF_EVEN\n\n\ndef line_cents(price: str, quantity: int) -> int:\n    cents = Decimal(price) * 100 * quantity\n    return int(cents.to_integral_value(rounding=ROUND_HALF_EVEN))\n";
    assert_eq!(read("pricing.py"), fixed);
    let mut hashes = serde_json::Map::new();
    for name in ["pricing.py", "suite.json", "tie.json"] {
        hashes.insert(
            name.to_string(),
            json!(dreaming_slp::sha256(read(name).as_bytes())),
        );
    }
    Value::Object(hashes)
}

async fn call(app: &Embedded, action: &str, body: Option<&Value>, status: u16) -> Value {
    let url = format!("dreaming://localhost/api/v1/{action}");
    let req = match body {
        Some(data) => Request::post(url)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-dreaming-view", "workspace")
            .body(serde_json::to_vec(data).unwrap())
            .unwrap(),
        None => Request::get(url)
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap(),
    };
    let reply = app.handle(WINDOW, req).await;
    assert!(!reply.headers().contains_key(header::SET_COOKIE));
    assert_eq!(reply.status(), status, "{action}");
    serde_json::from_slice(reply.body()).unwrap()
}

async fn settled(app: &Embedded) -> Value {
    tokio::time::timeout(Duration::from_secs(16), async {
        loop {
            let view = call(app, "chat", None, 200).await;
            let row = &view["threads"][0];
            assert_ne!(row["status"], "failed", "{row}");
            if row["status"] == "completed" {
                return row.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

fn receipts(thread: &Value) {
    let rows = thread["messages"].as_array().unwrap();
    assert_eq!(rows[0]["text"], PROMPT);
    assert!(thread["profile"]["sent"] == true);
    assert!(thread["profile"]["version"] == 1);
    let tools: Vec<_> = rows
        .iter()
        .filter(|r| r["role"] == "tool")
        .map(|r| r["text"].as_str().unwrap())
        .collect();
    let commands: Vec<_> = tools
        .iter()
        .filter(|s| s.starts_with("Command\n") || s.starts_with("Result\n"))
        .copied()
        .collect();
    assert_eq!(commands.len(), 4);
    assert_eq!(
        commands[0],
        "Command\n#1 · /usr/bin/python3 -I -B -S check.py\ncwd: ."
    );
    assert!(commands[1].starts_with("Result\n#1 · failed · exit 1 ·"));
    assert!(commands[1].contains("FAIL bulk.json: expected 8 cents, got 6"));
    assert_eq!(
        commands[2],
        "Command\n#2 · /usr/bin/python3 -I -B -S check.py\ncwd: ."
    );
    assert!(commands[3].starts_with("Result\n#2 · completed · exit 0 ·"));
    assert!(commands[3].contains("PASS bulk.json: 8 cents\nPASS tie.json: 62 cents"));
    let patch = tools.iter().position(|s| s.starts_with("Diff\n")).unwrap();
    assert!(tools[patch].contains("+    cents = Decimal(price) * 100 * quantity"));
    assert!(tools[patch].contains("+++ b/tie.json"));
    // File changes must occur between tests. The transport deliberately
    // flushes only the final diff at turn completion, not as a file event.
    assert!(tools[..patch].contains(&commands[3]));
    let files = tools
        .iter()
        .position(|s| s.starts_with("Files\ncompleted\npricing.py\nsuite.json\ntie.json"))
        .unwrap();
    assert!(tools[..files].contains(&commands[1]) && tools[files..].contains(&commands[2]));
    assert!(rows.iter().any(|m| m["role"] == "assistant"
        && m["text"] == "Controlled run: one failing line fixed. All three checks now pass."));
    assert!(!thread.to_string().contains("simulated-session"));
}

// The provider described three paths. Make a distinct, purely reviewer-owned
// edit *after* its turn. The scanner must measure the folder, not replay that
// report, and neither view can establish authorship.
const NOTE: &str = "Notes draft <tag>.md";
const PRIVATE: &str = "redaction.secret";

async fn observe(app: &Embedded, project: &Path, thread: &Value, query: &Value, outside: bool) {
    let index = project.join(".git/index");
    let start = fs::read(&index).unwrap();
    let reply = call(app, "chat/changes", Some(query), 200).await;
    assert_eq!(reply["projectId"], query["projectId"]);
    assert_eq!(reply["revision"], query["expectedRevision"]);
    assert_eq!(reply["workspaceStatusScope"], query["expectedStatusScope"]);
    let result = &reply["changes"];
    assert_eq!(result["omitted"], usize::from(outside));
    let rows = result["files"].as_array().unwrap();
    assert_eq!(rows.len(), 3 + usize::from(outside));
    for (name, state) in [
        ("pricing.py", "modified"),
        ("suite.json", "modified"),
        ("tie.json", "untracked"),
    ] {
        assert!(rows.contains(&json!({"path":name,"index":"unchanged","worktree":state})));
    }
    if outside {
        assert!(rows.contains(&json!({"path":NOTE,"index":"added","worktree":"modified"})));
    }
    assert_eq!(fs::read(&index).unwrap(), start);
    assert_eq!(
        call(app, "chat", None, 200).await["threads"],
        json!([thread])
    );
    for value in [
        PRIVATE,
        "QA only",
        "private-qa-only",
        project.to_str().unwrap(),
    ] {
        assert!(!reply.to_string().contains(value));
    }
    assert!(!thread.to_string().contains(NOTE));
    assert!(!thread.to_string().contains(PRIVATE));
}

async fn compare_local(app: &Embedded, project: &Path, thread: &Value) -> Value {
    let workspace = call(app, "workspace", None, 200).await;
    let current = call(app, "chat", None, 200).await;
    let query = json!({"projectId":workspace["projectId"],"expectedRevision":workspace["revision"],
        "expectedStatusScope":current["workspaceStatusScope"]});
    observe(app, project, thread, &query, false).await;
    fs::write(project.join(NOTE), "QA only\n").unwrap();
    git(project, &["add", "--", NOTE]);
    fs::write(project.join(NOTE), "QA only, edited\n").unwrap();
    fs::write(project.join(PRIVATE), "private-qa-only\n").unwrap();
    observe(app, project, thread, &query, true).await;
    query
}

#[tokio::main(flavor = "current_thread")]
pub(super) async fn run() {
    let tmp = tempfile::Builder::new()
        .prefix("controlled-edit-")
        .tempdir()
        .unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let project = root.join("Dreaming demo β");
    let data = root.join("data");
    seed(&root, &project);
    let open = || {
        Embedded::new(Service::open(&data, &project).unwrap(), [b"asset"; 5])
            .unwrap()
            .with_local_status()
    };
    let app = open();
    assert_eq!(
        call(&app, "chat", None, 200).await["workspaceWriteAvailable"],
        false
    );
    let workspace = call(&app, "workspace", None, 200).await;
    let id = &workspace["projectId"];
    let profile = json!({"action":"profile.create","requestId":"new","projectId":id,"expectedRevision":0,
      "payload":{"id":"builder","name":"Offline Engineer","profileVersion":0,
        "profile":{"role":"engineer","runtime":"codex","provider_instance":"codex","model":"fixture",
        "reasoning":null,"system_prompt":INSTRUCTIONS,"mode":"ask","environment":"project","worktree":"project",
        "supervisor_default":false,"skills":[],
        "grants":[{"capability":"read","resource":"host-readable"},{"capability":"write","resource":"project"},
        {"capability":"shell","resource":"sandbox"}]}}});
    let created = call(&app, "commands", Some(&profile), 200).await;
    assert_eq!(created["missions"], json!([]));
    let mut req = json!({"requestId":"edit","projectId":id,"provider":"codex","mode":"workspace-write",
        "prompt":PROMPT,"profile":{"id":"builder","version":1}});
    call(&app, "chat/send", Some(&req), 422).await;
    clean(&project);
    assert!(app.set_project_edits(true));
    assert_eq!(
        call(&app, "chat", None, 200).await["workspaceWriteAvailable"],
        true
    );
    let admitted = call(&app, "chat/send", Some(&req), 200).await;
    let thread = settled(&app).await;
    assert_eq!(admitted["selectedThreadId"], thread["id"]);
    receipts(&thread);
    let hashes = inspect(&project, false);
    assert!(call(&app, "chat", None, 200)
        .await
        .get("workspaceStatusScope")
        .is_none());
    assert!(app.set_project_edits(false));
    assert!(app.set_status_access(true));
    let observed = compare_local(&app, &project, &thread).await;
    // Local review must not enable a second provider turn.
    let mut denied = req.clone();
    denied["requestId"] = json!("status-only");
    denied["threadId"] = thread["id"].clone();
    call(&app, "chat/send", Some(&denied), 422).await;
    assert_eq!(
        call(&app, "chat", None, 200).await["workspaceWriteAvailable"],
        false
    );
    drop(app);
    let app = open();
    let restored = call(&app, "chat", None, 200).await;
    assert_eq!(restored["workspaceWriteAvailable"], false);
    call(&app, "chat/changes", Some(&observed), 409).await;
    assert_eq!(restored["threads"], json!([thread]));
    req["requestId"] = json!("no-replay");
    req["threadId"] = thread["id"].clone();
    call(&app, "chat/send", Some(&req), 422).await;
    assert_eq!(
        call(&app, "chat", None, 200).await["threads"],
        restored["threads"]
    );
    assert_eq!(inspect(&project, true), hashes);
    drop(app);
    let mut report = json!({"driver":"controlled-edit", "nativeModel":false,
        "localObservation":{"reported":3,"before":3,"after":4,"omitted":1,"statusOnlySend":422,"staleScope":409,"attribution":"unknown"},
        "beforeGrant":422,"afterRestart":422,"grants":[false,true,false],"exitCodes":[1,0],"edited":hashes});
    if env::args().nth(1).as_deref() == Some("--review-fixture") {
        report["review"] = json!(tmp.keep());
    }
    println!("{report}");
}
