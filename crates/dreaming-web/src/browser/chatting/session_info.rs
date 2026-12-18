//! A successful chat GET attests the current view only. No command response,
//! transport reconnect, old selection, or unchanged cache can mint this stamp.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ReadScope {
    pairing: u32,
    navigation: u32,
    revision: u64,
    epoch: u64,
}

thread_local! {
    static EPOCH: Cell<u64> = const { Cell::new(0) };
    static ACCEPTED: Cell<Option<ReadScope>> = const { Cell::new(None) };
}

fn epoch() -> u64 {
    EPOCH.get()
}

pub(in crate::browser) fn retire() {
    EPOCH.set(EPOCH.get().wrapping_add(1));
    ACCEPTED.set(None);
    sync();
}

fn scope(s: &Session) -> Option<ReadScope> {
    (s.paired && s.chat.open && !s.start_stale && s.pending_revision.is_none()).then_some(())?;
    Some(ReadScope {
        pairing: PAIRING.get(),
        navigation: NAVIGATION.get(),
        revision: s.data.as_ref()?.revision,
        epoch: epoch(),
    })
}

pub(super) fn begin() -> Option<ReadScope> {
    SESSION.with_borrow(scope)
}

pub(super) fn retry(read: Option<ReadScope>) -> Option<ReadScope> {
    // A failed read retires the panel immediately, even when existing
    // transport recovery is about to try once more for the same view.
    if read.is_some() && read == begin() {
        retire();
        begin()
    } else {
        None
    }
}

pub(super) fn accepted(read: Option<ReadScope>) {
    if read.is_some() && read == begin() {
        ACCEPTED.set(read);
    }
}

pub(in crate::browser) fn observed_workspace() {
    // Some workspace readbacks retain the existing conversation DOM. Clear
    // dependent metadata synchronously, even when that DOM is not redrawn.
    if SESSION.with_borrow(|s| s.start_stale)
        || ACCEPTED
            .get()
            .is_some_and(|accepted| Some(accepted) != begin())
    {
        retire();
    }
}

pub(in crate::browser) fn rebound() {
    // The native provider handoff already performed a new authenticated GET,
    // matched the workspace and restored a validated, complete snapshot.
    ACCEPTED.set(SESSION.with_borrow(scope));
    sync();
}

pub(super) fn sync() {
    let (Some(panel), Some(fields)) = (element("session-info"), element("session-info-fields"))
    else {
        return;
    };
    let next = SESSION.with_borrow(|s| {
        let valid = ACCEPTED.get().is_some_and(|stamp| scope(s) == Some(stamp));
        if !valid {
            return None;
        }
        chat::session_info::fields(&s.chat, &s.data.as_ref()?.project_id)
    });
    if let Some(content) = next {
        let content = content.into_string();
        if fields.inner_html() != content {
            fields.set_inner_html(&content);
        }
        let _ = panel.remove_attribute("hidden");
    } else {
        let _ = panel.set_attribute("hidden", "");
        let _ = panel.remove_attribute("open");
        if fields.first_child().is_some() {
            fields.set_text_content(None);
        }
    }
}
