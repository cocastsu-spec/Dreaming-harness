//! Persistent CLI state belongs outside the store's strict allowlist.
//! The store and its parent are trusted host locations, not browser inputs.
//! Slot identity is SHA256("dreaming/cockpit/v1\0" || canonical data UTF-8
//! || "\0" || canonical project UTF-8), lowercase hex, then instance hex.
//! No migration: never open, delete or reuse data/cockpit-codex here.
use super::*;
use sha2::{Digest, Sha256};
use std::{fs, io};

const UNAVAILABLE: &str =
    "Cockpit session folder unavailable. Check the private data location or start a new chat.";

fn layout(route: &CodexRoute, project: &Path) -> Option<(PathBuf, PathBuf)> {
    let data = &route.data_root;
    if !data.is_absolute()
        || !project.is_absolute()
        || route.instance_hex.len() != 64
        || !route
            .instance_hex
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"dreaming/cockpit/v1\0");
    h.update(data.to_str()?.as_bytes());
    h.update([0]);
    h.update(project.to_str()?.as_bytes());
    let root = data
        .parent()?
        .join(format!(".dreaming-cockpit-{:x}", h.finalize()));
    let home = root.join(&route.instance_hex);
    Some((root, home))
}

fn ordinary(dir: &Path, private: bool) -> bool {
    let Ok(meta) = dir.symlink_metadata() else {
        return false;
    };
    if !meta.is_dir() || dir.canonicalize().ok().as_deref() != Some(dir) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid takes no pointers and does not change process state.
        meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & (if private { 0o077 } else { 0o022 }) == 0
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = private;
        // Desktop state inherits the user's private LocalAppData ACL.
        meta.file_attributes() & 0x400 == 0
            && matches!(dir.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = private;
        false
    }
}

fn private_dir(path: &Path, create: bool) -> Result<bool> {
    let mut fresh = false;
    if create {
        let options = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            options.mode(0o700);
        }
        match options.create(path) {
            Ok(()) => fresh = true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(UNAVAILABLE.into()),
        }
    }
    if !ordinary(path, true) {
        return Err(UNAVAILABLE.into());
    }
    Ok(fresh)
}

fn overlap(a: &Path, b: &Path) -> bool {
    // The planned slot is ASCII and may not exist yet. Treat differently
    // cased spellings as aliases even on case-sensitive build hosts.
    a.components()
        .zip(b.components())
        .all(|(x, y)| x.as_os_str().eq_ignore_ascii_case(y.as_os_str()))
}

fn separated(root: &Path, login: &Path) -> bool {
    // Exclude both configured and default login paths even when missing.
    // Resolve the nearest existing ancestor, never open any account files.
    if !login.is_absolute() {
        return false;
    }
    let mut probe = login;
    let mut suffix = Vec::new();
    loop {
        match probe.canonicalize() {
            Ok(mut path) => {
                for part in suffix.into_iter().rev() {
                    path.push(part);
                }
                return !overlap(root, &path);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if probe.symlink_metadata().is_ok() {
                    return false;
                }
                let (Some(name), Some(parent)) = (probe.file_name(), probe.parent()) else {
                    return false;
                };
                // Never predict where Win32 would normalize a missing
                // component, alternate stream or possible 8.3 alias.
                let Some(part) = name.to_str() else {
                    return false;
                };
                if part.ends_with(['.', ' '])
                    || part.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*', '~'])
                    || part.chars().any(char::is_control)
                {
                    return false;
                }
                suffix.push(name);
                probe = parent;
            }
            _ => return false,
        }
    }
}

fn seal(root: &Path, home: &Path) -> PathBuf {
    // A private, empty marker directory distinguishes a managed slot from
    // a pre-existing arbitrary home. Not proof against a compromised owner.
    let digest = Sha256::digest(format!("{}\0{}", root.display(), home.display()).as_bytes());
    home.join(format!(".dreaming-slot-{digest:x}"))
}

fn empty_marker(path: &Path) -> bool {
    ordinary(path, true) && path.read_dir().is_ok_and(|mut rows| rows.next().is_none())
}

