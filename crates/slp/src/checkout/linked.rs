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

fn entries(git: &Git<'_>, list_only: bool) -> Result<(Vec<Entry>, bool, usize)> {
    let raw = git.lines(&["worktree", "list", "--porcelain", "-z"])?;
    parse_entries(&raw, git.dir, list_only)
}

fn parse_entries(raw: &str, repository: &Path, list_only: bool) -> Result<(Vec<Entry>, bool, usize)> {
    let mut out = Vec::new();
    let mut skipped_unborn = false;
    let mut registrations = 0;
    for record in raw.split("\0\0").filter(|r| !r.is_empty()) {
        // Capacity counts registrations, not just selectable profile rows.
        // Include the primary and rows excluded by any eligibility check.
        registrations += 1;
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
            .filter(|h| oid(h))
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
        if head.bytes().all(|b| b == b'0') {
            // Git lists an orphan worktree before its first commit. It is not
            // selectable, but must not hide its committed siblings. Keep the
            // complete, strict inventory requirement for every write.
            if list_only
                && !out.is_empty()
                && path.is_absolute()
                && path != repository
                && branch.as_deref().is_some_and(|name| !name.is_empty())
                // Git can retain an explicitly locked unborn registration.
                // Like the inventory parser, accept at most one lock field.
                && {
                    let mut attrs = parts.filter(|p| !p.is_empty());
                    match attrs.next() {
                        None => true,
                        Some(p) => {
                            (p == "locked" || p.starts_with("locked ")) && attrs.next().is_none()
                        }
                    }
                }
            {
                skipped_unborn = true;
                continue;
            }
            return Err(ReadError::Git);
        }
        // Do not offer locked, stale or otherwise unfamiliar registrations.
        if parts.any(|p| !p.is_empty()) || !path.is_absolute() || !path.is_dir() {
            continue;
        }
        let Ok(path) = canonical(&path) else { continue };
        if path == repository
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
    Ok((out, skipped_unborn, registrations))
}

fn has_creation_capacity(registrations: usize) -> bool {
    // Same limit as the manager: at most 63 linked registrations before a
    // new creation, plus the primary. Locked/stale rows still occupy slots.
    registrations <= 64
}

fn new_checkout_needed(
    all: &[Entry],
    registrations: usize,
    target: &Path,
    branch: &str,
) -> Result<bool> {
    // Preserve a retry of an already registered exact checkout, even when
    // the raw list is now at/over capacity. This is not selection by branch.
    if all
        .iter()
        .any(|t| t.path == target && t.branch.as_deref() == Some(branch))
    {
        return Ok(false);
    }
    if !has_creation_capacity(registrations) {
        return Err(ReadError::Scope);
    }
    Ok(true)
}

// Display only: ownership, exact retry and selection continue to use the
// accepted raw branch/path and opaque worktree ID, never this caption.
fn profile_label(branch: Option<&str>, head: &str, id: &str) -> String {
    match branch {
        Some(name) => {
            let label = inventory::display(name);
            if label.is_empty() {
                "Unnamed branch".into()
            } else {
                label
            }
        }
        None => format!("Detached {} · {}", &head[..8], &id[3..9]),
    }
}

fn distinguish_profile_labels(rows: &mut [LinkedCheckout]) -> Result<()> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut originals = BTreeMap::new();
    for row in rows.iter() {
        *originals.entry(row.label.clone()).or_insert(0usize) += 1;
    }
    // Preserve unique ordinary captions and reserve all original captions,
    // including real branch names which resemble a generated suffix.
    let mut reserved: BTreeSet<_> = originals.keys().cloned().collect();
    let bound = rows.len().saturating_mul(2).saturating_add(1);
    for row in rows {
        if originals.get(&row.label) == Some(&1) {
            continue;
        }
        // At most n originals and n-1 generated captions are reserved.
        // The distinct ordinal suffixes guarantee a free candidate within
        // this bound even when sanitization/truncation collapses names.
        let label = (1..=bound)
            .find_map(|ordinal| {
                let suffix = format!("·worktree-{ordinal}");
                let room = 256usize.saturating_sub(suffix.chars().count());
                let mut candidate: String = row.label.chars().take(room).collect();
                candidate.push_str(&suffix);
                reserved.insert(candidate.clone()).then_some(candidate)
            })
            .ok_or(ReadError::Limit)?;
        row.label = label;
    }
    Ok(())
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
        let (mut all, safe_to_create, mut registrations) = std::thread::scope(|scope| -> Result<_> {
            let config = scope.spawn(|| git.lines(&["config", "--list", "--name-only"]));
            let (rows, skipped_unborn, registrations) = entries(&git, create.is_none())?;
            let names = config.join().map_err(|_| ReadError::Git)??;
            let safe = !names
                .lines()
                .any(|k| k.to_ascii_lowercase().starts_with("filter."));
            Ok((rows, safe && !skipped_unborn, registrations))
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
            if new_checkout_needed(&all, registrations, &target, &branch)? {
                // No force, reset, remote resolution, config-provided filter
                // command, inherited hook or caller-selected path/ref.
                if !matches!(target.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                    || !safe_to_create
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
                let (rows, _, count) = entries(&git, false)?;
                all = rows;
                registrations = count;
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
            can_create_worktree: safe_to_create && has_creation_capacity(registrations),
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
            let label = profile_label(row.branch.as_deref(), &row.head, &id);
            options.worktrees.push(LinkedCheckout { id, label });
        }
        distinguish_profile_labels(&mut options.worktrees)?;
        Ok(options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &Path, head: &str, branch: &str, attrs: &[&str]) -> String {
        let mut row = format!("worktree {}\0HEAD {head}\0{branch}\0", path.display());
        for attr in attrs {
            row.push_str(attr);
            row.push('\0');
        }
        row.push('\0');
        row
    }

    #[test]
    fn profile_worktree_labels_are_bounded_distinct_and_keep_exact_choice_ids() {
        use std::collections::BTreeSet;
        let head = "a".repeat(40);
        let long = "界".repeat(256);
        let make = || {
            let specs = [
                (Some("team/topic"), "wt-aaaaaa01"),
                (Some("team/\u{202e}topic"), "wt-aaaaaa02"),
                (Some("team/topic·worktree-1"), "wt-bbbbbb01"),
                (Some("\u{2066}"), "wt-cccccc01"),
                (Some("\u{202e}"), "wt-cccccc02"),
                (Some("ordinary"), "wt-dddddd01"),
                (Some(long.as_str()), "wt-eeeeee01"),
                (Some(long.as_str()), "wt-eeeeee02"),
                (None, "wt-ffffff01"),
                (None, "wt-ffffff02"),
                (None, "wt-12345601"),
            ];
            LinkedOptions {
                worktrees: specs.into_iter().map(|(branch, id)| LinkedCheckout {
                    id: id.into(),
                    label: profile_label(branch, &head, id),
                }).collect(),
                can_create_worktree: true,
                created_worktree: Some("wt-aaaaaa02".into()),
                ownership_receipt: None,
            }
        };
        let mut a = make();
        let before = a.worktrees.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        let mut b = make();
        distinguish_profile_labels(&mut a.worktrees).unwrap();
        distinguish_profile_labels(&mut b.worktrees).unwrap();
        let labels = a.worktrees.iter().map(|row| row.label.as_str()).collect::<Vec<_>>();
        assert_eq!(labels.iter().copied().collect::<BTreeSet<_>>().len(), before.len());
        assert_eq!(labels[0], "team/topic·worktree-2");
        assert_eq!(labels[1], "team/topic·worktree-3");
        assert_eq!(labels[2], "team/topic·worktree-1");
        assert!(labels[3].starts_with("Unnamed branch·worktree-"));
        assert!(labels[4].starts_with("Unnamed branch·worktree-"));
        assert_eq!(labels[5], "ordinary");
        assert!(labels[6].ends_with("·worktree-1"));
        assert!(labels[7].ends_with("·worktree-2"));
        assert!(labels[8].starts_with("Detached aaaaaaaa · ffffff·worktree-"));
        assert!(labels[9].starts_with("Detached aaaaaaaa · ffffff·worktree-"));
        assert_eq!(labels[10], "Detached aaaaaaaa · 123456");
        assert!(labels.iter().all(|label| {
            !label.is_empty() && label.chars().count() <= 256
                && inventory::display(label) == *label
        }));
        assert!(a.worktrees.iter().map(|row| &row.id).eq(before.iter()));
        assert_eq!(a.created_worktree.as_deref(), Some("wt-aaaaaa02"));
        assert!(a.can_create_worktree);
        assert!(a.ownership_receipt.is_none());
        assert_eq!(serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
    }

    #[test]
    fn list_only_skips_locked_unborn_rows_without_hiding_committed_siblings() {
        let scratch = tempfile::tempdir().unwrap();
        let root = canonical(scratch.path()).unwrap();
        let primary = root.join("primary");
        let before = root.join("before");
        let after = root.join("after");
        let locked = root.join("locked");
        let orphan = root.join("orphan");
        for path in [&primary, &before, &after, &locked, &orphan] {
            fs::create_dir(path).unwrap();
            fs::write(path.join(".git"), b"synthetic registration").unwrap();
        }
        let snapshot = || {
            [&primary, &before, &after, &locked, &orphan]
                .map(|path| fs::read(path.join(".git")).unwrap())
        };
        let unchanged = snapshot();
        let head = "a".repeat(40);
        let zero = "0".repeat(40);
        let prefix = record(&primary, &head, "branch refs/heads/main", &[])
            + &record(&before, &head, "branch refs/heads/before", &[]);
        let suffix = record(&locked, &head, "branch refs/heads/locked", &["locked"])
            + &record(&after, &head, "branch refs/heads/after", &[]);
        let baseline = prefix.clone() + &suffix;
        let (expected, skipped, count) = parse_entries(&baseline, &primary, true).unwrap();
        assert!(!skipped);
        assert_eq!(count, 4);
        assert!(expected.iter().map(|row| &row.path).eq([&primary, &before, &after]));
        for attrs in [&[][..], &["locked"][..], &["locked offline checkout"][..]] {
            let raw = prefix.clone()
                + &record(&orphan, &zero, "branch refs/heads/future", attrs)
                + &suffix;
            let (rows, skipped, count) = parse_entries(&raw, &primary, true).unwrap();
            assert_eq!(count, 5);
            // inspect_from combines this flag with safe_config for can_create_worktree.
            assert!(skipped);
            assert_eq!(rows.len(), expected.len());
            assert!(rows.iter().zip(&expected).all(|(a, b)| {
                a.path == b.path && a.head == b.head && a.branch == b.branch
            }));
            // Exercise the writer's strict parser, not its create operation.
            assert_eq!(parse_entries(&raw, &primary, false).err(), Some(ReadError::Git));
            assert_eq!(snapshot(), unchanged);
        }
        let (strict, skipped, count) = parse_entries(&baseline, &primary, false).unwrap();
        assert!(!skipped);
        assert_eq!(count, 4);
        assert!(strict.iter().map(|row| &row.path).eq([&primary, &before, &after]));
        assert_eq!(snapshot(), unchanged);
    }

    #[test]
    fn raw_registration_cap_counts_ineligible_rows_and_preserves_exact_retry() {
        // Synthetic porcelain and plain fixture directories only. No Git
        // invocation or worktree creation/cleanup operation.
        let scratch = tempfile::tempdir().unwrap();
        let root = canonical(scratch.path()).unwrap();
        let primary = root.join("primary");
        let target = root.join("dreaming-fixture");
        let sibling = root.join("sibling");
        let orphan = root.join("unborn");
        let other = root.join("not-registered");
        for path in [&primary, &target, &sibling, &orphan] {
            fs::create_dir(path).unwrap();
            fs::write(path.join(".git"), b"synthetic registration").unwrap();
        }
        let head = "a".repeat(40);
        let branch = "dreaming/profile-fixture";
        let prefix = record(&primary, &head, "branch refs/heads/main", &[])
            + &record(&target, &head, &format!("branch refs/heads/{branch}"), &[]);
        let suffix = record(&sibling, &head, "branch refs/heads/sibling", &[]);
        let mut excluded = Vec::new();
        for n in 0..62 {
            let path = root.join(format!("ineligible-{n}"));
            let attrs: &[&str] = match n % 4 {
                0 | 3 => {
                    fs::create_dir(&path).unwrap();
                    fs::write(path.join(".git"), b"synthetic locked registration").unwrap();
                    if n % 4 == 0 { &["locked"] } else { &["locked fixture"] }
                }
                1 => &["prunable gitdir file points to non-existent location"],
                _ => &[], // missing, not marked prunable
            };
            excluded.push(record(&path, &head, "detached", attrs));
        }

        for total in [63, 64, 65] {
            let mut raw = prefix.clone();
            for row in &excluded[..total - 3] {
                raw.push_str(row);
            }
            raw.push_str(&suffix);
            for list_only in [true, false] {
                let (rows, skipped, registrations) = parse_entries(&raw, &primary, list_only).unwrap();
                assert_eq!(registrations, total);
                assert!(!skipped);
                assert!(rows.iter().map(|row| &row.path).eq([&primary, &target, &sibling]));
                assert_eq!(has_creation_capacity(registrations), total <= 64);
                // At cap or over cap, an exact existing path AND branch is
                // still a retry. A different branch/path requests a new slot.
                assert!(!new_checkout_needed(&rows, registrations, &target, branch).unwrap());
                for (path, name) in [(&target, "wrong-branch"), (&other, branch)] {
                    let decision = new_checkout_needed(&rows, registrations, path, name);
                    if total <= 64 {
                        assert!(decision.unwrap());
                    } else {
                        assert_eq!(decision.err(), Some(ReadError::Scope));
                    }
                }
            }
            let with_orphan = raw + &record(
                &orphan,
                &"0".repeat(40),
                "branch refs/heads/unborn",
                &["locked fixture"],
            );
            let (rows, skipped, registrations) =
                parse_entries(&with_orphan, &primary, true).unwrap();
            assert!(skipped);
            assert_eq!(registrations, total + 1);
            assert!(rows.iter().map(|row| &row.path).eq([&primary, &target, &sibling]));
            assert_eq!(parse_entries(&with_orphan, &primary, false).err(), Some(ReadError::Git));
        }
        assert_eq!(fs::read(target.join(".git")).unwrap(), b"synthetic registration");
        assert!(!other.exists());
    }

    #[test]
    fn malformed_or_unborn_primary_rows_remain_errors_in_list_only_mode() {
        let scratch = tempfile::tempdir().unwrap();
        let primary = canonical(scratch.path()).unwrap();
        let orphan = primary.join("orphan");
        let head = "a".repeat(40);
        let zero = "0".repeat(40);
        let seed = record(&primary, &head, "branch refs/heads/main", &[]);
        let branch = "branch refs/heads/future";
        let invalid = [
            record(&orphan, &zero, branch, &["unknown"]),
            record(&orphan, &zero, branch, &["lockedish"]),
            record(&orphan, &zero, branch, &["prunable"]),
            record(&orphan, &zero, branch, &["locked", "locked again"]),
            record(&orphan, &zero, branch, &["locked reason", "prunable no directory"]),
            record(&orphan, &zero, branch, &["prunable", "locked"]),
            record(&orphan, &zero, branch, &["locked", "unknown"]),
            record(Path::new("relative"), &zero, branch, &["locked"]),
            record(&primary, &zero, branch, &["locked"]),
            record(&orphan, &zero, "detached", &["locked"]),
            record(&orphan, &zero, "branch refs/heads/", &["locked"]),
            record(&orphan, &"0".repeat(39), branch, &["locked"]),
        ];
        for row in invalid {
            let raw = seed.clone() + &row;
            assert_eq!(parse_entries(&raw, &primary, true).err(), Some(ReadError::Git));
            assert_eq!(parse_entries(&raw, &primary, false).err(), Some(ReadError::Git));
        }
        // A first-row zero HEAD is still rejected even if otherwise well-formed.
        let raw = record(&primary, &zero, "branch refs/heads/main", &["locked"]) + &seed;
        assert_eq!(parse_entries(&raw, &primary, true).err(), Some(ReadError::Git));
        assert_eq!(parse_entries(&raw, &primary, false).err(), Some(ReadError::Git));
    }
}
