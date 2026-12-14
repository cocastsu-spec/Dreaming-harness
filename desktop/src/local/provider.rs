//! A separate, private per-project choice. No project file or web request is
//! consulted for executable selection, even when a saved choice becomes stale.
use super::*;
use dreaming_providers::{
    process::{LocalImage, NativeRuntime},
    Provider,
};
use std::sync::Weak;

pub struct Scope {
    pub(super) root: PathBuf,
    pub(super) project: PathBuf,
    pub(super) instance: Weak<Embedded>,
}
pub struct Change {
    scope: Scope,
    provider: Provider,
    image: Option<LocalImage>,
}

impl Scope {
    #[cfg(windows)]
    pub fn project(&self) -> &Path {
        &self.project
    }

    pub fn prepare(self, provider: Provider, path: Option<PathBuf>) -> io::Result<Change> {
        if !displayable(&self.project) {
            return Err(invalid());
        }
        let image = path
            .map(|p| {
                let path = checked(&p, &self.root, &self.project)?;
                let image = LocalImage::inspect(&path).ok_or_else(invalid)?;
                if image.path() != path {
                    return Err(invalid());
                }
                Ok(image)
            })
            .transpose()?;
        Ok(Change {
            scope: self,
            provider,
            image,
        })
    }
}

impl Change {
    pub fn prompt(&self) -> String {
        let project = self.scope.project.display();
        let provider = label(self.provider);
        let text = if let Some(image) = &self.image {
            format!("Use this {provider} executable for this project, including existing conversations and future runs?\n\n{}\n\nOnly choose a trusted, installed CLI. The application runs as your Windows user and may read your files and use your provider login. Dreaming checks file details on reopen and verifies the digest before first use. This does not sign in, send a prompt, or grant project edits.",image.path().display())
        } else {
            format!("Disable {provider} in this project, including any environment setting? Choose an executable to use it here again.")
        };
        format!("{text}\n\nProject: {project}\n\nReload this workspace? Unsaved drafts and permissions for local status and edits will be cleared. Saved work is kept.")
    }
}

fn label(p: Provider) -> &'static str {
    match p {
        Provider::Codex => "Codex",
        Provider::Claude => "Claude Code",
    }
}

fn file(root: &Path, project: &Path, provider: Provider) -> PathBuf {
    let name = project.to_str().expect("validated local project");
    let hash = dreaming_slp::sha256(name.as_bytes());
    root.join(format!(
        "{}-{}.json",
        if provider == Provider::Codex {
            "codex"
        } else {
            "claude"
        },
        &hash[7..]
    ))
}

pub(super) fn displayable(path: &Path) -> bool {
    // Never show truncated or bidirectionally overridden native consent text.
    path.to_str().is_some_and(|s|s.chars().count()<=1024 && !s.chars().any(|c|
        c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
}

fn checked(path: &Path, root: &Path, project: &Path) -> io::Result<PathBuf> {
    if !displayable(path)
        || !local(path)
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err(invalid());
    }
    ordinary(path, false)?;
    let p = path.canonicalize()?;
    if !displayable(&p)
        || !local(&p)
        || !p.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err(invalid());
    }
    // Component-by-component identity also covers alternate Windows spellings.
    for parent in p.ancestors().skip(1) {
        if same_file::is_same_file(parent, project)? || same_file::is_same_file(parent, root)? {
            return Err(invalid());
        }
    }
    Ok(p)
}

pub(super) fn runtime(root: &Path, project: &Path) -> NativeRuntime {
    let mut runtime = NativeRuntime::from_env();
    for provider in [Provider::Codex, Provider::Claude] {
        let src = file(root, project, provider);
        let selected = match ordinary(&src, false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Ok(meta) if meta.len() <= 256 * 1024 => fs::read(src)
                .ok()
                .and_then(|data| {
                    serde_json::from_slice::<(PathBuf, Provider, Option<LocalImage>)>(&data).ok()
                })
                .and_then(|(scope, p, image)| {
                    let image = image?;
                    (p == provider
                        && scope == project
                        && checked(image.path(), root, project).ok()?.as_path() == image.path())
                    .then_some(image)
                }),
            _ => None,
        };
        runtime = runtime.with_image(provider, selected);
    }
    runtime
}

