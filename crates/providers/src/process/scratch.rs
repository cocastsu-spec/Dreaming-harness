//! Per-child temporary directories never live in the strict store: even an
//! empty directory left by a host crash would prevent the next Store::open.
use super::*;

const ISOLATION: &str = "Cannot create isolated provider directory. Check the temporary folder.";

pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub(super) fn new(
        kind: &'static str,
        project: &Path,
        data: &Path,
        bin: &Path,
        login: Option<&Path>,
    ) -> Result<Self> {
        Self::isolated(kind, project, data, bin, login, &[])
    }

    pub(super) fn peer(project: &Path, data: &Path, bin: &Path) -> Result<Self> {
        // A cleared environment must not be undermined by starting a peer
        // inside *either* account directory. No account is required.
        let home = std::env::home_dir();
        let mut exclusions = Vec::new();
        for (key, default) in [("CODEX_HOME", ".codex"), ("CLAUDE_CONFIG_DIR", ".claude")] {
            let configured = std::env::var_os(key).map(PathBuf::from);
            let fallback = home.as_ref().map(|p| p.join(default));
            for candidate in configured.into_iter().chain(fallback) {
                match candidate.canonicalize() {
                    Ok(path) => exclusions.push(path),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(ISOLATION.into()),
                }
            }
        }
        Self::isolated("peer", project, data, bin, None, &exclusions)
    }

    fn isolated(
        kind: &'static str,
        project: &Path,
        data: &Path,
        bin: &Path,
        login: Option<&Path>,
        exclusions: &[PathBuf],
    ) -> Result<Self> {
        let temp = std::env::temp_dir();
        if !temp.is_absolute()
            || project.starts_with(data)
            || data.starts_with(project)
            || [project, data].iter().any(|root| {
                bin.starts_with(root)
                    || login.is_some_and(|p| p.starts_with(root) || root.starts_with(p))
            })
        {
            return Err(ISOLATION.into());
        }
        let cwd = temp
            .canonicalize()
            .map_err(|_| ISOLATION)?
            .join(format!(".{kind}-{}", random_id()?));
        for root in [project, data, bin.parent().ok_or(ISOLATION)?]
            .into_iter()
            .chain(login)
            .chain(exclusions.iter().map(PathBuf::as_path))
        {
            if !root.is_absolute()
                || !root.is_dir()
                || root.canonicalize().ok().as_deref() != Some(root)
                || cwd.starts_with(root)
                || root.starts_with(&cwd)
            {
                return Err(ISOLATION.into());
            }
        }
        let dir = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let mut dir = dir;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&cwd).map_err(|_| ISOLATION)?;
        let guard = Self(cwd);
        if guard.path().canonicalize().ok().as_deref() != Some(guard.path()) {
            return Err(ISOLATION.into());
        }
        Ok(guard)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Never recursively clean unexpected files or follow a child's link.
        let _ = std::fs::remove_dir(self.path());
    }
}

impl NativeRuntime {
    /// The caller supplies the canonical project as an exclusion, never as
    /// this tools-disabled child's working directory. No routed Supervisor.
    pub async fn run_supervisor(
        &self,
        mut turn: NativeTurn,
        controls: Receiver<NativeControl>,
        emit: impl FnMut(NativeEvent) -> Result<()> + Send,
        system: &str,
        data: &Path,
    ) -> Result<()> {
        if !turn.no_tools || turn.writable || turn.resume.is_some() {
            return Err(INVALID.into());
        }
        let bin = self.binary(turn.provider).ok_or(ISOLATION)?;
        let (key, default) = match turn.provider {
            Provider::Codex => ("CODEX_HOME", ".codex"),
            Provider::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        };
        // An explicit provider home must already exist. Allow an absent
        // default only when even its canonical parent is outside both roots.
        let home = match std::env::var_os(key) {
            Some(path) if Path::new(&path).is_absolute() => {
                Some(PathBuf::from(path).canonicalize().map_err(|_| ISOLATION)?)
            }
            Some(_) => return Err(ISOLATION.into()),
            None => {
                let base = std::env::home_dir()
                    .ok_or(ISOLATION)?
                    .canonicalize()
                    .map_err(|_| ISOLATION)?;
                let path = base.join(default);
                match path.symlink_metadata() {
                    Ok(_) => Some(path.canonicalize().map_err(|_| ISOLATION)?),
                    Err(e)
                        if e.kind() == std::io::ErrorKind::NotFound
                            && !base.starts_with(data)
                            && !base.starts_with(&turn.cwd) =>
                    {
                        None
                    }
                    Err(_) => return Err(ISOLATION.into()),
                }
            }
        };
        let scratch = Scratch::new("supervisor", &turn.cwd, data, bin, home.as_deref())?;
        turn.cwd = scratch.path().to_owned();
        self.run_scoped(turn, controls, emit, Some(system)).await
    }
}

/// Run a local host inspector in a fresh private directory isolated from
/// the project, store, executable and both CLI homes. Never stores a login.
pub fn with_inspection_directory<T>(
    project: &Path,
    data: &Path,
    executable: &Path,
    inspect: impl FnOnce(&Path) -> T,
) -> Option<T> {
    let isolated = Scratch::peer(project, data, executable).ok()?;
    Some(inspect(isolated.path()))
}
