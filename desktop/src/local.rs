//! One private authority per OS user. Paths originate in the native shell,
//! never in a URL, WebView command, environment project override or CWD.
use dreaming_server::{embedded::{owner_rules::saved_project_binding, Embedded}, service::Service};
use http::{Request, Response, StatusCode};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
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

mod selection;
use selection::{local, Record};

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

// Project IDs keep their tagged form. Only the on-disk component uses
// the bare digest: a colon is not an ordinary Windows directory character.
fn store_path(stores: &Path, name: &str) -> io::Result<PathBuf> {
    let id = dreaming_slp::sha256(name.as_bytes());
    let path = stores.join(id.strip_prefix("sha256:").ok_or_else(invalid)?);
    check_optional(&path, true)?;
    // Prior Unix builds could create a directory named "sha256:<hex>".
    // Preserve it in place; do not merge, copy, or choose between two DBs.
    // Never probe that spelling on Windows (alternate stream syntax).
    #[cfg(unix)]
    {
        let legacy = stores.join(id);
        check_optional(&legacy, true)?;
        if legacy.try_exists()? {
            if path.try_exists()? {
                return Err(invalid());
            }
            return Ok(legacy);
        }
    }
    Ok(path)
}

struct Project {
    path: PathBuf,
    // A failed in-process host drops its store and credential before the
    // next authorized read reopens this exact project, never a different one.
    host: Option<Arc<Embedded>>,
    // Outlives a retired host, but never the native selection/process. The
    // pathname (also the Store key) and the pinned object must both match.
    approved: Arc<same_file::Handle>,
}

#[derive(Clone, PartialEq, Eq)]
struct SavedSelection {
    raw: Option<Vec<u8>>,
    record: Option<Record>,
}
impl SavedSelection {
    fn same_path(&self, path: &Path) -> bool {
        self.record.as_ref().is_some_and(|record| record.path() == path)
    }

    fn legacy_for(&self, path: &Path) -> bool {
        matches!(&self.record, Some(Record::Legacy(old))
            if old.as_os_str() == path.as_os_str())
    }

    fn admit(&self, path: &Path, binding: &str, remember: bool, migrate: bool) -> io::Result<()> {
        if self.same_path(path) {
            let record = self.record.as_ref().ok_or_else(invalid)?;
            if record.path().as_os_str() != path.as_os_str() {
                return Err(invalid());
            }
            match record {
                Record::Bound { binding: expected, .. } if expected == binding && !migrate => Ok(()),
                Record::Legacy(_) if remember && migrate => Ok(()),
                _ => Err(invalid()),
            }
        } else if remember && !migrate {
            // A legacy alias that resolves to this candidate is not a
            // distinct new selection. Old records were canonical spellings;
            // do not reopen their path-keyed Store by avoiding the warning.
            if matches!(&self.record, Some(Record::Legacy(old))
                if old.canonicalize().is_ok_and(|resolved| resolved == path)) {
                return Err(invalid());
            }
            Ok(())
        } else {
            Err(invalid())
        }
    }
}

fn project_binding(path: &Path, approved: &same_file::Handle) -> io::Result<String> {
    if canonical(path)?.as_os_str() != path.as_os_str() {
        return Err(invalid());
    }
    saved_project_binding(path, approved).map_err(|_| invalid())
}

fn verify_project(path: &Path, approved: &same_file::Handle) -> io::Result<()> {
    project_binding(path, approved).map(|_| ())
}

pub(crate) mod navigation;
pub(crate) mod provider;
pub(crate) mod skill;

