//! A local, reversible jump. The origin lives on this instance of the button:
//! replacing the controls, changing thread or losing access drops it. No path,
//! scroll target, message text or permission is taken from the provider.
use super::*;

fn target() -> Option<(Element, Element, Element)> {
    let button = element("chat-patch")?;
    let id = button.get_attribute("data-id")?;
    let (index, count) = SESSION.with_borrow(|s| {
        // A separate send may still be awaiting confirmation. This jump is
        // entirely local: only the displayed, settled transcript matters.
        if !s.paired || !s.chat.open || s.nav || s.menu {
            return None;
        }
        let thread = s.chat.thread()?;
        if thread.id != id || s.data.as_ref()?.project_id != s.chat.snapshot.as_ref()?.project_id {
            return None;
        }
        Some((thread.latest_patch()?, thread.messages.len()))
    })?;
    let history = element("chat-history")?;
    if history.child_element_count() as usize != count {
        return None;
    }
    // history_from guarantees one root per message. Never follow a CSS
    // selector constructed from a command, path, thread ID or diff text.
    let row = history.children().item(u32::try_from(index).ok()?)?;
    if !row.matches("details.tool[data-kind=diff]").ok()? {
        return None;
    }
    Some((button, element("feed")?, row))
}

const ORIGIN: &str = "data-reader-top";
const FOLDED: &str = "data-reader-folded";

fn back(button: Element, feed: Element, row: Element, top: i32) {
    if button.has_attribute(FOLDED) {
        let _ = row.remove_attribute("open");
        let _ = button.remove_attribute(FOLDED);
    }
    let _ = button.remove_attribute(ORIGIN);
    button.set_text_content(Some("Latest diff"));
    focus("chat-patch");
    feed.set_scroll_top(top);
}

/// Escape is local only when focusing the jumped-to patch or its control.
/// Never override another editor or the navigation/inspector dismissal path.
pub(super) fn escape() -> bool {
    if drawer::covering() {
        return false;
    }
    let Some((button, feed, row)) = target() else {
        return false;
    };
    let Some(top) = button.get_attribute(ORIGIN).and_then(|s| s.parse().ok()) else {
        return false;
    };
    if !document()
        .active_element()
        .is_some_and(|el| el == button || row.contains(Some(&el)))
    {
        return false;
    }
    back(button, feed, row, top);
    true
}

pub(super) fn toggle(id: Option<&str>) {
    let Some((button, feed, row)) = target() else {
        return;
    };
    if button.get_attribute("data-id").as_deref() != id {
        return;
    }
    if let Some(top) = button.get_attribute(ORIGIN).and_then(|s| s.parse().ok()) {
        return back(button, feed, row, top);
    }
    let Some(summary) = row
        .first_element_child()
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    let _ = button.set_attribute(ORIGIN, &feed.scroll_top().to_string());
    if !row.has_attribute("open") {
        let _ = button.set_attribute(FOLDED, "");
        let _ = row.set_attribute("open", "");
    }
    button.set_text_content(Some("Back · Esc"));
    let _ = summary.focus();
    let delta = row.get_bounding_client_rect().top() - feed.get_bounding_client_rect().top();
    feed.set_scroll_top(feed.scroll_top() + delta.round() as i32);
}
