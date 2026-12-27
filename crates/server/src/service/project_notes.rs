//! The existing service mutex serializes this owner-only notes scope with
//! all workspace commands and durable revisions. No route, history parse,
//! provider, permission, scheduler, workspace mutation or prompt injection.
use super::Service;
use crate::embedded::owner_rules::identity;
use dreaming_store::{project_notes::{Listing, MutationReceipt, Note, Stamp}, Error};
use same_file::Handle;
use std::path::Path;

/// Host-only, not serializable. The scope is separately checked on every
/// native operation; no caller path, physical identifier or owner is trusted.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    project_id: String,
    workspace_revision: u64,
    physical: String,
}

impl Scope {
    pub(crate) fn project_id(&self) -> &str { &self.project_id }
    pub(crate) fn revision(&self) -> u64 { self.workspace_revision }
}

impl Service {
    pub(crate) fn current_project_notes_scope(
        &self, pinned: &Handle, project_id: &str, revision: u64,
    ) -> Result<Scope, Error> {
        if self.id != project_id || self.store.project_notes_workspace_revision()? != revision {
            return Err(Error::Conflict);
        }
        let physical=identity(Path::new(&self.path),pinned).map_err(|_| Error::Conflict)?;
        Ok(Scope { project_id:self.id.clone(), workspace_revision:revision, physical })
    }

    pub(crate) fn list_project_notes(&self, scope: &Scope) -> Result<Listing, Error> {
        if self.id != scope.project_id { return Err(Error::Conflict); }
        self.store.project_notes_list(&scope.physical)
    }

    pub(crate) fn read_project_note(&self, scope: &Scope, stamp: &Stamp, id: &str) -> Result<Note, Error> {
        if self.id != scope.project_id { return Err(Error::Conflict); }
        self.store.project_note_read(&scope.physical,stamp,id)
    }

    pub(crate) fn save_project_note(&mut self, scope: &Scope, stamp: &Stamp, body: &str) -> Result<MutationReceipt, Error> {
        if self.id != scope.project_id { return Err(Error::Conflict); }
        self.store.project_note_save(&scope.physical,stamp,body)
    }

    pub(crate) fn withdraw_project_note(&mut self, scope: &Scope, stamp: &Stamp, id: &str) -> Result<MutationReceipt, Error> {
        if self.id != scope.project_id { return Err(Error::Conflict); }
        self.store.project_note_withdraw(&scope.physical,stamp,id)
    }
}
