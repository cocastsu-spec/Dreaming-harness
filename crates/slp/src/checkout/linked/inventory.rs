//! Read-only projection of Git's registered checkouts. Unlike profile options,
//! this report includes locked and stale rows, without exposing checkout paths.
use super::{
    ownership::{Assessment, CleanupState},
    *,
};

const MAX_ROWS: usize = 256;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    repository: String,
    can_create_worktree: bool,
    local_bases: bases::LocalBases,
    primary: InventoryRow,
    linked: Vec<InventoryRow>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InventoryRow {
    id: String,
    branch: Option<String>,
    head: Option<String>,
    locked: bool,
    prunable: bool,
    missing: bool,
    verified_creation: bool,
    cleanup_state: CleanupState,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    ref_name: Option<String>,
}

pub(super) fn display(text: &str) -> String {
    // Git allows Unicode in branch names. Strip spoofing controls, but keep
    // normal names (including accented and right-to-left text).
    text.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(256)
        .collect()
}

fn rows(raw: &str, repository: &Path) -> Result<Vec<InventoryRow>> {
    let project = repository.to_str().ok_or(ReadError::Scope)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut all = Vec::new();
    for record in raw.split("\0\0").filter(|r| !r.is_empty()) {
        if all.len() == MAX_ROWS {
            return Err(ReadError::Limit);
        }
        let mut parts = record.split('\0');
        let raw_path = parts
            .next()
            .and_then(|s| s.strip_prefix("worktree "))
            .ok_or(ReadError::Git)?;
        let path = Path::new(raw_path);
        if !path.is_absolute() {
            return Err(ReadError::Git);
        }
        let head = parts
            .next()
            .and_then(|s| s.strip_prefix("HEAD "))
            .filter(|h| oid(h))
            .ok_or(ReadError::Git)?;
        let ref_name = match parts.next() {
            Some("detached") => None,
            Some(name) => Some(
                name.strip_prefix("branch refs/heads/")
                    .filter(|b| !b.is_empty())
                    .ok_or(ReadError::Git)?
                    .to_owned(),
            ),
            None => return Err(ReadError::Git),
        };
        let mut locked = false;
        let mut prunable = false;
        for attribute in parts.filter(|s| !s.is_empty()) {
            if !locked && (attribute == "locked" || attribute.starts_with("locked ")) {
                locked = true;
            } else if !prunable && (attribute == "prunable" || attribute.starts_with("prunable ")) {
                prunable = true;
            } else {
                return Err(ReadError::Git);
            }
        }
        // Only the first registration may be the primary. Canonicalization
        // also handles Git for Windows's spelling of drive paths.
        let canonical = canonical(path).ok();
        if all.is_empty() != (canonical.as_deref() == Some(repository)) {
            return Err(ReadError::Scope);
        }
        let identity = canonical
            .as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or(raw_path);
        if !seen.insert(identity.to_owned()) {
            return Err(ReadError::Git);
        }
        let head = head.bytes().any(|b| b != b'0').then(|| head.into());
        all.push(InventoryRow {
            id: format!(
                "wt-{}",
                &sha256(format!("{project}\0{identity}").as_bytes())[7..]
            ),
            branch: ref_name.as_deref().map(display),
            head,
            locked,
            prunable,
            // Never walk the contents of a linked checkout for this list.
            missing: canonical.is_none() || !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()),
            verified_creation: false,
            cleanup_state: if all.is_empty() {
                CleanupState::Primary
            } else {
                CleanupState::Unverified
            },
            path: canonical.unwrap_or_else(|| path.to_owned()),
            ref_name,
        });
    }
    Ok(all)
}

