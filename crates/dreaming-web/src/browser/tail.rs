//! A local cue on this conversation's dock, not a persisted unread count.
//! The button survives a controls refresh, but not a change of conversation.
use super::*;

pub(super) fn near_end(feed: &Element) -> bool {
    feed.scroll_height() - feed.client_height() - feed.scroll_top() < 60
}

fn admitted(s: &Session) -> bool {
    s.paired
        && s.chat.open
        && !s.chat.pending
        && s.chat.error.is_none()
        && s.data.as_ref().is_some_and(|w| {
            s.chat
                .snapshot
                .as_ref()
                .is_some_and(|v| v.project_id == w.project_id)
        })
        && s.chat.thread().is_some_and(|t| {
            t.cockpit_pin.is_none()
                && !t.stopping
                && t.approval.is_none()
                && matches!(t.status.as_str(), "running" | "completed")
        })
}

fn visible() -> Option<Element> {
    element("chat-latest").filter(|button| !button.has_attribute("hidden"))
}

pub(super) fn clear() {
    if let Some(button) = visible() {
        let _ = button.set_attribute("hidden", "");
    }
}

// A scroll or resize can dismiss, never create, the cue. No layout read
// while the reader is following the live answer in the normal case.
pub(super) fn check_position() {
    if let Some(button) = visible() {
        if element("feed").is_none_or(|feed| near_end(&feed)) {
            let _ = button.set_attribute("hidden", "");
        }
    }
}

pub(super) fn updated(new_content: bool) {
    if !SESSION.with_borrow(admitted) {
        clear();
    } else if new_content {
        if let Some(button) = element("chat-latest").filter(|el| el.has_attribute("hidden")) {
            if element("feed").is_some_and(|feed| !near_end(&feed)) {
                let _ = button.remove_attribute("hidden");
            }
        }
    }
}

// This is local navigation. Never send a command, submit the draft, close
// another overlay, or move focus just because a stream changed.
pub(super) fn jump() {
    if visible().is_none()
        || drawer::covering()
        || !SESSION.with_borrow(|s| admitted(s) && !s.menu && !s.nav)
    {
        return;
    }
    clear();
    focus("feed");
    if let Some(feed) = element("feed") {
        feed.set_scroll_top(feed.scroll_height());
        chatting::reading_place_dom::explicit_position();
    }
}
