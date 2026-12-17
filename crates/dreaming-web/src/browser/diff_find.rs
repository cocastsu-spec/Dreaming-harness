//! A local view of one reported patch. Query, disclosure and focus state
//! belong to its DOM subtree, never to an active project or provider request.
use super::*;

const PATCH: &str = "#chat-history > details[data-kind=diff][open]";
const ROWS: &str = ":scope > .diff-file:not([hidden]) > summary";
const CURRENT: &str = "data-diff-current";

fn current(root: &Element) -> Option<Element> {
    root.query_selector(":scope > .diff-file > summary[data-diff-current]")
        .ok()?
}

fn focus(root: &Element, summary: &HtmlElement) -> Option<()> {
    if let Some(current) = current(root) {
        current.remove_attribute(CURRENT).ok()?;
    }
    summary.set_attribute(CURRENT, "").ok()?;
    summary.focus().ok()
}

fn filter(root: &Element, field: &HtmlInputElement) -> Option<()> {
    // Match only the visible, validated names, not source lines or output.
    // No path or query ever becomes a selector, URL or HTML.
    let query = field.value().to_lowercase();
    let files = root.query_selector_all(":scope > .diff-file").ok()?;
    let total = files.length();
    let mut matches = 0;
    for index in 0..total {
        let row = files.item(index)?.dyn_into::<HtmlElement>().ok()?;
        let name = row.query_selector("summary bdi").ok()??.text_content()?;
        let show = query.is_empty() || name.to_lowercase().contains(&query);
        if row.hidden() == show {
            row.set_hidden(!show);
        }
        matches += u32::from(show);
    }
    let count = if query.is_empty() {
        format!("{total} files")
    } else if matches == 0 {
        "No matches".into()
    } else {
        format!("{matches} of {total}")
    };
    root.query_selector(".diff-find output")
        .ok()??
        .set_text_content(Some(&count));
    let buttons = root
        .query_selector_all(":scope > .diff-find .diff-nav button")
        .ok()?;
    for i in 0..buttons.length() {
        let button = buttons.item(i)?.dyn_into::<HtmlElement>().ok()?;
        if matches == 0 {
            button.set_attribute("disabled", "").ok()?;
        } else {
            button.remove_attribute("disabled").ok()?;
        }
    }
    Some(())
}

pub(super) fn input(target: &Element) {
    if let (Ok(Some(root)), Some(field)) = (target.closest(PATCH), target.dyn_ref()) {
        filter(&root, field);
    }
}

pub(super) fn click(target: &Element) -> bool {
    fn reveal(target: &Element) -> Option<()> {
        let button = target.closest("button[data-diff-step]").ok()??;
        let root = button.closest(PATCH).ok()??;
        if button.closest(".diff-nav").ok()?.is_none() || button.has_attribute("disabled") {
            return None;
        }
        let backward = match button.get_attribute("data-diff-step")?.as_str() {
            "previous" => true,
            "next" => false,
            _ => return None,
        };
        let rows = root.query_selector_all(ROWS).ok()?;
        let count = rows.length();
        if count == 0 {
            return None;
        }
        let index = current(&root).and_then(|current| {
            (0..count).find(|&i| rows.item(i).is_some_and(|n| n == *current.as_ref()))
        });
        let next = match (index, backward) {
            (Some(i), true) => (i + count - 1) % count,
            (Some(i), false) => (i + 1) % count,
            (None, true) => count - 1,
            (None, false) => 0,
        };
        let summary = rows.item(next)?.dyn_into::<HtmlElement>().ok()?;
        summary.parent_element()?.set_attribute("open", "").ok()?;
        focus(&root, &summary)
    }
    reveal(target).is_some()
}

pub(super) fn key(key: &KeyboardEvent) -> bool {
    if key.ctrl_key() || key.meta_key() || key.alt_key() {
        return false;
    }
    let name = key.key();
    if !matches!(name.as_str(), "Enter" | "Escape" | "ArrowDown" | "ArrowUp")
        || (key.shift_key() && name != "Enter")
    {
        return false;
    }
    handle(&name, key.shift_key()).is_some()
}

fn handle(key: &str, shift: bool) -> Option<()> {
    let active = document().active_element()?;
    let root = active.closest(PATCH).ok()??;
    let field = root
        .query_selector(":scope > .diff-find input")
        .ok()??
        .dyn_into::<HtmlInputElement>()
        .ok()?;
    let typing = active == *field.as_ref();
    if key == "Escape" {
        if field.value().is_empty() {
            return None; // Leave Latest diff → Back and inspector dismissal intact.
        }
        if typing {
            field.set_value("");
            return filter(&root, &field);
        }
        field.focus().ok()?;
        field.select();
        return Some(());
    }
    if !typing && (key == "Enter" || !active.matches(".diff-file > summary").ok()?) {
        return None; // Preserve native summary activation and scrolling in code.
    }
    let rows = root.query_selector_all(ROWS).ok()?;
    let count = rows.length();
    if count == 0 {
        return Some(());
    }
    let backward = key == "ArrowUp" || shift;
    let next = if typing {
        if backward {
            count - 1
        } else {
            0
        }
    } else {
        let index = (0..count).find(|&i| rows.item(i).is_some_and(|n| n == *active.as_ref()))?;
        (index + if backward { count - 1 } else { 1 }) % count
    };
    let summary = rows.item(next)?.dyn_into::<HtmlElement>().ok()?;
    if key == "Enter" {
        summary.parent_element()?.set_attribute("open", "").ok()?;
    }
    focus(&root, &summary)
}
