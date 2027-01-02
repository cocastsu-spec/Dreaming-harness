//! Details is docked on desktop and covers the workspace at narrower widths.
//! Scope the keyboard trap to the overlay; native dialogs stay on top of it.
mod reflow;
use super::*;

pub(super) fn covering() -> bool {
    SESSION.with_borrow(|s| s.inspect && !s.nav) && overlays_main()
}

fn visible_box(el: &Element) -> bool {
    el.is_connected()
        && el
            .dyn_ref::<HtmlElement>()
            .is_some_and(|el| el.offset_width() > 0 && el.offset_height() > 0)
        && el.closest("[hidden]").is_ok_and(|hidden| hidden.is_none())
}

fn set_inert(el: &Element, inert: bool) {
    if el.has_attribute("inert") != inert {
        if inert {
            let _ = el.set_attribute("inert", "");
        } else {
            let _ = el.remove_attribute("inert");
        }
    }
}

fn modal_semantics(surface: &Element, modal: bool) {
    // The aside is a layout shell. Only its named, generic inner surface
    // becomes a modal dialog; while docked it is a complementary landmark.
    if !modal && surface.has_attribute("aria-modal") {
        let _ = surface.remove_attribute("aria-modal");
    }
    let role = if modal { "dialog" } else { "complementary" };
    if surface.get_attribute("role").as_deref() != Some(role)
        && surface.set_attribute("role", role).is_err()
    {
        return;
    }
    if modal && surface.get_attribute("aria-modal").as_deref() != Some("true") {
        let _ = surface.set_attribute("aria-modal", "true");
    }
}

/// Reapply the overlay after a readback or crossing the docking breakpoint.
/// The mobile project drawer owns its own shield and wins if it is open.
pub(super) fn sync() {
    let panel = element("inspector");
    let surface = panel
        .as_ref()
        .and_then(|panel| panel.query_selector("#inspector-surface").ok().flatten());
    if SESSION.with_borrow(|s| s.nav) {
        if let Some(surface) = &surface {
            modal_semantics(surface, false);
        }
        // A visible mobile rail can take over from an already covering
        // Details pane. Retire the old shield before focusing Close list.
        if let Some(nav) = element("project-nav").filter(visible_box) {
            for el in ["mission-workspace", "inspector"]
                .into_iter()
                .filter_map(element)
            {
                set_inert(&el, true);
            }
            set_inert(&nav, false);
        }
        reflow::discard();
        return;
    }
    let previous = document().active_element();
    let overlay = covering()
        && surface.as_ref().is_some_and(|surface| {
            visible_box(surface)
                && surface.closest("[inert]").is_ok_and(|blocked| blocked.is_none())
        });
    for el in ["project-nav", "mission-workspace"]
        .into_iter()
        .filter_map(element)
    {
        set_inert(&el, overlay);
    }
    if let Some(surface) = &surface {
        let modal = overlay
            && ["project-nav", "mission-workspace"]
                .into_iter()
                .all(|id| element(id).is_some_and(|el| el.has_attribute("inert")));
        modal_semantics(surface, modal);
    }
    let Some(panel) = panel else {
        reflow::discard();
        return;
    };
    if !overlay {
        reflow::restore(&panel);
    } else if !previous.as_ref().is_some_and(|el| {
        panel.contains(Some(el)) || el.closest("dialog[open]").ok().flatten().is_some()
    }) {
        if let Ok(Some(tab)) = panel.query_selector(".tabs [aria-pressed=true]") {
            if let Some(tab) = tab.dyn_ref::<HtmlElement>() {
                reflow::handoff(tab, previous);
            }
        }
    }
}

/// Find the current boundary on Tab, not on render. A disclosure may have
/// opened, a launch action become disabled, or a profile been archived.
pub(super) fn wrap(key: &KeyboardEvent) {
    let Some(panel) = element("inspector") else {
        return;
    };
    let Some(active) = document().active_element() else {
        return;
    };
    let Ok(Some(first)) = panel.query_selector("button[data-action=inspect]") else {
        return;
    };
    if key.shift_key() && active != first {
        return;
    }
    let Ok(items) = panel.query_selector_all(
        "button:enabled, input:enabled, select:enabled, textarea:enabled, summary, a[href], [tabindex='0']",
    ) else { return };
    let Some(last) = (0..items.length())
        .rev()
        .filter_map(|i| items.item(i))
        .filter_map(|el| el.dyn_into::<HtmlElement>().ok())
        .find(|el| el.tab_index() >= 0 && el.offset_width() > 0)
    else {
        return;
    };
    if key.shift_key() {
        key.prevent_default();
        let _ = last.focus();
    } else if active.is_same_node(Some(&last)) {
        key.prevent_default();
        if let Some(first) = first.dyn_ref::<HtmlElement>() {
            let _ = first.focus();
        }
    }
}
