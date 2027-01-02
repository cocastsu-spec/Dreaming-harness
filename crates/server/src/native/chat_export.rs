//! Deliberate in-process native owner readback proof; not a route or save API.
//! A renderer's role labels, requested identity and freshness are proposals,
//! never authority. Both live and bounded durable host histories must agree.
use super::*;
use dreaming_ui_contract::fork_draft::{digest_text, MAX_PROVENANCE_ROWS};
use std::{collections::BTreeMap, path::Path, sync::Weak};

const MAX_POSITIVE_ROWS: usize = 512;
const MAX_POSITIVE_BYTES: usize = 64 * 1024;
const MAX_SELECTED_BYTES: usize = 8 * 1024 * 1024;

// No serde/Debug implementations on this native API or its proof. The
// eventual desktop menu must parse its own bounded display-only proposal.
#[derive(Clone, PartialEq, Eq)]
pub struct ExportIdentity {
    pub project_id: String,
    pub thread_id: String,
    pub turn_id: String,
    pub workspace_revision: u64,
    pub archive_revision: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExportRole {
    User,
    Assistant,
}

impl ExportRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ExportRow {
    pub role: ExportRole,
    pub text: String,
}

pub struct ExportProposal {
    pub identity: ExportIdentity,
    pub read_epoch: String,
    // Literal HTML text, with only browser CRLF/CR -> LF normalization.
    pub rows: Vec<ExportRow>,
}

/// Move-only positive proof, created exclusively after native readback.
/// It is not a grant, renderer payload, persistence or export operation.
pub struct VerifiedChatExport {
    identity: ExportIdentity,
    host: Weak<same_file::Handle>,
    epoch: String,
    custody: String,
    provider: Provider,
    mode: Mode,
    status: String,
    title: Option<String>,
    rows: Vec<ExportRow>,
}

impl VerifiedChatExport {
    pub fn identity(&self) -> &ExportIdentity {
        &self.identity
    }
    pub fn provider(&self) -> Provider {
        self.provider
    }
    pub fn mode(&self) -> &'static str {
        match self.mode {
            Mode::ReadOnly => "read-only",
            Mode::WorkspaceWrite => "workspace-write",
        }
    }
    pub fn status(&self) -> &str {
        &self.status
    }
    // A multiline, malformed or overlong automatic title is not safe review
    // metadata. The native caller can display a fixed fallback label.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }
    pub fn rows(&self) -> &[ExportRow] {
        &self.rows
    }
    pub(crate) fn same_prepared(&self, other: &Self) -> bool {
        self.host.ptr_eq(&other.host)
            && self.identity == other.identity
            && self.epoch == other.epoch
            && self.custody == other.custody
            && self.provider == other.provider
            && self.mode == other.mode
            && self.status == other.status
            && self.title == other.title
            && self.rows == other.rows
    }
}

fn hex_id(id: &str) -> bool {
    id.len() == 64
        && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// Same conservative positive text domain as the independent native
// formatter. The final TXT size, labels and UTF16 preview remain its job.
fn displayable(text: &str) -> bool {
    !text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' | '\u{feff}')
    })
}

fn positive_budget<'a>(rows: impl Iterator<Item = &'a str>) -> bool {
    let mut count = 0;
    let mut bytes = 0usize;
    for text in rows {
        count += 1;
        let Some(total) = bytes.checked_add(text.len()) else { return false };
        bytes = total;
        if count > MAX_POSITIVE_ROWS || bytes > MAX_POSITIVE_BYTES || !displayable(text) {
            return false;
        }
    }
    count > 0
}

impl ExportProposal {
    fn valid(&self) -> bool {
        digest_text(&self.identity.project_id)
            && hex_id(&self.identity.thread_id)
            && hex_id(&self.identity.turn_id)
            && digest_text(&self.read_epoch)
            && self.rows.len() <= MAX_POSITIVE_ROWS
            && positive_budget(self.rows.iter().map(|r| r.text.as_str()))
            && self.rows.iter().all(|r| !r.text.contains('\r'))
    }
}

