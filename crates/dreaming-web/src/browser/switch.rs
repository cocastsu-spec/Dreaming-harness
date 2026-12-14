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
