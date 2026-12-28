use crate::local::{
    navigation::{Destination, Origin},
    provider::{Change, Scope},
    unavailable, Desktop,
};
use dreaming_server::embedded::Embedded;
use std::path::PathBuf;
use tokio::sync::RwLock;

pub(crate) mod chat_export_text;
#[allow(dead_code)] // Private Stage B; no native menu or save caller yet.
pub(crate) mod chat_export;
pub(crate) mod owner_rule;

pub struct Controller {
    root: PathBuf,
    appearance: crate::appearance::Store,
    // A project switch never crosses a request. Keep concurrent reads and
    // Stop available, including when a Git lookup is in progress.
    owner: RwLock<Option<Desktop>>,
}

impl Controller {
    pub fn new(root: PathBuf) -> Self {
        Self {
            appearance: crate::appearance::Store::new(root.clone()),
            root,
            owner: RwLock::new(None),
        }
    }

    #[cfg(test)]
    pub async fn dispatch(
        &self,
        label: &str,
        request: http::Request<Vec<u8>>,
    ) -> http::Response<Vec<u8>> {
        self.dispatch_observing(label, request, |_| {}).await
    }

    pub async fn dispatch_observing(
        &self,
        label: &str,
        request: http::Request<Vec<u8>>,
        observe: impl FnOnce(tokio::sync::watch::Receiver<()>),
    ) -> http::Response<Vec<u8>> {
        if request.uri().path() == dreaming_ui_contract::appearance::DESKTOP_PATH {
            return self.appearance.request(label, request);
        }
        let resume = Embedded::reads_workspace(label, &request);
        if (Embedded::opens(label, &request) || resume)
            && self.owner.read().await.is_none()
            && (!resume || self.root.join("last-project").is_file())
        {
            let mut owner = self.owner.write().await;
            if owner.is_none() {
                *owner = Desktop::new(&self.root).ok();
            }
        }
        match self.owner.read().await.as_ref() {
            Some(desktop) => {
                if request.uri().path() == "/api/v1/chat" {
                    if let Some(changes) = desktop
                        .current()
                        .and_then(|h| h.take_chat_hints(label, &request))
                    {
                        observe(changes);
                    }
                }
                desktop.handle(label, request).await
            }
            None => unavailable(),
        }
    }

    // Only the native menu calls these; a request body never chooses
    // the target. Re-check after the modal confirmation.
    pub fn edit_target(&self) -> Option<Scope> {
        self.owner.try_read().ok()?.as_ref()?.edit_target()
    }

    pub fn allow_edits(&self, target: &Scope, enabled: bool) -> bool {
        self.owner.try_read().is_ok_and(|owner| {
            owner
                .as_ref()
                .is_some_and(|desktop| desktop.allow_edits(target, enabled))
        })
    }

    pub fn status_target(&self) -> Option<Scope> {
        self.owner.try_read().ok()?.as_ref()?.status_target()
    }

    pub fn allow_status(&self, target: Scope, enabled: bool) -> bool {
        self.owner.try_read().is_ok_and(|owner| {
            owner
                .as_ref()
                .is_some_and(|desktop| desktop.allow_status(target, enabled))
        })
    }

    pub fn provider_scope(&self) -> Option<Scope> {
        self.owner.try_read().ok()?.as_ref()?.provider_scope()
    }

    pub fn install_skill(&self, import: crate::local::skill::Import) -> Option<String> {
        self.owner
            .try_write()
            .ok()?
            .as_ref()?
            .install_skill(import)
            .ok()
    }

    pub fn change_provider(&self, change: Change) -> bool {
        self.owner.try_write().is_ok_and(|owner| {
            owner
                .as_ref()
                .is_some_and(|desktop| desktop.change_provider(change).is_ok())
        })
    }

    pub fn origin(&self) -> Option<Origin> {
        self.owner.try_read().ok()?.as_ref()?.origin()
    }

    pub fn navigate(&self, origin: &Origin, next: &Destination) -> bool {
        self.owner.try_write().is_ok_and(|owner| {
            owner
                .as_ref()
                .is_some_and(|desktop| desktop.navigate(origin, next))
        })
    }

