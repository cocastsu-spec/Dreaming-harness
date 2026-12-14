//! Details is docked on desktop and covers the workspace at narrower widths.
//! Scope the keyboard trap to the overlay; native dialogs stay on top of it.
use super::*;

pub(super) fn covering() -> bool {
    SESSION.with_borrow(|s| s.inspect && !s.nav) && overlays_main()
}

/// Reapply the overlay after a readback or crossing the docking breakpoint.
/// The mobile project drawer owns its own shield and wins if it is open.
pub(super) fn sync() {
    if SESSION.with_borrow(|s| s.nav) {
        return;
    }
    let overlay = covering();
    for el in ["project-nav", "mission-workspace"]
        .into_iter()
        .filter_map(element)
    {
        if el.has_attribute("inert") == overlay {
            continue;
        }
        if overlay {
            let _ = el.set_attribute("inert", "");
        } else {
            let _ = el.remove_attribute("inert");
        }
    }
    if overlay
        && !document().active_element().is_some_and(|el| {
            el.closest("#inspector, dialog[open]")
                .ok()
                .flatten()
                .is_some()
        })
    {
        if let Ok(Some(tab)) = document().query_selector("#inspector .tabs [aria-pressed=true]") {
            if let Some(tab) = tab.dyn_ref::<HtmlElement>() {
                let _ = tab.focus();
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