impl Desktop {
    pub fn provider_scope(&self) -> Option<Scope> {
        let state = self.active.try_read().ok()?;
        let p = state.as_ref()?;
        Some(Scope {
            root: self.root.clone(),
            project: p.path.clone(),
            instance: Arc::downgrade(p.host.as_ref()?),
        })
    }
    pub fn change_provider(&self, change: Change) -> io::Result<()> {
        let Change {
            scope,
            provider,
            image,
        } = change;
        let mut state = self.active.try_write().map_err(|_| invalid())?;
        let p = state.as_mut().ok_or_else(invalid)?;
        let owner = p.host.as_ref().ok_or_else(invalid)?;
        if scope.project != p.path
            || scope.root != self.root
            || !scope.instance.ptr_eq(&Arc::downgrade(owner))
            || !owner.can_rebind()
        {
            return Err(invalid());
        }
        if let Some(image) = &image {
            if !image.unchanged() || checked(image.path(), &self.root, &p.path)? != image.path() {
                return Err(invalid());
            }
        }
        let path = file(&self.root, &p.path, provider);
        check_optional(&path, false)?;
        let data = serde_json::to_vec(&(&p.path, provider, image)).map_err(|_| invalid())?;
        if data.len() > 256 * 1024 {
            return Err(invalid());
        }
        let mut next = tempfile::NamedTempFile::new_in(&self.root)?;
        next.write_all(&data)?;
        next.as_file_mut().sync_all()?;
        next.persist(path)?;
        // Nothing from the previous instance (in particular, an edit grant)
        // may cross the next native page load.
        p.host = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::Controller;
    use dreaming_server::embedded::WINDOW;
    use serde_json::Value;
    fn fake(path: &Path) {
        fs::write(path, b"not an executable; do not start").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    async fn page(controller: &Controller) {
        assert_eq!(
            controller
                .dispatch(
                    WINDOW,
                    Request::get("dreaming://localhost/").body(vec![]).unwrap()
                )
                .await
                .status(),
            200
        );
    }
    async fn chat(controller: &Controller) -> Value {
        let req = Request::get("dreaming://localhost/api/v1/chat")
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap();
        let reply = controller.dispatch(WINDOW, req).await;
        assert_eq!(reply.status(), 200);
        serde_json::from_slice(reply.body()).unwrap()
    }
    #[tokio::test]
    async fn operator_binds_one_project_without_publishing_paths_or_inheriting_edit_authority() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let folder = tmp.path().join("mã nguồn");
        fs::create_dir(&folder).unwrap();
        let program = tmp.path().join("công cụ β.exe");
        fake(&program);
        let app = Controller::new(root.clone());
        page(&app).await;
        assert!(app.select(Some(folder.clone())));
        let target = app.edit_target().unwrap();
        assert!(app.allow_edits(&target, true));
        let choose = app
            .provider_scope()
            .unwrap()
            .prepare(Provider::Codex, Some(program.clone()))
            .unwrap();
        assert!(choose.prompt().contains("công cụ β.exe"));
        assert!(app.change_provider(choose));
        page(&app).await;
        let value = chat(&app).await;
        assert_eq!(value["providers"][0]["available"], true);
        assert!(!value.to_string().contains("công cụ"));
        assert_eq!(value["workspaceWriteAvailable"], false);
        let stale = app
            .provider_scope()
            .unwrap()
            .prepare(Provider::Codex, None)
            .unwrap();
        assert!(app.select(None));
        assert!(!app.change_provider(stale));
        assert!(app.select(Some(folder.clone())));
        drop(app);
        let app = Controller::new(root.clone());
        page(&app).await;
        assert_eq!(chat(&app).await["providers"][0]["available"], true);
        fs::write(&program, b"changed").unwrap();
        assert_eq!(chat(&app).await["providers"][0]["available"], false);
        let disable = app
            .provider_scope()
            .unwrap()
            .prepare(Provider::Codex, None)
            .unwrap();
        assert!(disable.prompt().contains("Disable Codex"));
        assert!(app.change_provider(disable));
        drop(app);
        let app = Controller::new(root.clone());
        page(&app).await;
        assert_eq!(chat(&app).await["providers"][0]["available"], false);
        assert!(!fs::read_to_string(file(&root, &target, Provider::Codex))
            .unwrap()
            .contains("công cụ"));
    }
    #[tokio::test]
    async fn refuse_untrusted_files_late_changes_and_non_native_commands() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let app = Controller::new(root.clone());
        page(&app).await;
        let project = root.join("Workspace");
        for p in [
            project.join("codex.exe"),
            root.join("tool.exe"),
            tmp.path().join("shim.cmd"),
            tmp.path().join("tool\u{202e}safe.exe"),
        ] {
            fake(&p);
            assert!(app
                .provider_scope()
                .unwrap()
                .prepare(Provider::Codex, Some(p))
                .is_err());
        }
        let exe = tmp.path().join("cli.exe");
        fake(&exe);
        #[cfg(unix)]
        {
            let link = tmp.path().join("linked.exe");
            std::os::unix::fs::symlink(&exe, &link).unwrap();
            assert!(app
                .provider_scope()
                .unwrap()
                .prepare(Provider::Claude, Some(link))
                .is_err());
        }
        let pending = app
            .provider_scope()
            .unwrap()
            .prepare(Provider::Claude, Some(exe.clone()))
            .unwrap();
        fs::write(&exe, b"changed during confirmation").unwrap();
        assert!(!app.change_provider(pending));
        let req = Request::post("dreaming://localhost/api/v1/providers")
            .header("x-dreaming-view", "workspace")
            .header("content-type", "application/json")
            .header("origin", dreaming_server::embedded::ORIGIN)
            .body(b"{}".to_vec())
            .unwrap();
        assert_eq!(app.dispatch(WINDOW, req).await.status(), 403);
        let target = file(&root, &project.canonicalize().unwrap(), Provider::Claude);
        assert!(!target.exists());
        fs::write(target, b"{invalid").unwrap();
        drop(app);
        let app = Controller::new(root);
        page(&app).await;
        assert_eq!(chat(&app).await["providers"][1]["available"], false);
    }
}