    #[cfg(test)]
    pub fn select(&self, folder: Option<PathBuf>) -> bool {
        self.owner.try_write().ok().is_some_and(|owner| {
            owner.as_ref().is_some_and(|desktop| {
                match folder {
                    Some(folder) => desktop.choose(&folder),
                    None => desktop.home(),
                }
                .is_ok()
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_server::embedded::{ORIGIN, WINDOW};
    use http::{header, Request};
    use serde_json::{json, Value};
    use std::fs;

    fn page() -> Request<Vec<u8>> {
        Request::get("dreaming://localhost/").body(vec![]).unwrap()
    }

    async fn read(app: &Controller) -> Value {
        let req = Request::get("dreaming://localhost/api/v1/workspace")
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap();
        let res = app.dispatch(WINDOW, req).await;
        assert_eq!(res.status(), 200);
        assert!(!res.headers().contains_key(header::SET_COOKIE));
        serde_json::from_slice(res.body()).unwrap()
    }

    async fn command(app: &Controller, cmd: Value) -> Value {
        let req = Request::post("dreaming://localhost/api/v1/commands")
            .header("x-dreaming-view", "workspace")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, ORIGIN)
            .body(serde_json::to_vec(&cmd).unwrap())
            .unwrap();
        let res = app.dispatch(WINDOW, req).await;
        assert_eq!(res.status(), 200);
        assert!(!res.headers().contains_key(header::SET_COOKIE));
        serde_json::from_slice(res.body()).unwrap()
    }

    #[tokio::test]
    async fn first_launch_and_native_project_switch_restore_exact_stopped_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("Dự án β");
        let root = tmp.path().join("Desktop");
        fs::create_dir(&project).unwrap();
        let app = Controller::new(root.clone());
        assert_ne!(app.dispatch("wrong", page()).await.status(), 200);
        assert!(!root.exists());
        let index = app.dispatch(WINDOW, page()).await;
        assert_eq!(index.status(), 200);
        assert!(index.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("connect-src 'self'"));
        assert_eq!(index.body(), include_bytes!("../../ui/dist/index.html"));
        let first = read(&app).await;
        assert_eq!(first["revision"], 0);
        assert!(app.select(Some(project.clone())));
        let selected = read(&app).await;
        assert_ne!(first["projectId"], selected["projectId"]);
        let start = command(&app, json!({"action":"start","requestId":"start1",
            "projectId":selected["projectId"],"expectedRevision":0,
            "payload":{"objective":"Check reopening","profileId":"local-planning","profileVersion":1}})).await;
        let m = &start["missions"][0];
        let stopped = command(
            &app,
            json!({"action":"stop","requestId":"stop1",
            "projectId":selected["projectId"],"missionId":m["id"],
            "expectedRevision":m["revision"],"generation":m["generation"],"payload":{}}),
        )
        .await;
        assert_eq!(stopped["missions"][0]["status"], "stopped");
        assert_eq!(stopped["revision"], 2);
        assert!(app.select(None));
        assert_eq!(read(&app).await, first);
        assert!(app.select(Some(project.clone())));
        let duplicate = Controller::new(root.clone());
        assert_eq!(duplicate.dispatch(WINDOW, page()).await.status(), 503);
        drop(app);
        assert_eq!(duplicate.dispatch(WINDOW, page()).await.status(), 200);
        assert_eq!(read(&duplicate).await, stopped);
        assert_eq!(fs::read_dir(project).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn missing_project_retries_only_a_trusted_navigation_and_preserves_pointer() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let project = tmp.path().join("Temporary");
        let away = tmp.path().join("Moved");
        fs::create_dir(&project).unwrap();
        let owner = Desktop::new(&root).unwrap();
        owner.choose(&project).unwrap();
        let saved = root.join("last-project");
        let expected = fs::read(&saved).unwrap();
        for path in [
            tmp.path(),
            &root,
            &root.join("Stores"),
            &root.join("missing"),
        ] {
            assert!(owner.choose(path).is_err());
            assert_eq!(fs::read(&saved).unwrap(), expected);
        }
        drop(owner);
        fs::rename(&project, &away).unwrap();
        let app = Controller::new(root.clone());
        assert_eq!(app.dispatch(WINDOW, page()).await.status(), 503);
        assert_eq!(fs::read(&saved).unwrap(), expected);
        fs::rename(&away, &project).unwrap();
        assert_ne!(app.dispatch("wrong", page()).await.status(), 200);
        assert_eq!(app.dispatch(WINDOW, page()).await.status(), 200);
        assert_eq!(fs::read(&saved).unwrap(), expected);
        let held = app.owner.read().await;
        assert!(!app.select(None));
        assert_eq!(fs::read(&saved).unwrap(), expected);
        drop(held);
        drop(app);
        fs::write(&saved, b"../untrusted").unwrap();
        let app = Controller::new(root);
        assert_eq!(app.dispatch(WINDOW, page()).await.status(), 503);
        assert_eq!(fs::read(&saved).unwrap(), b"../untrusted");
    }

    // Read only disposable fixture files after closing their Store owner.
    // Denied cold restoration must not touch the old database or create a
    // second path-keyed Store. Nothing here uses a real provider or user data.
    fn stored_bytes(root: &std::path::Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
        fn walk(
            base: &std::path::Path, at: &std::path::Path,
            rows: &mut std::collections::BTreeMap<PathBuf, Option<Vec<u8>>>,
        ) {
            for entry in fs::read_dir(at).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let relative = path.strip_prefix(base).unwrap().to_owned();
                let ty = entry.file_type().unwrap();
                if ty.is_dir() {
                    rows.insert(relative,None);
                    walk(base,&path,rows);
                } else {
                    assert!(ty.is_file());
                    rows.insert(relative,Some(fs::read(path).unwrap()));
                }
            }
        }
        let mut rows = std::collections::BTreeMap::new();
        let stores = root.join("Stores");
        walk(&stores,&stores,&mut rows);
        rows
    }

    async fn stopped_history(root: &std::path::Path, folder: &std::path::Path) -> Value {
        let app=Controller::new(root.to_owned());
        assert_eq!(app.dispatch(WINDOW,page()).await.status(),200);
        assert!(app.select(Some(folder.to_owned())));
        let open=read(&app).await;
        let started=command(&app,json!({"action":"start","requestId":"cold-start","projectId":open["projectId"],
            "expectedRevision":0,"payload":{"objective":"Pinned cold history","profileId":"local-planning","profileVersion":1}})).await;
        let mission=&started["missions"][0];
        let stopped=command(&app,json!({"action":"stop","requestId":"cold-stop","projectId":open["projectId"],
            "missionId":mission["id"],"expectedRevision":mission["revision"],
            "generation":mission["generation"],"payload":{}})).await;
        assert_eq!(stopped["revision"],2);
        assert_eq!(stopped["missions"][0]["status"],"stopped");
        let target=app.edit_target().unwrap();
        assert!(app.allow_edits(&target,true));
        assert!(app.allow_status(app.status_target().unwrap(),true));
        drop(app);
        stopped
    }

    #[tokio::test]
    async fn cold_same_spelling_replacement_never_reopens_saved_store_until_original_returns() {
        let temp=tempfile::tempdir().unwrap();
        let root=temp.path().join("Desktop");
        let folder=temp.path().join("Original β");
        let away=temp.path().join("Moved");
        let replacement=temp.path().join("Empty");
        fs::create_dir(&folder).unwrap();
        let expected=stopped_history(&root,&folder).await;
        let pointer=root.join("last-project");
        let raw=fs::read(&pointer).unwrap();
        assert!(raw.starts_with(b"Dreaming-last-project-v1\nsha256:"));
        let before=stored_bytes(&root);
        fs::rename(&folder,&away).unwrap();
        fs::create_dir(&folder).unwrap();
        let app=Controller::new(root.clone());
        assert_ne!(app.dispatch("wrong",page()).await.status(),200);
        assert_eq!(app.dispatch(WINDOW,page()).await.status(),503);
        assert!(app.origin().unwrap().unavailable());
        assert!(app.origin().unwrap().choose(Some(folder.clone())).is_err());
        assert!(!app.select(Some(folder.clone())));
        assert_eq!(app.dispatch(WINDOW,page()).await.status(),503);
        let attempt=Request::get("dreaming://localhost/api/v1/workspace")
            .header("x-dreaming-view","workspace").body(vec![]).unwrap();
        assert_eq!(app.dispatch(WINDOW,attempt).await.status(),503);
        assert_eq!(fs::read(&pointer).unwrap(),raw);
        assert_eq!(stored_bytes(&root),before);
        assert!(fs::read_dir(&folder).unwrap().next().is_none());
        // Restore the exact physical object to its original canonical name.
        fs::rename(&folder,&replacement).unwrap();
        fs::rename(&away,&folder).unwrap();
        assert_ne!(app.dispatch("wrong",page()).await.status(),200);
        assert_eq!(stored_bytes(&root),before);
        assert_eq!(app.dispatch(WINDOW,page()).await.status(),200);
        assert_eq!(read(&app).await,expected);
        let chat=chat_view(&app).await;
        assert_eq!(chat["workspaceWriteAvailable"],false);
        assert!(chat["workspaceStatusScope"].is_null());
        assert_eq!(fs::read(&pointer).unwrap(),raw);
        assert!(fs::read_dir(replacement).unwrap().next().is_none());
        let binding=std::str::from_utf8(&raw).unwrap().lines().nth(1).unwrap();
        assert!(!chat.to_string().contains(binding));
    }

    #[tokio::test]
    async fn legacy_pointer_only_migrates_after_confirming_the_current_held_native_destination() {
        let temp=tempfile::tempdir().unwrap();
        let root=temp.path().join("Desktop");
        let folder=temp.path().join("Saved");
        let other=temp.path().join("Other");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&other).unwrap();
        let expected=stopped_history(&root,&folder).await;
        let pointer=root.join("last-project");
        let prior=fs::read(&pointer).unwrap();
        let legacy=folder.canonicalize().unwrap().to_str().unwrap().as_bytes().to_vec();
        // Test fixture: the exact historical record, without an object stamp.
        fs::write(&pointer,&legacy).unwrap();
        let before=stored_bytes(&root);
        let app=Controller::new(root.clone());
        assert_ne!(app.dispatch("wrong",page()).await.status(),200);
        assert_eq!(app.dispatch(WINDOW,page()).await.status(),503);
        assert!(!app.select(Some(folder.clone())));
        let cancelled=app.origin().unwrap();
        let pending=cancelled.choose(Some(folder.clone())).unwrap().unwrap();
        let message=pending.prompt(crate::local::provider::Preflight::Clear);
        assert!(message.contains("only the path") && message.contains("original folder"));
        assert!(message.contains(folder.canonicalize().unwrap().to_str().unwrap()));
        drop(pending); // Native Cancel has no navigation/mutation.
        assert_eq!(fs::read(&pointer).unwrap(),legacy);
        assert_eq!(stored_bytes(&root),before);

        // The old pointer's exact preimage belongs to the confirmation.
        let stale=app.origin().unwrap();
        let pending=stale.choose(Some(folder.clone())).unwrap().unwrap();
        let changed=other.canonicalize().unwrap().to_str().unwrap().as_bytes().to_vec();
        fs::write(&pointer,&changed).unwrap();
        assert!(!app.navigate(&stale,&pending));
        assert_eq!(fs::read(&pointer).unwrap(),changed);
        assert_eq!(stored_bytes(&root),before);
        drop(pending);
        fs::write(&pointer,&legacy).unwrap();

        // A held native destination must still be that exact filesystem
        // object. The rename while a handle is held is exercised on Unix;
        // Windows cold replacement has its separate real fixture above.
        #[cfg(unix)]
        {
            let stale=app.origin().unwrap();
            let pending=stale.choose(Some(folder.clone())).unwrap().unwrap();
            let away=temp.path().join("Held original");
            let empty=temp.path().join("Held replacement");
            fs::rename(&folder,&away).unwrap();
            fs::create_dir(&folder).unwrap();
            assert!(!app.navigate(&stale,&pending));
            assert_eq!(fs::read(&pointer).unwrap(),legacy);
            assert_eq!(stored_bytes(&root),before);
            assert!(fs::read_dir(&folder).unwrap().next().is_none());
            fs::rename(&folder,&empty).unwrap();
            fs::rename(&away,&folder).unwrap();
            drop(pending);
        }

        let confirmed=app.origin().unwrap();
        let pending=confirmed.choose(Some(folder.clone())).unwrap().unwrap();
        assert!(app.navigate(&confirmed,&pending));
        assert_eq!(read(&app).await,expected);
        // The same original physical directory now has the same exact
        // versioned identity and will automatically restore next launch.
        assert_eq!(fs::read(&pointer).unwrap(),prior);
        drop(pending);
        drop(app);
        let reopened=Controller::new(root);
        assert_eq!(reopened.dispatch(WINDOW,page()).await.status(),200);
        assert_eq!(read(&reopened).await,expected);
    }

    #[tokio::test]
    async fn malformed_saved_preference_is_not_migrated_or_overwritten_by_generic_selection() {
        let temp=tempfile::tempdir().unwrap();
        let root=temp.path().join("Desktop");
        let folder=temp.path().join("Original");
        let other=temp.path().join("Different");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&other).unwrap();
        let expected=stopped_history(&root,&folder).await;
        let pointer=root.join("last-project");
        let good=fs::read(&pointer).unwrap();
        let malformed=b"Dreaming-last-project-v2\nbad";
        fs::write(&pointer,malformed).unwrap();
        let before=stored_bytes(&root);
        let app=Controller::new(root);
        assert_eq!(app.dispatch(WINDOW,page()).await.status(),503);
        assert!(app.origin().is_none());
        assert!(!app.select(Some(folder)));
        assert!(!app.select(Some(other)));
        assert!(!app.select(None));
        assert_eq!(fs::read(&pointer).unwrap().as_slice(),malformed);
        assert_eq!(stored_bytes(pointer.parent().unwrap()),before);
        fs::write(&pointer,&good).unwrap();
        assert_ne!(app.dispatch("wrong",page()).await.status(),200);
        assert_eq!(stored_bytes(pointer.parent().unwrap()),before);
        assert_eq!(app.dispatch(WINDOW,page()).await.status(),200);
        assert_eq!(read(&app).await,expected);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_for_private_files_and_the_project() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let trap = tmp.path().join("other");
        let root = tmp.path().join("Desktop");
        fs::create_dir(&trap).unwrap();
        fs::create_dir(&root).unwrap();
        symlink(trap.join("do-not-create"), root.join("owner.lock")).unwrap();
        assert!(Desktop::new(&root).is_err());
        let app = Desktop::new(&tmp.path().join("another")).unwrap();
        let link = tmp.path().join("project-link");
        symlink(&trap, &link).unwrap();
        assert!(app.choose(&link).is_err());
        assert_eq!(fs::read_dir(trap).unwrap().count(), 0);
    }

    async fn chat_view(app: &Controller) -> Value {
        let req = Request::get("dreaming://localhost/api/v1/chat")
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap();
        let res = app.dispatch(WINDOW, req).await;
        assert_eq!(res.status(), 200);
        serde_json::from_slice(res.body()).unwrap()
    }

    async fn can_edit(app: &Controller) -> bool {
        chat_view(app).await["workspaceWriteAvailable"]
            .as_bool()
            .unwrap()
    }

    #[tokio::test]
    async fn status_is_consent_for_one_open_project_not_for_coding() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let a = tmp.path().join("Project α");
        let b = tmp.path().join("Project β");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let app = Controller::new(root.clone());
        assert_eq!(app.dispatch(WINDOW, page()).await.status(), 200);
        assert!(app.status_target().is_none());
        assert_eq!(chat_view(&app).await["workspaceStatusSupported"], false);
        assert!(!app.allow_status(app.provider_scope().unwrap(), true));

        assert!(app.select(Some(a.clone())));
        let stale = app.status_target().unwrap();
        assert!(app.select(Some(b)));
        assert!(app.select(Some(a)));
        assert!(!app.allow_status(stale, true));
        let target = app.edit_target().unwrap();
        assert!(app.allow_edits(&target, true));
        let current = chat_view(&app).await;
        assert_eq!(current["workspaceStatusSupported"], true);
        assert!(current.get("workspaceStatusScope").is_none());

        assert!(app.allow_edits(&target, false));
        assert!(app.allow_status(app.status_target().unwrap(), true));
        let status = chat_view(&app).await;
        assert!(status["workspaceStatusScope"].is_string());
        assert_eq!(status["workspaceWriteAvailable"], false);
        assert!(app.allow_edits(&target, true));
        assert!(app.allow_status(app.status_target().unwrap(), false));
        assert!(chat_view(&app).await.get("workspaceStatusScope").is_none());
        assert!(can_edit(&app).await);
        assert!(app.allow_status(app.status_target().unwrap(), true));
        drop(app);

        let app = Controller::new(root);
        assert_eq!(app.dispatch(WINDOW, page()).await.status(), 200);
        let restored = chat_view(&app).await;
        assert_eq!(restored["workspaceStatusSupported"], true);
        assert!(restored.get("workspaceStatusScope").is_none());
        assert_eq!(restored["workspaceWriteAvailable"], false);
    }

