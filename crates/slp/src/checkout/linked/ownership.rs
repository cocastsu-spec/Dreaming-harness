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
        admin_identity,
        backlink_identity,
        common_identity,
    ))
    .map_err(|_| ReadError::Unsupported)?;
    Ok((admin, sha256(&bytes)))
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
        let Ok((admin, digest)) = registration(self.project, self.checkout) else {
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
        if !registration(self.project, self.checkout).is_ok_and(|(_, id)| id == digest) {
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
