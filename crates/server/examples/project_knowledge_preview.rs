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
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{
        collections::BTreeMap,
        fs,
        io::{self, BufRead, Read, Write},
    };

    const ONE: &str = "Codec inventory: verify UTF-8 readback <strong>literal</strong>";
    const TWO: &str = "Inventory fixture: revision changed";
    const MAX_FRAME: u64 = 16 * 1024;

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
        if std::env::args_os().len() != 1
            || std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("DREAMING_"))
        {
            return Err("qualification bridge requires a clean fixture invocation".into());
        }
        let scratch = tempfile::tempdir()?;
        let project = scratch.path().join("Codec qualification");
        fs::create_dir(&project)?;
        let private = project.join("private-decoy.txt");
        fs::write(&private, b"SYNTHETIC_DISK_ONLY_CANARY")?;
        let app = Embedded::new(
            Service::open(&scratch.path().join("data"), &project)?,
            [b"no static assets via this fixture"; 5],
        )?;
        let initial = start(&app, "fixture-first", ONE).await;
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