    #[tokio::test]
    async fn only_a_native_grant_for_the_current_project_survives_until_switch_or_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let a = tmp.path().join("Project α");
        let b = tmp.path().join("Project β");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let app = Controller::new(root.clone());
        assert_eq!(app.dispatch(WINDOW, page()).await.status(), 200);
        assert!(app.edit_target().is_none());
        assert!(!app.allow_edits(&app.provider_scope().unwrap(), true));
        assert!(app.select(Some(a.clone())));
        let target = app.edit_target().unwrap();
        assert_eq!(target.project(), a.canonicalize().unwrap());
        assert!(!can_edit(&app).await);
        assert!(app.allow_edits(&target, true));
        assert!(can_edit(&app).await);
        assert!(app.select(Some(b)));
        assert!(!app.allow_edits(&target, true));
        assert!(!can_edit(&app).await);
        assert!(app.select(Some(a)));
        assert!(!can_edit(&app).await);
        // A dialog opened for the first service is stale after a round trip.
        assert!(!app.allow_edits(&target, true));
        assert!(!can_edit(&app).await);
        assert!(app.allow_edits(&app.edit_target().unwrap(), true));
        assert!(!app.allow_edits(&target, false));
        assert!(can_edit(&app).await);
        drop(app);
        let app = Controller::new(root);
        assert_eq!(app.dispatch(WINDOW, page()).await.status(), 200);
        assert_eq!(app.edit_target().unwrap().project(), target.project());
        assert!(!app.allow_edits(&target, true));
        assert!(!can_edit(&app).await);
    }

    #[tokio::test]
    async fn private_chat_hints_follow_the_single_live_host_and_never_open_a_listener() {
        let tmp = tempfile::tempdir().unwrap();
        let app = Controller::new(tmp.path().join("Desktop"));
        let a = tmp.path().join("A");
        fs::create_dir(&a).unwrap();
        let chat = || {
            Request::get("dreaming://localhost/api/v1/chat")
                .header("x-dreaming-view", "workspace")
                .body(vec![])
                .unwrap()
        };
        let unexpected = |_| panic!("Invalid or duplicate observation");
        app.dispatch_observing(WINDOW, page(), unexpected).await;
        assert!(app.select(Some(a)));
        assert_eq!(
            app.dispatch_observing("other", chat(), unexpected)
                .await
                .status(),
            403
        );
        let mut invalid = chat();
        invalid.headers_mut().remove("x-dreaming-view");
        assert_eq!(
            app.dispatch_observing(WINDOW, invalid, unexpected)
                .await
                .status(),
            403
        );
        let target = app.edit_target().unwrap();
        let mut hints = None;
        let first = app
            .dispatch_observing(WINDOW, chat(), |rx| {
                hints = Some(rx);
                // Test the subscribe-before-read fence with a menu update.
                assert!(app.allow_edits(&target, true));
            })
            .await;
        assert_eq!(first.status(), 200);
        let state: Value = serde_json::from_slice(first.body()).unwrap();
        assert_eq!(state["workspaceWriteAvailable"], true);
        let mut hints = hints.unwrap();
        assert!(hints.has_changed().unwrap());
        hints.borrow_and_update();
        assert_eq!(
            app.dispatch_observing(WINDOW, chat(), unexpected)
                .await
                .status(),
            200
        );
        assert!(!hints.has_changed().unwrap());
        assert!(app.allow_edits(&target, false));
        assert!(hints.has_changed().unwrap());
        assert!(app.select(None));
        assert!(hints.has_changed().is_err());
        let mut next = None;
        assert_eq!(
            app.dispatch_observing(WINDOW, chat(), |rx| next = Some(rx))
                .await
                .status(),
            200
        );
        assert!(!next.unwrap().has_changed().unwrap());
    }
}

