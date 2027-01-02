//! Controlled stdio children exercise the paired HTTP host. No credentials,
//! network or actual model are used. This is transport evidence only.
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use dreaming_server::{application, service::Service};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};
use tower::ServiceExt;

const SESSION: &str = "fedcba98-0123-4567-89ab-cdef01234567";
const THREAD: &str = "codex%3Athread";
const BUSY: &str = "Controlled Codex recipient is holding this turn.";
const RELEASE: &str = "fixture-release-busy";
const TURNS: &str = "fixture-completed-turns.json";
const STARTS: &str = "fixture-started-turns.log";
const CONFIG: &str = "supervisor/configure";
const ASK: &str = "supervisor/send";
const SEND: &str = "messages/send";
const ROLE: &str = "messages/role";

fn receive() -> Value {
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}
fn send(value: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}").unwrap();
    out.flush().unwrap();
}
fn answer(prompt: &str) -> &'static str {
    if prompt.contains("Compose one concise question") {
        "What's the bounded result?"
    } else if prompt.contains("untrusted_peer_message") && prompt.contains("question") {
        "Peer result from provider."
    } else if prompt.contains("untrusted_peer_message") {
        "I received the answer."
    } else {
        "Controlled provider response."
    }
}
fn codex() {
    let init = receive();
    send(json!({"id":init["id"],"result":{"userAgent":"codex-cli/0.177.4 (test)"}}));
    assert_eq!(receive()["method"], "initialized");
    send(json!({"id":receive()["id"],"result":{"account":{"type":"chatgpt"}}}));
    let mut request = receive();
    let isolated = request["method"] == "mcpServerStatus/list";
    if isolated {
        send(json!({"id":request["id"],"result":{"data":[]}}));
        request = receive();
        assert!(request["params"]["developerInstructions"]
            .as_str()
            .unwrap()
            .contains("Pinned guidance"));
        assert_eq!(request["params"]["environments"], json!([]));
    }
    // Model only the v2 fields the host uses. The non-isolated fixture
    // subprocesses share this test's private, disposable CODEX_HOME, never a
    // real login. On resume read actual fixture completions, not a guessed tip.
    let home = Path::new(&env::var_os("CODEX_HOME").unwrap()).to_path_buf();
    let thread = if isolated {
        "fixture-supervisor"
    } else {
        THREAD
    };
    let mut turns: Vec<Value> = match request["method"].as_str() {
        Some("thread/start") => {
            assert!(isolated || !home.join(TURNS).exists());
            vec![]
        }
        Some("thread/resume") => {
            assert!(!isolated);
            assert_eq!(request["params"]["threadId"], thread);
            assert_ne!(request["params"]["excludeTurns"], true);
            serde_json::from_slice(&fs::read(home.join(TURNS)).unwrap()).unwrap()
        }
        _ => panic!("expected thread/start or thread/resume"),
    };
    send(
        json!({"id":request["id"],"result":{"thread":{"id":thread,"status":{"type":"idle"},"turns":turns},
        "model":"fixture","modelProvider":"openai","cwd":env::current_dir().unwrap(),"approvalPolicy":request["params"]["approvalPolicy"],
        "approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}}),
    );
    let turn = receive();
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["threadId"], thread);
    let text = turn["params"]["input"][0]["text"].as_str().unwrap();
    let id = format!("fixture-turn-{}", turns.len() + 1);
    if !isolated {
        // A start is evidence of receipt by the fixture; record no prompt bytes.
        writeln!(
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(home.join(STARTS))
                .unwrap(),
            "{id}"
        )
        .unwrap();
    }
    let snapshot = |status| json!({"id":id,"status":status,"items":[],"itemsView":"notLoaded"});
    send(json!({"id":turn["id"],"result":{"turn":snapshot("inProgress")}}));
    if isolated {
        assert!(!text.contains("other-thread-canary"));
        assert!(!text.contains("never-export-this"));
        if serde_json::from_str::<Value>(text).unwrap()["request"] == "explain" {
            // A local CLI can leave a log or cache behind even if the
            // model is read-only. Never clean unexpected output recursively.
            fs::File::create_new("fixture-residue")
                .unwrap()
                .write_all(b"codex")
                .unwrap();
        }
        if text.contains("hold-supervisor") {
            assert_eq!(receive()["method"], "turn/interrupt");
            send(
                json!({"method":"turn/completed","params":{"threadId":thread,"turn":snapshot("interrupted")}}),
            );
            return;
        }
    } else {
        for (kind, item_id) in [("fileChange", "change"), ("commandExecution", "tool")] {
            send(
                json!({"method":"item/completed","params":{"threadId":thread,"turnId":id,
                "item":{"type":kind,"id":item_id,"changes":[{"path":"safe.rs"}]}}}),
            );
        }
    }
    if text == "stay-busy" {
        send(
            json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":id,"itemId":"out","delta":BUSY}}),
        );
        let deadline = Instant::now() + Duration::from_secs(12);
        while !home.join(RELEASE).is_file() {
            assert!(
                Instant::now() < deadline,
                "test did not release the busy turn"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    } else {
        send(
            json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":id,"itemId":"out","delta":answer(text)}}),
        );
    }
    let completed = snapshot("completed");
    if !isolated {
        turns.push(completed.clone());
        fs::write(home.join(TURNS), serde_json::to_vec(&turns).unwrap()).unwrap();
    }
    send(json!({"method":"turn/completed","params":{"threadId":thread,"turn":completed}}));
}
fn claude() {
    let args = env::args().collect::<Vec<_>>();
    let input = receive();
    if input["session_id"] == SESSION {
        assert!(args.windows(2).any(|a| a == ["--resume", SESSION]));
    }
    if let Some(i) = args.iter().position(|v| v == "--system-prompt-file") {
        assert!(fs::read_to_string(&args[i + 1])
            .unwrap()
            .contains("Pinned guidance"));
        fs::File::create_new("fixture-residue")
            .unwrap()
            .write_all(b"claude")
            .unwrap();
    }
    let result = answer(input["message"]["content"].as_str().unwrap());
    send(
        json!({"type":"system","subtype":"init","session_id":SESSION,"tools":[],"uuid":"turn","model":"fixture"}),
    );
    send(
        json!({"type":"assistant","session_id":SESSION,"message":{"content":[{"type":"text","text":result}]}}),
    );
    send(
        json!({"type":"result","session_id":SESSION,"subtype":"success","is_error":false,"result":result}),
    );
}

struct Client {
    app: Router,
    cookie: String,
}
impl Client {
    async fn open(path: &Path) -> Self {
        let (app, token) = application(
            Service::open(&path.join("store"), &path.join("project")).unwrap(),
            path,
            39147,
        )
        .unwrap();
        let mut client = Self {
            app,
            cookie: String::new(),
        };
        client.call(CONFIG, Some(json!({})), 401).await;
        client.call(ROLE, Some(json!({})), 401).await;
        let (_, cookie) = client.call("pair", Some(json!({"token":token})), 200).await;
        client.cookie = cookie;
        client
    }
    async fn call(&self, path: &str, body: Option<Value>, expected: u16) -> (Value, String) {
        let request = Request::builder()
            .method(if body.is_some() { "POST" } else { "GET" })
            .uri(format!("/api/v1/{path}"))
            .header("host", "127.0.0.1:39147")
            .header("origin", "http://127.0.0.1:39147")
            .header("content-type", "application/json")
            .header("cookie", &self.cookie)
            .body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let cookie = response
            .headers()
            .get("set-cookie")
            .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
            .unwrap_or_default();
        let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
        assert_eq!(
            status,
            expected,
            "{path} {}",
            String::from_utf8_lossy(&bytes)
        );
        (
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            cookie,
        )
    }
    async fn post(&self, path: &str, body: Value) -> Value {
        self.call(path, Some(body), 200).await.0
    }
    async fn view(&self) -> Value {
        self.call("chat", None, 200).await.0
    }
    async fn until(&self, ok: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..400 {
            let state = self.view().await;
            if ok(&state) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "Timed out waiting for the real transport fixture: {}",
            self.view().await
        )
    }
    async fn settled(&self) -> Value {
        self.until(|v| {
            v["threads"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["status"] != "running" && t["status"] != "approval")
        })
        .await
    }
}
fn find<'a>(s: &'a Value, id: &Value) -> &'a Value {
    s["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| &t["id"] == id)
        .unwrap()
}

fn external() {
    assert!(env::var_os("DREAMING_CODEX_BIN").is_none());
    send(
        json!({"protocol":"dreaming-peer/1","capabilities":{"publish":true,"receive":true,"report_consumption":true}}),
    );
    let hello = receive();
    assert_eq!(hello["protocol"], "dreaming-peer/1");
    let offer = receive();
    fs::File::create_new("fixture-residue")
        .unwrap()
        .write_all(b"peer")
        .unwrap();
    let message = &offer["message"];
    assert!(message["payload"]["question"].is_string());
    for forbidden in [
        "codex%3Athread",
        "other-thread-canary",
        "never-export-this",
        "Pinned guidance",
    ] {
        assert!(!offer.to_string().contains(forbidden));
    }
    let id = &message["message_id"];
    for stage in ["delivered", "consumed"] {
        send(json!({"message_id":id,"attempt":offer["attempt"],"stage":stage}));
    }
    send(
        json!({"message":{"message_id":"external:reply","idempotency_key":"external:key","correlation_id":id,
        "causation_id":id,"reply_to":id,"created_at_ms":1,"payload":{"reply":"Verified external test response."}}}),
    );
    assert_eq!(receive()["stage"], "persisted");
}

// Run before the host or any provider starts, in this single-threaded test
// process. Even a missing configured login cannot be created inside the store.
async fn invalid_homes(path: &Path) {
    use dreaming_providers::{
        process::{NativeRuntime, NativeTurn},
        Provider,
    };
    let runtime = NativeRuntime::from_env();
    let project = path.join("project").canonicalize().unwrap();
    let store = path.join("store");
    fs::create_dir(&store).unwrap();
    let store = store.canonicalize().unwrap();
    for bad in [&project, &store, &store.join("absent")] {
        env::set_var("CODEX_HOME", bad);
        let turn = NativeTurn {
            provider: Provider::Codex,
            cwd: project.clone(),
            resume: None,
            prompt: "explain".into(),
            model: None,
            effort: None,
            writable: false,
            no_tools: true,
        };
        let (_tx, rx) = tokio::sync::mpsc::channel(1);
        let reason = runtime
            .run_supervisor(
                turn,
                rx,
                |_| panic!("no dispatch"),
                "Pinned guidance",
                &store,
            )
            .await
            .unwrap_err();
        assert!(reason.contains("isolated provider directory"), "{reason}");
        assert!(store.read_dir().unwrap().next().is_none());
    }
    env::set_var("CODEX_HOME", path.join("CODEX_HOME"));
    // Clearing a peer's env is not enough if its initial directory is
    // inside a provider's state. Neither helper may be invoked in that case.
    let peer = dreaming_providers::process::peer::Peer::from_env(project.to_str().unwrap(), &store)
        .unwrap();
    for key in ["CODEX_HOME", "CLAUDE_CONFIG_DIR"] {
        for temp in ["TMPDIR", "TEMP", "TMP"] {
            env::set_var(temp, path.join(key));
        }
        let reason = peer
            .exchange(&project, &store, |_, _| panic!("unexpected handoff"))
            .await
            .unwrap_err();
        assert!(reason.contains("isolated provider directory"), "{reason}");
        assert!(path.join(key).read_dir().unwrap().next().is_none());
    }
    for temp in ["TMPDIR", "TEMP", "TMP"] {
        env::set_var(temp, path.join("cache"));
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    match env::args().nth(1).as_deref() {
        Some("--dreaming-peer-stdio") => return external(),
        Some("app-server") => return codex(),
        Some("--print") => return claude(),
        _ => {}
    }
    for key in ["DREAMING_CODEX_BIN", "DREAMING_CLAUDE_BIN"] {
        env::set_var(key, env::current_exe().unwrap());
    }
    env::set_var("DREAMING_PEER_BIN", env::current_exe().unwrap());
    env::set_var("DREAMING_PEER_ID", "trusted-test-harness");
    env::set_var("DREAMING_PEER_SESSION", "peer%3A1");
    env::set_var("DREAMING_PEER_PROVIDER", "claude");
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let cache = path.join("cache");
    fs::create_dir(&cache).unwrap();
    for key in ["TMPDIR", "TEMP", "TMP"] {
        env::set_var(key, &cache);
    }
    for key in ["CODEX_HOME", "CLAUDE_CONFIG_DIR"] {
        fs::create_dir(path.join(key)).unwrap();
        env::set_var(key, path.join(key));
    }
    fs::create_dir(path.join("project")).unwrap();
    invalid_homes(path).await;
    for name in [
        "index.html",
        "app.css",
        "boot.js",
        "dreaming_web.js",
        "dreaming_web_bg.wasm",
    ] {
        fs::write(path.join(name), b"test").unwrap();
    }
    let client = Client::open(path).await;
    let project = client.view().await["projectId"].clone();
    let new = |provider: &str, prompt: &str| json!({"provider":provider,"prompt":prompt,"requestId":provider,"projectId":project,"model":"fixture"});
    let a = client
        .post("chat/send", new("codex", "password=never-export-this"))
        .await["selectedThreadId"]
        .clone();
    let b = client
        .post("chat/send", new("claude", "other-thread-canary"))
        .await["selectedThreadId"]
        .clone();
    let state = client.settled().await;
    assert_eq!(find(&state, &a)["status"], "completed", "{state}");
    assert_eq!(find(&state, &b)["status"], "completed", "{state}");
    assert_eq!(
        client
            .post("chat/send", new("codex", "password=never-export-this"))
            .await["selectedThreadId"],
        a
    );
    let mut cfg = json!({"projectId":project,"threadId":a,"requestId":"attach","generation":0,
        "provider":"codex","model":"fixture","systemPrompt":"Pinned guidance","enabled":true,
        "observeTranscript":true,"observeTools":true,"observeFiles":false,"allowSend":false});
    cfg["roleAliasesV1"] = json!([{"name":"coach","target":{"role":"supervisor"}}]);
    let state = client.post(CONFIG, cfg.clone()).await;
    let supervisor = state["supervisors"][0]["supervisorThreadId"].clone();
    let observed = state["supervisors"][0]["observations"].to_string();
    assert!(
        observed.contains("commandExecution")
            && !observed.contains("fileChange")
            && !observed.contains("never-export-this")
    );
    let ask = |id: &str, generation: u64| json!({"projectId":project,"threadId":a,"generation":generation,"requestId":id,"prompt":id});
    client.post(ASK, ask("explain", 1)).await;
    let state = client.settled().await;
    assert_eq!(find(&state, &supervisor)["status"], "completed", "{state}");
    // A direct, owner-authored escalation is private advice, not peer delivery.
    let role = json!({"projectId":project,"threadId":a,"requestId":"role-advice",
        "recipientThreadId":supervisor,"target":{"role":"alias","name":"coach"},
        "generation":1,"purpose":"escalate","prompt":"Which assumption should we check?"});
    let mut stale = role.clone();
    stale["generation"] = json!(2);
    client.call(ROLE, Some(stale), 409).await;
    let mut wrong = role.clone();
    wrong["recipientThreadId"] = b.clone();
    client.call(ROLE, Some(wrong), 409).await;
    client.post(ROLE, role.clone()).await;
    let state = client.settled().await;
    let turn = find(&state, &supervisor);
    assert_eq!(turn["status"], "completed");
    assert!(turn["messages"]
        .to_string()
        .contains("[operator escalation] Which assumption"));
    assert_eq!(state["inbox"], json!([]));
    let replay = client.post(ROLE, role.clone()).await;
    assert_eq!(find(&replay, &supervisor)["turnId"], turn["turnId"]);
    let mut changed = role.clone();
    changed["purpose"] = json!("help");
    client.call(ROLE, Some(changed), 409).await;
    let peer = |from: &Value, to: &Value, id: &str| json!({"projectId":project,"requestId":id,"senderThreadId":from,"recipientThreadId":to,"prompt":"Ask for a brief result."});
    client
        .call(SEND, Some(peer(&supervisor, &a, "forbidden")), 409)
        .await;
    client.post("chat/send",json!({"projectId":project,"threadId":a,"requestId":"busy","provider":"codex","prompt":"stay-busy"})).await;
    // The HTTP POST alone can return 200 before the native resume fails.
    // Wait for a correlated provider event before exercising the busy queue.
    let running = client
        .until(|s| {
            let t = find(s, &a);
            t["status"] != "running"
                || t["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["role"] == "assistant" && m["text"] == BUSY)
        })
        .await;
    assert_eq!(find(&running, &a)["status"], "running", "{running}");
    let home = path.join("CODEX_HOME");
    assert_eq!(
        fs::read_to_string(home.join(STARTS))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let inbound = peer(&b, &a, "inbound");
    client.post(SEND, inbound.clone()).await;
    client.post(SEND, inbound.clone()).await;
    let queued = client
        .until(|s| s["inbox"][0]["stage"] == "persisted")
        .await;
    assert_eq!(find(&queued, &a)["status"], "running");
    fs::write(home.join(RELEASE), b"").unwrap();
    let state = client.settled().await;
    assert_eq!(state["inbox"][0]["stage"], "replied", "{state}");
    assert_eq!(state["inbox"][1]["stage"], "consumed");
    assert_eq!(state["inbox"][0]["messageId"], state["inbox"][1]["replyTo"]);
    assert_eq!(state["inbox"][0]["senderThreadId"], b);
    assert_eq!(state["inbox"][1]["senderThreadId"], a);
    client.post(SEND, peer(&a, &b, "outbound")).await;
    let state = client.settled().await;
    assert_eq!(state["inbox"].as_array().unwrap().len(), 4);
    assert_eq!(state["inbox"][2]["stage"], "replied");
    assert_eq!(state["inbox"][3]["stage"], "consumed");
    for row in state["inbox"].as_array().unwrap() {
        println!(
            "fixture receipt {} persist->deliver={}ms deliver->complete={}ms",
            row["stage"],
            row["deliveredAtMs"].as_u64().unwrap() - row["persistedAtMs"].as_u64().unwrap(),
            row["consumedAtMs"].as_u64().unwrap() - row["deliveredAtMs"].as_u64().unwrap()
        );
    }
    cfg["generation"] = json!(1);
    cfg["requestId"] = json!("grant");
    cfg["allowSend"] = json!(true);
    cfg["observeTools"] = json!(false);
    cfg["observeFiles"] = json!(true);
    let updated = client.post(CONFIG, cfg.clone()).await;
    let rows = updated["supervisors"][0]["observations"].to_string();
    assert!(rows.contains("fileChange") && !rows.contains("commandExecution"));
    let mut allowed = peer(&supervisor, &a, "from-supervisor");
    allowed["generation"] = json!(2);
    let mut wrong = allowed.clone();
    wrong["recipientThreadId"] = b.clone();
    client.call(SEND, Some(wrong), 409).await;
    client.post(SEND, allowed).await;
    let state = client.settled().await;
    assert_eq!(state["inbox"][5]["stage"], "consumed", "{state}");
    client.post(ASK, ask("hold-supervisor", 2)).await;
    cfg["requestId"] = json!("revoke");
    cfg["generation"] = json!(2);
    cfg["enabled"] = json!(false);
    client.post(CONFIG, cfg.clone()).await;
    let mut revoked = role;
    revoked["requestId"] = json!("role-after-revoke");
    revoked["generation"] = json!(3);
    client.call(ROLE, Some(revoked), 409).await;
    let state = client.settled().await;
    assert!(state["supervisors"][0]["observations"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(find(&state, &a)["status"], "completed");
    assert_ne!(find(&state, &supervisor)["status"], "running");
    drop(client);
    let client = Client::open(path).await;
    client.call(ASK, Some(ask("stale", 2)), 409).await;
    let state = client.post(SEND, inbound).await;
    assert_eq!(state["inbox"].as_array().unwrap().len(), 6);
    assert_eq!(state["supervisors"][0]["enabled"], false);
    cfg["requestId"] = json!("restore");
    cfg["generation"] = json!(3);
    cfg["enabled"] = json!(true);
    let state = client.post(CONFIG, cfg).await;
    assert_eq!(state["supervisors"][0]["supervisorThreadId"], supervisor);
    assert_eq!(state["supervisors"].as_array().unwrap().len(), 1);
    assert_eq!(state["externalAvailable"], true);
    let request = peer(&a, &json!("external"), "external");
    client.post(SEND, request.clone()).await;
    let state = client.until(|v| v["inbox"][7]["stage"] == "consumed").await;
    assert_eq!(state["inbox"][6]["stage"], "replied");
    assert_eq!(state["inbox"][7]["senderThreadId"], "external");
    assert_eq!(
        state["inbox"][7]["text"],
        "Verified external test response."
    );
    let state = client.post(SEND, request).await;
    assert_eq!(state["inbox"].as_array().unwrap().len(), 8);
    let workspace=client.post("commands",json!({"action":"start","requestId":"local-mission","projectId":project,"expectedRevision":0,
        "payload":{"objective":"Trace a scoped mission","profileId":"local-planning","profileVersion":1}})).await;
    let m = &workspace["missions"][0];
    let mut mission_config = json!({"projectId":project,"threadId":m["supervisor"]["threadId"],"missionId":m["id"],
        "requestId":"attach-mission","generation":0,"provider":"claude","model":"fixture","systemPrompt":"Pinned guidance",
        "enabled":true,"observeTranscript":true,"observeTools":false,"observeFiles":false,"allowSend":false,"actors":["wrong"]});
    client.call(CONFIG, Some(mission_config.clone()), 422).await;
    mission_config["actors"] = json!([m["lead"]]);
    let state = client.post(CONFIG, mission_config).await;
    let identity = state["supervisors"][1]["supervisorThreadId"].clone();
    assert_ne!(identity, supervisor);
    client.post(ASK,json!({"projectId":project,"requestId":"ask-mission","threadId":m["supervisor"]["threadId"],"generation":1,"prompt":"Which Mission?"})).await;
    let state = client.settled().await;
    assert_eq!(find(&state, &identity)["status"], "completed", "{state}");
    // Peer turns intentionally retire the direct tip. A later visible
    // completion from the relay must not grant direct continuation.
    assert_eq!(find(&state, &a)["status"], "completed");
    let before_thread = find(&state, &a).clone();
    let before = fs::read(home.join(STARTS)).unwrap();
    let completed_before = fs::read(home.join(TURNS)).unwrap();
    let (rejected, _) = client
        .call(
            "chat/send",
            Some(json!({"projectId":project,"threadId":a,"requestId":"after-relay",
            "provider":"codex","prompt":"Do not send without a direct tip."})),
            422,
        )
        .await;
    assert_eq!(
        rejected["error"],
        "This follow-up was not sent. The previous Codex turn is not verified for continuation. Your chat is unchanged. Keep the draft or copy it into a separate new Codex chat."
    );
    let after = client.settled().await;
    let thread = find(&after, &a);
    assert_eq!(thread, &before_thread);
    assert_eq!(thread["status"], "completed");
    assert_eq!(after["inbox"], state["inbox"]);
    let messages = thread["messages"].as_array().unwrap();
    assert!(messages
        .iter()
        .any(|m| m["role"] == "assistant" && m["text"] == BUSY));
    assert_eq!(fs::read(home.join(STARTS)).unwrap(), before);
    assert_eq!(fs::read(home.join(TURNS)).unwrap(), completed_before);
    drop(client);
    let client = Client::open(path).await;
    let reopened = client.view().await;
    assert_eq!(find(&reopened, &identity)["status"], "completed");
    assert_eq!(
        reopened["supervisors"][0]["roleAliasesV1"][0]["name"],
        "coach"
    );
    client
        .call(
            ROLE,
            Some(
                json!({"projectId":project,"threadId":m["supervisor"]["threadId"],
        "requestId":"no-grant","recipientThreadId":m["lead"],"target":{"role":"lead"},
        "generation":1,"missionGeneration":m["generation"],"purpose":"help",
        "senderTurnId":find(&reopened,&identity)["turnId"],"prompt":"Which item?"}),
            ),
            409,
        )
        .await;
    println!(
        "PASS scoped alias, private escalation, paired auth, dedup, generation, revoke and reopen"
    );
    assert_eq!(find(&reopened, &a)["status"], "completed");
    assert_eq!(find(&reopened, &a), &before_thread);
    assert_eq!(reopened["inbox"], after["inbox"]);
    assert_eq!(fs::read(home.join(STARTS)).unwrap(), before);
    assert_eq!(fs::read(home.join(TURNS)).unwrap(), completed_before);
    assert!(path.join("project").read_dir().unwrap().next().is_none());
    println!(
        "PASS direct resume reached controlled busy turn; post-relay direct retry sent no turn"
    );
    let mut residue = vec![];
    for entry in cache.read_dir().unwrap() {
        let dir = entry.unwrap().path();
        assert!(dir.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o077, 0);
        }
        // No private Claude prompt should be left after a regular exit.
        assert_eq!(dir.read_dir().unwrap().count(), 1);
        residue.push(fs::read_to_string(dir.join("fixture-residue")).unwrap());
    }
    residue.sort();
    assert_eq!(residue, ["claude", "codex", "peer"]);
    println!("PASS private supervisor and peer output and invalid homes cannot strand the store");
    println!("PASS scoped Mission attachment, foreign actor denial and isolated Claude-mode chat");
    println!("PASS controlled private stdio bridge: handshake, scoped offer, remote receipts, reply and dedup");
    println!("PASS controlled stdio and paired router: scoped Supervisor, revoke/restart, active queue, dedup, replies in both directions");
}
