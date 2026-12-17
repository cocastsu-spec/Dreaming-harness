//! Incognito WebView stays incognito. A private native adapter owns only
//! fixed-format display preferences shared across this app's local projects.
use dreaming_server::embedded::allows_local_appearance;
use dreaming_ui_contract::appearance::{Appearance, MAX_BYTES};
use http::{header, Method, Request, Response, StatusCode};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::PathBuf,
    sync::Mutex,
};

pub struct Store {
    root: PathBuf,
    write_gate: Mutex<()>,
}

fn reply(status: StatusCode, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(body)
        .expect("static appearance response headers")
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            write_gate: Mutex::new(()),
        }
    }

    fn load(&self) -> io::Result<Appearance> {
        let path = self.root.join("appearance-v1.json");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Appearance::default()),
            info => {
                let info = info?;
                if !info.is_file() || info.len() > MAX_BYTES as u64 {
                    return Err(io::Error::other("invalid appearance storage"));
                }
            }
        }
        let mut raw = Vec::new();
        File::open(path)?
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut raw)?;
        // A corrupted or obsolete format never applies an unknown preference.
        Ok(Appearance::decode(&raw).unwrap_or_default())
    }

    fn store(&self, value: Appearance) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer(&mut temp, &value)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join("appearance-v1.json"))?;
        Ok(())
    }

    pub fn request(&self, label: &str, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        if !allows_local_appearance(label, &request) {
            return reply(StatusCode::FORBIDDEN, vec![]);
        }
        let Ok(_guard) = self.write_gate.lock() else {
            return reply(StatusCode::SERVICE_UNAVAILABLE, vec![]);
        };
        let result = if request.method() == Method::POST {
            let Some(value) = Appearance::decode(request.body()) else {
                return reply(StatusCode::UNPROCESSABLE_ENTITY, vec![]);
            };
            self.store(value).map(|()| value)
        } else {
            self.load()
        };
        match result
            .ok()
            .and_then(|value| serde_json::to_vec(&value).ok())
        {
            Some(body) => reply(StatusCode::OK, body),
            None => reply(StatusCode::SERVICE_UNAVAILABLE, vec![]),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::controller::Controller;
    use dreaming_server::embedded::{ORIGIN, WINDOW};
    use dreaming_ui_contract::appearance::{
        Appearance, ChatTextSize, Motion, QuickSwitchShortcut, Theme, MAX_BYTES,
    };
    use http::{Request, StatusCode};
    const PATH: &str = "dreaming://localhost/api/v1/local-appearance";

    fn get() -> Request<Vec<u8>> {
        Request::get(PATH)
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap()
    }

    fn post(raw: Vec<u8>, origin: &str) -> Request<Vec<u8>> {
        Request::post(PATH)
            .header("x-dreaming-view", "workspace")
            .header("content-type", "application/json")
            .header("origin", origin)
            .body(raw)
            .unwrap()
    }

    #[tokio::test]
    async fn private_preferences_persist_without_starting_a_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("Desktop");
        let value = Appearance {
            theme: Theme::Dark,
            motion: Motion::Reduce,
            chat_text_size: ChatTextSize::Large,
            quick_switch_key: QuickSwitchShortcut::F8,
        };
        let bytes = serde_json::to_vec(&value).unwrap();
        let app = Controller::new(dir.clone());
        let initial = app.dispatch(WINDOW, get()).await;
        assert_eq!(initial.status(), StatusCode::OK);
        assert_eq!(
            Appearance::decode(initial.body()),
            Some(Appearance::default())
        );
        assert!(!dir.exists());
        for (label, request) in [
            ("foreign-view", post(bytes.clone(), ORIGIN)),
            (WINDOW, post(bytes.clone(), "https://foreign.example")),
            (WINDOW, post(vec![b' '; MAX_BYTES + 1], ORIGIN)),
            (WINDOW, Request::get(PATH).body(vec![]).unwrap()),
            (
                WINDOW,
                Request::get(format!("{PATH}?project=foreign"))
                    .header("x-dreaming-view", "workspace")
                    .body(vec![])
                    .unwrap(),
            ),
        ] {
            assert_eq!(
                app.dispatch(label, request).await.status(),
                StatusCode::FORBIDDEN
            );
            assert!(!dir.exists());
        }
        let bad = post(
            br#"{"theme":"dark","motion":"reduce","code":"not allowed"}"#.to_vec(),
            ORIGIN,
        );
        assert_eq!(
            app.dispatch(WINDOW, bad).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let legacy = br#"{"theme":"dark","motion":"reduce"}"#;
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("appearance-v1.json"), legacy).unwrap();
        let old = app.dispatch(WINDOW, get()).await;
        assert_eq!(old.status(), StatusCode::OK);
        assert_eq!(old.body(), legacy);
        assert_eq!(
            Appearance::decode(old.body()).unwrap().chat_text_size,
            ChatTextSize::Standard
        );
        assert_eq!(
            std::fs::read(dir.join("appearance-v1.json")).unwrap(),
            legacy
        );

        let arbitrary = post(
            br#"{"theme":"dark","motion":"reduce","chatTextSize":"25px"}"#.to_vec(),
            ORIGIN,
        );
        assert_eq!(
            app.dispatch(WINDOW, arbitrary).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let unlisted_shortcut = post(
            br#"{"theme":"dark","motion":"reduce","quickSwitchKey":"ctrl+w"}"#.to_vec(),
            ORIGIN,
        );
        assert_eq!(
            app.dispatch(WINDOW, unlisted_shortcut).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let saved = app.dispatch(WINDOW, post(bytes, ORIGIN)).await;
        assert_eq!(saved.status(), StatusCode::OK);
        assert_eq!(saved.headers()["cache-control"], "no-store");
        assert_eq!(Appearance::decode(saved.body()), Some(value));
        assert!(!dir.join("last-project").exists());
        assert!(app.origin().is_none());
        drop(app);
        let restarted = Controller::new(dir.clone());
        assert_eq!(
            Appearance::decode(restarted.dispatch(WINDOW, get()).await.body()),
            Some(value)
        );
        assert!(restarted.origin().is_none());

        let defaults = serde_json::to_vec(&Appearance::default()).unwrap();
        assert_eq!(
            restarted
                .dispatch(WINDOW, post(defaults, ORIGIN))
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            Appearance::decode(restarted.dispatch(WINDOW, get()).await.body()),
            Some(Appearance::default())
        );
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    }
}
