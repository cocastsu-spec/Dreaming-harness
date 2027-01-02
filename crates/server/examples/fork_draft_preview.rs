//! Assisted Linux Chromium fixture; not a deployed transport or native OS
//! certification. Uses actual Embedded routes and a disposable Store.
#[cfg(feature = "desktop")]
mod fixture {
    use axum::http::{header, Request};
    use dreaming_server::{
        embedded::{Embedded, WINDOW},
        service::Service,
    };
    use dreaming_store::Store;
    use dreaming_ui_contract::fork_draft::ROUTE;
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{
        collections::BTreeMap,
        env, fs,
        io::{self, BufRead, Read, Write},
        path::Path,
    };

    const NAME: &str = "Source draft fixture";
    const SOURCE: &str = "source-fork-fixture";
    const SELECTED: &str = "Rewrite this second request 🦀";
    const PROOF: &str = "controlled-run-proof.json";
    const CURRENT_REUSE_QA: &str = "current-reuse-pending-fixture";
    const UNEXPECTED_PROVIDER: &str = "unexpected-provider-entry";
    const MAX_FRAME: u64 = 160 * 1024;

    fn seeded() -> Value {
        json!({
            "threads":[{
                "id":SOURCE,"provider":"codex","title":NAME,"status":"completed","turnId":"old-turn",
                "session":"provider-session-must-not-be-reused","stopping":false,"archiveRevision":2,
                "messages":[
                    {"role":"user","text":"First request"},
                    {"role":"assistant","text":format!("Prior literal <b>quoted context</b>\n{}", "Q".repeat(920))},
                    {"role":"tool","text":"DO_NOT_COPY_DIRECTORY_TOOL"},
                    {"role":"system","text":"DO_NOT_COPY_SYSTEM"},
                    {"role":"context","text":"DO_NOT_COPY_CONTEXT"},
                    {"role":"user","text":SELECTED},
                    {"role":"assistant","text":"DO_NOT_COPY_LATER"}
                ]
            }, {
                "id":"unverified-legacy","provider":"codex","title":"Unverified legacy fixture",
                "status":"completed","turnId":"legacy-turn","stopping":false,
                "messages":[{"role":"user","text":"DO_NOT_LIST_UNKNOWN_LEGACY_ORIGIN"}]
            }, {
                "id":"completed-relay-source","provider":"codex","title":"Historical Relay fixture",
                "status":"completed","turnId":"relay-then-done","stopping":false,
                "messages":[{"role":"user","text":"DO_NOT_LIST_SETTLED_RELAY_WRAPPER"}]
            }],
            "receipts":{
                "seed-direct-a":dreaming_slp::sha256(b"controlled native request a"),
                "seed-direct-b":dreaming_slp::sha256(b"controlled native request b"),
                "seed-relay-count-control":dreaming_slp::sha256(b"matching count is insufficient")
            },
            "selections":{
                "seed-direct-a":SOURCE,"seed-direct-b":SOURCE,
                "seed-relay-count-control":"completed-relay-source"
            },
            "relay":{
                "supervisors":[],"mailbox":dreaming_providers::Mailbox::default(),
                "exchanges":[{"sender":"completed-relay-source","recipient":"peer-fixture",
                    "generation":1,"turn":"relay-then-done","offset":1,
                    "route":null,"seq":null,"delivery":null,"done":true}]
            }
        })
    }

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    enum Input {
        Request {
            method: String,
            path: String,
            headers: BTreeMap<String, String>,
            body: String,
        },
        Inspect {
            #[serde(default)]
            durable: bool,
        },
        Restart,
        DenyNext,
        InspectArchived,
    }