/// Resolve only a caller-named, currently eligible row in the primary Git's
/// live inventory. Do not reconstruct a pathname from the opaque ID.
#[cfg(target_os = "linux")]
pub(super) fn live_directory(executable: &Path, repository: &Path, id: &str) -> Result<PathBuf> {
    if id.len() != 67
        || !id.strip_prefix("wt-").is_some_and(crate::hex)
        || canonical(executable)? != executable
        || canonical(repository)? != repository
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
        deadline: Instant::now() + Duration::from_secs(8),
    };
    let raw = git.lines(&["worktree", "list", "--porcelain", "-z"])?;
    let row = rows(&raw, repository)?
        .into_iter()
        .find(|row| row.id == id)
        .ok_or(ReadError::Changed)?;
    if row.locked || row.prunable || row.missing || row.head.is_none() {
        return Err(ReadError::Changed);
    }
    // Display may canonicalize Git's spelling. A physical selection must also
    // see the exact canonical pathname in the actual registration: do not
    // silently follow an alias through a symlinked ancestor.
    let exact = raw
        .split("\0\0")
        .filter_map(|r| r.split('\0').next())
        .filter_map(|first| first.strip_prefix("worktree "))
        .filter(|path| std::ffi::OsStr::new(path) == row.path.as_os_str())
        .count();
    if exact != 1 {
        return Err(ReadError::Scope);
    }
    Ok(row.path)
}

impl Inventory {
    pub fn linked_ids(&self) -> impl Iterator<Item = &str> {
        self.linked.iter().map(|r| r.id.as_str())
    }

    pub fn review(
        &mut self,
        executable: &Path,
        repository: &Path,
        receipts: &std::collections::BTreeMap<String, OwnershipReceipt>,
        preview: bool,
        active: bool,
        profile_claims: &std::collections::BTreeSet<String>,
    ) {
        let git = preview.then(|| Git {
            executable,
            dir: repository,
            deadline: Instant::now() + Duration::from_secs(8),
        });
        for r in &mut self.linked {
            let observation = Assessment {
                project: repository,
                checkout: &r.path,
                branch: r.ref_name.as_deref(),
                head: r.head.as_deref(),
                base: self.primary.head.as_deref(),
                id: &r.id,
                missing: r.missing || r.prunable,
                locked: r.locked,
            };
            (r.verified_creation, r.cleanup_state) = observation.run(
                receipts.get(&r.id),
                git.as_ref(),
                active,
                profile_claims.contains(&r.id),
            );
        }
    }

    pub fn fence_activity(&mut self) {
        for r in &mut self.linked {
            if matches!(r.cleanup_state, CleanupState::ReadOnlyCandidate) {
                r.cleanup_state = CleanupState::Active;
            }
        }
    }

    pub fn inspect(executable: &Path, repository: &Path) -> Result<Self> {
        if canonical(executable)? != executable
            || canonical(repository)? != repository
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
            deadline: Instant::now() + Duration::from_secs(8),
        };
        let (mut all, safe_config) = std::thread::scope(|scope| -> Result<_> {
            let config = scope.spawn(|| git.lines(&["config", "--list", "--name-only"]));
            let raw = git.lines(&["worktree", "list", "--porcelain", "-z"])?;
            let all = rows(&raw, repository)?;
            let names = config.join().map_err(|_| ReadError::Git)??;
            let safe = !names
                .lines()
                .any(|k| k.to_ascii_lowercase().starts_with("filter."));
            Ok((all, safe))
        })?;
        if all.is_empty() {
            return Err(ReadError::Git);
        }
        let linked = all.split_off(1);
        let primary = all.pop().ok_or(ReadError::Git)?;
        let can_create_worktree = safe_config
            && primary.head.is_some()
            && !primary.missing
            && !primary.locked
            && !primary.prunable
            && linked.len() < 64
            // The create preflight requires a commit for every registration.
            && linked.iter().all(|row| row.head.is_some());
        Ok(Self {
            repository: repository
                .file_name()
                .and_then(|x| x.to_str())
                .map_or_else(|| "Current project".into(), display),
            primary,
            linked,
            can_create_worktree,
            local_bases: if can_create_worktree {
                bases::LocalBases::inspect(&git).unwrap_or_default()
            } else {
                bases::LocalBases::default()
            },
        })
    }
}
