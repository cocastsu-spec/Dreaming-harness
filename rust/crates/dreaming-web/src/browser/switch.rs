//! Keep the rail, its scroll position and the toolbar alive when switching
//! between existing Missions. Overlays, draft transitions and in-flight
//! commands still go through draw(), which restores their extra state.
use super::*;

pub(super) fn eligible(s: &Session) -> bool {
    s.paired
        && s.selected.is_some()
        && !s.drafting
        && !s.nav
        && !s.menu
        && !s.inspect
        && !s.start_stale
        && s.pending_revision.is_none()
        && !BUSY.get()
}

pub(super) fn update() -> Option<()> {
    let list = element("mission-list")?;
    let title = element("mission-title")?;
    let thread = element("conversation")?;
    let current = list.query_selector(".row[aria-current=true]").ok()??;
    let (next, heading, html) = SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        let id = s.selected.as_ref()?;
        let index = w.missions.iter().position(|m| &m.id == id)?;
        // Derive the row id from the snapshot, not an unescaped CSS selector.
        let next = element(&format!("mission-row-{index}"))?;
        if next.get_attribute("data-id").as_ref() != Some(id) {
            return None;
        }
        Some((
            next,
            w.missions[index].objective.clone(),
            view::conversation(s, w).into_string(),
        ))
    })?;
    current.set_attribute("aria-current", "false").ok()?;
    next.set_attribute("aria-current", "true").ok()?;
    title.set_text_content(Some(&heading));
    thread.set_inner_html(&html);
    events::sync(false);
    palette::reveal_row(&list, &next);
    mark("dreaming:dom-commit");
    Some(())
}
