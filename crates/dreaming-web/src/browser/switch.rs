//! Keep the rail, its scroll position and the toolbar alive when switching
//! Missions or opening a fresh composer. Repeated New must still restore the
//! existing draft and selection. Keep overlays and pending work on draw().
use super::*;

pub(super) fn eligible(s: &Session, action: &str) -> bool {
    s.paired
        && !s.chat.open
        && (action == "mission" || (s.selected.is_some() && !s.drafting && !s.menu))
        && !s.nav
        && !s.inspect
        && !s.start_stale
        && s.pending_revision.is_none()
        && !BUSY.get()
}

pub(super) fn update() -> Option<()> {
    let list = element("mission-list")?;
    let title = element("mission-title")?;
    let thread = element("conversation")?;
    // Selecting from search must reveal the result even in a folded project.
    list.closest("details[open]").ok()??;
    let current = list.query_selector(".row[aria-current=true]").ok()?;
    let (next, heading, html) = SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        let Some(id) = s.selected.as_ref() else {
            return Some((
                None,
                "New mission".into(),
                view::conversation(s, w).into_string(),
            ));
        };
        let index = w.missions.iter().position(|m| &m.id == id)?;
        // Derive the row id from the snapshot, not an unescaped CSS selector.
        let next = element(&format!("mission-row-{index}"))?;
        if next.get_attribute("data-id").as_ref() != Some(id) {
            return None;
        }
        Some((
            Some(next),
            w.missions[index].objective.clone(),
            view::conversation(s, w).into_string(),
        ))
    })?;
    if let Some(search) = element("mission-search") {
        search.remove();
    }
    if let Some(row) = current {
        row.set_attribute("aria-current", "false").ok()?;
    }
    if let Some(row) = &next {
        row.set_attribute("aria-current", "true").ok()?;
    }
    title.set_text_content(Some(&heading));
    thread.set_inner_html(&html);
    events::sync(false);
    if let Some(row) = next {
        palette::reveal_row(&list, &row);
    }
    mark("dreaming:dom-commit");
    Some(())
}

/// A chat-to-chat switch does not change the workspace, navigation actions
/// or inspector. Never reuse an open panel with source-specific commands.
pub(super) fn retain_chat_shell(s: &Session) -> bool {
    s.paired
        && s.chat.open
        && s.chat.thread().is_some()
        && !s.chat.pending
        && s.selected.is_none()
        && !s.nav
        && !s.menu
        && !s.inspect
        && !s.start_stale
        && s.pending_revision.is_none()
        && !BUSY.get()
}

pub(super) fn change_chat() -> Option<()> {
    let list = element("chat-list")?;
    list.closest("details[open]").ok()??;
    let previous = list.query_selector(".row[aria-current=true]").ok()??;
    let title = element("mission-title")?;
    let transcript = element("conversation")?;
    let (next, heading, html) = SESSION.with_borrow(|s| {
        let workspace = s.data.as_ref()?;
        let selected = s.chat.thread()?;
        let index = s.chat.threads().iter().position(|t| t.id == selected.id)?;
        // Never interpolate a host-provided id into a selector. A row
        // missing after a refresh simply falls back to the complete draw.
        let row = element(&format!("chat-row-{index}"))?;
        if !list.contains(Some(&row)) || row.get_attribute("data-id").as_ref() != Some(&selected.id)
        {
            return None;
        }
        Some((
            row,
            selected.title.clone(),
            chat::conversation(s, workspace).into_string(),
        ))
    })?;
    previous.set_attribute("aria-current", "false").ok()?;
    next.set_attribute("aria-current", "true").ok()?;
    title.set_text_content(Some(&heading));
    transcript.set_inner_html(&html);
    // No cache of old conversation content. Keep the current SSE attachment
    // and authenticated chat readback, just as with a complete draw.
    events::sync(false);
    mark("dreaming:dom-commit");
    Some(())
}