#[cfg(test)]
mod switch_guard {
    use super::*;
    use crate::local::provider::Preflight;
    use std::fs;

    fn open() -> (tempfile::TempDir, Controller) {
        let tmp = tempfile::tempdir().unwrap();
        let app = Controller::new(tmp.path().join("Dreaming"));
        *app.owner.try_write().unwrap() = Some(Desktop::new(&app.root).unwrap());
        (tmp, app)
    }
    #[test]
    fn confirmed_for_one_source_and_destination_only() {
        let (tmp, app) = open();
        let project = tmp.path().join("Dự án");
        let another = tmp.path().join("B");
        let moved = tmp.path().join("C");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&another).unwrap();
        let a = app.origin().unwrap();
        assert!(!a.unavailable() && a.choose(None).unwrap().is_none());
        assert!(a.choose(Some(app.root.clone())).is_err());
        assert!(a.choose(Some(app.root.join("Stores"))).is_err());
        let b = a.choose(Some(project.clone())).unwrap().unwrap();
        assert!(b.prompt(Preflight::Draft).contains("Unsent"));
        assert!(b.prompt(Preflight::Clear).contains("saved"));
        assert!(app.navigate(&a, &b));
        let b1 = app.origin().unwrap();
        assert!(b1.choose(Some(project.clone())).unwrap().is_none());
        let target = b1.choose(Some(another.clone())).unwrap().unwrap();
        assert!(app.select(None));
        assert!(app.select(Some(project.clone())));
        assert!(!app.navigate(&b1, &target));
        let b2 = app.origin().unwrap();
        fs::rename(&another, &moved).unwrap();
        fs::create_dir(&another).unwrap();
        assert!(!app.navigate(&b2, &target));
        assert!(b2.same(&app.origin().unwrap()));
        let current = b2.choose(Some(another.clone())).unwrap().unwrap();
        let _reader = app.owner.try_read().unwrap();
        assert!(!app.navigate(&b2, &current));
        drop(_reader);
        assert!(app.navigate(&b2, &current));
        assert!(!app.navigate(&b2, &current));
    }
    #[test]
    fn unavailable_owner_can_select_a_fresh_root_without_old_authority() {
        let (tmp, app) = open();
        let missing = tmp.path().join("absent");
        let other = tmp.path().join("other");
        fs::create_dir(&missing).unwrap();
        assert!(app.select(Some(missing.clone())));
        let root = app.root.clone();
        drop(app);
        fs::rename(&missing, &other).unwrap();
        let app = Controller::new(root);
        *app.owner.try_write().unwrap() = Some(Desktop::new(&app.root).unwrap());
        let origin = app.origin().unwrap();
        assert!(origin.unavailable());
        let home = origin.choose(None).unwrap().unwrap();
        assert!(app.navigate(&origin, &home));
        assert!(!app.origin().unwrap().unavailable());
        assert!(!app.navigate(&origin, &home));
    }
}
