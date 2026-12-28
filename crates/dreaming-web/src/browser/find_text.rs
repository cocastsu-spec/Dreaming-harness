//! Find one exact, literal match in this direct transcript's text nodes.
//! No hidden receipts, prompts, drafts, network requests or persisted query.
use super::*;
use crate::view::icon;
use maud::html;

mod anchor;
pub(super) mod quote;
pub(super) use quote::dismiss as cancel_quote;

const PANEL: &str = "thread-search";
const QUERY: &str = "thread-query";

fn available() -> bool {
    !drawer::covering()
        && SESSION.with_borrow(|s| {
            s.paired
                && !s.menu
                && !s.nav
                && s.data
                    .as_ref()
                    .is_some_and(|w| chat::find::allowed(&s.chat, w))
        })
}

fn clear_hit() {
    if let Some(p) = element("thread-hit").and_then(|e| e.closest("#chat-history p").ok().flatten())
    {
        p.set_text_content(p.text_content().as_deref());
    }
}

// Discard before any new turn or identity change. Automatic teardown
// cannot move the current view or focus the outgoing owner's controls.
pub(super) fn retire() {
    let _ = detach();
}

fn detach() -> Option<anchor::Point> {
    cancel_quote();
    let mut point = None;
    if let Some(panel) = element(PANEL) {
        clear_hit();
        point = anchor::take();
        if let Some(help) = panel
            .previous_element_sibling()
            .filter(|el| el.id() == "thread-quote-limit")
        {
            help.remove();
        }
        panel.remove();
        chatting::sync_reader();
        if let Some(b) = element("thread-find") {
            let _ = b.set_attribute("aria-expanded", "false");
            let _ = b.remove_attribute("aria-controls");
        }
    }
    point
}

fn close() -> Option<()> {
    let panel = element(PANEL)?;
    let origin = panel.get_attribute("data-origin")?;
    let scroll = panel.get_attribute("data-scroll")?.parse::<i32>().ok()?;
    let point = detach();
    focus(if origin == "feed" {
        "feed"
    } else {
        "thread-find"
    });
    let feed = element("feed")?;
    let target = point
        .and_then(|point| point.destination(&feed))
        .unwrap_or(scroll);
    feed.set_scroll_top(target);
    Some(())
}

fn open() -> Option<()> {
    if !available() {
        return None;
    }
    let feed = element("feed")?;
    if element(PANEL).is_none() {
        let button = element("thread-find")?;
        let origin = if document().active_element().as_ref() == Some(&feed) {
            "feed"
        } else {
            "thread-find"
        };
        let point = anchor::capture(&feed);
        let can_quote = insert::may_quote();
        let hint = if can_quote {
            "Find in chat or quote an answer line"
        } else {
            "Find in chat"
        };
        let guidance = "User messages and answers. Enter for next, Shift+Enter for previous. Escape returns to your place.";
        let limit = "Quote requires an eligible answer line (at most 2,048 UTF-8 bytes).";
        let description = if can_quote {
            format!("{guidance} {limit}")
        } else {
            guidance.to_owned()
        };
        let markup = html! {
            // A separate line preserves the controls row at narrow widths.
            @if can_quote {
                p #thread-quote-limit.meta { (limit) }
            }
            div #thread-search role="search" aria-label="Conversation text" data-origin=(origin) data-scroll=(feed.scroll_top()) {
                input #thread-query type="text" autocomplete="off" maxlength="200" spellcheck="false"
                    placeholder=(hint) aria-label="Find in chat" aria-description=(description);
                output #thread-count aria-label="Matches" {}
                button type="button" data-action="chat.before" disabled title="Previous match (Shift+Enter)" aria-label="Previous match" { (icon("M5 15l7-7 7 7")) }
                button type="button" data-action="chat.after" disabled title="Next match (Enter)" aria-label="Next match" { (icon("M5 9l7 7 7-7")) }
                button #thread-quote type="button" data-action="quote.open" aria-label="Quote matching line"
                    title="Quote matching line" aria-haspopup="dialog" hidden {
                    (icon("M10 6l-6 6 6 6M4 12h10a6 6 0 0 1 6 6")) span { "Quote" }
                }
                button type="button" data-action="chat.close-find" title="Return to reading position (Esc)" aria-label="Close search and return" { (icon("M6 6l12 12M6 18 18 6")) }
            }
        };
        feed.insert_adjacent_html("beforebegin", &markup.into_string())
            .ok()?;
        if let Some(point) = point {
            point.mark();
        }
        chatting::sync_reader();
        button.set_attribute("aria-controls", PANEL).ok()?;
        button.set_attribute("aria-expanded", "true").ok()?;
    }
    focus(QUERY);
    element(QUERY)?
        .dyn_into::<HtmlInputElement>()
        .ok()?
        .select();
    Some(())
}

