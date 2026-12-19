//! Owner-selected local Git project. Discovery never changes a branch, and
//! selecting an entry in a profile confers neither custody nor execution.
mod bases;
mod inventory;
mod ownership;
use super::*;
pub use inventory::Inventory;
#[cfg(target_os = "linux")]
pub use ownership::LocalWorktreeSelection;
pub use ownership::OwnershipReceipt;

#[derive(Serialize)]
pub struct LinkedCheckout {
    id: String,
    label: String,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LinkedOptions {
    worktrees: Vec<LinkedCheckout>,
    can_create_worktree: bool,
    created_worktree: Option<String>,
    #[serde(skip)]
    ownership_receipt: Option<OwnershipReceipt>,
}

struct Entry {
    path: PathBuf,
    head: String,
    branch: Option<String>,
}

fn entries(git: &Git<'_>) -> Result<Vec<Entry>> {
    let raw = git.lines(&["worktree", "list", "--porcelain", "-z"])?;
    let mut out = Vec::new();
    for record in raw.split("\0\0").filter(|r| !r.is_empty()) {
        let mut parts = record.split('\0');
        let path = PathBuf::from(
            parts
                .next()
                .and_then(|s| s.strip_prefix("worktree "))
                .ok_or(ReadError::Git)?,
        );
        let head = parts
            .next()
            .and_then(|s| s.strip_prefix("HEAD "))
            .filter(|h| oid(h) && h.bytes().any(|b| b != b'0'))
            .ok_or(ReadError::Git)?;
        let branch = match parts.next() {
            Some("detached") => None,
            Some(name) => Some(
                name.strip_prefix("branch refs/heads/")
                    .ok_or(ReadError::Git)?
                    .to_owned(),
            ),
            None => return Err(ReadError::Git),
        };
        // Do not offer locked, stale or otherwise unfamiliar registrations.
        if parts.any(|p| !p.is_empty()) || !path.is_absolute() || !path.is_dir() {
            continue;
        }
        let Ok(path) = canonical(&path) else { continue };
        if path == git.dir
            || path
                .join(".git")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file())
        {
            out.push(Entry {
                path,
                head: head.into(),
                branch,
            });
        }
    }
    Ok(out)
}

impl LinkedOptions {
    pub fn ownership_receipt(&self) -> Option<&OwnershipReceipt> {
        self.ownership_receipt.as_ref()
    }

    /// All three paths are canonical and come from the host, never a client.
    /// An explicit request ID maps to one new sibling under the already
    /// trusted private data parent, not inside either the database or source.
    pub fn inspect(
        executable: &Path,
        repository: &Path,
        data: &Path,
        create: Option<&str>,
    ) -> Result<Self> {
        Self::inspect_at(executable, repository, data, create, None)
    }

    /// A dedicated manager can pin the exact primary HEAD it displayed
    /// before confirmation. The older profile editor still uses live HEAD.
    pub fn inspect_at(
        executable: &Path,
        repository: &Path,
        data: &Path,
        create: Option<&str>,
        expected_base: Option<&str>,
    ) -> Result<Self> {
        Self::inspect_from(executable, repository, data, create, expected_base, None)
    }

    pub fn inspect_from(
        executable: &Path,
        repository: &Path,
        data: &Path,
        create: Option<&str>,
        expected_base: Option<&str>,
        expected_ref: Option<&str>,
    ) -> Result<Self> {
        if expected_ref.is_some() && (create.is_none() || expected_base.is_none()) {
            return Err(ReadError::Scope);
        }
        if canonical(executable)? != executable
            || canonical(repository)? != repository
            || canonical(data)? != data
            || executable.starts_with(repository)
            || !repository
                .join(".git")
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir())
        {
            return Err(ReadError::Scope);
        }
        let git = Git {
            executable,
            dir: repository,
            deadline: Instant::now() + Duration::from_secs(12),
        };
        // Independent local reads share one deadline. Don't cache discovery
        // across opens or grant creation based on a previous configuration.
        let (mut all, safe_config) = std::thread::scope(|scope| -> Result<_> {
            let config = scope.spawn(|| git.lines(&["config", "--list", "--name-only"]));
            let rows = entries(&git)?;
            let names = config.join().map_err(|_| ReadError::Git)??;
            let safe = !names
                .lines()
                .any(|k| k.to_ascii_lowercase().starts_with("filter."));
            Ok((rows, safe))
        })?;
        let primary = all
            .first()
            .filter(|t| t.path == repository)
            .ok_or(ReadError::Scope)?;
        if expected_base
            .is_some_and(|head| !oid(head) || (expected_ref.is_none() && head != primary.head))
        {
            return Err(ReadError::Changed);
        }
        let named_base = expected_ref
            .map(|id| bases::LocalBases::inspect(&git)?.selected(id))
            .transpose()?;
        let parent = data.parent().ok_or(ReadError::Scope)?;
        let project = repository.to_str().ok_or(ReadError::Scope)?;
        let mut created = None;
        let mut newly_created = false;
        if let Some(id) = create {
            if id.len() != 36
                || !id.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                })
            {
                return Err(ReadError::Scope);
            }
            let digest = sha256(format!("{project}\0{id}").as_bytes());
            let name = format!("dreaming-{}", &digest[7..31]);
            let target = parent.join(&name);
            let branch = format!("dreaming/profile-{}", &digest[7..23]);
            let base = if let Some(pick) = named_base {
                let expected = expected_base.ok_or(ReadError::Scope)?;
                pick.recheck(&git, expected)?;
                expected
            } else {
                &primary.head
            };
            if !all
                .iter()
                .any(|t| t.path == target && t.branch.as_ref() == Some(&branch))
            {
                // No force, reset, remote resolution, config-provided filter
                // command, inherited hook or caller-selected path/ref.
                if all.len() > 64
                    || !matches!(target.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                    || !safe_config
                {
                    return Err(ReadError::Scope);
                }
                git.run(
                    &[
                        "-c",
                        "submodule.recurse=false",
                        "-c",
                        "branch.autoSetupMerge=false",
                        "worktree",
                        "add",
                        "--quiet",
                        "--no-track",
                        "-b",
                        &branch,
                        &git_worktree_arg(&target)?,
                        base,
                    ],
                    METADATA,
                )?;
                newly_created = true;
                all = entries(&git)?;
            }
            if !all.iter().any(|t| {
                t.path == target
                    && t.branch.as_ref() == Some(&branch)
                    && expected_ref.is_none_or(|_| expected_base == Some(t.head.as_str()))
            }) {
                return Err(ReadError::Changed);
            }
            created = Some(target);
        }
        let mut options = Self {
            can_create_worktree: safe_config && all.len() <= 64,
            ..Self::default()
        };
        for row in all.into_iter().skip(1) {
            let path = row.path.to_str().ok_or(ReadError::Scope)?;
            let id = format!(
                "wt-{}",
                &sha256(format!("{project}\0{path}").as_bytes())[7..]
            );
            if created.as_ref() == Some(&row.path) {
                options.created_worktree = Some(id.clone());
                if newly_created {
                    options.ownership_receipt = row.branch.as_deref().and_then(|branch| {
                        OwnershipReceipt::capture(
                            repository,
                            &row.path,
                            id.clone(),
                            branch,
                            &row.head,
                        )
                        .ok()
                    });
                }
            }
            let label = row
                .branch
                .unwrap_or_else(|| format!("Detached {} · {}", &row.head[..8], &id[3..9]));
            options.worktrees.push(LinkedCheckout { id, label });
        }
        Ok(options)
    }
}
