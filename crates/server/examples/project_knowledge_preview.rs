//! Linux renderer qualification fixture, not a server or application bridge.
//! stdin/stdout carries only local child-process JSON lines; no listener,
//! user workspace, provider, credential, or arbitrary file path is accepted.
#[cfg(feature = "desktop")]
mod fixture {
    use axum::http::{header, Request, StatusCode};
    use dreaming_server::{
        embedded::{Embedded, ORIGIN, WINDOW},
        service::Service,
    };
    use dreaming_slp::{Mission, ProfileService};
    use dreaming_store::{Snapshot, Store};
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{
        collections::BTreeMap,
        fs,
        io::{self, BufRead, Read, Write},
        path::Path,
    };

    const ONE: &str = "Codec inventory: verify UTF-8 readback <strong>literal</strong>";
    const TWO: &str = "Inventory fixture: revision changed";
    const MAX_FRAME: u64 = 16 * 1024;
    const PAGING_TAIL: &str = "Pagination fixture paging-tail-39: Kết quả cuối";
    const MIDDLE_TAIL: &str = "Pagination fixture paging-tail-65: Kết quả cuối";
    const OVERSIZE_TAIL: &str = "Pagination fixture oversize-fixture-marker";

    fn seed_numbered(
        data: &Path,
        project: &Path,
        count: u64,
        tail: &str,
    ) -> Result<Service, Box<dyn std::error::Error>> {
        let service = Service::open(data, project)?;
        let initial = service.view()?;
        assert!(initial.missions.is_empty());
        drop(service);
        let mut store = Store::open(data, &initial.project_id, "local-owner")?;
        store.mutate(
            "local-owner",
            "fixture-numbered-seed",
            &json!({"fixtureRows":count}),
            |snapshot: &mut Snapshot<Value>, _| {
                // Intentionally reverse insertion order. The independently
                // known final row has the greatest fixed mission ID.
                let missions: Vec<_> = (1..=count)
                    .rev()
                    .map(|index| {
                        let text = if index == count {
                            tail.to_owned()
                        } else {
                            format!("Pagination fixture row {index:02}")
                        };
                        let mission = Mission::new(
                            format!("sha256:{index:064x}"),
                            text,
                            "local-planning".into(),
                            1,
                        )
                        .unwrap();
                        serde_json::to_value(mission).unwrap()
                    })
                    .collect();
                if snapshot.state.is_null() {
                    snapshot.state = json!({"profiles":ProfileService::default(),"missions":[]});
                }
                assert!(snapshot.state["missions"].as_array().unwrap().is_empty());
                snapshot.state["missions"] = Value::Array(missions);
                Ok(())
            },
        )?;
        drop(store);
        let reopened = Service::open(data, project)?;
        assert_eq!(reopened.view()?.missions.len() as u64, count);
        Ok(reopened)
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
        Advance,
        DenyNext,
    }

