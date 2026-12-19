//! Process-local CWD binding for an explicit native checkout selector.
//! No shell, grant, checkout mutation, session, wire type, or path input from a client.
use super::*;
use std::os::{
    fd::{AsFd, BorrowedFd},
    unix::fs::MetadataExt,
};

/// Non-serializable selection of one registered checkout; not an execution grant.
/// The native owner holds the repository lease across selection/use. If a future
/// terminal host consumes this, it must check its separate *current* local-user
/// grant and use the checked descriptor as cwd, never re-open a pathname.
pub struct LocalWorktreeSelection {
    git: PathBuf,
    project: PathBuf,
    id: String,
    binding: String,
    directory: fs::File,
}

fn binding(project: &Path, path: &Path) -> Result<String> {
    if project != path {
        return registration(project, path).map(|(_, digest)| digest);
    }
    let encoded = serde_json::to_vec(&(
        "primary-checkout-selection:v1",
        project,
        identity(project, true)?,
        identity(&project.join(".git"), true)?,
    ))
    .map_err(|_| ReadError::Unsupported)?;
    Ok(sha256(&encoded))
}

fn same_directory(left: &fs::File, right: &fs::File) -> Result<bool> {
    let a = left.metadata().map_err(|_| ReadError::Scope)?;
    let b = right.metadata().map_err(|_| ReadError::Scope)?;
    Ok(a.is_dir() && b.is_dir() && a.dev() == b.dev() && a.ino() == b.ino())
}

impl LocalWorktreeSelection {
    /// Trusted native host supplies its executable and selected primary project;
    /// the only selector value from the owner is an opaque live inventory ID.
    pub fn capture(git: &Path, project: &Path, id: &str) -> Result<Self> {
        let path = super::super::inventory::live_directory(git, project, id)?;
        let directory = verified::directory_handle(&path)?;
        let selected = Self {
            git: git.into(),
            project: project.into(),
            id: id.into(),
            binding: binding(project, &path)?,
            directory,
        };
        selected.current_directory(git, project)?;
        Ok(selected)
    }

    /// Re-check registration, the current host project, and its physical binding.
    /// Borrowed descriptor pins the original directory even if renamed after the
    /// check. It does not assert a grant or continuously monitor Git or filesystem.
    pub fn current_directory(&self, git: &Path, project: &Path) -> Result<BorrowedFd<'_>> {
        if git != self.git || project != self.project {
            return Err(ReadError::Scope);
        }
        let path = super::super::inventory::live_directory(git, project, &self.id)?;
        if binding(project, &path)? != self.binding
            || !same_directory(&self.directory, &verified::directory_handle(&path)?)?
        {
            return Err(ReadError::Changed);
        }
        Ok(self.directory.as_fd())
    }
}
