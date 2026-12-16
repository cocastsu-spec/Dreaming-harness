//! A late accepted Start may add one Mission to an otherwise unchanged
//! workspace. Retain the newer conversation's DOM only for that precise
//! scoped delta, never for a changed eligibility, authority or active dialog.
use super::*;

pub(super) fn can_retain(s: &Session) -> bool {
    !s.desktop
        && !s.nav
        && !s.inspect
        && s.chat.open
        && !s.chat.pending
        && s.chat.held.empty()
        && s.chat.route.is_none()
        && s.chat.profile.is_none()
        && !s.chat.review_settings
        && s.chat.local.pending.is_none()
        && !s.chat.uses_local_list()
        && !insert::pending()
        && element("profile-editor").is_none()
        && element("thread-quote-dialog").is_none()
        && s.chat.thread().is_some_and(|turn| {
            turn.status == "completed"
                && !turn.stopping
                && turn.cockpit_pin.is_none()
                && turn.approval.is_none()
        })
}

pub(super) fn only_inserted(old: &Workspace, new: &Workspace, id: &str) -> Option<usize> {
    if old.revision.checked_add(1)? != new.revision {
        return None;
    }
    let (index, _) = new
        .missions
        .iter()
        .enumerate()
        .find(|(_, row)| row.id == id)?;
    let mut rest = new.clone();
    rest.missions.remove(index);
    rest.revision = old.revision;
    (&rest == old).then_some(index)
}

pub(super) fn update_rail(index: usize) -> Option<()> {
    let rail = element("mission-list")?;
    let count = element("project-mission-count")?;
    let nodes = rail
        .query_selector_all("button[data-action=mission]")
        .ok()?;
    let (size, html) = SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        let added = w.missions.get(index)?;
        let size = w.missions.len();
        if nodes.length() as usize + 1 != size {
            return None;
        }
        for (next, row) in w.missions.iter().enumerate() {
            if next == index {
                continue;
            }
            let old = next - usize::from(next > index);
            let button = nodes.item(old as u32)?.dyn_into::<Element>().ok()?;
            if button.id() != format!("mission-row-{old}")
                || button.get_attribute("data-id").as_deref() != Some(row.id.as_str())
            {
                return None;
            }
        }
        Some((size, view::mission_rail_row(s, index, added).into_string()))
    })?;
    // Move only the IDs of the original, already validated row nodes. Their
    // order and DOM identities (including the owner's focus) stay intact.
    for old in index..nodes.length() as usize {
        nodes
            .item(old as u32)?
            .dyn_into::<Element>()
            .ok()?
            .set_attribute("id", &format!("mission-row-{}", old + 1))
            .ok()?;
    }
    if let Some(old) = nodes.item(index as u32) {
        old.dyn_into::<Element>()
            .ok()?
            .insert_adjacent_html("beforebegin", &html)
            .ok()?;
    } else {
        rail.insert_adjacent_html("beforeend", &html).ok()?;
    }
    if size == 1 {
        if let Ok(Some(empty)) = rail.query_selector(":scope > p.meta") {
            empty.remove();
        }
    }
    count.set_text_content(Some(&size.to_string()));
    if let Some(busy) = element("busy") {
        busy.set_text_content(None);
    }
    palette::decisions_changed();
    if SESSION.with_borrow(|s| s.menu && !s.waiting_only) {
        palette::refresh();
    }
    update_start_info();
    events::sync(false);
    mark("dreaming:dom-commit");
    Some(())
}
