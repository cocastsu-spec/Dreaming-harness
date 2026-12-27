//! Private qualification adapter, not a deployed transport or a desktop
//! window. The only caller is the isolated test controller over stdin/stdout.
//! Real Embedded/private router, real Store, fixed disposable project objects.
//! No provider, user workspace, arbitrary URI, path or listening socket.
#[cfg(feature = "desktop")]
mod fixture {
    use axum::http::{header, Request};
    use dreaming_server::{
        embedded::{Embedded, WINDOW},
        service::Service,
    };
    use dreaming_store::Store;
    use dreaming_ui_contract::project_notes::{MAX_REQUEST_BYTES, ROUTE};
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{
        collections::BTreeSet,
        fs,
        io::{self, BufRead, Read, Write},
        path::{Path, PathBuf},
    };

    const MAX_FRAME: u64 = 128 * 1024;
    const MAX_OUTPUT: usize = 2 * 1024 * 1024;
    const CANARY: &[u8] = b"SYNTHETIC_UNCHANGED_PROJECT_FILE\n";

    #[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "snake_case")]
    enum Selection {
        Home,
        A,
        B,
    }
    impl Selection {
        fn index(self) -> usize {
            match self {
                Self::Home => 0,
                Self::A => 1,
                Self::B => 2,
            }
        }
        fn name(self) -> &'static str {
            match self {
                Self::Home => "home",
                Self::A => "a",
                Self::B => "b",
            }
        }
    }

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    enum Input {
        Request {
            method: String,
            path: String,
            headers: Vec<(String, String)>,
            body: String,
        },
        Select { project: Selection },
        Restart,
        DenyNext,
    }

    struct Project {
        directory: PathBuf,
        data: PathBuf,
        physical: same_file::Handle,
        id: String,
        baseline: (u64, Value, Value),
    }

    impl Project {
        fn init(root: &Path, which: Selection) -> Result<Self, Box<dyn std::error::Error>> {
            // Fixed siblings: selected A/B are outside the Home root,
            // independent physical project objects with independent stores.
            let parent = root.join(which.name());
            fs::create_dir(&parent)?;
            let directory = parent.join("project");
            let data = parent.join("data");
            fs::create_dir(&directory)?;
            fs::write(directory.join("canary.txt"), CANARY)?;
            let directory = directory.canonicalize()?;
            let physical = same_file::Handle::from_path(&directory)?;
            let service = Service::open(&data, &directory)?;
            let id = service.view()?.project_id;
            drop(service);
            let data = data.canonicalize()?;
            let baseline = Self::snapshot(&data, &id)?;
            Ok(Self { directory, data, physical, id, baseline })
        }

        // Observe only unrelated, real persisted domains. Notes intentionally
        // mutate their own Store tables; never claim the DB file is unchanged.
        fn snapshot(data: &Path, id: &str) -> Result<(u64, Value, Value), Box<dyn std::error::Error>> {
            let store = Store::open(data, id, "local-owner")?;
            let view = store.read::<Value>()?;
            let chat = store.chat_read::<Value>()?;
            if store.next_queued("native.slp.step.v1")?.is_some() {
                return Err("unexpected native effect".into());
            }
            Ok((view.revision, view.state, chat))
        }

        fn check(&self) -> Result<(), Box<dyn std::error::Error>> {
            if same_file::Handle::from_path(&self.directory)? != self.physical
                || self.directory.canonicalize()? != self.directory
                || fs::read(self.directory.join("canary.txt"))? != CANARY
                || fs::read_dir(&self.directory)?.count() != 1
                || Self::snapshot(&self.data, &self.id)? != self.baseline
            {
                return Err("fixture physical object or unrelated state changed".into());
            }
            Ok(())
        }

        fn open(&self, which: Selection) -> Result<Embedded, Box<dyn std::error::Error>> {
            self.check()?;
            let service = Service::open(&self.data, &self.directory)?;
            if service.view()?.project_id != self.id {
                return Err("fixture re-open selected a different project".into());
            }
            let app = Embedded::new(service, [b"fixture serves no static bytes"; 5])?;
            let app = if which == Selection::Home {
                app
            } else {
                app.with_project_notes()
            };
            if !app.matches_project(&self.physical) {
                return Err("fixture host physical selection mismatch".into());
            }
            Ok(app)
        }
    }

    fn allowed(method: &str, path: &str) -> bool {
        matches!((method, path),
            ("GET", "/api/v1/workspace" | "/api/v1/chat" | "/api/v1/local-appearance")
            | ("POST", ROUTE))
    }

    async fn dispatch(
        app: &Embedded,
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        body: String,
        deny: bool,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let mut names = BTreeSet::new();
        if !allowed(&method, &path)
            || body.len() > MAX_REQUEST_BYTES
            || (method == "GET" && !body.is_empty())
            || headers.len() > 5
            || headers.iter().any(|(k, v)| {
                !matches!(k.as_str(), "x-dreaming-view" | "origin" | "host" | "content-type" | "sec-fetch-site")
                    || v.len() > 256 || !names.insert(k.clone())
            })
        {
            return Err("unsupported fixture request or headers".into());
        }
        // Header values are the recognized original browser values. No
        // synthetic marker, cookie, origin or successful response is supplied.
        let mut req = Request::builder()
            .method(method.as_str())
            .uri(format!("dreaming://localhost{path}"));
        for (key, value) in headers {
            req = req.header(key, value);
        }
        let label = if deny { "different-qualification-window" } else { WINDOW };
        let reply = app.handle(label, req.body(body.into_bytes())?).await;
        if reply.headers().contains_key(header::SET_COOKIE) || reply.status().is_redirection()
            || reply.headers().get(header::CACHE_CONTROL).and_then(|h| h.to_str().ok()) != Some("no-store")
        {
            return Err("unexpected actual private response".into());
        }
        // The renderer receives exactly this genuine response. Framing only;
        // no raw body is printed to a diagnostic/log outside the protocol.
        Ok(json!({
            "status": reply.status().as_u16(),
            "content_type": reply.headers().get(header::CONTENT_TYPE).and_then(|h| h.to_str().ok()),
            "cache_control": "no-store",
            "body": std::str::from_utf8(reply.body())?,
        }))
    }

    #[tokio::main(flavor = "current_thread")]
    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        if std::env::args_os().nth(1).is_some()
            || std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("DREAMING_"))
        {
            return Err("fixture accepts no arguments or provider configuration".into());
        }
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let projects = [
            Project::init(&root, Selection::Home)?,
            Project::init(&root, Selection::A)?,
            Project::init(&root, Selection::B)?,
        ];
        if projects[0].physical == projects[1].physical
            || projects[0].physical == projects[2].physical
            || projects[1].physical == projects[2].physical
        {
            return Err("fixture project roots are not distinct".into());
        }
        let mut selected = Selection::Home;
        let mut app = projects[selected.index()].open(selected)?;
        let mut deny_next = false;
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        loop {
            let mut raw = Vec::new();
            let count = input.by_ref().take(MAX_FRAME + 1).read_until(b'\n', &mut raw)?;
            if count == 0 {
                break;
            }
            if count as u64 > MAX_FRAME || raw.last() != Some(&b'\n') {
                return Err("fixture input frame length".into());
            }
            let message: Input = serde_json::from_slice(&raw)
                .map_err(|_| "invalid closed fixture input")?;
            let reply = match message {
                Input::DenyNext if !deny_next && selected != Selection::Home => {
                    deny_next = true;
                    json!({"armed":true})
                }
                Input::Select { project } if project != selected && !deny_next => {
                    if !app.can_rebind() {
                        return Err("fixture selection while actual host busy".into());
                    }
                    drop(app);
                    projects[selected.index()].check()?;
                    selected = project;
                    app = projects[selected.index()].open(selected)?;
                    json!({"selected":selected.name(), "unrelated_store_and_project_unchanged":true})
                }
                Input::Restart if !deny_next => {
                    if !app.can_rebind() {
                        return Err("fixture restart while actual host busy".into());
                    }
                    drop(app);
                    projects[selected.index()].check()?;
                    app = projects[selected.index()].open(selected)?;
                    json!({"restarted":selected.name(), "same_physical_object":true, "unrelated_store_and_project_unchanged":true})
                }
                Input::Request { method, path, headers, body } => {
                    let deny = path == ROUTE && method == "POST" && std::mem::take(&mut deny_next);
                    dispatch(&app, method, path, headers, body, deny).await?
                }
                _ => return Err("unsupported fixture control".into()),
            };
            let bytes = serde_json::to_vec(&reply)?;
            if bytes.len() + 1 > MAX_OUTPUT {
                return Err("fixture output frame length".into());
            }
            output.write_all(&bytes)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
        if deny_next || !app.can_rebind() {
            return Err("unsettled fixture at close".into());
        }
        drop(app);
        for project in projects {
            project.check()?;
        }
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
