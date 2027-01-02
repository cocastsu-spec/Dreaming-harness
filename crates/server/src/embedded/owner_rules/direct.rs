//! In-process owner intent. Opening a preview grants nothing. There is no
//! HTTP route, renderer IPC, provider credential, or implicit next-turn state.
use super::{identity, Embedded, Error, RuleSnapshot, Stamp};
use crate::{native::owner_direct, Host};
use dreaming_providers::Provider;
use std::{path::Path, sync::Arc};

/// The host must present these exact values when asking the owner to send.
#[derive(Clone)]
pub struct OwnerDirectDraft {
    pub request_id: String,
    pub provider: Provider,
    pub model: String,
    pub effort: Option<String>,
    pub prompt: String,
}

/// A specific prepared intent, not transferable to a different host or
/// mutable into another send. Same intent can retrieve its prior admission.
pub struct PreparedOwnerDirect(Arc<Intent>);

struct Intent {
    draft: OwnerDirectDraft,
    stamp: Stamp,
    operation: String,
    scope: String,
    note: String,
    input: String,
}

impl PreparedOwnerDirect {
    pub fn draft(&self) -> &OwnerDirectDraft {
        &self.0.draft
    }
    pub fn rule_text(&self) -> &str {
        &self.0.note
    }
    pub fn provider_input(&self) -> &str {
        &self.0.input
    }
    /// Opaque receipt lookup identifier, not an authority to dispatch.
    pub fn operation_id(&self) -> &str {
        &self.0.operation
    }

    pub(crate) fn applies_to(&self, root: &Arc<same_file::Handle>, scope: &str) -> bool {
        self.0.scope == scope && self.0.stamp.host.ptr_eq(&Arc::downgrade(root))
    }

    // Called with history locked. Owner edits and the durable receipt/chat
    // commit serialize on this same service lock (store is single-owner).
    pub(crate) fn admit(
        &self,
        host: &Host,
        root: &Arc<same_file::Handle>,
        history: &impl serde::Serialize,
    ) -> Result<String, Error> {
        let mut service = host.service.lock().map_err(|_| Error::Invalid)?;
        let path = std::path::PathBuf::from(&service.path);
        let scope = identity(&path, root)?;
        if !self.applies_to(root, &scope) {
            return Err(Error::Conflict);
        }
        let record = service.store.owner_rule_read(&scope)?;
        if !record.enabled
            || record.version != self.0.stamp.version
            || record.text.as_deref() != Some(&self.0.note)
            || identity(&path, root)? != scope
        {
            return Err(Error::Conflict);
        }
        service.store.chat_write(history)?;
        Ok(self.0.input.clone())
    }
}

impl Embedded {
    /// A public stale-view fence. Knowing this value grants no authority.
    pub fn current_owner_composer(&self, epoch: &str) -> bool {
        self.native_host
            .native
            .fork_draft_epoch(*self.native_host.revisions.borrow())
            .as_deref()
            == Some(epoch)
    }

    /// Original request identity is minted by the host, not the renderer.
    pub fn prepare_owner_composer(
        &self,
        snapshot: &RuleSnapshot,
        epoch: &str,
        provider: Provider,
        model: String,
        effort: Option<String>,
        prompt: String,
    ) -> Result<PreparedOwnerDirect, Error> {
        if !self.current_owner_composer(epoch) {
            return Err(Error::Conflict);
        }
        self.prepare_owner_direct(
            snapshot,
            OwnerDirectDraft {
                request_id: crate::key()?,
                provider,
                model,
                effort,
                prompt,
            },
        )
    }
    pub fn prepare_owner_direct(
        &self,
        snapshot: &RuleSnapshot,
        draft: OwnerDirectDraft,
    ) -> Result<PreparedOwnerDirect, Error> {
        owner_direct::validate(&draft)?;
        let (note, scope) = self.with_owner_rule(Some(&snapshot.stamp), |store, scope| {
            let row = store.owner_rule_read(scope)?;
            if !snapshot.enabled
                || !row.enabled
                || row.version != snapshot.stamp.version
                || row.text != snapshot.text
            {
                return Err(Error::Conflict);
            }
            Ok((row.text.ok_or(Error::Conflict)?, scope.to_owned()))
        })?;
        let input = format!("Owner-selected project note (user context, {} UTF-8 bytes):\n{note}\n\nUser request ({} UTF-8 bytes):\n{}",note.len(),draft.prompt.len(),draft.prompt);
        if input.len() > 64 * 1024 {
            return Err(Error::Invalid);
        }
        Ok(PreparedOwnerDirect(Arc::new(Intent {
            draft,
            stamp: Stamp {
                host: Arc::downgrade(&self.project),
                version: snapshot.stamp.version,
            },
            operation: crate::key()?,
            scope,
            note,
            input,
        })))
    }

    /// Trusted host only. Must follow owner confirmation of the frozen
    /// preview and chosen destination. Forget cannot recall admitted turns.
    pub async fn confirm_owner_direct(
        &self,
        prepared: &PreparedOwnerDirect,
    ) -> Result<String, Error> {
        let host = self.native_host.clone();
        let root = self.project.clone();
        let intent = PreparedOwnerDirect(prepared.0.clone());
        tokio::task::spawn_blocking(move || owner_direct::confirm(&host, &root, &intent))
            .await
            .map_err(|_| Error::Invalid)?
    }

    /// Read-only reconciliation, including after restart. Never mints a
    /// selection, retrieves a note, retries a process or re-sends a turn.
    pub fn owner_direct_receipt(
        &self,
        draft: &OwnerDirectDraft,
        operation_id: &str,
    ) -> Result<Option<String>, Error> {
        owner_direct::lookup(&self.native_host, &self.project, draft, operation_id)
    }
}

pub(crate) fn current_scope(host: &Host, root: &Arc<same_file::Handle>) -> Result<String, Error> {
    let s = host.service.lock().map_err(|_| Error::Invalid)?;
    identity(Path::new(&s.path), root)
}