fn positive_thread<'a>(history: &'a History, identity: &ExportIdentity) -> Option<&'a Thread> {
    if history.threads.len() > 256 {
        return None;
    }
    // One union witness: even a different thread reusing the selected turn
    // (or the selected thread with a different turn) is ambiguous.
    let mut matches = history.threads.iter().filter(|row|
        row.id == identity.thread_id || row.turn_id == identity.turn_id);
    let row = matches.next()?;
    if matches.next().is_some()
        || row.id != identity.thread_id || row.turn_id != identity.turn_id
        || row.archive_revision != identity.archive_revision
        || !matches!((row.provider, row.mode),
            (Provider::Codex, Mode::ReadOnly | Mode::WorkspaceWrite) | (Provider::Claude, Mode::ReadOnly))
        || !matches!(row.status.as_str(), "completed" | "failed" | "interrupted")
        || row.profile.is_some() || row.supervisor_for.is_some() || row.cockpit_pin.is_some()
        || row.archived || row.stopping || row.approval.is_some()
        || row.reported_plan.is_some() || row.retry_reported
        || history.active.contains_key(&row.turn_id)
        || row.messages.len() > MAX_PROVENANCE_ROWS
        || row.messages.iter().try_fold(0usize, |sum, m|
            sum.checked_add(m.text.len()).filter(|n| *n <= MAX_SELECTED_BYTES)).is_none()
        // Whole-history positive owner proof, including completed Relay and
        // historical Supervisor veto. Never infer from ownerRequestDraftV1.
        || !fork_draft::known_owner_history(history, row)
    {
        return None;
    }
    positive_budget(row.messages.iter().filter(|m|
        matches!(m.role.as_str(), "user" | "assistant")).map(|m| m.text.as_str()))
        .then_some(row)
}

fn same_selected(a: &Thread, b: &Thread) -> bool {
    a.id == b.id && a.turn_id == b.turn_id && a.archive_revision == b.archive_revision
        && a.provider == b.provider && a.mode == b.mode && a.status == b.status
        && a.title == b.title && a.title_revision == b.title_revision
        && a.pinned == b.pinned && a.pin_revision == b.pin_revision
        && a.model == b.model && a.effort == b.effort
        // Compare transport state inside the host only: never copy or expose it.
        && a.session == b.session && a.direct_tip == b.direct_tip
        && a.start_model == b.start_model && a.usage == b.usage
        && a.messages.len() == b.messages.len()
        && a.messages.iter().zip(&b.messages).all(|(x, y)|
            x.role == y.role && x.at_ms == y.at_ms && x.text.as_str() == y.text.as_str())
}

// Validated by known_owner_history on each side (bounded request IDs and
// digest syntax). Compare the complete selection/receipt witness, not count.
fn selected_receipts<'a>(history: &'a History, thread: &str) -> Option<BTreeMap<&'a str, &'a str>> {
    history.selections.iter().filter(|(_, id)| id.as_str() == thread)
        .map(|(key, _)| Some((key.as_str(), history.receipts.get(key)?.as_str())))
        .collect()
}

fn positive_rows(row: &Thread, proposal: &[ExportRow]) -> Option<Vec<ExportRow>> {
    let actual = row.messages.iter().filter_map(|m| {
        let role = match m.role.as_str() {
            "user" => ExportRole::User,
            "assistant" => ExportRole::Assistant,
            _ => return None,
        };
        Some((role, m.text.as_str()))
    }).collect::<Vec<_>>();
    if actual.len() != proposal.len() || actual.iter().zip(proposal).any(|((role, text), proposed)| {
        if *role != proposed.role { return true; }
        if text.contains('\r') {
            text.replace("\r\n", "\n").replace('\r', "\n") != proposed.text.as_str()
        } else {
            *text != proposed.text.as_str()
        }
    }) {
        return None;
    }
    // Only verified positive literal host rows leave the history lock.
    Some(actual.into_iter().map(|(role, text)| ExportRow { role, text: text.to_owned() }).collect())
}

