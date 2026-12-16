//! Keep the rail, its scroll position and the toolbar alive when switching
//! Missions or opening a fresh composer. Repeated New must still restore the
//! existing draft and selection. Keep overlays and pending work on draw().
use super::*;

fn stable_shell(s: &Session) -> bool {
    s.paired
        && !s.nav
        && !s.inspect
        && !s.start_stale
        && s.pending_revision.is_none()
        && !BUSY.get()
}

// A mixed-rail switch reuses navigation, never the previous conversation.
// Keep the full draw for missing or stale chat snapshots and pending work.
fn mixed_source(s: &Session, action: &str, id: &str) -> Option<()> {
    let w = s.data.as_ref()?;
    let chat = &s.chat;
    if chat.snapshot.as_ref()?.project_id != w.project_id
        || chat.pending
        || chat.error.is_some()
        || chat.local.pending.is_some()
        || chat.retry.is_some()
    {
        return None;
    }
    let list = element("mission-list")?;
    let rows = list.query_selector_all(".row[aria-current=true]").ok()?;
    if rows.length() != 1 {
        return None;
    }
    let source = rows.item(0)?.dyn_into::<Element>().ok()?;
    (source.get_attribute("data-action")? == action && source.get_attribute("data-id")? == id)
        .then_some(())
}

// Resolve only internal, index-based selectors. A stale or duplicate target
// must never leave two rows referring to the same active conversation.
fn indexed(list: &Element, kind: &str, index: usize) -> Option<Element> {
    let rows = list
        .query_selector_all(&format!("#{kind}-row-{index}"))
        .ok()?;
    if rows.length() != 1 {
        return None;
    }
    rows.item(0)?.dyn_into::<Element>().ok()
}

pub(super) fn eligible(s: &Session, action: &str) -> bool {
    stable_shell(s)
        && if s.chat.open {
            action == "mission"
                && s.chat.thread().is_some_and(|t| {
                    t.status == "completed"
                        && t.cockpit_pin.is_none()
                        && mixed_source(s, "chat.open", &t.id).is_some()
                })
        } else {
            action == "mission" || (s.selected.is_some() && !s.drafting && !s.menu)
        }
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
        let next = indexed(&list, "mission", index)?;
        if next.get_attribute("data-action").as_deref() != Some("mission")
            || next.get_attribute("data-id").as_ref() != Some(id)
        {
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
    mission_draft::capture();
    thread.set_inner_html(&html);
    mission_draft::restore(false);
    events::sync(false);
    if let Some(row) = next {
        palette::reveal_row(&list, &row);
    }
    mark("dreaming:dom-commit");
    Some(())
}

/// A saved Mission or direct chat can share the project rail. Never keep
/// a composer draft, pending workspace change or inspector in the shell.
pub(super) fn retain_chat_shell(s: &Session) -> bool {
    stable_shell(s)
        && !s.menu
        && !s.chat.pending
        && if s.chat.open {
            s.chat.thread().is_some() && s.selected.is_none()
        } else {
            !s.drafting
                && s.mission()
                    .is_some_and(|m| mixed_source(s, "mission", &m.id).is_some())
        }
}

pub(super) fn change_chat() -> Option<()> {
    let list = element("chat-list")?;
    let rail = element("mission-list")?;
    list.closest("details[open]").ok()??;
    let previous = rail.query_selector(".row[aria-current=true]").ok()??;
    let title = element("mission-title")?;
    let transcript = element("conversation")?;
    let (next, heading, html) = SESSION.with_borrow(|s| {
        let workspace = s.data.as_ref()?;
        let selected = s.chat.thread()?;
        if !list.contains(Some(&previous))
            && (selected.status != "completed" || selected.cockpit_pin.is_some())
        {
            return None;
        }
        let index = s.chat.threads().iter().position(|t| t.id == selected.id)?;
        // Never interpolate a host-provided id into a selector. A row
        // missing after a refresh simply falls back to the complete draw.
        let row = indexed(&list, "chat", index)?;
        if row.get_attribute("data-action").as_deref() != Some("chat.open")
            || row.get_attribute("data-id").as_ref() != Some(&selected.id)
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
    // A Ctrl+K target can be outside the current rail viewport even when
    // the retained shell and both saved sessions are otherwise current.
    palette::reveal_row(&rail, &next);
    // No cache of old conversation content. Keep the current SSE attachment
    // and authenticated chat readback, just as with a complete draw.
    events::sync(false);
    mark("dreaming:dom-commit");
    Some(())
}
