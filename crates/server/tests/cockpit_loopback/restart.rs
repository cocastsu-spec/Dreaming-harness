//! One disposable owner, one synthetic grant, separate OS processes.
//! No credentials, real provider, remote service or WebView are involved.
use super::*;
use axum::http::header;
use dreaming_server::embedded::{Embedded, ORIGIN, WINDOW};
use std::process::Command;

pub(super) fn verify() {
    let tmp = private_owner();
    let root = tmp.path().canonicalize().unwrap();
    let project = root.join("project");
    for dir in ["project", "direct-login", "home", "tmp"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    fs::write(root.join("direct-login/direct-only"), b"not an account").unwrap();
    fs::write(project.join("owner-loopback"), b"isolated").unwrap();
    fs::write(project.join("finish-turn"), b"ok").unwrap();
    let id = Service::open(&root.join("store"), &project)
        .unwrap()
        .view()
        .unwrap()
        .project_id;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let grant = json!({"projectId":id,"origin":format!("http://{}",listener.local_addr().unwrap()),
        "serviceId":"test-service","credentialRef":KEY,"expiresAt":now()+120,"ttlSeconds":60,"codex":true});
    let upstream = std::thread::spawn(move || serve(listener, [MODEL, MODEL]));
    let exe = env::current_exe().unwrap();
    for phase in ["start", "resume", "removed"] {
        let mut cmd = Command::new(&exe);
        cmd.current_dir(&root)
            .env_clear()
            .arg("--private-owner")
            .env("DREAMING_OWNER_PHASE", phase)
            .env("DREAMING_CODEX_BIN", &exe)
            .env("CODEX_HOME", root.join("direct-login"))
            .env("HOME", root.join("home"))
            .env("USERPROFILE", root.join("home"));
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        for key in ["TEMP", "TMP", "TMPDIR"] {
            cmd.env(key, root.join("tmp"));
        }
        if phase != "removed" {
            cmd.env("DREAMING_COCKPIT_GRANT", grant.to_string())
                .env(KEY, TOKEN);
        }
        assert!(cmd.status().unwrap().success(), "owner phase {phase}");
    }
    upstream.join().unwrap();
    assert!(project.join("resumed").is_file());
    assert_eq!(fs::read_dir(root.join("direct-login")).unwrap().count(), 1);

    assert_eq!(
        fs::read(root.join("direct-login/direct-only")).unwrap(),
        b"not an account"
    );

    // No relaxation of the store boundary for unrelated entries or
    // counterfeit route names. Use a fresh real store for each case.
    for (i, entry) in ["other-subdirectory", "cockpit-codex/not-a-route"]
        .iter()
        .enumerate()
    {
        let store = root.join(format!("invalid-{i}"));
        drop(Service::open(&store, &project).unwrap());
        fs::create_dir_all(store.join(entry)).unwrap();
        assert!(Service::open(&store, &project).is_err());
        assert!(store.join(entry).is_dir());
    }
    println!("PASS isolated Cockpit restart, pinned resume, grant retirement and unrelated directory rejection");
}

async fn call(app: &Embedded, action: &str, body: Option<Value>, status: u16) -> Value {
    let url = format!("dreaming://localhost/api/v1/{action}");
    let request = if let Some(body) = body {
        Request::post(url)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-dreaming-view", "workspace")
            .body(serde_json::to_vec(&body).unwrap())
            .unwrap()
    } else {
        Request::get(url)
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap()
    };
    let reply = app.handle(WINDOW, request).await;
    assert_eq!(reply.status(), status, "{action}");
    assert!(!reply.headers().contains_key(header::SET_COOKIE));
    for value in [
        TOKEN,
        KEY,
        "test-service",
        "private-label",
        "not-in-scope",
        "direct-only",
    ] {
        assert!(!String::from_utf8_lossy(reply.body()).contains(value));
    }
    serde_json::from_slice(reply.body()).unwrap_or(Value::Null)
}

pub(super) async fn owner() {
    let root = env::current_dir().unwrap();
    assert!(root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("dreaming-owner-"));
    assert_eq!(
        fs::read(root.join("project/owner-loopback")).unwrap(),
        b"isolated"
    );
    let phase = env::var("DREAMING_OWNER_PHASE").unwrap();
    assert!(matches!(phase.as_str(), "start" | "resume" | "removed"));
    let service = Service::open(&root.join("store"), &root.join("project"))
        .expect("same owner can reopen store");
    let app = Embedded::new(service, [b"isolated"; 5]).unwrap();
    let chat = call(&app, "chat", None, 200).await;
    assert_eq!(chat["workspaceWriteAvailable"], false);
    let mut req =
        json!({"projectId":chat["projectId"],"requestId":phase,"provider":"codex","prompt":phase});
    let first = phase == "start";
    if first {
        assert_eq!(chat["threads"], json!([]));
    } else {
        assert_eq!(chat["threads"].as_array().unwrap().len(), 1);
        let row = &chat["threads"][0];
        assert_eq!(row["status"], "completed");
        assert_eq!(row["cockpitPin"]["effective"], MODEL);
        assert_eq!(row["cockpitPin"]["reasoning"], "high");
        assert_eq!(row["mode"], "read-only");
        req["threadId"] = row["id"].clone();
    }
    if phase == "removed" {
        assert_eq!(
            call(&app, "workspace", None, 200).await["router"]["status"],
            "unconfigured"
        );
        call(&app, "chat/send", Some(req), 422).await;
        assert_eq!(
            call(&app, "chat", None, 200).await["threads"],
            chat["threads"]
        );
        return;
    }
    call(
        &app,
        "cockpit/refresh",
        Some(json!({"projectId":chat["projectId"]})),
        403,
    )
    .await;
    let route = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let view = call(&app, "workspace", None, 200).await;
            if view["router"]["status"] == "available" {
                break view["router"].clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    if first {
        req["model"] = json!(MODEL);
        req["effort"] = json!("high");
        req["routerInstanceId"] = route["instanceId"].clone();
    } else {
        assert_eq!(
            chat["threads"][0]["cockpitPin"]["instanceId"],
            route["instanceId"]
        );
    }
    let sent = call(&app, "chat/send", Some(req), 200).await;
    if !first {
        assert_eq!(chat["threads"][0]["id"], sent["selectedThreadId"]);
    }
    for _ in 0..320 {
        let state = call(&app, "chat", None, 200).await;
        let row = &state["threads"][0];
        if row["status"] == "completed" {
            assert_eq!(row["cockpitPin"]["instanceId"], route["instanceId"]);
            assert_eq!(row["cockpitPin"]["requested"], MODEL);
            assert_eq!(
                row["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["role"] == "user")
                    .count(),
                if first { 1 } else { 2 }
            );
            return;
        }
        assert_eq!(row["status"], "running");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("controlled route did not finish");
}