fn reveal(p: &Element, text: &str, (a, b): (usize, usize)) -> Option<()> {
    let hit = document().create_element("mark").ok()?;
    hit.set_id("thread-hit");
    hit.set_text_content(Some(&text[a..b]));
    let span = document().create_element("span").ok()?;
    span.set_text_content(Some(&text[..a]));
    span.append_child(&hit).ok()?;
    span.insert_adjacent_text("beforeend", &text[b..]).ok()?;
    p.replace_children_with_node_1(&span);
    bring_hit_into_view(&hit)
}

fn bring_hit_into_view(hit: &Element) -> Option<()> {
    // Only move the feed. scrollIntoView also moves ancestor drawers.
    let feed = element("feed")?;
    let bounds = feed.get_bounding_client_rect();
    let pos = hit.get_bounding_client_rect();
    if pos.top() < bounds.top() || pos.bottom() > bounds.bottom() {
        let delta = pos.top() - bounds.top() - (bounds.height() - pos.height()).max(0.) / 2.;
        feed.set_scroll_top(feed.scroll_top().saturating_add(scroll_units(&feed, delta)));
    }
    Some(())
}

fn search(step: i32) -> Option<()> {
    let panel = element(PANEL)?;
    if !available() {
        return None;
    }
    let value = element(QUERY)?.dyn_into::<HtmlInputElement>().ok()?.value();
    let needle = if value.trim().is_empty() {
        String::new()
    } else {
        chat::find::fold(&value)
    };
    let number = |name: &str| {
        panel
            .get_attribute(name)
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or_default()
    };
    let count = number("data-total");
    let next = if count <= 0 || step == 0 {
        0
    } else {
        (number("data-current") + step).rem_euclid(count) as usize
    };
    // Read visibility before clearing the old mark. Reading offsetHeight on a
    // just-cleared paragraph would lay out the entire long answer twice.
    let mut visible = Vec::new();
    if !needle.is_empty() {
        // history_from renders plain, escaped text only in these two paragraphs.
        let rows = element("chat-history")?
            .query_selector_all(":scope > p.objective,:scope > .answer > p")
            .ok()?;
        for i in 0..rows.length() {
            let p = rows.item(i)?.dyn_into::<HtmlElement>().ok()?;
            if p.offset_height() != 0 {
                visible.push(p);
            }
        }
    }
    clear_hit();
    let mut total = 0;
    let mut selected = None;
    for p in visible {
        if p.child_element_count() != 0 {
            continue;
        }
        let txt = p.text_content()?;
        let (n, span) =
            chat::find::locate(&txt, &needle, next.checked_sub(total).unwrap_or(usize::MAX));
        if let Some(span) = span {
            selected = Some((p, txt, span));
        }
        total += n;
    }
    panel.set_attribute("data-total", &total.to_string()).ok()?;
    panel
        .set_attribute("data-current", &next.to_string())
        .ok()?;
    let label = if needle.is_empty() {
        String::new()
    } else if total == 0 {
        "0/0".into()
    } else {
        format!("{}/{total}", next + 1)
    };
    element("thread-count")?.set_text_content(Some(&label));
    for name in ["chat.before", "chat.after"] {
        let b = panel
            .query_selector(&format!("button[data-action='{name}']"))
            .ok()??;
        if total == 0 {
            b.set_attribute("disabled", "").ok()?;
        } else {
            b.remove_attribute("disabled").ok()?;
        }
    }
    quote::offer(
        selected
            .as_ref()
            .map(|(p, text, span)| (p.as_ref(), text.as_str(), *span)),
    );
    if let Some((p, text, span)) = selected {
        reveal(&p, &text, span)?;
    }
    Some(())
}

pub(super) fn action(name: &str) {
    match name {
        "chat.find" if element(PANEL).is_none() => open(),
        "chat.find" | "chat.close-find" => close(),
        "chat.before" => search(-1),
        "chat.after" => search(1),
        _ => search(0),
    };
}

pub(super) fn key(key: &KeyboardEvent) -> bool {
    if key.alt_key() || !matches!(key.key().as_str(), "f" | "F" | "Enter" | "Escape") {
        return false;
    }
    let Some(active) = document().active_element() else {
        return false;
    };
    if key.ctrl_key() || key.meta_key() {
        return !key.shift_key()
            && key.key().eq_ignore_ascii_case("f")
            && matches!(active.id().as_str(), "thread-find" | "feed" | QUERY)
            && open().is_some();
    }
    if key.key() == "Enter" && active.id() == QUERY {
        let _ = search(if key.shift_key() { -1 } else { 1 });
        return true;
    }
    key.key() == "Escape"
        && active.closest("#thread-search").ok().flatten().is_some()
        && close().is_some()
}
