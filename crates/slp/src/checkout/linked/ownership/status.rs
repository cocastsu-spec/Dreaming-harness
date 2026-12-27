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

// --ignore-submodules=all can hide a gitlink deleted from the index.
// A clean preview therefore requires supported entries in the pinned HEAD,
// not merely a supported index. Parse metadata only; never open these paths.
fn supported_head_tree(bytes: &[u8]) -> StatusResult<()> {
    let mut previous: Option<&[u8]> = None;
    for row in rows(bytes)? {
        let mut parts = row.splitn(2, |&b| b == b'\t');
        let mut fields = parts.next().ok_or(Unknown)?.split(|&b| b == b' ');
        let path = parts.next().filter(|p| !p.is_empty()).ok_or(Unknown)?;
        // Check only the raw flattened relative-path framing. Names remain
        // opaque bytes, including non-UTF8 and embedded tabs/newlines.
        if path.split(|&b| b == b'/').any(|part| {
            part.is_empty() || matches!(part, b"." | b"..")
        }) || previous.is_some_and(|p| p >= path) {
            return Err(Unknown);
        }
        previous = Some(path);
        let mode = fields.next().ok_or(Unknown)?;
        let kind = fields.next().ok_or(Unknown)?;
        if !matches!(mode, b"100644" | b"100755" | b"120000") || kind != b"blob" {
            return Err(Unknown);
        }
        let object = fields.next().ok_or(Unknown)?;
        if object.len() != 40
            || !object.iter().all(|&b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || object.iter().all(|&b| b == b'0')
            || fields.next().is_some()
        {
            return Err(Unknown);
        }
    }
    Ok(())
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

    // Inspect the same scratch HEAD and isolated object binding used for
    // status. A gitlink anywhere in its recursive metadata is unsupported.
    supported_head_tree(
        &reader
            .run_guarded(
                &["ls-tree", "-r", "-z", "--full-tree", "HEAD"],
                MAX_PATCH,
                bindings,
            )
            .map_err(|_| Unknown)?,
    )?;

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

#[cfg(test)]
mod tests {
    use super::*;

    fn tree_row(mode: &str, kind: &str, object: &str, path: &[u8]) -> Vec<u8> {
        let mut bytes = format!("{mode} {kind} {object}\t").into_bytes();
        bytes.extend_from_slice(path);
        bytes.push(0);
        bytes
    }

    #[test]
    fn pinned_head_tree_accepts_only_complete_supported_blob_metadata() {
        let oid = "a".repeat(40);
        assert!(supported_head_tree(b"").is_ok());
        let mut clean = tree_row("100644", "blob", &oid, b"a");
        clean.extend(tree_row("100755", "blob", &oid, b"dir/nested"));
        // Raw names can contain tabs, line breaks and non-UTF8. Only the
        // first TAB is a delimiter; no path is decoded or followed.
        clean.extend(tree_row("120000", "blob", &oid, b"odd\tname\n\xff"));
        assert!(supported_head_tree(&clean).is_ok());

        let uppercase = "A".repeat(40);
        let zero = "0".repeat(40);
        let long = "a".repeat(64);
        for malformed in [
            b"bad\0".to_vec(),
            tree_row("100644", "blob", &oid, b""),
            tree_row("100640", "blob", &oid, b"z"),
            tree_row("100644", "tree", &oid, b"z"),
            tree_row("040000", "tree", &oid, b"z"),
            tree_row("160000", "commit", &oid, b"z/deep/nested-link"),
            tree_row("160000", "blob", &oid, b"z"),
            tree_row("100644", "blob", &uppercase, b"z"),
            tree_row("100644", "blob", &zero, b"z"),
            tree_row("100644", "blob", &long, b"z"),
            tree_row("100644", "blob", "short", b"z"),
            format!("100644  blob {oid}\tz\0").into_bytes(),
            format!("100644 blob {oid} extra\tz\0").into_bytes(),
            format!("100644 blob {oid}\0").into_bytes(),
            tree_row("100644", "blob", &oid, b"a"), // duplicate/backwards
            tree_row("100644", "blob", &oid, b"b"), // backwards
        ] {
            let mut raw = clean.clone();
            raw.extend(malformed);
            assert!(matches!(supported_head_tree(&raw), Err(Unknown)));
        }
        // Independently validate a complete canonical blob header followed
        // by malformed flattened paths, without relying on ordering errors.
        for path in [
            b"/abs".as_slice(), b"a//b", b"a/../b", b"./a", b"a/.", b"a/", b".", b"..",
        ] {
            assert!(matches!(
                supported_head_tree(&tree_row("100644", "blob", &oid, path)),
                Err(Unknown)
            ));
        }
        let mut truncated = clean.clone();
        truncated.pop();
        assert!(matches!(supported_head_tree(&truncated), Err(Unknown)));
        let mut double_nul = clean;
        double_nul.push(0);
        assert!(matches!(supported_head_tree(&double_nul), Err(Unknown)));
        assert!(matches!(supported_head_tree(b"\0"), Err(Unknown)));
        assert!(matches!(
            supported_head_tree(&tree_row("160000", "commit", &oid, b"nested-link")),
            Err(Unknown)
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn staged_gitlink_deletion_cannot_disappear_into_a_clean_preview() {
        // Actual repository setup only in a disposable fixture. A synthetic
        // gitlink references a local commit; there is no submodule checkout,
        // .gitmodules, provider, remote or network.
        let fixture = tempfile::tempdir().unwrap();
        let root = canonical(fixture.path()).unwrap();
        let project = root.join("project");
        let linked = root.join("gitlink-head");
        let ordinary = root.join("ordinary-head");
        let exe = canonical(Path::new("/usr/bin/git")).unwrap();
        fs::create_dir(&project).unwrap();
        let run = |cwd: &Path, args: &[&str]| {
            Git {
                executable: &exe,
                dir: cwd,
                deadline: Instant::now() + Duration::from_secs(30),
            }
            .lines(args)
            .unwrap()
        };
        run(&project, &["init", "--template=", "-q", "-b", "main"]);
        fs::write(project.join("tracked.txt"), b"ordinary fixture\n").unwrap();
        run(&project, &["add", "--", "tracked.txt"]);
        let commit = |cwd: &Path| {
            run(cwd, &[
                "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                "-c", "commit.gpgsign=false", "commit", "-qm", "fixture",
            ])
        };
        commit(&project);
        let seed = run(&project, &["rev-parse", "--verify", "HEAD"]).trim().to_owned();
        run(&project, &[
            "update-index", "--add", "--cacheinfo", &format!("160000,{seed},nested-link"),
        ]);
        commit(&project);
        let with_gitlink = run(&project, &["rev-parse", "--verify", "HEAD"]).trim().to_owned();
        for (path, branch, head) in [
            (&linked, "gitlink-fixture", &with_gitlink),
            (&ordinary, "ordinary-fixture", &seed),
        ] {
            run(&project, &[
                "worktree", "add", "--quiet", "--no-track", "-b", branch,
                &git_worktree_arg(path).unwrap(), head,
            ]);
        }

        // Git may create an empty directory for the gitlink. Only remove
        // that empty fixture directory, then stage the deletion in its index.
        let link = linked.join("nested-link");
        if link.is_dir() {
            fs::remove_dir(&link).unwrap();
        }
        run(&linked, &["update-index", "--remove", "--", "nested-link"]);
        let index_rows = run(&linked, &["ls-files", "-v", "--stage", "-z"]);
        assert!(!index_rows.contains("nested-link"));
        assert_eq!(index_rows.split_terminator('\0').count(), 1);
        assert!(index_rows.starts_with("H 100644 "));
        let status = |path: &Path, ignore: &str| {
            run(path, &[
                "status", "--porcelain=v1", "--untracked-files=all", "--ignored=matching",
                ignore, "-z",
            ])
        };
        assert_eq!(status(&linked, "--ignore-submodules=all"), "");
        assert_eq!(status(&linked, "--ignore-submodules=none"), "D  nested-link\0");

        let admin = |path: &Path| {
            canonical(Path::new(
                run(path, &["rev-parse", "--absolute-git-dir"]).trim()
            )).unwrap()
        };
        let linked_admin = admin(&linked);
        let ordinary_admin = admin(&ordinary);
        let observe = |checkout: &Path, administrative: &Path, head: &str| {
            let git = Git {
                executable: &exe,
                dir: &project,
                deadline: Instant::now() + Duration::from_secs(30),
            };
            inspect(&git, checkout, administrative, head)
        };
        let snapshot = || {
            let files = [
                project.join(".git/HEAD"), project.join(".git/index"),
                project.join(".git/config"), project.join(".git/refs/heads/main"),
                project.join(".git/refs/heads/gitlink-fixture"),
                project.join(".git/refs/heads/ordinary-fixture"),
                linked_admin.join("HEAD"), linked_admin.join("index"),
                ordinary_admin.join("HEAD"), ordinary_admin.join("index"),
                linked.join(".git"), ordinary.join(".git"),
                project.join("tracked.txt"), linked.join("tracked.txt"),
            ].map(|path| fs::read(path).unwrap());
            (
                files,
                fs::read(ordinary.join("tracked.txt")).ok(),
                run(&project, &["show-ref"]),
                run(&project, &["worktree", "list", "--porcelain", "-z"]),
            )
        };

        let before = snapshot();
        assert!(matches!(observe(&linked, &linked_admin, &with_gitlink), Err(Unknown)));
        // The primary HEAD has a gitlink, but the other checkout's pinned
        // HEAD does not. Inspect its own HEAD, not the current primary.
        assert!(matches!(observe(&ordinary, &ordinary_admin, &seed), Ok(Inspection::Clean)));
        assert_eq!(snapshot(), before);
        assert!(!link.exists());

        // Ordinary staged deletions continue to be classified as dirty.
        fs::remove_file(ordinary.join("tracked.txt")).unwrap();
        run(&ordinary, &["add", "-u", "--", "tracked.txt"]);
        let before = snapshot();
        assert!(matches!(observe(&ordinary, &ordinary_admin, &seed), Ok(Inspection::Dirty)));
        assert_eq!(snapshot(), before);
    }
}
