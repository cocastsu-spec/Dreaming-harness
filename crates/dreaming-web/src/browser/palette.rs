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
        } else if document()
            .active_element()
            .is_none_or(|el| el.tag_name() == "BODY")
        {
            // Either launcher can disappear when a desktop window narrows.
            // Don't override a valid native return target (especially a draft).
            focus("toggle-nav");
        }
    } else {
        let markup =
            SESSION.with_borrow(|s| s.data.as_ref().map(|w| view::palette(s, w).into_string()));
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
        // The first option and empty state are already present in the markup.
        // Let native autofocus place the caret without a second O(n) DOM walk.
        if dialog.show_modal().is_err() {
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
        if let Some(list) = element("matches") {
            reveal_row(&list, row);
        }
    } else {
        let _ = input.remove_attribute("aria-activedescendant");
    }
}

// Normalize only the visible comparison text, never the ID or saved objective.
// Use the WebView's Unicode tables instead of embedding another set in WASM.
fn search_key(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    js_sys::JsString::from(text)
        .normalize("NFC")
        .to_lower_case()
        .into()
}

fn identity(row: &Element) -> Option<(String, String)> {
    Some((
        row.get_attribute("data-action")?,
        row.get_attribute("data-id")?,
    ))
}

pub(super) fn open_chat(id: Option<String>) {
    let Some(id) = id else { return };
    if SESSION.with_borrow(|s| {
        s.menu
            && s.data
                .as_ref()
                .is_some_and(|w| view::visible_chats(s, w).any(|t| t.id == id))
    }) {
        // Native close restores the prior draft selection before chat.open
        // captures it. The normal chat action owns access reset and readback.
        toggle();
        action("chat.open", Some(id));
    }
}

/// A second tab may create, finish or request approval while search is open.
/// Keep the input, IME composition and selected identity, not a stale index.
pub(super) fn refresh() {
    let Some(input) = element("search").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()) else {
        return;
    };
    let Some(list) = element("matches") else {
        return;
    };
    let keep = input
        .get_attribute("aria-activedescendant")
        .and_then(|key| element(&key))
        .and_then(|el| identity(&el));
    SESSION.with_borrow(|s| {
        if let Some(w) = &s.data {
            list.set_inner_html(&view::palette_rows(s, w).into_string());
            if let Some(title) = element("palette-title") {
                title.set_text_content(Some(if view::visible_chats(s, w).next().is_some() {
                    "Chats and missions"
                } else {
                    "Missions"
                }));
            }
        }
    });
    if let Some(note) = element("no-matches") {
        note.set_text_content(Some(if list.first_element_child().is_some() {
            "No matches."
        } else {
            "No missions yet."
        }));
    }
    if let Some(first) = list.first_element_child() {
        let _ = first.set_attribute("aria-selected", "false");
    }
    apply(&input.value(), keep);
}

pub(super) fn filter(query: &str) {
    apply(query, None);
}

fn apply(query: &str, keep: Option<(String, String)>) {
    let query = search_key(query.trim());
    let mut row = element("matches").and_then(|e| e.first_element_child());
    let mut first = None;
    // Compare only visible title and status, never the ID or transcript.
    while let Some(el) = row {
        let show = query.is_empty()
            || ["title", "aria-description"].iter().any(|attr| {
                el.get_attribute(attr)
                    .is_some_and(|value| search_key(&value).contains(&query))
            });
        if show {
            if el.has_attribute("hidden") {
                let _ = el.remove_attribute("hidden");
            }
            if first.is_none() || (keep.is_some() && identity(&el) == keep) {
                first = Some(el.clone());
            }
        } else if !el.has_attribute("hidden") {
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

// A full readback replaces the rail, losing its scroll offset. Reveal only in
// this scroller; scrolling the whole document can displace the editor or feed.
pub(super) fn reveal_current() {
    let Some(list) = element("mission-list") else {
        return;
    };
    let Ok(Some(active)) = list.query_selector("[aria-current=true]:not(:first-child)") else {
        return;
    };
    reveal_row(&list, &active);
}

// Both lists position their rows relative to the scroll container. Keep the
// existing anchor when the user chooses an option already inside its bounds.
pub(super) fn reveal_row(list: &Element, row: &Element) {
    let Some(button) = row.dyn_ref::<HtmlElement>() else {
        return;
    };
    let top = button.offset_top();
    let end = top + button.offset_height();
    let scroll = list.scroll_top();
    if top < scroll {
        list.set_scroll_top(top);
    } else if end > scroll + list.client_height() {
        list.set_scroll_top(end - list.client_height());
    }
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
        if let Some((name, id)) = identity(&active) {
            if matches!(name.as_str(), "mission" | "palette.chat") {
                action(&name, Some(id));
            }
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