fn exact_spelling(home: &Path, reported: &Path) -> bool {
    #[cfg(windows)]
    if let Some(disk) = home.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if Path::new(disk) == reported {
            return true;
        }
    }
    home == reported
}

pub(super) fn prepare(route: &CodexRoute, turn: &NativeTurn, binary: &Path) -> Result<PathBuf> {
    let (root, home) = layout(route, &turn.cwd).ok_or(UNAVAILABLE)?;
    let data = &route.data_root;
    if !ordinary(data, false)
        || !ordinary(data.parent().ok_or(UNAVAILABLE)?, false)
        || overlap(data, &turn.cwd)
        || overlap(&root, &turn.cwd)
        || overlap(&root, data)
        || binary.starts_with(data)
        || overlap(&root, binary.parent().ok_or(UNAVAILABLE)?)
    {
        return Err(UNAVAILABLE.into());
    }
    let user = std::env::home_dir();
    for (key, default) in [("CODEX_HOME", ".codex"), ("CLAUDE_CONFIG_DIR", ".claude")] {
        for login in std::env::var_os(key)
            .map(PathBuf::from)
            .into_iter()
            .chain(user.as_ref().map(|p| p.join(default)))
        {
            if !separated(&root, &login) {
                return Err(UNAVAILABLE.into());
            }
        }
    }
    private_dir(&root, turn.resume.is_none())?;
    let fresh = private_dir(&home, turn.resume.is_none())?;
    let marker = seal(&root, &home);
    private_dir(&marker, fresh)?;
    if !empty_marker(&marker) {
        return Err(UNAVAILABLE.into());
    }
    Ok(home)
}

