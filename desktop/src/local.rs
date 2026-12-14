//! One private authority per OS user. Paths originate in the native shell,
//! never in a URL, WebView command, environment project override or CWD.
use dreaming_server::{embedded::Embedded, service::Service};
use http::{Request, Response, StatusCode};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

const ASSETS: [&[u8]; 5] = [
    include_bytes!("../../ui/dist/index.html"),
    include_bytes!("../../ui/dist/boot.js"),
    include_bytes!("../../ui/dist/app.css"),
    include_bytes!("../../ui/dist/dreaming_web.js"),
    include_bytes!("../../ui/dist/dreaming_web_bg.wasm"),
];

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

fn ordinary(path: &Path, directory: bool) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            // FILE_ATTRIBUTE_REPARSE_POINT
            return Err(invalid());
        }
    }
    if (directory && meta.is_dir()) || (!directory && meta.is_file()) {
        Ok(meta)
    } else {
        Err(invalid())
    }
}

fn check_optional(path: &Path, directory: bool) -> io::Result<()> {
    match ordinary(path, directory) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn directory(path: &Path) -> io::Result<()> {
    if let Err(err) = fs::create_dir(path) {
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    ordinary(path, true)?;
    Ok(())
}

fn local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return false;
        }
    }
    path.is_absolute()
        && path.parent().is_some()
        && path
            .to_str()
            .is_some_and(|s| !s.chars().any(char::is_control))
        && !path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
}

fn canonical(path: &Path) -> io::Result<PathBuf> {
    if !local(path) {
        return Err(invalid());
    }
    ordinary(path, true)?;
    let resolved = path.canonicalize()?;
    if !local(&resolved) {
        return Err(invalid());
    }
    Ok(resolved)
}

struct Project {
    path: PathBuf,
    // A failed in-process host drops its store and credential before the
    // next authorized read reopens this exact project, never a different one.
    host: Option<Arc<Embedded>>,
}

pub struct Desktop {
    root: PathBuf,
    active: RwLock<Option<Project>>,
    _owner: File,
}

impl Desktop {
    /// The caller supplies a dedicated directory below the app's LocalAppData.
    pub fn new(root: &Path) -> io::Result<Self> {
        if !local(root) {
            return Err(invalid());
        }
        directory(root)?;
        let root = canonical(root)?;
        let lease = root.join("owner.lock");
        check_optional(&lease, false)?;
        let owner = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lease)?;
        owner
            .try_lock()
            .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))?;
        let this = Self {
            root,
            active: RwLock::new(None),
            _owner: owner,
        };
        // An unavailable saved project never falls back to an unrelated one.
        // The owner can retry or choose a different folder from the native menu.
        let _ = this.restore();
        Ok(this)
    }

    fn restore(&self) -> io::Result<()> {
        let file = self.root.join("last-project");
        match ordinary(&file, false) {
            Ok(meta) if meta.len() <= 128 * 1024 => {
                let path = PathBuf::from(fs::read_to_string(file)?);
                if canonical(&path)? != path {
                    return Err(invalid());
                }
                self.open(&path, false)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.home(),
            _ => Err(invalid()),
        }
    }

    pub fn home(&self) -> io::Result<()> {
        let path = self.root.join("Workspace");
        directory(&path)?;
        self.open(&path, true)
    }

    pub fn choose(&self, folder: &Path) -> io::Result<()> {
        self.open(folder, true)
    }

    fn open(&self, path: &Path, remember: bool) -> io::Result<()> {
        let path = canonical(path)?;
        if (path.starts_with(&self.root) && path != self.root.join("Workspace"))
            || self.root.starts_with(&path)
        {
            return Err(invalid());
        }
        let mut active = self.active.write().map_err(|_| invalid())?;
        if active
            .as_ref()
            .is_some_and(|p| p.path == path && p.host.is_some())
        {
            return Ok(());
        }
        let stores = self.root.join("Stores");
        directory(&stores)?;
        let name = path.to_str().ok_or_else(invalid)?;
        let data = stores.join(dreaming_slp::sha256(name.as_bytes()));
        check_optional(&data, true)?;
        if data.try_exists()? {
            for entry in fs::read_dir(&data)? {
                ordinary(&entry?.path(), false)?;
            }
        }
        let service = Service::open(&data, &path).map_err(|_| invalid())?;
        let host = Embedded::new(service, ASSETS).map_err(|_| invalid())?;
        if remember {
            // Commit the selection only AFTER opening the matching database.
            // One file replace, never truncate the last good selection in place.
            let dest = self.root.join("last-project");
            check_optional(&dest, false)?;
            let mut next = tempfile::NamedTempFile::new_in(&self.root)?;
            next.write_all(name.as_bytes())?;
            next.as_file_mut().sync_all()?;
            next.persist(dest)?;
        }
        *active = Some(Project {
            path,
            host: Some(Arc::new(host)),
        });
        Ok(())
    }

    fn retire(&self, failed: &Arc<Embedded>) {
        if let Ok(mut state) = self.active.write() {
            if let Some(project) = state.as_mut() {
                if project
                    .host
                    .as_ref()
                    .is_some_and(|h| Arc::ptr_eq(h, failed))
                {
                    project.host = None;
                }
            }
        }
    }

    fn current(&self) -> Option<Arc<Embedded>> {
        self.active.read().ok()?.as_ref()?.host.clone()
    }

    pub async fn handle(&self, label: &str, req: Request<Vec<u8>>) -> Response<Vec<u8>> {
        if self.current().is_none() {
            let path = self
                .active
                .read()
                .ok()
                .and_then(|s| s.as_ref().map(|p| p.path.clone()));
            let navigate = Embedded::opens(label, &req);
            if let Some(path) = path {
                if navigate || Embedded::reads_workspace(label, &req) {
                    let _ = self.open(&path, false);
                }
            } else if navigate {
                let _ = self.restore();
            }
        }
        let Some(host) = self.current() else {
            return unavailable();
        };
        let reply = host.handle(label, req).await;
        if reply.status().is_server_error() {
            self.retire(&host);
            return unavailable();
        }
        reply
    }
}

