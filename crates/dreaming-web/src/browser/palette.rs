//! Native modal focus return; a single editable combobox drives the result list.
use super::*;
use web_sys::HtmlDialogElement;

// Private questions and mission objectives live in the open editor. Do
// not offer a switch that could destroy one. Normal chat drafts have
// their own per-conversation preservation and selection restoration.
fn can_navigate() -> bool {
    !BUSY.get()
        && !["question", "objective"]
            .iter()
            .any(|id| input_text(id).is_some_and(|e| !e.value().is_empty()))
}

pub(super) fn start(id: Option<String>) {
    let Some(name) = id else { return };
    if !can_navigate()
        || !SESSION.with_borrow(|s| {
            s.menu
                && s.data
                    .as_ref()
                    .is_some_and(|w| view::starters(s, w).any(|entry| entry == name))
        })
    {
        return;
    }
    toggle(false);
    if SESSION.with_borrow(|s| s.nav) {
        toggle_navigation(false);
    }
    // A second New chat while drafting should focus, not reset the
    // chosen profile, access mode, model or text selection.
    if name == "chat.new" && SESSION.with_borrow(|s| s.chat.open && s.chat.selected.is_none()) {
        if drawer::covering() {
            action("dismiss", None);
        }
        focus("message");
    } else {
        action(&name, None);
    }
}

pub(super) fn toggle(waiting: bool) {
    if let Some(dialog) = element("mission-search") {
        SESSION.with_borrow_mut(|s| {
            s.menu = false;
            s.waiting_only = false;
            s.offer_starters = false;
        });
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
            if document()
                .active_element()
                .is_none_or(|el| el.tag_name() == "BODY")
            {
                focus("toggle-rail");
            }
        }
    } else {
        let markup = SESSION.with_borrow_mut(|s| {
            let w = s.data.as_ref()?;
            if waiting && view::waiting_count(s, w) == 0 {
                return None;
            }
            s.waiting_only = waiting;
            s.offer_starters = !waiting
                && w.missions.is_empty()
                && view::visible_chats(s, w).next().is_none()
                && can_navigate();
            Some(view::palette(s, w).into_string())
        });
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
            SESSION.with_borrow_mut(|s| {
                s.menu = false;
                s.waiting_only = false;
                s.offer_starters = false;
            });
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
        let _ = input.remove_attribute("data-action-retired");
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
                .is_some_and(|w| view::choices(s, w).any(|t| t.id == id))
    }) {
        // Native close restores the prior draft selection before chat.open
        // captures it. The normal chat action owns access reset and readback.
        toggle(false);
        action("chat.open", Some(id));
    }
}

// Keep a folded toolbar current without recreating its focused button.
pub(super) fn decisions_changed() {
    let Some(cue) = element("chat-awaiting") else {
        return;
    };
    let count = SESSION.with_borrow(|s| s.data.as_ref().map_or(0, |w| view::waiting_count(s, w)));
    if let Some(label) = element("waiting-count") {
        label.set_text_content(Some(&count.to_string()));
    }
    let _ = cue.set_attribute("aria-label", &view::waiting_label(count));
    if count == 0 {
        let _ = cue.set_attribute("hidden", "");
    } else {
        let _ = cue.remove_attribute("hidden");
    }
    if SESSION.with_borrow(|s| s.menu && s.waiting_only) {
        refresh();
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
                title.set_text_content(Some(view::palette_title(s, w)));
            }
            if !s.waiting_only {
                let actions = view::starters(s, w).next().is_some();
                if let Some(hint) = element("palette-hint") {
                    hint.set_text_content((!actions).then_some("Title or status"));
                }
                input.set_placeholder(if actions {
                    "Find an action…"
                } else {
                    "Find a chat or mission…"
                });
            }
            if let Some(note) = element("no-matches") {
                note.set_text_content(Some(view::empty_palette(
                    s,
                    list.first_element_child().is_none(),
                )));
            }
        }
    });
    if let Some(first) = list.first_element_child() {
        let _ = first.set_attribute("aria-selected", "false");
    }
    apply(&input.value(), keep, true);
}

// T3 SidebarThreadHeader: an explicit clear affordance; don't make the
// owner select and erase the previous query to see the full list again.
pub(super) fn clear() {
    if let Some(input) = element("search").and_then(|el| el.dyn_into::<HtmlInputElement>().ok()) {
        if !input.value().is_empty() {
            input.set_value("");
            filter("");
            focus("search");
        }
    }
}

pub(super) fn filter(query: &str) {
    if let Some(button) = element("clear-switch") {
        let _ = button.toggle_attribute_with_force("hidden", query.is_empty());
    }
    apply(query, None, false);
}

fn apply(query: &str, keep: Option<(String, String)>, live: bool) {
    let query = search_key(query.trim());
    let mut row = element("matches").and_then(|e| e.first_element_child());
    let mut first = None;
    let mut matched = false;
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
            let exact = keep.is_some() && identity(&el) == keep;
            if first.is_none() || exact {
                matched |= exact;
                first = Some(el.clone());
            }
        } else if !el.has_attribute("hidden") {
            let _ = el.set_attribute("hidden", "");
        }
        row = el.next_element_sibling();
    }
    // Never move Enter to a different pending request after a resolution
    // in another window. A new query or explicit arrow chooses again.
    let waiting = SESSION.with_borrow(|s| s.waiting_only);
    // If another tab replaces the first-run actions with real threads,
    // keep Enter inert until the user chooses from the new results.
    let was_action = keep
        .as_ref()
        .is_some_and(|(kind, _)| kind == "palette.start");
    let retired = element("search").is_some_and(|el| {
        if !live {
            let _ = el.remove_attribute("data-action-retired");
        } else if was_action && !matched {
            let _ = el.set_attribute("data-action-retired", "");
        }
        el.has_attribute("data-action-retired")
    });
    let lost = live && !matched && first.is_some() && (waiting || retired);
    if lost {
        first = None;
    }
    if let Some(note) = element("no-matches") {
        if lost {
            note.set_text_content(Some(if waiting {
                "Choose a chat to review."
            } else {
                "Choose a result to open."
            }));
        } else if element("matches").is_some_and(|list| list.first_element_child().is_some()) {
            note.set_text_content(Some("No matches."));
        }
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
        toggle(false);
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
        if name != "Enter" {
            if let Some(row) = element("matches")
                .and_then(|list| list.query_selector("button:not([hidden])").ok().flatten())
            {
                if let Some(note) = element("no-matches") {
                    let _ = note.set_attribute("hidden", "");
                }
                choose(Some(&row));
            }
        }
        return;
    };
    if name == "Enter" {
        if let Some((name, id)) = identity(&active) {
            if matches!(name.as_str(), "mission" | "palette.chat" | "palette.start") {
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