pub struct Desktop {
    root: PathBuf,
    active: RwLock<Option<Project>>,
    _owner: File,
    selection_owner: Arc<()>,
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
            selection_owner: Arc::new(()),
        };
        // An unavailable saved project never falls back to an unrelated one.
        // The owner can retry or choose a different folder from the native menu.
        let _ = this.restore();
        Ok(this)
    }

    fn saved(&self) -> io::Result<SavedSelection> {
        let path = self.root.join("last-project");
        match ordinary(&path, false) {
            Ok(meta) if meta.len() <= selection::LIMIT as u64 => {
                let file = File::open(path)?;
                if !file.metadata()?.is_file() {
                    return Err(invalid());
                }
                let mut raw = Vec::new();
                file.take((selection::LIMIT + 1) as u64).read_to_end(&mut raw)?;
                let record = selection::decode(&raw)?;
                Ok(SavedSelection { raw: Some(raw), record: Some(record) })
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound =>
                Ok(SavedSelection { raw: None, record: None }),
            _ => Err(invalid()),
        }
    }

    fn restore(&self) -> io::Result<()> {
        let saved = self.saved()?;
        match &saved.record {
            Some(Record::Bound { path, .. }) => {
                // Unlike the legacy path-only pointer, this is evidence
                // about the physical folder that the owner actually selected.
                // Do not canonicalize a different spelling into a new pin.
                if canonical(path)?.as_os_str() != path.as_os_str() {
                    return Err(invalid());
                }
                self.open_bound(path, false, None, None, &saved, false)
            }
            Some(Record::Legacy(_)) => Err(invalid()),
            None => self.home_from(&saved),
        }
    }

    pub fn home(&self) -> io::Result<()> {
        self.home_from(&self.saved()?)
    }

    fn home_from(&self, saved: &SavedSelection) -> io::Result<()> {
        let path = self.root.join("Workspace");
        match ordinary(&path, true) {
            Ok(_) => {
                let resolved = canonical(&path)?;
                self.open_bound(&resolved, true, None, None, saved, false)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.create_home(saved),
            Err(e) => Err(e),
        }
    }

    // An absent Home is only a new selection when no saved witness names it.
    // A native confirmation of absence must not adopt a folder that appeared.
    fn create_home(&self, saved: &SavedSelection) -> io::Result<()> {
        let path = self.root.join("Workspace");
        if &self.saved()? != saved || saved.same_path(&path) {
            return Err(invalid());
        }
        fs::create_dir(&path)?;
        let resolved = canonical(&path)?;
        self.open_bound(&resolved, true, None, None, saved, false)
    }

    pub fn choose(&self, folder: &Path) -> io::Result<()> {
        self.open(folder, true)
    }

    // Ordinary selection/recovery cannot migrate a path-only record. The
    // native confirmation owns the alternate, held-destination entry below.
    fn open(&self, path: &Path, remember: bool) -> io::Result<()> {
        let path = canonical(path)?;
        let saved = self.saved()?;
        self.open_bound(&path, remember, None, None, &saved, false)
    }

    fn open_bound(
        &self, path: &Path, remember: bool, held: Option<Arc<same_file::Handle>>,
        expected_binding: Option<&str>, saved: &SavedSelection, migrate: bool,
    ) -> io::Result<()> {
        if canonical(path)?.as_os_str() != path.as_os_str()
            || (path.starts_with(&self.root) && path != self.root.join("Workspace").as_path())
            || self.root.starts_with(path)
            || held.is_some() != expected_binding.is_some()
        {
            return Err(invalid());
        }
        let mut active = self.active.write().map_err(|_| invalid())?;
        if &self.saved()? != saved || (migrate && (active.is_some() || held.is_none())) {
            return Err(invalid());
        }

        let approved = match active.as_ref().filter(|p| p.path == path) {
            Some(selected) => {
                // A retired host still owns the old directory pin. An
                // explicit same-spelling selection cannot re-pin a replacement.
                let pinned = project_binding(path, &selected.approved)?;
                if let Some(candidate) = &held {
                    if project_binding(path, candidate)? != pinned {
                        return Err(invalid());
                    }
                }
                Arc::clone(&selected.approved)
            }
            None if !remember && active.is_some() => return Err(invalid()),
            // Cold restore takes a pin, verifies it against the stored
            // binding BEFORE touching Store, and carries it to publication.
            None => match held {
                Some(handle) => handle,
                None => Arc::new(same_file::Handle::from_path(path)?),
            },
        };
        let binding = project_binding(path, &approved)?;
        if expected_binding.is_some_and(|expected| expected != binding) {
            return Err(invalid());
        }
        saved.admit(path, &binding, remember, migrate)?;
        if let Some(selected) = active.as_ref().filter(|p| p.path == path) {
            if let Some(host) = &selected.host {
                // A no-op is not a new selection or migration.
                saved.admit(path, &binding, false, false)?;
                return host.matches_saved_project(path, &approved, &binding)
                    .then_some(()).ok_or_else(invalid);
            }
        }
        if active.as_ref().and_then(|p| p.host.as_ref()).is_some_and(|h| !h.chat_idle()) {
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        let next_record = remember.then(|| selection::encode(path,&binding)).transpose()?;
        let verify = || -> io::Result<()> {
            if &self.saved()? != saved || project_binding(path, &approved)? != binding {
                return Err(invalid());
            }
            Ok(())
        };
        // In the deterministic mismatch case no Store directory, provider
        // configuration or database is touched. This is a point-in-time
        // fence on ordinary paths, not an OS-level atomic path lease.
        verify()?;
        let stores = self.root.join("Stores");
        directory(&stores)?;
        let name = path.to_str().ok_or_else(invalid)?;
        let data = store_path(&stores, name)?;
        if data.try_exists()? {
            // The shared Store validates allowed names, digest file shape,
            // and links. Also reject Windows reparse points at both levels.
            for entry in fs::read_dir(&data)? {
                let entry = entry?;
                let skills = entry.file_name() == "skills";
                ordinary(&entry.path(), skills)?;
                if skills {
                    for skill in fs::read_dir(entry.path())? {
                        ordinary(&skill?.path(), false)?;
                    }
                }
            }
        }
        let runtime = provider::runtime(&self.root, path);
        verify()?;
        let service = Service::open_with_runtime(&data, path, runtime).map_err(|_| invalid())?;
        let host = Embedded::new(service, ASSETS).map_err(|_| invalid())?;
        let host = if path.starts_with(&self.root) {
            host
        } else {
            let host=host.with_local_status();
            if provider::displayable(path) {
                host.with_project_notes().with_agent_enrollment().with_agent_memory()
            } else { host }
        };
        // Verify both the original held selection and Embedded's independent
        // full native identity. Do not publish a different physical object.
        verify()?;
        if !host.matches_saved_project(path, &approved, &binding) {
            return Err(invalid());
        }
        if let Some(raw) = &next_record {
            // Atomically replace the record only after opening the matching
            // database. Legacy migration uses exactly the prior raw bytes
            // approved by the native confirmation, not the currently guessed path.
            let dest = self.root.join("last-project");
            check_optional(&dest, false)?;
            let mut next = tempfile::NamedTempFile::new_in(&self.root)?;
            next.write_all(raw)?;
            next.as_file_mut().sync_all()?;
            verify()?;
            if !host.matches_saved_project(path, &approved, &binding) {
                return Err(invalid());
            }
            next.persist(dest)?;
            if self.saved()?.raw.as_deref() != Some(raw.as_slice()) {
                return Err(invalid());
            }
        }
        // A race observed after opening/replacing the pointer never publishes
        // this host. This is not a promise to roll back OS-level racing writes.
        let expected_raw = next_record.as_deref().or(saved.raw.as_deref());
        if project_binding(path, &approved)? != binding
            || !host.matches_saved_project(path, &approved, &binding)
            || self.saved()?.raw.as_deref() != expected_raw
        {
            return Err(invalid());
        }
        *active = Some(Project {
            path: path.to_owned(),
            host: Some(Arc::new(host)),
            approved,
        });
        Ok(())
    }

    pub fn edit_target(&self) -> Option<provider::Scope> {
        self.project_target()
    }

    pub fn allow_edits(&self, dialog: &provider::Scope, enabled: bool) -> bool {
        self.with_project_target(dialog, |host| host.set_project_edits(enabled))
    }

    pub fn status_target(&self) -> Option<provider::Scope> {
        self.project_target()
    }

    pub fn allow_status(&self, dialog: provider::Scope, enabled: bool) -> bool {
        self.with_project_target(&dialog, |host| host.set_status_access(enabled))
    }

    fn project_target(&self) -> Option<provider::Scope> {
        self.provider_scope()
            .filter(|s| !s.project.starts_with(&self.root) && provider::displayable(&s.project))
    }

    fn with_project_target(
        &self,
        dialog: &provider::Scope,
        apply: impl FnOnce(&Embedded) -> bool,
    ) -> bool {
        // A confirmation can outlive an entire switch away and back. Match
        // the exact service, not just the folder spelling or current window.
        let Ok(state) = self.active.try_read() else {
            return false;
        };
        let Some(selected) = state.as_ref() else {
            return false;
        };
        !dialog.project.starts_with(&self.root)
            && provider::displayable(&dialog.project)
            && dialog.root == self.root
            && dialog.project == selected.path
            && selected
                .host
                .as_ref()
                .is_some_and(|host| dialog.instance.ptr_eq(&Arc::downgrade(host)) && apply(host))
    }

    fn retire(&self, failed: &Arc<Embedded>) {
        if !failed.chat_idle() {
            return;
        }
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

    pub(crate) fn current(&self) -> Option<Arc<Embedded>> {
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
        .body(br#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="dark light"><title>Dreaming</title><main id="workspace-unavailable"><h1>Workspace unavailable</h1><p role="alert">Check the project folder and close any other Dreaming window. Your previous selection is preserved.</p><p><a href="/">Try again</a> or choose a folder from the Project menu.</p></main></html>"#.to_vec()).expect("static response")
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

    #[cfg(any(unix, windows))]
    fn rename_recovery_fixture(from: &Path, to: &Path, phase: &str) {
        #[cfg(unix)]
        {
            let _ = phase;
            fs::rename(from, to).unwrap();
        }
        #[cfg(windows)]
        if let Err(err) = fs::rename(from, to) {
            // Real filesystem admission is required. These OS errors
            // make the requested rename scenario untested, not passed.
            // Never close the retained pin, retry with broader sharing
            // or substitute a mock identity to get around the failure.
            match err.raw_os_error() {
                Some(code @ (1 | 5 | 32 | 33 | 50)) => {
                    panic!("BLOCKED_WINDOWS_RENAME phase={phase} raw_os_error={code}: {err}");
                }
                code => {
                    panic!("WINDOWS_RENAME_FIXTURE_ERROR phase={phase} raw_os_error={code:?}: {err}");
                }
            }
        }
    }

    // A private temporary fixture only: no live provider or user directory.
    // Exercise the actual native selection and recovery, without replacing
    // the retained pin in test code.
    #[cfg(any(unix, windows))]
    async fn check_recovery_binding(replace_before_retire: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let path = tmp.path().join("chosen");
        let moved = tmp.path().join("held-original");
        let empty = tmp.path().join("held-empty");
        fs::create_dir(&path).unwrap();
        let app = Desktop::new(&root).unwrap();
        app.choose(&path).unwrap();
        let selection = fs::read(root.join("last-project")).unwrap();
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
        assert_eq!(saved["revision"], 1);
        assert_eq!(saved["missions"].as_array().unwrap().len(), 1);
        let stores = root.join("Stores");
        let canonical_path = path.canonicalize().unwrap();
        let data = store_path(&stores, canonical_path.to_str().unwrap()).unwrap();
        let owner = app.current().unwrap();
        let previous = Arc::downgrade(&owner);
        let approved = app.active.read().unwrap().as_ref().unwrap().approved.clone();
        assert!(owner.matches_project(&approved));
        let old_scope = app.edit_target().unwrap();
        assert!(app.allow_edits(&old_scope, true));
        assert!(app.allow_status(app.status_target().unwrap(), true));

        let replace = || {
            let phase = if replace_before_retire {
                "replace-before-retire"
            } else {
                "replace-after-retire"
            };
            rename_recovery_fixture(&path, &moved, phase);
            fs::create_dir(&path).unwrap();
            assert_eq!(path.canonicalize().unwrap(), canonical_path);
            assert!(same_file::Handle::from_path(&moved).unwrap() == *approved);
            assert!(same_file::Handle::from_path(&path).unwrap() != *approved);
        };
        if replace_before_retire {
            replace();
        }
        app.retire(&owner);
        drop(owner);
        assert!(previous.upgrade().is_none(), "the old service really closed");
        assert!(app.current().is_none());
        if !replace_before_retire {
            replace();
        }
        assert!(Arc::ptr_eq(
            &app.active.read().unwrap().as_ref().unwrap().approved,
            &approved
        ));

        // Observe Store files only after the retired owner has been dropped.
        let store_files = || {
            fs::read_dir(&data)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    let bytes = entry
                        .file_type()
                        .unwrap()
                        .is_file()
                        .then(|| fs::read(entry.path()).unwrap());
                    (entry.file_name(), bytes)
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let store_names = || {
            fs::read_dir(&stores)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let original_files = store_files();
        let original_names = store_names();
        assert!(data.join("dreaming.sqlite3").is_file());
        let request = |url| {
            Request::get(url)
                .header("x-dreaming-view", "workspace")
                .body(vec![])
                .unwrap()
        };
        assert_eq!(
            app.handle(WINDOW, command("not-replayed", 1)).await.status(),
            503
        );
        assert_eq!(
            app.handle(WINDOW, request("dreaming://localhost/api/v1/workspace"))
                .await
                .status(),
            503
        );
        assert!(app.current().is_none());
        assert_eq!(store_files(), original_files);
        assert_eq!(store_names(), original_names);
        assert!(fs::read_dir(&path).unwrap().next().is_none());
        assert_eq!(fs::read(root.join("last-project")).unwrap(), selection);

        // Restore the same native directory object, not a new selection.
        rename_recovery_fixture(&path, &empty, "move-empty-replacement-aside");
        rename_recovery_fixture(&moved, &path, "restore-original-directory");
        assert!(same_file::Handle::from_path(&path).unwrap() == *approved);
        assert_eq!(
            app.handle(WINDOW, command("also-not-replayed", 1)).await.status(),
            503
        );
        assert!(app.current().is_none());
        assert_eq!(store_files(), original_files);
        for _ in 0..2 {
            assert_eq!(read(&app).await, saved);
            let state = app.active.read().unwrap();
            assert!(Arc::ptr_eq(&state.as_ref().unwrap().approved, &approved));
            drop(state);
            let chat = app
                .handle(WINDOW, request("dreaming://localhost/api/v1/chat"))
                .await;
            assert_eq!(chat.status(), 200);
            let value: Value = serde_json::from_slice(chat.body()).unwrap();
            assert_eq!(value["workspaceWriteAvailable"], false);
            assert!(value["workspaceStatusScope"].is_null());
            assert!(!app.allow_edits(&old_scope, true));
            // A normal repeated loss must preserve the same object pin too.
            app.retire(&app.current().unwrap());
            assert!(app.current().is_none());
        }
        assert_eq!(read(&app).await, saved);
        assert_eq!(fs::read(root.join("last-project")).unwrap(), selection);
        assert!(fs::read_dir(&empty).unwrap().next().is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replace_before_retire_does_not_rebind_the_approved_directory() {
        check_recovery_binding(true).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replace_after_retire_fails_closed_and_original_directory_recovers() {
        check_recovery_binding(false).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_replace_before_retire_does_not_rebind_approved_directory() {
        check_recovery_binding(true).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_replace_after_retire_fails_closed_and_original_directory_recovers() {
        check_recovery_binding(false).await;
    }

    // Reopening the current path is a no-op, not authority to reuse a
    // spelling that now names a different filesystem object.
    #[cfg(any(unix, windows))]
    fn check_live_same_path_noop_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let path = tmp.path().join("selected");
        let moved = tmp.path().join("original");
        let empty = tmp.path().join("replacement");
        fs::create_dir(&path).unwrap();
        let app = Desktop::new(&root).unwrap();
        app.choose(&path).unwrap();
        let owner = app.current().unwrap();
        let approved = app.active.read().unwrap().as_ref().unwrap().approved.clone();
        let origin = app.origin().unwrap();
        let selected = fs::read(root.join("last-project")).unwrap();
        let stores = root.join("Stores");
        let names = || {
            fs::read_dir(&stores)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let before = names();
        assert!(origin.choose(Some(path.clone())).unwrap().is_none());
        app.choose(&path).unwrap();
        assert!(Arc::ptr_eq(&owner, &app.current().unwrap()));

        rename_recovery_fixture(&path, &moved, "live-noop-replace");
        fs::create_dir(&path).unwrap();
        assert!(same_file::Handle::from_path(&moved).unwrap() == *approved);
        assert!(same_file::Handle::from_path(&path).unwrap() != *approved);
        // Both the normal native-menu preview and the underlying direct
        // same-path open must reject, not report already open or rebind.
        assert!(origin.choose(Some(path.clone())).is_err());
        assert!(app.origin().unwrap().choose(Some(path.clone())).is_err());
        assert!(app.choose(&path).is_err());
        assert!(Arc::ptr_eq(&owner, &app.current().unwrap()));
        assert!(Arc::ptr_eq(
            &approved,
            &app.active.read().unwrap().as_ref().unwrap().approved
        ));
        assert_eq!(fs::read(root.join("last-project")).unwrap(), selected);
        assert_eq!(names(), before);
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

        rename_recovery_fixture(&path, &empty, "live-noop-move-replacement");
        rename_recovery_fixture(&moved, &path, "live-noop-restore-original");
        assert!(origin.choose(Some(path.clone())).unwrap().is_none());
        app.choose(&path).unwrap();
        assert!(Arc::ptr_eq(&owner, &app.current().unwrap()));
        assert!(origin.same(&app.origin().unwrap()));
        assert_eq!(fs::read(root.join("last-project")).unwrap(), selected);
        assert_eq!(names(), before);
    }

    #[cfg(unix)]
    #[test]
    fn live_same_spelling_noop_rejects_replacement_and_accepts_original() {
        check_live_same_path_noop_identity();
    }

    #[cfg(windows)]
    #[test]
    fn windows_live_same_spelling_noop_rejects_replacement_and_accepts_original() {
        check_live_same_path_noop_identity();
    }

    #[test]
    fn retired_same_path_origin_does_not_survive_a_new_native_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let path = tmp.path().join("selected");
        let other = tmp.path().join("other");
        fs::create_dir(&path).unwrap();
        fs::create_dir(&other).unwrap();
        let app = Desktop::new(&root).unwrap();
        app.choose(&path).unwrap();
        let old = app.current().unwrap();
        let previous = Arc::downgrade(&old);
        app.retire(&old);
        drop(old);
        assert!(previous.upgrade().is_none());
        let origin = app.origin().unwrap();
        assert!(origin.unavailable());
        let destination = origin.choose(Some(other.clone())).unwrap().unwrap();

        // An explicit round trip creates a new selection even for this
        // exact physical directory; a later retirement is not the old one.
        let first = app.origin().unwrap();
        assert!(origin.same(&first));
        assert!(app.navigate(&first, &destination));
        let there = app.origin().unwrap();
        let back = there.choose(Some(path.clone())).unwrap().unwrap();
        assert!(app.navigate(&there, &back));
        let host = app.current().unwrap();
        app.retire(&host);
        drop(host);

        let current = app.origin().unwrap();
        let saved = fs::read(root.join("last-project")).unwrap();
        assert!(current.unavailable());
        assert!(!origin.same(&current));
        assert!(current.same(&app.origin().unwrap()));
        assert!(!app.navigate(&origin, &destination));
        assert!(app.current().is_none());
        assert_eq!(fs::read(root.join("last-project")).unwrap(), saved);

        // A fresh confirmation from the current selection still works.
        let fresh = current.choose(Some(other.clone())).unwrap().unwrap();
        assert!(app.navigate(&current, &fresh));
        assert!(app.current().is_some());
        assert_eq!(
            app.active.read().unwrap().as_ref().unwrap().path,
            other.canonicalize().unwrap()
        );
    }

    #[test]
    fn legacy_home_migrates_only_through_the_warned_native_home_destination() {
        let tmp=tempfile::tempdir().unwrap();
        let root=tmp.path().join("Desktop");
        drop(Desktop::new(&root).unwrap());
        let pointer=root.join("last-project");
        let prior=fs::read(&pointer).unwrap();
        let home=root.join("Workspace").canonicalize().unwrap();
        let legacy=home.to_str().unwrap().as_bytes().to_vec();
        fs::write(&pointer,&legacy).unwrap();
        let desk=Desktop::new(&root).unwrap();
        assert!(desk.current().is_none());
        assert!(desk.home().is_err());
        let origin=desk.origin().unwrap();
        let pending=origin.choose(None).unwrap().unwrap();
        assert!(pending.prompt(provider::Preflight::Clear).contains(home.to_str().unwrap()));
        assert!(pending.prompt(provider::Preflight::Clear).contains("only the path"));
        drop(pending);
        assert_eq!(fs::read(&pointer).unwrap(),legacy);
        let origin=desk.origin().unwrap();
        let pending=origin.choose(None).unwrap().unwrap();
        assert!(desk.navigate(&origin,&pending));
        assert_eq!(fs::read(&pointer).unwrap(),prior);
        assert!(desk.current().is_some());
    }

    #[test]
    fn cold_replaced_built_in_home_is_not_recreated_or_adopted_by_home_action() {
        let tmp=tempfile::tempdir().unwrap();
        let root=tmp.path().join("Desktop");
        drop(Desktop::new(&root).unwrap());
        let home=root.join("Workspace");
        let away=root.join("Original home");
        let empty=root.join("Replacement home");
        let pointer=root.join("last-project");
        let prior=fs::read(&pointer).unwrap();
        let canonical_home=home.canonicalize().unwrap();
        let data=store_path(&root.join("Stores"),canonical_home.to_str().unwrap()).unwrap();
        let db=data.join("dreaming.sqlite3");
        let before=fs::read(&db).unwrap();
        fs::rename(&home,&away).unwrap();
        let desk=Desktop::new(&root).unwrap();
        assert!(desk.current().is_none());
        assert!(desk.home().is_err());
        assert!(desk.origin().unwrap().choose(None).is_err());
        assert!(!home.exists(),"missing saved Home must not be recreated");
        fs::create_dir(&home).unwrap();
        assert!(desk.home().is_err());
        assert!(desk.origin().unwrap().choose(None).is_err());
        assert!(desk.restore().is_err());
        assert!(desk.current().is_none());
        assert_eq!(fs::read(&db).unwrap(),before);
        assert_eq!(fs::read(&pointer).unwrap(),prior);
        fs::rename(&home,&empty).unwrap();
        fs::rename(&away,&home).unwrap();
        desk.restore().unwrap();
        assert!(desk.current().is_some());
        assert_eq!(fs::read(&pointer).unwrap(),prior);
    }

    #[test]
    fn desktop_store_component_is_windows_safe_and_reopens_with_pinned_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let app = Desktop::new(&root).unwrap();
        assert!(app.current().is_some());
        drop(app);
        let folder = root.join("Workspace").canonicalize().unwrap();
        let project_id = dreaming_slp::sha256(folder.to_str().unwrap().as_bytes());
        let hex = project_id.strip_prefix("sha256:").unwrap();
        let data = root.join("Stores").join(hex);
        assert!(
            data.join("dreaming.sqlite3").is_file(),
            "digest prefix contains ':'"
        );
        let skills = data.join("skills");
        fs::create_dir(&skills).unwrap();
        let skill = skills.join(format!("{}.md", &dreaming_slp::sha256(b"Review")[7..]));
        fs::write(&skill, "Review").unwrap();
        assert!(Desktop::new(&root).unwrap().current().is_some());
        assert_eq!(fs::read(&skill).unwrap(), b"Review");
        fs::write(skills.join("other.md"), "not a pinned file").unwrap();
        assert!(Desktop::new(&root).unwrap().current().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn preserves_legacy_store_but_refuses_ambiguous_roots_or_linked_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        drop(Desktop::new(&root).unwrap());
        let folder = root.join("Workspace").canonicalize().unwrap();
        let project_id = dreaming_slp::sha256(folder.to_str().unwrap().as_bytes());
        let modern = root.join("Stores").join(&project_id[7..]);
        let legacy = root.join("Stores").join(project_id);
        fs::rename(&modern, &legacy).unwrap();
        assert!(Desktop::new(&root).unwrap().current().is_some());
        assert!(!modern.exists());
        fs::create_dir(&modern).unwrap();
        assert!(Desktop::new(&root).unwrap().current().is_none());
        fs::remove_dir(&modern).unwrap();
        let other = tmp.path().join("other");
        fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(other, legacy.join("skills")).unwrap();
        assert!(Desktop::new(&root).unwrap().current().is_none());
    }

    #[tokio::test]
    async fn project_notes_presentation_follows_only_native_external_project_selection() {
        let tmp=tempfile::tempdir().unwrap();
        let app=Desktop::new(&tmp.path().join("Desktop")).unwrap();
        let home=read(&app).await;
        assert!(home.get("projectNotesV1").is_none());
        let project=tmp.path().join("Selected");
        fs::create_dir(&project).unwrap();
        app.choose(&project).unwrap();
        let selected=read(&app).await;
        assert_eq!(selected["projectNotesV1"],true);
        assert_ne!(selected["projectId"],home["projectId"]);
        app.home().unwrap();
        let restored=read(&app).await;
        assert_eq!(restored["projectId"],home["projectId"]);
        assert!(restored.get("projectNotesV1").is_none());
    }


    #[tokio::test]
    async fn enrollment_presentation_only_for_explicit_external_native_project() {
        let tmp=tempfile::tempdir().unwrap();
        let app=Desktop::new(&tmp.path().join("Desktop")).unwrap();
        let home=read(&app).await;
        assert!(home.get("agentEnrollmentV1").is_none());
        let project=tmp.path().join("Selected");
        fs::create_dir(&project).unwrap();
        app.choose(&project).unwrap();
        let selected=read(&app).await;
        assert_eq!(selected["agentEnrollmentV1"],true);
        assert_ne!(selected["projectId"],home["projectId"]);
        app.home().unwrap();
        let restored=read(&app).await;
        assert_eq!(restored["projectId"],home["projectId"]);
        assert!(restored.get("agentEnrollmentV1").is_none());
    }

    #[tokio::test]
    async fn agent_memory_presentation_only_for_explicit_external_native_project() {
        let tmp=tempfile::tempdir().unwrap();
        let app=Desktop::new(&tmp.path().join("Desktop")).unwrap();
        let home=read(&app).await;
        assert!(home.get("agentMemoryV1").is_none());
        let project=tmp.path().join("Selected");
        fs::create_dir(&project).unwrap();
        app.choose(&project).unwrap();
        let selected=read(&app).await;
        assert_eq!(selected["agentEnrollmentV1"],true);
        assert_eq!(selected["agentMemoryV1"],true);
        assert_ne!(selected["projectId"],home["projectId"]);
        app.home().unwrap();
        let restored=read(&app).await;
        assert_eq!(restored["projectId"],home["projectId"]);
        assert!(restored.get("agentMemoryV1").is_none());
    }
}