    fn frame() -> Value {
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn emit(value: Value) {
        let mut out = io::stdout().lock();
        writeln!(out, "{value}").unwrap();
        out.flush().unwrap();
    }

    fn answer(method: &str, result: Value) -> Value {
        let req = frame();
        assert_eq!(req["method"], method);
        emit(json!({"id":req["id"],"result":result}));
        req["params"].clone()
    }

    fn provider() {
        let cwd = env::current_dir().unwrap();
        let temp = cwd.parent().unwrap();
        if temp.join(CURRENT_REUSE_QA).is_file() {
            // This separate qualification mode must never start even the
            // controlled provider. Witness entry before any protocol step.
            fs::write(temp.join(UNEXPECTED_PROVIDER), b"unexpected provider entry").unwrap();
            panic!("provider forbidden in current-reuse-pending fixture");
        }
        assert_eq!(
            fs::read(cwd.join("canary.txt")).unwrap(),
            b"owner fixture only"
        );
        answer(
            "initialize",
            json!({"userAgent":"Dreaming local test fixture"}),
        );
        assert_eq!(frame()["method"], "initialized");
        answer("account/read", json!({"account":{"type":"chatgpt"}}));
        let mut start = frame();
        if start["method"] == "mcpServerStatus/list" {
            emit(json!({"id":start["id"],"result":{"data":[]}}));
            start = frame();
        }
        assert_eq!(
            start["method"], "thread/start",
            "must not resume the source provider session"
        );
        assert_eq!(start["params"]["sandbox"], "read-only");
        assert!(start["params"]["threadId"].is_null());
        assert!(start["params"]["model"].is_null());
        let launched = "new-fixture-provider-session";
        let turn_id = "new-fixture-provider-turn";
        emit(json!({"id":start["id"],"result":{
            "thread":{"id":launched,"status":{"type":"idle"},"turns":[]},
            "model":"controlled-default","cwd":cwd,"approvalPolicy":start["params"]["approvalPolicy"],
            "approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}
        }}));
        let req = answer(
            "turn/start",
            json!({"turn":{"id":turn_id,"items":[],"status":"inProgress"}}),
        );
        assert_eq!(req["threadId"], launched);
        assert_eq!(
            req["sandboxPolicy"],
            json!({"type":"readOnly","networkAccess":false})
        );
        let prompt = req["input"][0]["text"].as_str().unwrap();
        assert!(prompt.ends_with(SELECTED) && !prompt.contains("DO_NOT_COPY"));
        let marker = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(temp.join(PROOF))
            .unwrap();
        serde_json::to_writer(
            marker,
            &json!({"freshReadOnly":true,
                "promptDigest":dreaming_slp::sha256(prompt.as_bytes())
            }),
        )
        .unwrap();
        emit(
            json!({"method":"item/completed","params":{"threadId":launched,"turnId":turn_id,
                "item":{"type":"agentMessage","id":"text","text":"Controlled new-turn receipt"}
            }}),
        );
        emit(
            json!({"method":"turn/completed","params":{"threadId":launched,
                "turn":{"id":turn_id,"status":"completed","items":[]}
            }}),
        );
    }

    fn embedded(data: &Path, project: &Path) -> Result<Embedded, Box<dyn std::error::Error>> {
        Ok(Embedded::new(
            Service::open(data, project)?,
            [b"fixture"; 5],
        )?)
    }

    fn database_image(path: &Path) -> io::Result<Vec<Option<Vec<u8>>>> {
        [
            "dreaming.sqlite3",
            "dreaming.sqlite3-wal",
            "dreaming.sqlite3-journal",
        ]
        .into_iter()
        .map(|name| match fs::read(path.join(name)) {
            Ok(contents) => Ok(Some(contents)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        })
        .collect()
    }

    fn normalized_messages(
        history: &Value,
    ) -> Result<Vec<(Value, Value, u64)>, Box<dyn std::error::Error>> {
        Ok(history["messages"]
            .as_array()
            .ok_or("missing fixture source messages")?
            .iter()
            .map(|msg| {
                (
                    msg["role"].clone(),
                    msg["text"].clone(),
                    msg["at_ms"].as_u64().unwrap_or_default(),
                )
            })
            .collect())
    }

    #[tokio::main(flavor = "current_thread")]
    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        if env::args().nth(1).as_deref() == Some("app-server") {
            provider();
            return Ok(());
        }
        let arguments: Vec<_> = env::args_os().skip(1).collect();
        let current_reuse_qa = match arguments.as_slice() {
            [] => false,
            [arg] if arg == "--current-reuse-pending" => true,
            _ => return Err("this fixture accepts only a clean isolated invocation".into()),
        };
        if env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("DREAMING_")) {
            return Err("this fixture accepts only a clean isolated invocation".into());
        }
        let tmp = tempfile::tempdir()?;
        let project = tmp.path().join("Fixture project");
        let data = tmp.path().join("data");
        fs::create_dir(&project)?;
        fs::write(project.join("canary.txt"), b"owner fixture only")?;
        if current_reuse_qa {
            fs::write(tmp.path().join(CURRENT_REUSE_QA), b"no provider entry")?;
        }
        // The only configured provider is this same compiled fixture. Neither
        // a caller-supplied executable nor a real provider credential is used.
        env::set_var("DREAMING_CODEX_BIN", env::current_exe()?);
        let now = Service::open(&data, &project)?;
        let project_id = now.view()?.project_id;
        drop(now);
        Store::open(&data, &project_id, "local-owner")?.chat_write(&seeded())?;
        let mut app = embedded(&data, &project)?;
        let mut before_draft = database_image(&data)?;
        let mut deny = false;
        let mut archive_attempted = false;
        let mut archive_accepted = false;
        let mut input = io::stdin().lock();
        loop {
            let mut raw = Vec::new();
            let read = input
                .by_ref()
                .take(MAX_FRAME + 1)
                .read_until(b'\n', &mut raw)?;
            if read == 0 {
                break;
            }
            if read as u64 > MAX_FRAME || raw.last() != Some(&b'\n') {
                return Err("oversize qualification fixture frame".into());
            }
            let msg = serde_json::from_slice::<Input>(&raw)?;
            let out = match msg {
                Input::Restart if !current_reuse_qa => {
                    drop(app);
                    app = embedded(&data, &project)?;
                    before_draft = database_image(&data)?;
                    json!({"restarted":true})
                }
                Input::DenyNext if !current_reuse_qa => {
                    deny = true;
                    json!({"armed":true})
                }
                Input::Inspect { durable } => {
                    let unchanged = database_image(&data)? == before_draft;
                    let saved = if durable {
                        // Only after the explicit controlled turn is settled.
                        // Respect the same exclusive Store ownership gate.
                        drop(app);
                        let view =
                            Store::open(&data, &project_id, "local-owner")?.chat_read::<Value>()?;
                        app = embedded(&data, &project)?;
                        view
                    } else {
                        let read = Request::get("dreaming://localhost/api/v1/chat")
                            .header("x-dreaming-view", "workspace")
                            .body(Vec::new())?;
                        let response = app.handle(WINDOW, read).await;
                        assert_eq!(response.status(), 200);
                        serde_json::from_slice(response.body())?
                    };
                    let threads = saved["threads"]
                        .as_array()
                        .ok_or("missing fixture history")?;
                    let source = threads
                        .iter()
                        .find(|x| x["id"] == SOURCE)
                        .ok_or("missing source")?;
                    let initial = &seeded()["threads"][0];
                    assert_eq!(normalized_messages(source)?, normalized_messages(initial)?);
                    for field in [
                        "id",
                        "provider",
                        "title",
                        "turnId",
                        "status",
                        "archiveRevision",
                        "stopping",
                    ] {
                        assert_eq!(source[field], initial[field]);
                    }
                    if durable {
                        assert_eq!(source["session"], initial["session"]);
                    }
                    assert_eq!(fs::read(project.join("canary.txt"))?, b"owner fixture only");
                    let run = match fs::read(tmp.path().join(PROOF)) {
                        Ok(data) => serde_json::from_slice(&data)?,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => Value::Null,
                        Err(e) => return Err(e.into()),
                    };
                    json!({"threads":threads.len(),"persistedReadback":durable,
                        "unchangedSourceAndProject":true,"databaseBytesUnchanged":unchanged,
                        "providerWitness":run})
                }
                Input::InspectArchived if current_reuse_qa && archive_accepted => {
                    // Independent durable proof, not the archived browser row.
                    // Original Inspect deliberately retains its old epoch-2
                    // assertions and is not loosened for this new journey.
                    let changed = database_image(&data)? != before_draft;
                    drop(app);
                    let saved = Store::open(&data, &project_id, "local-owner")?.chat_read::<Value>()?;
                    app = embedded(&data, &project)?;
                    let expected = seeded();
                    let rows = saved["threads"].as_array().ok_or("missing archived fixture history")?;
                    let original = expected["threads"].as_array().ok_or("missing seed rows")?;
                    assert_eq!(rows.len(), 3);
                    for seed in original {
                        let mut matches = rows.iter().filter(|row| row["id"] == seed["id"]);
                        let row = matches.next().ok_or("missing exact archived fixture row")?;
                        assert!(matches.next().is_none());
                        let archived = seed["id"] == SOURCE;
                        assert_eq!(normalized_messages(row)?, normalized_messages(seed)?);
                        for field in ["id", "provider", "title", "turnId", "status", "stopping", "session"] {
                            assert_eq!(row[field], seed[field]);
                        }
                        assert_eq!(row["archiveRevision"], if archived { 3 } else { 0 });
                        assert_eq!(row["archived"], archived);
                        assert_eq!(row["titleRevision"], 0);
                        assert_eq!(row["pinRevision"], 0);
                        assert_eq!(row["pinned"], false);
                        assert_eq!(row["mode"], "read-only");
                        for field in ["profile", "approval", "cockpitPin", "supervisorFor", "model", "effort"] {
                            assert!(row[field].is_null());
                        }
                    }
                    assert_eq!(saved["receipts"], expected["receipts"]);
                    assert_eq!(saved["selections"], expected["selections"]);
                    assert!(changed);
                    assert_eq!(fs::read(project.join("canary.txt"))?, b"owner fixture only");
                    assert!(matches!(fs::symlink_metadata(tmp.path().join(PROOF)),
                        Err(e) if e.kind() == io::ErrorKind::NotFound));
                    assert!(matches!(fs::symlink_metadata(tmp.path().join(UNEXPECTED_PROVIDER)),
                        Err(e) if e.kind() == io::ErrorKind::NotFound));
                    json!({"threads":3,"archiveRevision":3,"archived":true,
                        "persistedReadback":true,"originalThreadsAndProjectUnchangedExceptArchive":true,
                        "databaseBytesChanged":true,"providerWitness":Value::Null,
                        "controlledProviderEntry":false})
                }
                Input::Request {
                    method,
                    path,
                    headers,
                    body,
                } if (
                    matches!(
                        (method.as_str(), path.as_str()),
                        (
                            "GET",
                            "/api/v1/chat" | "/api/v1/workspace" | "/api/v1/local-appearance"
                        ) | ("POST", ROUTE | "/api/v1/chat/send")
                    ) && (!current_reuse_qa || path != "/api/v1/chat/send")
                ) || (current_reuse_qa && method == "POST" && path == "/api/v1/chat/archive") =>
                {
                    let archive = current_reuse_qa && path == "/api/v1/chat/archive";
                    if archive {
                        // At most one real archive admission on this disposable
                        // seeded source. Do not synthesize a status or expose
                        // an arbitrary additional route in the original mode.
                        if archive_attempted || serde_json::from_str::<Value>(&body)? != json!({
                            "projectId": &project_id, "threadId": SOURCE, "turnId": "old-turn",
                            "titleRevision": 0, "pinRevision": 0, "archiveRevision": 2, "archived": true
                        }) {
                            return Err("unexpected current-reuse archive request".into());
                        }
                        archive_attempted = true;
                    }
                    let mut req = Request::builder()
                        .method(method.as_str())
                        .uri(format!("dreaming://localhost{path}"));
                    for (key, value) in headers {
                        req = req.header(key, value);
                    }
                    let label = if path == ROUTE && std::mem::take(&mut deny) {
                        "different-fixture-window"
                    } else {
                        WINDOW
                    };
                    let r = app.handle(label, req.body(body.into_bytes())?).await;
                    if archive {
                        archive_accepted = r.status().as_u16() == 200;
                    }
                    assert!(!r.headers().contains_key(header::SET_COOKIE));
                    json!({"status":r.status().as_u16(),"body":std::str::from_utf8(r.body())?,
                        "type":r.headers().get(header::CONTENT_TYPE).and_then(|h|h.to_str().ok())})
                }
                _ => return Err("unsupported fixture request".into()),
            };
            emit(out);
        }
        Ok(())
    }
}

#[cfg(feature = "desktop")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    fixture::run()
}
#[cfg(not(feature = "desktop"))]
fn main() {
    eprintln!("This qualification fixture requires the private desktop feature.");
}