pub(super) fn verify(route: &CodexRoute, project: &Path, init: &Value) -> Result<()> {
    let (root, home) = layout(route, project).ok_or(UNAVAILABLE)?;
    let reported = Path::new(init["codexHome"].as_str().ok_or(UNAVAILABLE)?);
    if !reported.is_absolute()
        || !exact_spelling(&home, reported)
        || reported.canonicalize().ok().as_ref() != Some(&home)
        || !ordinary(&root, true)
        || !ordinary(&home, true)
        || !empty_marker(&seal(&root, &home))
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Case {
        base: PathBuf,
        binary: PathBuf,
        turn: NativeTurn,
        route: CodexRoute,
    }
    impl Case {
        fn new() -> Self {
            let base = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("route-{}", random_id().unwrap()));
            assert!(private_dir(&base, true).unwrap());
            for name in ["store", "project β", "cli", "direct"] {
                assert!(private_dir(&base.join(name), true).unwrap());
            }
            let route = CodexRoute {
                data_root: base.join("store"),
                instance_hex: "a".repeat(64),
                base_url: String::new(),
                bearer: String::new(),
            };
            let turn = NativeTurn {
                provider: Provider::Codex,
                cwd: base.join("project β"),
                resume: None,
                prompt: String::new(),
                model: None,
                effort: None,
                writable: false,
                no_tools: false,
            };
            Self {
                binary: base.join("cli").join("controlled"),
                base,
                route,
                turn,
            }
        }
        fn prepare(&self) -> Result<PathBuf> {
            prepare(&self.route, &self.turn, &self.binary)
        }
    }
    impl Drop for Case {
        fn drop(&mut self) {
            // Entirely generated private fixture, no real CLI or login.
            fs::remove_dir_all(&self.base).unwrap();
        }
    }

    #[test]
    fn resume_only_reopens_its_own_managed_home_without_touching_the_store() {
        let mut c = Case::new();
        c.turn.resume = Some("opaque".into());
        assert!(c.prepare().is_err());
        let (root, home) = layout(&c.route, &c.turn.cwd).unwrap();
        assert!(!root.exists());
        c.turn.resume = None;
        assert_eq!(c.prepare().unwrap(), home);
        assert_eq!(root.parent(), c.route.data_root.parent());
        assert!(!overlap(&root, &c.turn.cwd));
        assert_eq!(fs::read_dir(&c.route.data_root).unwrap().count(), 0);
        fs::write(home.join("controlled-marker"), b"simulated").unwrap();
        assert!(verify(&c.route, &c.turn.cwd, &json!({"codexHome":home})).is_ok());
        for value in [
            json!({}),
            json!({"codexHome":c.turn.cwd}),
            json!({"codexHome":"."}),
        ] {
            assert!(verify(&c.route, &c.turn.cwd, &value).is_err());
        }
        c.turn.resume = Some("opaque".into());
        assert_eq!(c.prepare().unwrap(), home);
        c.route.instance_hex = "b".repeat(64);
        assert!(c.prepare().is_err());
        c.turn.resume = None;
        assert_ne!(c.prepare().unwrap(), home);
        c.route.instance_hex = "a".repeat(64);
        c.turn.cwd = c.base.join("direct");
        assert_ne!(c.prepare().unwrap(), home);
        assert_eq!(
            fs::read(home.join("controlled-marker")).unwrap(),
            b"simulated"
        );
    }

    #[test]
    fn malformed_slot_unmanaged_state_and_nested_destinations_do_not_launch() {
        let mut c = Case::new();
        let (root, home) = layout(&c.route, &c.turn.cwd).unwrap();
        assert!(!separated(&root, &root.join("missing").join("direct")));
        assert!(!separated(&root, &c.base));
        assert!(separated(&root, &c.base.join("direct")));
        c.binary = root.join("bin").join("cli");
        assert!(c.prepare().is_err());
        assert!(!root.exists());
        c.binary = c.base.join("cli/controlled");
        for invalid in [
            "..".to_string(),
            "A".repeat(64),
            "f".repeat(63),
            "/".repeat(64),
        ] {
            c.route.instance_hex = invalid;
            assert!(c.prepare().is_err());
        }
        c.route.instance_hex = "a".repeat(64);
        assert!(private_dir(&root, true).unwrap());
        assert!(private_dir(&home, true).unwrap());
        fs::write(home.join("unmanaged"), b"keep").unwrap();
        assert!(c.prepare().is_err());
        assert_eq!(fs::read(home.join("unmanaged")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(home).unwrap().count(), 1);
    }

    #[test]
    fn missing_login_aliases_are_rejected_before_slot_creation() {
        let c = Case::new();
        let (root, _) = layout(&c.route, &c.turn.cwd).unwrap();
        let upper = root
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_ascii_uppercase();
        for name in [
            &upper[..],
            &format!("{upper}."),
            &format!("{upper} "),
            &format!("{upper}:stream"),
        ] {
            assert!(!separated(&root, &c.base.join(name).join("login")));
        }
        assert!(!root.exists());
    }

    #[test]
    fn a_nonempty_marker_does_not_prove_a_managed_slot() {
        let c = Case::new();
        let home = c.prepare().unwrap();
        let root = home.parent().unwrap();
        let marker = seal(root, &home);
        fs::write(marker.join("unexpected"), b"keep").unwrap();
        assert!(c.prepare().is_err());
        assert!(verify(&c.route, &c.turn.cwd, &json!({"codexHome":home})).is_err());
        assert_eq!(fs::read(marker.join("unexpected")).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn a_reported_alias_is_not_a_matching_home() {
        let c = Case::new();
        let home = c.prepare().unwrap();
        let alias = c.base.join("alias");
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        assert!(verify(&c.route, &c.turn.cwd, &json!({"codexHome":alias})).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn reject_links_and_shared_permissions_before_writing() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let c = Case::new();
        let (root, home) = layout(&c.route, &c.turn.cwd).unwrap();
        let direct = c.base.join("direct");
        symlink(&direct, &root).unwrap();
        assert!(c.prepare().is_err());
        fs::remove_file(&root).unwrap();
        private_dir(&root, true).unwrap();
        symlink(&direct, &home).unwrap();
        assert!(c.prepare().is_err());
        assert_eq!(fs::read_dir(direct).unwrap().count(), 0);
        fs::remove_file(&home).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(c.prepare().is_err());
        assert!(!home.exists());
    }
}
