//! Read-only Git status through a disposable, app-configured Git directory.
//! Reading the source configuration to check support is not a security fence:
//! another process may change it immediately. Git's status commands never
//! load that configuration or the linked checkout's administrative directory.
use super::*;

pub(super) enum Inspection {
    Clean,
    Dirty,
    Ignored,
}

pub(super) enum StatusFailure {
    Configuration,
    Unknown,
}
use StatusFailure::*;

type StatusResult<T> = std::result::Result<T, StatusFailure>;

fn absent(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn file(path: &Path, limit: usize) -> StatusResult<Vec<u8>> {
    let expected = identity(path, false).map_err(|_| Unknown)?;
    bounded_metadata(path, limit, &expected).map_err(|_| Unknown)
}

fn policy(records: &[u8]) -> StatusResult<String> {
    let mut config = String::from("[core]\n bare = false\n");
    for raw in rows(records).map_err(|_| Configuration)? {
        let text = std::str::from_utf8(raw).map_err(|_| Configuration)?;
        let (key, value) = text.split_once('\n').unwrap_or((text, "true"));
        let key = key.to_ascii_lowercase();
        if key.starts_with("include")
            || key.starts_with("filter.")
            || key.starts_with("extensions.")
            || key.starts_with("submodule.")
            || key.starts_with("diff.")
            || key.starts_with("merge.")
            || key == "core.bare" && value != "false"
            || key == "core.repositoryformatversion" && value != "0"
        {
            return Err(Configuration);
        }
        match key.as_str() {
            "core.autocrlf" | "core.filemode" | "core.ignorecase" | "core.symlinks" => {
                if !matches!(value, "true" | "false")
                    && !(key == "core.autocrlf" && value == "input")
                {
                    return Err(Configuration);
                }
                config.push_str(&format!(" {} = {value}\n", &key[5..]));
            }
            "core.bare" | "core.repositoryformatversion" | "core.logallrefupdates" => {}
            _ if key.starts_with("core.") => return Err(Configuration),
            _ => {}
        }
    }
    Ok(config)
}

fn reject_layout(repo: &Path, admin: &Path) -> StatusResult<()> {
    for path in [
        repo.join("config.worktree"),
        admin.join("config.worktree"),
        repo.join("info/attributes"),
        repo.join("info/sparse-checkout"),
        admin.join("info/sparse-checkout"),
    ] {
        if !absent(&path) {
            return Err(Configuration);
        }
    }
    for path in [
        repo.join("objects/info/alternates"),
        repo.join("objects/info/http-alternates"),
        repo.join("shallow"),
        admin.join("index.lock"),
    ] {
        if !absent(&path) {
            return Err(Unknown);
        }
    }
    if canonical(&repo.join("objects")).map_err(|_| Unknown)? != repo.join("objects")
        || canonical(&repo.join("objects/info")).map_err(|_| Unknown)? != repo.join("objects/info")
    {
        return Err(Unknown);
    }
    Ok(())
}

fn exclude(repo: &Path, admin: &Path) -> StatusResult<Option<Vec<u8>>> {
    if !absent(&admin.join("info/exclude")) {
        return Err(Configuration);
    }
    let path = repo.join("info/exclude");
    if absent(&path) {
        Ok(None)
    } else {
        file(&path, METADATA).map(Some)
    }
}

fn rows(bytes: &[u8]) -> StatusResult<impl Iterator<Item = &[u8]>> {
    if !bytes.is_empty()
        && (!bytes.ends_with(&[0])
            || bytes.starts_with(&[0])
            || bytes.windows(2).any(|x| x == [0, 0]))
    {
        return Err(Unknown);
    }
    Ok(bytes.split(|&b| b == 0).take_while(|r| !r.is_empty()))
}

pub(super) fn inspect(
    git: &Git<'_>,
    checkout: &Path,
    admin: &Path,
    head: &str,
) -> StatusResult<Inspection> {
    if head.len() != 40 || !oid(head) {
        return Err(Configuration);
    }
    let repo = git.dir.join(".git");
    reject_layout(&repo, admin)?;
    let original_config = repo.join("config");
    let original_index = admin.join("index");
    let config_before = file(&original_config, METADATA)?;
    let index = file(&original_index, MAX_PATCH)?;
    let ignores = exclude(&repo, admin)?;

    let temp = tempfile::Builder::new()
        .prefix("dreaming-readback-")
        .tempdir()
        .map_err(|_| Unknown)?;
    let scratch = canonical(temp.path()).map_err(|_| Unknown)?;
    for dir in ["refs", "objects", "info"] {
        fs::create_dir(scratch.join(dir)).map_err(|_| Unknown)?;
    }
    fs::write(scratch.join("HEAD"), format!("{head}\n")).map_err(|_| Unknown)?;
    fs::write(scratch.join("index"), &index).map_err(|_| Unknown)?;
    if let Some(ignore) = &ignores {
        fs::write(scratch.join("info/exclude"), ignore).map_err(|_| Unknown)?;
    }
    let reader = Git {
        dir: &scratch,
        ..*git
    };
    let objects = repo.join("objects");
    // Parse the exact bounded capture with includes disabled. Never give Git
    // the source path nor put captured settings in its authoritative config.
    let config_input = scratch.join("config.input");
    fs::write(&config_input, &config_before).map_err(|_| Unknown)?;
    let bindings = Some((checkout, objects.as_path()));
    let path = git_worktree_arg(&config_input).map_err(|_| Unknown)?;
    let records = reader
        .run_guarded(
            &["config", "--no-includes", "--file", &path, "--list", "-z"],
            METADATA,
            bindings,
        )
        .map_err(|_| Configuration)?;
    fs::write(scratch.join("config"), policy(&records)?).map_err(|_| Unknown)?;

    let checked_index = reader
        .run_guarded(&["ls-files", "-v", "--stage", "-z"], MAX_PATCH, bindings)
        .map_err(|_| Unknown)?;
    if rows(&checked_index)?.any(|r| {
        // Unknown index flags, submodules, sparse entries and unmerged
        // indexes are never eligible to produce a clean observation.
        !r.starts_with(b"H 100") && !r.starts_with(b"H 120000 ")
            || r.splitn(2, |c| *c == b'\t')
                .next()
                .is_none_or(|meta| !meta.ends_with(b" 0"))
    }) {
        return Err(Unknown);
    }

    let result = reader
        .run_guarded(
            &[
                "-c",
                "core.splitIndex=false",
                "-c",
                "core.preloadIndex=false",
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
                "--ignored=matching",
                "--ignore-submodules=all",
                "-z",
            ],
            METADATA,
            bindings,
        )
        .map_err(|_| Unknown)?;
    // Source config and index are read back for freshness, not to make the
    // protection above safe. A concurrent edit still cannot become config.
    reject_layout(&repo, admin)?;
    if file(&original_config, METADATA)? != config_before {
        return Err(Configuration);
    }
    if file(&original_index, MAX_PATCH)? != index || exclude(&repo, admin)? != ignores {
        return Err(Unknown);
    }

    let entries = rows(&result)?;
    if result.is_empty() {
        Ok(Inspection::Clean)
    } else if entries.into_iter().all(|r| r.starts_with(b"!! ")) {
        Ok(Inspection::Ignored)
    } else {
        Ok(Inspection::Dirty)
    }
}
