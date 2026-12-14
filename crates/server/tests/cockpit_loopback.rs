//! Paired HTTP + real loopback GETs + isolated stdio child. All upstream data is synthetic.
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use dreaming_server::{application, service::Service};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

#[cfg(feature = "desktop")]
#[path = "cockpit_loopback/restart.rs"]
mod restart;

const TOKEN: &str = "synthetic-grant-marker";
const MODEL: &str = "test%3Aλ";
const KEY: &str = "DREAMING_COCKPIT_KEY_TEST";
const ROUTE: &str = "dreaming_cockpit";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn upstream(listener: TcpListener) {
    serve(listener, [MODEL, "replacement"]);
}

fn serve(listener: TcpListener, models: [&str; 2]) {
    for model in models {
        for (path, body) in [
            (
                "/v1/cockpit/connection",
                json!({"product":"cockpit-tools","protocolVersion":1,"serviceId":"test-service","status":"active","models":[model],"keyLabel":"private-label","capabilities":{"responses":true,"usage":true}}),
            ),
            (
                "/v1/models",
                json!({"data":[{"id":model,"owned_by":"configured-upstream","capabilities":["completion","tools"],"model_info":{"supported_reasoning_efforts":["high"]}},{"id":"not-in-scope"}]}),
            ),
            (
                "/v1/cockpit/quota",
                json!({"version":1,"scope":"api_key_account_pool","stale":false,"updatedAt":now(),"accountCount":3,"availableAccountCount":2,"weeklyRemainingPercent":175,"weeklyCapacityPercent":300,"fiveHourRemainingPercent":125,"fiveHourCapacityPercent":200}),
            ),
            (
                "/v1/cockpit/usage?range=week",
                json!({"product":"cockpit-tools","protocolVersion":1,"updatedAt":now()*1000,"range":"week","usage":{"totalTokens":57,"estimatedCostUsd":0.03}}),
            ),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
            assert_eq!(lines.next().unwrap(), format!("GET {path} HTTP/1.1"));
            assert!(lines
                .take_while(|l| !l.is_empty())
                .any(|l| l.eq_ignore_ascii_case(&format!("Authorization: Bearer {TOKEN}"))));
            let body = body.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    }
}

fn frame(method: &str) -> Value {
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    let input: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(input["method"], method);
    input["params"].clone()
}
fn send(v: Value) {
    println!("{v}");
    io::stdout().flush().unwrap();
}
fn respond(method: &str, result: Value) {
    frame(method);
    send(json!({"id":method,"result":result}));
}

fn child() {
    assert!(env::var_os(KEY).is_none() && env::var_os("DREAMING_COCKPIT_GRANT").is_none());
    assert_eq!(env::var("DREAMING_ROUTED_API_KEY").unwrap(), TOKEN);
    let args = env::args().collect::<Vec<_>>();
    assert!(args.iter().all(|s| !s.contains(TOKEN)));
    let config = args
        .iter()
        .find(|s| s.starts_with("model_providers.dreaming_cockpit="))
        .unwrap();
    let base = config
        .split_once("base_url=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert!(base.starts_with("http://127.0.0.1:") && base.ends_with("/v1"));
    let home = Path::new(&env::var_os("CODEX_HOME").unwrap())
        .canonicalize()
        .unwrap();
    respond(
        "initialize",
        json!({"userAgent":"dreaming/0.177.4","codexHome":home}),
    );
    frame("initialized");
    respond("account/read", json!({"requiresOpenaiAuth":false}));
    respond(
        "config/read",
        json!({"config":{"model_provider":ROUTE,
        "model_providers":{(ROUTE):{"base_url":base,"env_key":"DREAMING_ROUTED_API_KEY","wire_api":"responses","requires_openai_auth":false}},
        "shell_environment_policy":{"inherit":"none","exclude":["DREAMING_ROUTED_API_KEY"]}}}),
    );
    let owner = Path::new("owner-loopback").is_file();
    let resumed = owner && Path::new("turn-started").is_file();
    let method = if resumed {
        "thread/resume"
    } else {
        "thread/start"
    };
    let thread = frame(method);
    assert_eq!(thread["model"], MODEL);
    assert_eq!(thread["modelProvider"], ROUTE);
    if resumed {
        assert_eq!(thread["threadId"], "test-session");
    } else {
        assert_eq!(thread["allowProviderModelFallback"], false);
    }
    if owner {
        let cwd = env::current_dir().unwrap().canonicalize().unwrap();
        let root = cwd.parent().unwrap();
        assert!(root
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("dreaming-owner-"));
        assert!(home.starts_with(root) && !home.starts_with(&cwd));
        assert!(!home.starts_with(root.join("direct-login")) && !home.join("direct-only").exists());
        let marker = home.join("synthetic-session");
        if resumed {
            assert!(!home.starts_with(root.join("store")));
            assert_eq!(fs::read(marker).unwrap(), b"test-session");
            fs::write("resumed", b"ok").unwrap();
        } else {
            fs::File::create_new(marker)
                .unwrap()
                .write_all(b"test-session")
                .unwrap();
        }
    }
    send(
        json!({"id":method,"result":{"thread":{"id":"test-session","turns":[{"status":"completed"}]},"model":MODEL,"modelProvider":ROUTE,
        "cwd":env::current_dir().unwrap(),"approvalPolicy":"untrusted","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}}),
    );
    let turn = frame("turn/start");
    assert_eq!(turn["model"], MODEL);
    assert_eq!(turn["effort"], "high");
    send(json!({"id":"turn","result":{"turn":{"id":"controlled-turn"}}}));
    // Hold the controlled child across a real catalog replacement.
    fs::write("turn-started", b"ok").unwrap();
    for _ in 0..600 {
        if Path::new("finish-turn").is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(Path::new("finish-turn").is_file());
    send(
        json!({"method":"turn/completed","params":{"threadId":"test-session","turn":{"id":"controlled-turn","status":"completed"}}}),
    );
}

struct Client {
    app: Router,
    cookie: String,
}
impl Client {
    async fn open(path: &Path) -> Self {
        let service = Service::open(&path.join("store"), &path.join("project")).unwrap();
        let (app, token) = application(service, path, 39271).unwrap();
        let mut client = Self {
            app,
            cookie: String::new(),
        };
        client.call("cockpit/refresh", Some(json!({})), 401).await;
        client.cookie = client
            .call("pair", Some(json!({"token":token})), 200)
            .await
            .1;
        client
    }
    async fn call(&self, path: &str, body: Option<Value>, expected: u16) -> (Value, String) {
        let req = Request::builder()
            .method(if body.is_some() { "POST" } else { "GET" })
            .uri(format!("/api/v1/{path}"))
            .header("host", "127.0.0.1:39271")
            .header("origin", "http://127.0.0.1:39271")
            .header("cookie", &self.cookie)
            .header("content-type", "application/json")
            .body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
            .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let cookie = res
            .headers()
            .get("set-cookie")
            .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned())
            .unwrap_or_default();
        assert_eq!(res.status().as_u16(), expected, "{path}");
        let bytes = to_bytes(res.into_body(), 1_000_000).await.unwrap();
        for hidden in [TOKEN, KEY, "private-label", "test-service", "not-in-scope"] {
            assert!(!String::from_utf8_lossy(&bytes).contains(hidden));
        }
        (
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            cookie,
        )
    }
}

// Both owner and paired paths must use a private data parent even on
// hosts with a cooperative group umask. Never lower the runtime guard.
fn private_owner() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("dreaming-owner-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir().unwrap()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("app-server") {
        return child();
    }
    #[cfg(feature = "desktop")]
    if env::args().nth(1).as_deref() == Some("--private-owner") {
        return restart::owner().await;
    }
    #[cfg(feature = "desktop")]
    restart::verify();
    let tmp = private_owner();
    let path = tmp.path();
    fs::create_dir(path.join("project")).unwrap();
    for name in [
        "index.html",
        "app.css",
        "boot.js",
        "dreaming_web.js",
        "dreaming_web_bg.wasm",
    ] {
        fs::write(path.join(name), b"test").unwrap();
    }
    let project = Service::open(&path.join("store"), &path.join("project"))
        .unwrap()
        .view()
        .unwrap()
        .project_id;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let grant = json!({"projectId":project,"origin":format!("http://{}",listener.local_addr().unwrap()),
        "serviceId":"test-service","credentialRef":KEY,"expiresAt":now()+120,"ttlSeconds":60,"codex":true});
    env::set_var("DREAMING_CODEX_BIN", env::current_exe().unwrap());
    env::set_var(KEY, TOKEN);
    let mut wrong = grant.clone();
    wrong["projectId"] = json!("other");
    env::set_var("DREAMING_COCKPIT_GRANT", wrong.to_string());
    let denied = Client::open(path).await;
    assert_eq!(
        denied.call("workspace", None, 200).await.0["router"]["status"],
        "authorization_required"
    );
    drop(denied);
    env::set_var("DREAMING_COCKPIT_GRANT", grant.to_string());
    let upstream = std::thread::spawn(move || upstream(listener));
    let c = Client::open(path).await;
    let refresh = || c.call("cockpit/refresh", Some(json!({"projectId":project})), 200);
    c.call("cockpit/refresh", Some(json!({"projectId":"other"})), 409)
        .await;
    c.call(
        "cockpit/refresh",
        Some(json!({"projectId":project,"origin":"evil"})),
        422,
    )
    .await;
    let router = refresh().await.0;
    assert_eq!(router["status"], "available");
    assert_eq!(router["execution"], "native_codex");
    assert_eq!(router["catalog"]["data"][0]["id"], MODEL);
    assert_eq!(
        router["quota"]["data"]["weekly"]["remainingBasisPoints"],
        5833
    );
    assert_eq!(
        router["quota"]["data"]["fiveHour"]["remainingBasisPoints"],
        6250
    );
    assert_eq!(router["usage"]["data"]["totalTokens"], 57);
    let mut start = json!({"requestId":"one","projectId":project,"provider":"codex","model":MODEL,"prompt":"synthetic","effort":"high","routerInstanceId":"wrong"});
    c.call("chat/send", Some(start.clone()), 422).await;
    start["routerInstanceId"] = router["instanceId"].clone();
    let view = c.call("chat/send", Some(start), 200).await.0;
    let id = view["selectedThreadId"].clone();
    let pin = view["threads"][0]["cockpitPin"].clone();
    assert_eq!(pin["requested"], MODEL);
    assert_eq!(pin["effective"], MODEL);
    let project_dir = path.join("project");
    for _ in 0..200 {
        if project_dir.join("turn-started").is_file() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(project_dir.join("turn-started").is_file());
    tokio::time::sleep(Duration::from_secs(5)).await;
    let next = refresh().await.0;
    assert_eq!(next["catalog"]["data"][0]["id"], "replacement");
    let mut row = c.call("chat", None, 200).await.0["threads"][0].clone();
    assert_eq!(row["status"], "running");
    assert_eq!(row["cockpitPin"], pin);
    fs::write(project_dir.join("finish-turn"), b"ok").unwrap();
    for _ in 0..200 {
        row = c.call("chat", None, 200).await.0["threads"][0].clone();
        if row["status"] != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(row["status"], "completed");
    assert_eq!(row["cockpitPin"], pin);
    c.call("chat/send",Some(json!({"requestId":"next","projectId":project,"provider":"codex","prompt":"blocked","threadId":id})),422).await;
    upstream.join().unwrap();
    println!("Controlled Cockpit v1 GETs, paired host, exact native route, removal and continuation denial passed.");
}
