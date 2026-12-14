//! Reversible local jumps. The origin lives only on the current control;
//! replacing the controls, changing thread or losing access drops it. No path,
//! scroll target, message text or permission is taken from the provider.
use super::*;

const ORIGIN: &str = "data-reader-top";
const FOLDED: &str = "data-reader-folded";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Destination {
    Patch,
    Failure,
}
use Destination::{Failure, Patch};

impl Destination {
    fn id(self) -> &'static str {
        match self {
            Patch => "chat-patch",
            Failure => "chat-failure",
        }
    }

    fn target(self) -> Option<Target> {
        let button = element(self.id())?;
        let id = button.get_attribute("data-id")?;
        let (index, count) = SESSION.with_borrow(|s| {
            // A separate send may still be awaiting confirmation. This jump is
            // entirely local: only the displayed, settled transcript matters.
            if !s.paired || !s.chat.open || s.nav || s.menu {
                return None;
            }
            let thread = s.chat.thread()?;
            if thread.id != id
                || s.data.as_ref()?.project_id != s.chat.snapshot.as_ref()?.project_id
            {
                return None;
            }
            let index = match self {
                Patch => thread.latest_patch()?,
                Failure => thread.commands()?.last_failure?,
            };
            Some((index, thread.messages.len()))
        })?;
        let history = element("chat-history")?;
        if history.child_element_count() as usize != count {
            return None;
        }
        // history_from guarantees one root per message. Never follow a CSS
        // selector constructed from a command, path, thread ID or diff text.
        let row = history.children().item(u32::try_from(index).ok()?)?;
        let selector = match self {
            Patch => "details.tool[data-kind=diff]",
            Failure => "details.tool[data-kind=result]",
        };
        if !row.matches(selector).ok()? {
            return None;
        }
        Some(Target {
            kind: self,
            button,
            feed: element("feed")?,
            row,
        })
    }
}

struct Target {
    kind: Destination,
    button: Element,
    feed: Element,
    row: Element,
}

impl Target {
    fn restore(&self) {
        if self.button.has_attribute(FOLDED) {
            let _ = self.row.remove_attribute("open");
            let _ = self.button.remove_attribute(FOLDED);
        }
        let _ = self.button.remove_attribute(ORIGIN);
        self.button.set_text_content(Some(match self.kind {
            Patch => "Latest diff",
            Failure => "Show last failure",
        }));
    }

    fn back(&self, top: i32) {
        self.restore();
        focus(self.kind.id());
        self.feed.set_scroll_top(top);
    }
}

fn current() -> Option<(Target, i32)> {
    for kind in [Patch, Failure] {
        if let Some(top) = element(kind.id()).and_then(|button| button.get_attribute(ORIGIN)) {
            return Some((kind.target()?, top.parse().ok()?));
        }
    }
    None
}

/// Escape is local only when focusing the jumped-to row or its control.
/// Never override another editor or the navigation/inspector dismissal path.
pub(super) fn escape() -> bool {
    if drawer::covering() {
        return false;
    }
    let Some((target, top)) = current() else {
        return false;
    };
    if !document()
        .active_element()
        .is_some_and(|el| el == target.button || target.row.contains(Some(&el)))
    {
        return false;
    }
    target.back(top);
    true
}

pub(super) fn toggle(kind: Destination, id: Option<&str>) {
    let Some(target) = kind.target() else {
        return;
    };
    if target.button.get_attribute("data-id").as_deref() != id {
        return;
    }
    let Some(summary) = target
        .row
        .first_element_child()
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    let origin = if let Some((prior, top)) = current() {
        if prior.kind == kind {
            return prior.back(top);
        }
        // Move directly between the two targets. The first reading position
        // remains the user's destination, without a transient focus bounce.
        prior.restore();
        top
    } else {
        target.feed.scroll_top()
    };
    let _ = target.button.set_attribute(ORIGIN, &origin.to_string());
    if !target.row.has_attribute("open") {
        let _ = target.button.set_attribute(FOLDED, "");
        let _ = target.row.set_attribute("open", "");
    }
    target.button.set_text_content(Some("Back · Esc"));
    let _ = summary.focus();
    let delta =
        target.row.get_bounding_client_rect().top() - target.feed.get_bounding_client_rect().top();
    target
        .feed
        .set_scroll_top(target.feed.scroll_top() + delta.round() as i32);
}