pub fn unavailable() -> Response<Vec<u8>> {
    Response::builder().status(StatusCode::SERVICE_UNAVAILABLE)
        .header("content-type", "text/html; charset=utf-8")
        .header("cache-control", "no-store")
        .header("content-security-policy", "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
        .body(br#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="dark light"><title>Dreaming</title><main><h1>Workspace unavailable</h1><p role="alert">Check the project folder and close any other Dreaming window. Your previous selection is preserved.</p><p><a href="/">Try again</a> or choose a folder from the Project menu.</p></main></html>"#.to_vec()).expect("static response")
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_server::embedded::{ORIGIN, WINDOW};
    use serde_json::{json, Value};

    async fn read(app: &Desktop) -> Value {
        let req = Request::get("dreaming://localhost/api/v1/workspace")
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap();
        let reply = app.handle(WINDOW, req).await;
        assert_eq!(reply.status(), 200);
        serde_json::from_slice(reply.body()).unwrap()
    }

    #[tokio::test]
    async fn service_loss_drops_the_real_store_and_only_a_read_can_reconnect() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let app = Desktop::new(&root).unwrap();
        let first = read(&app).await;
        let command = |id: &str, revision: u64| {
            Request::post("dreaming://localhost/api/v1/commands")
                .header("x-dreaming-view", "workspace")
                .header("content-type", "application/json")
                .header("origin", ORIGIN)
                .body(serde_json::to_vec(&json!({"action":"start","requestId":id,
                    "projectId":first["projectId"],"expectedRevision":revision,
                    "payload":{"objective":"Keep this mission","profileId":"local-planning","profileVersion":1}})).unwrap())
                .unwrap()
        };
        assert_eq!(app.handle(WINDOW, command("first", 0)).await.status(), 200);
        let saved = read(&app).await;
        let owner = app.current().unwrap();
        let previous = Arc::downgrade(&owner);
        app.retire(&owner);
        drop(owner);
        assert!(previous.upgrade().is_none());
        // The native window and owner lease remain. This valid new request
        // must NOT start a second mission or bring the service back.
        assert_eq!(app.handle(WINDOW, command("other", 1)).await.status(), 503);
        assert!(app.current().is_none());
        let (a, b) = tokio::join!(read(&app), read(&app));
        assert_eq!(a, saved);
        assert_eq!(b, saved);
        assert_eq!(a["revision"], 1);
        assert_eq!(a["missions"].as_array().unwrap().len(), 1);
        assert!(app.current().is_some());
    }
}
