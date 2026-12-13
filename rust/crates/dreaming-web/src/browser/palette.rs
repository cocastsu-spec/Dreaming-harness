//! Native modal focus return; a single editable combobox drives the result list.
use super::*;
use web_sys::HtmlDialogElement;

pub(super) fn toggle() {
    if let Some(dialog) = element("mission-search") {
        SESSION.with_borrow_mut(|s| s.menu = false);
        if let Some(el) = dialog.dyn_ref::<HtmlDialogElement>() {
            el.close();
        }
        restore_selection(&dialog);
        dialog.remove();
        // The viewport may have narrowed since the palette opened.
        if overlays_main()
            && SESSION.with_borrow(|s| s.inspect && !s.nav)
            && !document()
                .active_element()
                .is_some_and(|el| el.closest("#inspector").ok().flatten().is_some())
        {
            if let Ok(Some(tab)) = document().query_selector("#inspector button[aria-pressed=true]")
            {
                if let Some(tab) = tab.dyn_ref::<HtmlElement>() {
                    let _ = tab.focus();
                }
            }
        }
    } else {
        let markup =
            SESSION.with_borrow(|s| s.data.as_ref().map(|w| view::palette(w).into_string()));
        if let (Some(root), Some(markup)) = (element("workspace"), markup) {
            if root.insert_adjacent_html("beforeend", &markup).is_ok() {
                SESSION.with_borrow_mut(|s| s.menu = true);
                activate();
            }
        }
    }
    mark("dreaming:dom-commit");
}

// Chromium returns focus after a native dialog but resets textarea selection.
// Retain only numeric offsets on this modal, never the draft or an old DOM node.
fn save_selection(dialog: &Element) -> Option<()> {
    let field = document()
        .active_element()?
        .dyn_into::<HtmlTextAreaElement>()
        .ok()?;
    dialog.set_attribute("data-origin", &field.id()).ok()?;
    dialog
        .set_attribute("data-start", &field.selection_start().ok()??.to_string())
        .ok()?;
    dialog
        .set_attribute("data-end", &field.selection_end().ok()??.to_string())
        .ok()?;
    dialog
        .set_attribute("data-direction", &field.selection_direction().ok()??)
        .ok()
}

fn restore_selection(dialog: &Element) -> Option<()> {
    let origin = dialog.get_attribute("data-origin")?;
    let field = document()
        .active_element()?
        .dyn_into::<HtmlTextAreaElement>()
        .ok()?;
    if field.id() != origin {
        return None;
    }
    let start = dialog.get_attribute("data-start")?.parse().ok()?;
    let end = dialog.get_attribute("data-end")?.parse().ok()?;
    field
        .set_selection_range_with_direction(start, end, &dialog.get_attribute("data-direction")?)
        .ok()
}

pub(super) fn activate() {
    if let Some(dialog) =
        element("mission-search").and_then(|d| d.dyn_into::<HtmlDialogElement>().ok())
    {
        save_selection(&dialog);
        if dialog.show_modal().is_ok() {
            focus("search");
            filter("");
        } else {
            dialog.remove();
            SESSION.with_borrow_mut(|s| s.menu = false);
        }
    }
}

fn choose(row: Option<&Element>) {
    let Some(input) = element("search") else {
        return;
    };
    if let Some(prev) = input
        .get_attribute("aria-activedescendant")
        .and_then(|id| element(&id))
    {
        let _ = prev.set_attribute("aria-selected", "false");
    }
    if let Some(row) = row {
        let _ = input.set_attribute("aria-activedescendant", &row.id());
        let _ = row.set_attribute("aria-selected", "true");
        if let Some(list) = element("matches").and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
            if let Some(button) = row.dyn_ref::<HtmlElement>() {
                let top = button.offset_top();
                let end = top + button.offset_height();
                if top < list.scroll_top() {
                    list.set_scroll_top(top);
                } else if end > list.scroll_top() + list.client_height() {
                    list.set_scroll_top(end - list.client_height());
                }
            }
        }
    } else {
        let _ = input.remove_attribute("aria-activedescendant");
    }
}

pub(super) fn filter(query: &str) {
    let query = query.trim().to_lowercase();
    let mut row = element("matches").and_then(|e| e.first_element_child());
    let mut first = None;
    while let Some(el) = row {
        if el
            .text_content()
            .unwrap_or_default()
            .to_lowercase()
            .contains(&query)
        {
            let _ = el.remove_attribute("hidden");
            first.get_or_insert_with(|| el.clone());
        } else {
            let _ = el.set_attribute("hidden", "");
        }
        row = el.next_element_sibling();
    }
    if let Some(note) = element("no-matches") {
        if first.is_none() {
            let _ = note.remove_attribute("hidden");
        } else {
            let _ = note.set_attribute("hidden", "");
        }
    }
    choose(first.as_ref());
}

pub(super) fn key(key: &KeyboardEvent) {
    if key.key() == "Escape"
        || ((key.ctrl_key() || key.meta_key()) && key.key().eq_ignore_ascii_case("k"))
    {
        key.prevent_default();
        toggle();
        return;
    }
    let Some(input) = document().active_element().filter(|e| e.id() == "search") else {
        return;
    };
    let name = key.key();
    if !matches!(name.as_str(), "Enter" | "ArrowUp" | "ArrowDown") {
        return;
    }
    key.prevent_default();
    let Some(active) = input
        .get_attribute("aria-activedescendant")
        .and_then(|id| element(&id))
        .filter(|r| !r.has_attribute("hidden"))
    else {
        return;
    };
    if name == "Enter" {
        if let Some(id) = active.get_attribute("data-id") {
            action("mission", Some(id));
        }
        return;
    }
    let Some(list) = element("matches") else {
        return;
    };
    let forward = name == "ArrowDown";
    let mut cursor = active;
    loop {
        let next = if forward {
            cursor
                .next_element_sibling()
                .or_else(|| list.first_element_child())
        } else {
            cursor
                .previous_element_sibling()
                .or_else(|| list.last_element_child())
        };
        let Some(row) = next else { break };
        if !row.has_attribute("hidden") {
            choose(Some(&row));
            break;
        }
        cursor = row;
    }
}