    async fn dispatch(
        app: &Embedded,
        label: &str,
        method: &str,
        path: &str,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
    ) -> axum::http::Response<Vec<u8>> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("dreaming://localhost{path}"));
        for (name, value) in headers {
            request = request.header(name, value);
        }
        app.handle(label, request.body(body).unwrap()).await
    }

    fn app_headers() -> BTreeMap<String, String> {
        BTreeMap::from([("x-dreaming-view".into(), "workspace".into())])
    }

    async fn start(app: &Embedded, id: &str, objective: &str) -> u64 {
        let workspace = dispatch(
            app,
            WINDOW,
            "GET",
            "/api/v1/workspace",
            app_headers(),
            Vec::new(),
        )
        .await;
        assert_eq!(workspace.status(), StatusCode::OK);
        let workspace: Value = serde_json::from_slice(workspace.body()).unwrap();
        let mut headers = app_headers();
        headers.insert("origin".into(), ORIGIN.into());
        headers.insert("content-type".into(), "application/json".into());
        let response = dispatch(
            app,
            WINDOW,
            "POST",
            "/api/v1/commands",
            headers,
            json!({
                "action":"start","requestId":id,
                "projectId": workspace["projectId"], "expectedRevision": workspace["revision"],
                "payload":{"profileId":"local-planning","profileVersion":1,"objective":objective}
            })
            .to_string()
            .into_bytes(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        serde_json::from_slice::<Value>(response.body()).unwrap()["revision"]
            .as_u64()
            .unwrap()
    }

    #[tokio::main(flavor = "current_thread")]
    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        // NativeRuntime only accepts the explicit providers/environment. The
        // driver launches us with an empty environment except PATH and LANG.
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let numbered = match args.as_slice() {
            [] => None,
            [mode] if mode == "--paging" => Some((33, PAGING_TAIL)),
            [mode] if mode == "--middle-page" => Some((65, MIDDLE_TAIL)),
            [mode] if mode == "--empty" => Some((0, "")),
            [mode] if mode == "--oversized" => Some((129, OVERSIZE_TAIL)),
            _ => return Err("unrecognized qualification scenario".into()),
        };
        if std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("DREAMING_")) {
            return Err("qualification bridge requires a clean fixture invocation".into());
        }
        let scratch = tempfile::tempdir()?;
        let project = scratch.path().join("Codec qualification");
        fs::create_dir(&project)?;
        let private = project.join("private-decoy.txt");
        fs::write(&private, b"SYNTHETIC_DISK_ONLY_CANARY")?;
        let data = scratch.path().join("data");
        let service = if let Some((count, tail)) = numbered {
            seed_numbered(&data, &project, count, tail)?
        } else {
            Service::open(&data, &project)?
        };
        let revision = service.view()?.revision;
        let app = Embedded::new(service, [b"no static assets via this fixture"; 5])?;
        let initial = if numbered.is_some() {
            revision
        } else {
            start(&app, "fixture-first", ONE).await
        };
        let mut moved = false;
        let mut deny_next = false;
        let mut reader = io::stdin().lock();
        let mut writer = io::stdout().lock();
        loop {
            let mut bytes = Vec::new();
            let count = reader
                .by_ref()
                .take(MAX_FRAME + 1)
                .read_until(b'\n', &mut bytes)?;
            if count == 0 {
                break;
            }
            if count as u64 > MAX_FRAME || bytes.last() != Some(&b'\n') {
                return Err("qualification bridge frame length".into());
            }
            let input: Input =
                serde_json::from_slice(&bytes).map_err(|_| "qualification bridge frame invalid")?;
            let output = match input {
                Input::Advance if !moved => {
                    let revision = start(&app, "fixture-second", TWO).await;
                    assert!(revision > initial);
                    moved = true;
                    json!({"revision":revision})
                }
                Input::Advance => return Err("fixture can advance only once".into()),
                Input::DenyNext if !deny_next => {
                    deny_next = true;
                    json!({"deny_next":true})
                }
                Input::DenyNext => return Err("fixture already pending a denial".into()),
                Input::Request {
                    method,
                    path,
                    headers,
                    body,
                } if matches!(
                    (method.as_str(), path.as_str()),
                    (
                        "GET",
                        "/api/v1/workspace" | "/api/v1/chat" | "/api/v1/local-appearance"
                    ) | ("POST", "/api/v1/project-knowledge")
                ) =>
                {
                    let label = if path == "/api/v1/project-knowledge" && deny_next {
                        deny_next = false;
                        "qualification-foreign-window"
                    } else {
                        WINDOW
                    };
                    let reply =
                        dispatch(&app, label, &method, &path, headers, body.into_bytes()).await;
                    let content_type = reply
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .and_then(|h| h.to_str().ok());
                    let cache_control = reply
                        .headers()
                        .get(header::CACHE_CONTROL)
                        .and_then(|h| h.to_str().ok());
                    assert!(reply.headers().get(header::SET_COOKIE).is_none());
                    json!({"status":reply.status().as_u16(),
                        "content_type":content_type,"cache_control":cache_control,
                        "body":std::str::from_utf8(reply.body())? })
                }
                Input::Request { .. } => return Err("unrecognized fixture request".into()),
            };
            serde_json::to_writer(&mut writer, &output)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
        assert_eq!(fs::read(private)?, b"SYNTHETIC_DISK_ONLY_CANARY");
        assert_eq!(fs::read_dir(project)?.count(), 1);
        Ok(())
    }
}

#[cfg(feature = "desktop")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    fixture::run()
}

#[cfg(not(feature = "desktop"))]
fn main() -> std::process::ExitCode {
    eprintln!("Build this fixture with --features desktop.");
    std::process::ExitCode::from(2)
}
