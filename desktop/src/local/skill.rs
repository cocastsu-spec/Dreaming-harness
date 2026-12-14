//! Only a native file choice and native confirmation may import a skill.
//! The view can request verified digests, never a source path or file body.
use super::provider::{displayable, Scope};
use super::*;
use std::io::Read;

const LIMIT: usize = 65_536;
pub struct Import {
    scope: Scope,
    source: PathBuf,
    bytes: Vec<u8>,
    digest: String,
}

// Reject reparse points and symlinks at every existing component. Ordinary
// checks assume a trusted OS account, not protection against local races.
fn validate(path: &Path, file: bool) -> io::Result<()> {
    if !local(path) || !displayable(path) {
        return Err(invalid());
    }
    for (i, part) in path.ancestors().enumerate() {
        ordinary(part, i != 0 || !file)?;
    }
    Ok(())
}
fn read(path: &Path) -> io::Result<Vec<u8>> {
    validate(path, true)?;
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("md"))
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .is_none_or(|n| n.contains(':'))
    {
        return Err(invalid());
    }
    let f = File::open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > LIMIT as u64 {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(invalid());
        }
    }
    let mut b = Vec::new();
    f.take(LIMIT as u64 + 1).read_to_end(&mut b)?;
    if !dreaming_server::embedded::valid_skill_body(&b) {
        return Err(invalid());
    }
    Ok(b)
}

impl Scope {
    pub fn prepare_skill(self, source: PathBuf) -> io::Result<Import> {
        validate(&source, true)?;
        if !displayable(&self.project) {
            return Err(invalid());
        }
        let path = source.canonicalize()?;
        for dir in path.ancestors().skip(1) {
            if same_file::is_same_file(dir, &self.root)? {
                return Err(invalid());
            }
        }
        let bytes = read(&path)?;
        let digest = dreaming_slp::sha256(&bytes);
        Ok(Import {
            scope: self,
            source: path,
            bytes,
            digest,
        })
    }
}

impl Import {
    pub fn prompt(&self) -> String {
        format!("Install this Markdown skill for this project?\n\nSource: {}\nProject: {}\n{} bytes · {}\n\nOnly import instructions you have reviewed. This copies the file locally. It does not run code or grant permissions. If you use a profile that pins this exact digest, including an existing optional pin, the file can be sent to its provider as context.\n\nIn a profile, use Installed skills to add this digest.",self.source.display(),self.scope.project.display(),self.bytes.len(),self.digest)
    }
}

