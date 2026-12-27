//! Durable evidence of a first-party checkout creation. This module can
//! inspect registrations and Git state only. No receipt authorizes removal.
use super::*;
use serde::Deserialize;

#[cfg(target_os = "linux")]
mod selection;
#[cfg(target_os = "linux")]
pub use selection::LocalWorktreeSelection;
mod status;
mod verified;
use status::{Inspection, StatusFailure};
use verified::{bounded_metadata, identity};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnershipReceipt {
    schema_version: u8,
    pub(crate) id: String,
    creation_branch: String,
    creation_commit: String,
    identity: String,
}

impl OwnershipReceipt {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn capture(
        project: &Path,
        checkout: &Path,
        id: String,
        branch: &str,
        commit: &str,
    ) -> Result<Self> {
        let (_, identity) = registration(project, checkout)?;
        Ok(Self {
            schema_version: 1,
            id,
            creation_branch: branch.into(),
            creation_commit: commit.into(),
            identity,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CleanupState {
    Primary,
    Missing,
    Locked,
    Unverified,
    ChangedIdentity,
    MetadataUnsupported,
    NotReviewed,
    Active,
    ProfileReference,
    RefChanged,
    GitBusy,
    StatusUnknown,
    ConfigUnsupported,
    Dirty,
    IgnoredOrDirty,
    NotIncluded,
    ReadOnlyCandidate,
}

fn small_pointer(path: &Path, expected: &verified::Identity) -> Result<String> {
    let bytes = bounded_metadata(path, 4096, expected)?;
    let buffer = std::str::from_utf8(&bytes).map_err(|_| ReadError::Scope)?;
    let buffer = buffer.trim_end_matches(['\r', '\n']);
    if buffer.is_empty() || buffer.contains(['\r', '\n', '\0']) {
        return Err(ReadError::Scope);
    }
    Ok(buffer.into())
}

fn registration(project: &Path, checkout: &Path) -> Result<(PathBuf, String)> {
    let (admin, digest, _) = registration_with_admin_identity(project, checkout)?;
    Ok((admin, digest))
}

fn registration_with_admin_identity(
    project: &Path,
    checkout: &Path,
) -> Result<(PathBuf, String, verified::Identity)> {
    if project == checkout || !project.is_absolute() || !checkout.is_absolute() {
        return Err(ReadError::Scope);
    }
    let repo = project.join(".git");
    let repository_identity = identity(project, true)?;
    let repo_identity = identity(&repo, true)?;
    let checkout_identity = identity(checkout, true)?;
    let control = checkout.join(".git");
    let control_identity = identity(&control, false)?;
    let pointer = small_pointer(&control, &control_identity)?;
    let raw_admin = checkout.join(pointer.strip_prefix("gitdir: ").ok_or(ReadError::Scope)?);
    let admin = canonical(&raw_admin)?;
    let store = repo.join("worktrees");
    let store_identity = identity(&store, true)?;
    if admin.parent() != Some(&store) || raw_admin.symlink_metadata().map_or(true, |m| !m.is_dir())
    {
        return Err(ReadError::Scope);
    }
    let admin_identity = identity(&admin, true)?;
    let backlink = admin.join("gitdir");
    let backlink_identity = identity(&backlink, false)?;
    if canonical(&admin.join(small_pointer(&backlink, &backlink_identity)?))? != control {
        return Err(ReadError::Scope);
    }
    let common = admin.join("commondir");
    let common_identity = identity(&common, false)?;
    if canonical(&admin.join(small_pointer(&common, &common_identity)?))? != repo {
        return Err(ReadError::Scope);
    }
    // Keep only a digest in the database. No external path or native file ID
    // is serialized to the UI or needs to be stored as clear text.
    let bytes = serde_json::to_vec(&(
        "linked-checkout-ownership:v1",
        project,
        checkout,
        &admin,
        repository_identity,
        repo_identity,
        checkout_identity,
        control_identity,
        store_identity,
        &admin_identity,
        backlink_identity,
        common_identity,
    ))
    .map_err(|_| ReadError::Unsupported)?;
    Ok((admin, sha256(&bytes), admin_identity))
}

fn custody_admin_handle(admin: &Path) -> Result<fs::File> {
    #[cfg(target_os = "linux")]
    {
        verified::directory_handle(admin)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = admin;
        Err(ReadError::Unsupported)
    }
}

// Preview is advisory: a missing slot is only a negative observation, not
// evidence that a lease was released. Require the same captured registration
// identity for the held directory and the current pathname before each probe.
fn custody_marker_not_observed(
    admin: &Path,
    directory: &fs::File,
    expected: &verified::Identity,
) -> bool {
    #[cfg(target_os = "linux")]
    {
        if !verified::directory_matches(directory, expected)
            || !identity(admin, true).is_ok_and(|actual| actual == *expected)
        {
            return false;
        }
        matches!(
            rustix::fs::statat(
                directory,
                crate::checkout::custody::SLOT,
                rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
            ),
            Err(rustix::io::Errno::NOENT)
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (admin, directory, expected);
        false
    }
}

pub(super) struct Assessment<'a> {
    pub project: &'a Path,
    pub checkout: &'a Path,
    pub branch: Option<&'a str>,
    pub head: Option<&'a str>,
    pub base: Option<&'a str>,
    pub id: &'a str,
    pub missing: bool,
    pub locked: bool,
}

impl Assessment<'_> {
    pub(super) fn run(
        &self,
        receipt: Option<&OwnershipReceipt>,
        git: Option<&Git<'_>>,
        active: bool,
        profile_reference: bool,
    ) -> (bool, CleanupState) {
        use CleanupState::*;
        if !verified::SUPPORTED {
            return (false, self.unavailable().unwrap_or(MetadataUnsupported));
        }
        let Some(receipt) = receipt.filter(|r| r.schema_version == 1 && r.id == self.id) else {
            return (false, self.unavailable().unwrap_or(Unverified));
        };
        let Ok((admin, digest, admin_identity)) =
            registration_with_admin_identity(self.project, self.checkout)
        else {
            return (false, self.unavailable().unwrap_or(ChangedIdentity));
        };
        if digest != receipt.identity {
            return (false, self.unavailable().unwrap_or(ChangedIdentity));
        }
        if let Some(state) = self.unavailable() {
            return (true, state);
        }
        let Some(git) = git else {
            return (true, NotReviewed);
        };
        if active {
            return (true, Active);
        }
        if profile_reference {
            return (true, ProfileReference);
        }
        let (Some(head), Some(base)) = (self.head.filter(|h| oid(h)), self.base.filter(|h| oid(h)))
        else {
            return (true, RefChanged);
        };
        if !oid(&receipt.creation_commit)
            || self.branch != Some(&receipt.creation_branch)
            || !receipt
                .creation_branch
                .strip_prefix("dreaming/profile-")
                .is_some_and(|suffix| suffix.len() == 16 && hex(suffix))
        {
            return (true, RefChanged);
        }
        for path in [
            self.project.join(".git/packed-refs.lock"),
            self.project
                .join(format!(".git/refs/heads/{}.lock", receipt.creation_branch)),
        ] {
            match path.symlink_metadata() {
                Ok(_) => return (true, GitBusy),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return (true, StatusUnknown),
            }
        }
        for name in [
            "index.lock",
            "HEAD.lock",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_LOG",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
        ] {
            match admin.join(name).symlink_metadata() {
                Ok(_) => return (true, GitBusy),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return (true, StatusUnknown),
            }
        }

        // Keep one verified, nofollow directory handle across both checks.
        let Ok(admin_directory) = custody_admin_handle(&admin) else {
            return (true, StatusUnknown);
        };
        if !custody_marker_not_observed(&admin, &admin_directory, &admin_identity) {
            return (true, StatusUnknown);
        }
        let checkout = Git {
            dir: self.checkout,
            ..*git
        };
        match status::inspect(git, self.checkout, &admin, head) {
            Ok(Inspection::Clean) => {}
            Ok(Inspection::Dirty) => return (true, Dirty),
            Ok(Inspection::Ignored) => return (true, IgnoredOrDirty),
            Err(StatusFailure::Configuration) => return (true, ConfigUnsupported),
            Err(StatusFailure::Unknown) => return (true, StatusUnknown),
        }
        // Require the linked tip to be an ancestor of the current local
        // primary, not merely a branch-name match or a successful status.
        if head != base
            && !git
                .lines(&["merge-base", "--all", head, base])
                .is_ok_and(|merge_bases| merge_bases.lines().any(|line| line == head))
        {
            return (true, NotIncluded);
        }
        // Observations are advisory. Still no authorization or delete route.
        if !registration_with_admin_identity(self.project, self.checkout).is_ok_and(
            |(current_admin, id, current_identity)| {
                current_admin == admin && id == digest && current_identity == admin_identity
            },
        ) {
            return (false, ChangedIdentity);
        }
        if !checkout
            .lines(&["rev-parse", "--verify", "HEAD"])
            .is_ok_and(|value| value.trim() == head)
            || !git
                .lines(&["rev-parse", "--verify", "HEAD"])
                .is_ok_and(|value| value.trim() == base)
            || !checkout
                .lines(&["symbolic-ref", "--quiet", "HEAD"])
                .is_ok_and(|value| {
                    value.trim().strip_prefix("refs/heads/") == Some(&receipt.creation_branch)
                })
        {
            return (true, RefChanged);
        }
        // Recheck just before publishing the advisory result. This is not
        // a reservation and does not exclude future lease acquisition.
        if !custody_marker_not_observed(&admin, &admin_directory, &admin_identity) {
            return (true, StatusUnknown);
        }
        (true, ReadOnlyCandidate)
    }

    fn unavailable(&self) -> Option<CleanupState> {
        if self.missing {
            Some(CleanupState::Missing)
        } else if self.locked {
            Some(CleanupState::Locked)
        } else {
            None
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn custody_marker_probe_only_accepts_definite_absence() {
        let fixture = tempfile::tempdir().unwrap();
        let root = canonical(fixture.path()).unwrap();
        let admin = root.join("admin");
        fs::create_dir(&admin).unwrap();
        let marker = admin.join(crate::checkout::custody::SLOT);
        let captured = identity(&admin, true).expect("qualified Linux fixture identity");
        let held = custody_admin_handle(&admin).unwrap();
        let probe = || custody_marker_not_observed(&admin, &held, &captured);
        assert!(probe());

        // A late marker is seen using the original held administrator
        // descriptor. Fixture setup only: never read the marker's contents.
        fs::write(&marker, b"opaque synthetic marker").unwrap();
        assert!(!probe());
        assert!(marker.is_file());
        fs::remove_file(&marker).unwrap();
        symlink(root.join("missing-target"), &marker).unwrap();
        assert!(!probe());
        assert!(fs::symlink_metadata(&marker).unwrap().file_type().is_symlink());
        fs::remove_file(&marker).unwrap();
        fs::create_dir(&marker).unwrap();
        assert!(!probe());
        fs::remove_dir(&marker).unwrap();

        let alias = root.join("admin-alias");
        symlink(&admin, &alias).unwrap();
        assert!(!custody_marker_not_observed(&alias, &held, &captured));
        assert!(!custody_marker_not_observed(&root.join("missing-admin"), &held, &captured));
        assert!(probe());

        // Same-name replacement while the original fd remains open: even
        // with no marker in either directory, neither the stale fd nor a
        // newly opened replacement fd can witness the captured registration.
        fs::rename(&admin, root.join("retired-admin")).unwrap();
        fs::create_dir(&admin).unwrap();
        assert!(!probe());
        let replacement = custody_admin_handle(&admin).unwrap();
        assert!(!custody_marker_not_observed(&admin, &replacement, &captured));
    }

    #[test]
    fn cleanup_preview_never_treats_a_custody_marker_as_released() {
        use crate::checkout::{Custody, Registration};
        use std::os::unix::fs::MetadataExt;
        let fixture = tempfile::tempdir().unwrap();
        let root = canonical(fixture.path()).unwrap();
        let project = root.join("project");
        let leased = root.join("leased");
        let peer = root.join("peer");
        let leased_branch = "dreaming/profile-1111111111111111";
        let peer_branch = "dreaming/profile-2222222222222222";
        let exe = canonical(Path::new("/usr/bin/git")).unwrap();
        fs::create_dir(&project).unwrap();
        let run = |args: &[&str]| {
            Git {
                executable: &exe,
                dir: &project,
                deadline: Instant::now() + Duration::from_secs(30),
            }
            .lines(args)
            .unwrap()
        };
        run(&["init", "--template=", "-q", "-b", "main"]);
        fs::write(project.join("file.txt"), b"ordinary fixture\n").unwrap();
        run(&["add", "--", "file.txt"]);
        run(&[
            "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "-c", "commit.gpgsign=false", "commit", "-qm", "fixture",
        ]);
        let head = run(&["rev-parse", "--verify", "HEAD"]).trim().to_owned();
        for (path, branch) in [(&leased, leased_branch), (&peer, peer_branch)] {
            run(&[
                "worktree", "add", "--quiet", "--no-track", "-b", branch,
                &git_worktree_arg(path).unwrap(), &head,
            ]);
        }
        let id = |path: &Path| {
            format!(
                "wt-{}",
                &sha256(
                    format!("{}\0{}", project.to_str().unwrap(), path.to_str().unwrap()).as_bytes()
                )[7..]
            )
        };
        let leased_id = id(&leased);
        let peer_id = id(&peer);
        let receipts: BTreeMap<_, _> = [
            (&leased, leased_branch, &leased_id),
            (&peer, peer_branch, &peer_id),
        ]
        .into_iter()
        .map(|(path, branch, id)| {
            (
                id.to_owned(),
                OwnershipReceipt::capture(&project, path, id.to_owned(), branch, &head)
                    .expect("qualified Linux fixture with stable filesystem identities"),
            )
        })
        .collect();

        let inspect = |preview| {
            let mut inventory = Inventory::inspect(&exe, &project).unwrap();
            inventory.review(&exe, &project, &receipts, preview, false, &Default::default());
            serde_json::to_value(inventory).unwrap()
        };
        let assert_states = |data: serde_json::Value, leased_state: &str, peer_state: &str| {
            let linked = data["linked"].as_array().unwrap();
            assert_eq!(linked.len(), 2);
            for (id, state) in [(&leased_id, leased_state), (&peer_id, peer_state)] {
                let row = linked.iter().find(|r| r["id"] == id.as_str()).unwrap();
                assert_eq!(row["verifiedCreation"], true);
                assert_eq!(row["cleanupState"], state);
            }
        };
        let no_preview = inspect(false);
        assert_states(no_preview.clone(), "not_reviewed", "not_reviewed");
        assert_states(inspect(true), "read_only_candidate", "read_only_candidate");

        let (leased_admin, _) = registration(&project, &leased).unwrap();
        let (peer_admin, _) = registration(&project, &peer).unwrap();
        let snapshot = || {
            let files = [
                project.join(".git/HEAD"), project.join(".git/index"),
                project.join(".git/config"), project.join(".git/refs/heads/main"),
                project.join(format!(".git/refs/heads/{leased_branch}")),
                project.join(format!(".git/refs/heads/{peer_branch}")),
                leased_admin.join("HEAD"), leased_admin.join("index"),
                leased_admin.join("commondir"), leased_admin.join("gitdir"),
                peer_admin.join("HEAD"), peer_admin.join("index"),
                peer_admin.join("commondir"), peer_admin.join("gitdir"),
                project.join("file.txt"), leased.join("file.txt"), peer.join("file.txt"),
                leased.join(".git"), peer.join(".git"),
            ].map(|path| fs::read(path).unwrap());
            (
                files,
                run(&["show-ref"]),
                run(&["worktree", "list", "--porcelain", "-z"]),
                serde_json::to_value(&receipts).unwrap(),
            )
        };
        let before = snapshot();
        let marker = leased_admin.join(crate::checkout::custody::SLOT);
        let marker_stamp = || {
            let m = fs::symlink_metadata(&marker).unwrap();
            (m.dev(), m.ino(), m.mode(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec())
        };
        let make_lease = |lease: &str, generation| Registration {
            owner: "fixture-owner".into(),
            project_id: "fixture-project".into(),
            task: "fixture-task".into(),
            generation,
            worktree_id: leased_id.clone(),
            lease_id: lease.into(),
            expires: Instant::now() + Duration::from_secs(120),
            executable: exe.clone(),
            repository: project.clone(),
            worktree: leased.clone(),
            branch: Some(leased_branch.into()),
            head: head.clone(),
        };
        let check_marker = || {
            let marker_before = marker_stamp();
            assert_states(inspect(true), "status_unknown", "read_only_candidate");
            assert_eq!(inspect(false), no_preview);
            assert_eq!(marker_stamp(), marker_before);
            assert_eq!(snapshot(), before);
        };

        let mut held = Custody::acquire(make_lease("lease-1", 1)).unwrap();
        assert!(held.live("fixture-owner", "fixture-project", "fixture-task", 1));
        check_marker();
        assert!(held.live("fixture-owner", "fixture-project", "fixture-task", 1));

        // The existing explicit release still leaves its durable marker. It
        // is not a clean-advisory candidate merely because the lock is free.
        held.release("fixture-owner", "fixture-project", "fixture-task", 1).unwrap();
        check_marker();

        // A dropped active lease leaves uncertainty; preview must not try to
        // acquire or reconcile it. This is fixture setup via existing APIs.
        let abandoned = Custody::acquire(make_lease("lease-2", 2)).unwrap();
        drop(abandoned);
        check_marker();
    }

    #[test]
    fn file_identity_distinguishes_replacement_and_refuses_links() {
        let path = std::env::temp_dir().join(format!(
            "dreaming-identity-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        struct OwnFixture(PathBuf);
        impl Drop for OwnFixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let tmp = OwnFixture(canonical(&path).unwrap());
        let link_target = tmp.0.join("where");
        let link = tmp.0.join("pointer");
        fs::create_dir(&link_target).unwrap();
        symlink(&link_target, &link).unwrap();
        assert!(matches!(identity(&link, true), Err(ReadError::Scope)));

        let file = tmp.0.join("metadata");
        fs::write(&file, "original disposable file").unwrap();
        let Ok(prior) = identity(&file, false) else {
            // Unix filesystems without stable creation times are not eligible.
            assert!(matches!(
                identity(&file, false),
                Err(ReadError::Unsupported)
            ));
            return;
        };
        fs::rename(&file, tmp.0.join("kept-original")).unwrap();
        fs::write(&file, "ordinary new disposable file").unwrap();
        let fresh = identity(&file, false).unwrap();
        assert_ne!(
            serde_json::to_value(prior).unwrap(),
            serde_json::to_value(fresh).unwrap()
        );
    }
}
