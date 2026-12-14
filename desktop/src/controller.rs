use crate::local::{unavailable, Desktop};
use dreaming_server::embedded::Embedded;
use std::path::PathBuf;
use tokio::sync::RwLock;

pub struct Controller {
    root: PathBuf,
    // A project switch never crosses a request. Keep concurrent reads and
    // Stop available, including when a Git lookup is in progress.
    owner: RwLock<Option<Desktop>>,
}

impl Controller {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            owner: RwLock::new(None),
        }
    }

    pub async fn dispatch(
        &self,
        label: &str,
        request: http::Request<Vec<u8>>,
    ) -> http::Response<Vec<u8>> {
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
            Some(desktop) => desktop.handle(label, request).await,
            None => unavailable(),
        }
    }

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
}