impl Desktop {
    pub fn install_skill(&self, import: Import) -> io::Result<String> {
        let state = self.active.try_read().map_err(|_| invalid())?;
        let project = state.as_ref().ok_or_else(invalid)?;
        let host = project.host.as_ref().ok_or_else(invalid)?;
        if self.root != import.scope.root
            || project.path != import.scope.project
            || !import.scope.instance.ptr_eq(&Arc::downgrade(host))
            || !host.can_rebind()
            || read(&import.source)? != import.bytes
        {
            return Err(invalid());
        }
        let data = store_path(
            &self.root.join("Stores"),
            project.path.to_str().ok_or_else(invalid)?,
        )?;
        validate(&data, false)?;
        let skills = data.join("skills");
        directory(&skills)?;
        validate(&skills, false)?;
        let file = skills.join(format!("{}.md", &import.digest[7..]));
        match ordinary(&file, false) {
            Ok(_) if read(&file)? == import.bytes => return Ok(import.digest),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(invalid()),
        }
        // A crash must not leave a temporary file in the strict project store.
        let mut next = tempfile::NamedTempFile::new_in(&self.root)?;
        next.write_all(&import.bytes)?;
        next.as_file_mut().sync_all()?;
        next.persist_noclobber(&file)?;
        Ok(import.digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_server::embedded::{ORIGIN, WINDOW};
    use http::header;
    use serde_json::{json, Value};
    fn data(app: &Desktop) -> PathBuf {
        let path = app.provider_scope().unwrap().project;
        store_path(&app.root.join("Stores"), path.to_str().unwrap()).unwrap()
    }
    async fn api(app: &Desktop, body: Option<Value>, status: u16) -> Value {
        let req = if let Some(payload) = body {
            Request::post("dreaming://localhost/api/v1/profile-options")
                .header(header::ORIGIN, ORIGIN)
                .header("x-dreaming-view", "workspace")
                .header(header::CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(&payload).unwrap())
                .unwrap()
        } else {
            Request::get("dreaming://localhost/api/v1/workspace")
                .header("x-dreaming-view", "workspace")
                .body(vec![])
                .unwrap()
        };
        let res = app.handle(WINDOW, req).await;
        assert_eq!(res.status(), status);
        serde_json::from_slice(res.body()).unwrap_or(Value::Null)
    }
    #[tokio::test]
    async fn selects_only_digest_without_context_leak_or_implicit_assignment() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let project = tmp.path().join("thử β");
        fs::create_dir(&project).unwrap();
        let source = project.join("private-owner-title.md");
        let body = "# private-body\r\nChạy kiểm thử trước.\n";
        fs::write(&source, body).unwrap();
        let app = Desktop::new(&root).unwrap();
        app.choose(&project).unwrap();
        let before = api(&app, None, 200).await;
        let options = json!({"projectId":before["projectId"],"expectedRevision":before["revision"],"listInstalledSkills":true});
        let pending = app
            .provider_scope()
            .unwrap()
            .prepare_skill(source.clone())
            .unwrap();
        assert!(pending.prompt().contains("private-owner-title.md"));
        assert!(!pending.prompt().contains("private-body"));
        assert!(!data(&app).join("skills").exists());
        let digest = app.install_skill(pending).unwrap();
        assert_eq!(digest, dreaming_slp::sha256(body.as_bytes()));
        let path = data(&app)
            .join("skills")
            .join(format!("{}.md", &digest[7..]));
        assert_eq!(fs::read(&path).unwrap(), body.as_bytes());
        assert_eq!(
            app.install_skill(
                app.provider_scope()
                    .unwrap()
                    .prepare_skill(source.clone())
                    .unwrap()
            )
            .unwrap(),
            digest
        );
        assert_eq!(api(&app, None, 200).await, before);
        drop(app);
        let app = Desktop::new(&root).unwrap();
        for invalid in [" \u{feff} ", "a\0b", "a\u{1b}[31m"] {
            let sha = dreaming_slp::sha256(invalid.as_bytes());
            fs::write(
                data(&app).join("skills").join(format!("{}.md", &sha[7..])),
                invalid,
            )
            .unwrap();
        }
        let listed = api(&app, Some(options.clone()), 200).await;
        assert_eq!(
            listed["installedSkills"],
            json!([{"digest":digest,"bytes":body.len()}])
        );
        assert!(!listed.to_string().contains("private-"));
        assert_eq!(before, api(&app, None, 200).await);
        let mut mixed = options.clone();
        mixed["discoverLocalCodex"] = json!(true);
        api(&app, Some(mixed), 422).await;
        app.home().unwrap();
        api(&app, Some(options.clone()), 409).await;
        app.choose(&project).unwrap();
        fs::write(&path, "changed pin").unwrap();
        assert_eq!(
            api(&app, Some(options), 200).await["installedSkills"],
            json!([])
        );
        let pending = app.provider_scope().unwrap().prepare_skill(source).unwrap();
        assert!(app.install_skill(pending).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "changed pin");
    }

    #[test]
    fn unopened_controller_cannot_accept_another_owners_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let app = Desktop::new(&tmp.path().join("Desktop")).unwrap();
        let file = tmp.path().join("test.md");
        fs::write(&file, "sample").unwrap();
        let import = app.provider_scope().unwrap().prepare_skill(file).unwrap();
        let other = crate::controller::Controller::new(tmp.path().join("other"));
        assert!(other.install_skill(import).is_none());
    }
    #[test]
    fn reject_changed_sources_project_switch_links_and_invalid_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Desktop");
        let app = Desktop::new(&root).unwrap();
        let file = tmp.path().join("skill.md");
        let prepare = || app.provider_scope().unwrap().prepare_skill(file.clone());
        for bytes in [
            vec![],
            vec![b' '; 3],
            vec![0xff],
            vec![0, 1],
            vec![b'a'; LIMIT + 1],
        ] {
            fs::write(&file, bytes).unwrap();
            assert!(prepare().is_err());
        }
        fs::write(&file, vec![b'a'; LIMIT]).unwrap();
        let changed = prepare().unwrap();
        fs::write(&file, "different").unwrap();
        assert!(app.install_skill(changed).is_err());
        let old = prepare().unwrap();
        let b = tmp.path().join("other");
        fs::create_dir(&b).unwrap();
        app.choose(&b).unwrap();
        app.home().unwrap();
        assert!(app.install_skill(old).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = tmp.path().join("alias.md");
            symlink(&file, &link).unwrap();
            assert!(app.provider_scope().unwrap().prepare_skill(link).is_err());
            let outside = tmp.path().join("elsewhere");
            fs::create_dir(&outside).unwrap();
            let pending = prepare().unwrap();
            symlink(&outside, data(&app).join("skills")).unwrap();
            assert!(app.install_skill(pending).is_err());
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        }
    }
}