fn custody(row: &Thread, receipts: &BTreeMap<&str, &str>) -> Result<String, Error> {
    // Bounded, deterministic internal change witness for the next explicit
    // review. No raw hidden message, private receipt or hash leaves a getter.
    let messages = row.messages.iter().map(|m| (m.role.as_str(), m.at_ms, m.text.len(),
        dreaming_slp::sha256(m.text.as_bytes()))).collect::<Vec<_>>();
    let receipt_hashes = receipts.iter().map(|(request, digest)| (
        dreaming_slp::sha256(request.as_bytes()), dreaming_slp::sha256(digest.as_bytes())))
        .collect::<Vec<_>>();
    let opaque_text = |value: Option<&str>| value.map(|v| dreaming_slp::sha256(v.as_bytes()));
    let transport = (
        opaque_text(row.session.as_deref()), opaque_text(row.model.as_deref()),
        opaque_text(row.effort.as_deref()), opaque_text(row.start_model.as_deref()),
        dreaming_slp::sha256(&serde_json::to_vec(&row.direct_tip)?),
        dreaming_slp::sha256(&serde_json::to_vec(&row.usage)?),
    );
    Ok(dreaming_slp::sha256(&serde_json::to_vec(&(
        "native-chat-export-custody-v1", row.title_revision, row.pin_revision, row.pinned,
        dreaming_slp::sha256(row.title.as_bytes()), messages, receipt_hashes, transport
    ))?))
}

impl Chat {
    pub(crate) fn verify_chat_export(
        &self, host: &Host, approved: &Arc<same_file::Handle>, proposal: &ExportProposal,
    ) -> Result<VerifiedChatExport, Error> {
        if !proposal.valid() || host.origin != crate::embedded::ORIGIN
            || host.authority != "dreaming.localhost"
            || !Arc::ptr_eq(&self.state, &host.native.state)
            || host.knowledge_root.as_ref().is_none_or(|root| !Arc::ptr_eq(root, approved))
            || self.project != proposal.identity.project_id
        {
            return Err(Error::Conflict);
        }
        // Same order as native persist: History -> Service. Never block a
        // live worker or hold either lock through a native dialog.
        let history = self.state.try_lock().map_err(|_| Error::Conflict)?;
        let service = host.service.try_lock().map_err(|_| Error::Conflict)?;
        let revision = proposal.identity.workspace_revision;
        let path = Path::new(&service.path);
        let current = || {
            service.id == self.project && self.cwd.as_path() == path
                && *host.revisions.borrow() == revision
                && service.store.project_notes_workspace_revision().ok() == Some(revision)
                && self.fork_draft_epoch(revision).as_deref() == Some(proposal.read_epoch.as_str())
        };
        if !current() {
            return Err(Error::Conflict);
        }
        let physical = crate::embedded::owner_rules::identity(path, approved).map_err(|_| Error::Conflict)?;
        let live = positive_thread(&history, &proposal.identity).ok_or(Error::Conflict)?;
        // The ordinary chat reader defaults missing state to empty; that is
        // not a durable positive proof. Reuse the bounded canonical reader.
        let durable: History = service.store.owner_history_chat_read().map_err(|_| Error::Conflict)?;
        let recorded = positive_thread(&durable, &proposal.identity).ok_or(Error::Conflict)?;
        let live_receipts = selected_receipts(&history, &live.id).ok_or(Error::Conflict)?;
        let durable_receipts = selected_receipts(&durable, &recorded.id).ok_or(Error::Conflict)?;
        if !same_selected(live, recorded) || live_receipts != durable_receipts {
            return Err(Error::Conflict);
        }
        let rows = positive_rows(live, &proposal.rows).ok_or(Error::Conflict)?;
        let custody = custody(live, &live_receipts).map_err(|_| Error::Conflict)?;
        let title = (live.title.len() <= 320 && live.title.chars().count() <= 80
            && !live.title.trim().is_empty() && !live.title.chars().any(char::is_control)
            && displayable(&live.title)).then(|| live.title.clone());
        let proof = VerifiedChatExport {
            identity: proposal.identity.clone(),
            host: Arc::downgrade(approved),
            epoch: proposal.read_epoch.clone(),
            custody,
            provider: live.provider,
            mode: live.mode,
            status: live.status.clone(),
            title,
            rows,
        };
        if !current() || crate::embedded::owner_rules::identity(path, approved).ok().as_ref() != Some(&physical) {
            return Err(Error::Conflict);
        }
        Ok(proof)
    }
}

#[cfg(test)]
mod tests;
