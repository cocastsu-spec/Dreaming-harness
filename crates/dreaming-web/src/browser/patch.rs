//! Reversible local jumps. The origin lives only on the current control;
//! replacing the controls, changing thread or losing access drops it. No path,
//! scroll target, message text or permission is taken from the provider.
use super::*;
mod evidence;

const ORIGIN: &str = "data-reader-top";
const OFFSET: &str = "data-failure-offset";
const FOLDED: &str = "data-reader-folded";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Destination {
    Patch,
    Failure,
    CommandResult,
}
use Destination::{CommandResult, Failure, Patch};

impl Destination {
    fn id(self) -> &'static str {
        match self {
            Patch => "chat-patch",
            Failure => "chat-failure",
            CommandResult => "chat-command-result",
        }
    }

    fn target(self, offset: usize) -> Option<Target> {
        let button = element(self.id())?;
        let id = button.get_attribute("data-id")?;
        let (index, count) = SESSION.with_borrow(|s| {
            // A separate send may still be awaiting confirmation. This jump is
            // entirely local: only the displayed, settled transcript matters.
            if !s.paired || !s.chat.open || s.nav || s.menu {
                return None;
            }
            let thread = s.chat.thread()?;
            let snapshot = s.chat.snapshot.as_ref()?;
            if s.data.as_ref()?.project_id != snapshot.project_id || id.is_empty() {
                return None;
            }
            let index = match self {
                Patch if thread.id == id => thread.latest_patch()?,
                Failure
                    if thread.turn_id == id
                        && thread.approval.is_none()
                        && snapshot
                            .threads
                            .iter()
                            .filter(|t| t.id == thread.id || t.turn_id == id)
                            .count()
                            == 1 =>
                {
                    *thread.commands()?.failures.get(offset)?
                }
                CommandResult
                    if thread.turn_id == id
                        && thread.approval.is_none()
                        && !s.start_stale
                        && s.pending_revision.is_none()
                        && button.get_attribute("data-result-thread").as_deref()
                            == Some(thread.id.as_str())
                        && snapshot
                            .threads
                            .iter()
                            .filter(|t| t.id == thread.id || t.turn_id == id)
                            .count()
                            == 1 =>
                {
                    thread.commands()?.latest_result?
                }
                _ => return None,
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
            Failure | CommandResult => "details.tool[data-kind=result]",
        };
        if !row.matches(selector).ok()? {
            return None;
        }
        Some(Target {
            kind: self,
            offset,
            button,
            feed: element("feed")?,
            row,
        })
    }
}

struct Target {
    kind: Destination,
    offset: usize,
    button: Element,
    feed: Element,
    row: Element,
}

impl Target {
    fn restore(&self) {
        clear_origin();
        if self.kind == Patch {
            evidence::restore_patch(self);
        }
        if self.button.has_attribute(FOLDED) {
            let _ = self.row.remove_attribute("open");
            let _ = self.button.remove_attribute(FOLDED);
        }
        let _ = self.button.remove_attribute(ORIGIN);
        let _ = self.button.remove_attribute(OFFSET);
        self.button.set_text_content(Some(match self.kind {
            Patch => "Latest diff",
            Failure => "Show last failure",
            CommandResult => "Show latest result",
        }));
    }

    fn back(&self, top: i32) {
        let origin = evidence::return_focus(self).unwrap_or(self.kind.id());
        self.restore();
        show_draft();
        focus(origin);
        self.feed.set_scroll_top(top);
    }
}

fn current() -> Option<(Target, i32)> {
    for kind in [Patch, Failure, CommandResult] {
        if let Some(button) = element(kind.id()).filter(|b| b.has_attribute(ORIGIN)) {
            let top = button.get_attribute(ORIGIN)?.parse().ok()?;
            let offset = match kind {
                Patch | CommandResult => 0,
                Failure => button.get_attribute(OFFSET)?.parse().ok()?,
            };
            let target = kind.target(offset)?;
            return evidence::current_matches(&target).then_some((target, top));
        }
    }
    None
}

// This opt-in lives on one settled patch control, never on the session.
// Replacing the controls (grant, new turn, project or navigation) restores
// composition automatically. The live textarea and its selection stay intact.
pub(super) fn reviewing() -> bool {
    element("chat-review")
        .and_then(|button| button.get_attribute("aria-expanded"))
        .as_deref()
        == Some("false")
}

fn show_draft() {
    if let Some(button) = element("chat-review").filter(|_| reviewing()) {
        let _ = button.set_attribute("aria-expanded", "true");
        button.set_text_content(Some("Focus review"));
    }
}

pub(super) fn review(id: Option<&str>) {
    let Some(button) = element("chat-review") else {
        return;
    };
    if id.is_none() || button.get_attribute("data-id").as_deref() != id || drawer::covering() {
        return;
    }
    if reviewing() {
        show_draft();
        focus("message");
    } else if SESSION.with_borrow(|s| {
        !s.chat.pending
            && s.chat.selected.as_deref() == id
            && s.chat
                .thread()
                .is_some_and(|t| t.status == "completed" && t.approval.is_none())
    }) && Patch.target(0).is_some()
    {
        let _ = button.set_attribute("aria-expanded", "false");
        button.set_text_content(Some("Show draft"));
    }
}

/// Never take Escape from another editor, modal, inspector or navigation.
pub(super) fn escape() -> bool {
    if drawer::covering() || SESSION.with_borrow(|s| s.nav || s.menu) {
        return false;
    }
    let Some(active) = document().active_element() else {
        return false;
    };
    if let Some((target, top)) = current() {
        if active == target.button || target.row.contains(Some(&active)) {
            target.back(top);
            return true;
        }
    }
    if reviewing()
        && (active.id() == "chat-review" || active.closest("#feed").ok().flatten().is_some())
    {
        show_draft();
        focus("message");
        return true;
    }
    false
}

// The extra label exists only for the explicit jump. Keep one direct
// child per history row and never derive markup or a target from output.
pub(super) fn clear_origin() {
    evidence::clear();
    for id in ["failure-origin", "failure-nav"] {
        if let Some(origin) = element(id) {
            origin.remove();
        }
    }
}

pub(super) fn toggle(kind: Destination, id: Option<&str>) {
    if kind == Patch && evidence::click(id) {
        return;
    }
    let Some(target) = kind.target(0) else { return };
    if target.button.get_attribute("data-id").as_deref() != id || drawer::covering() {
        return;
    }
    if let Some((prior, top)) = current() {
        if prior.kind == kind {
            return prior.back(top);
        }
        target.show(Some(prior), top);
    } else {
        target.show(None, target.feed.scroll_top());
    }
}

// The transient controls belong to the actual open result, not to the
// composer. Resolve the turn, both positions and the row again on each
// step. Never use the text printed by a tool as a target.
pub(super) fn step(id: Option<&str>, older: bool) {
    let Some((prior, top)) = current() else {
        return;
    };
    if prior.kind != Failure
        || drawer::covering()
        || prior.button.get_attribute("data-id").as_deref() != id
        || !prior.row.has_attribute("open")
        || !element("failure-nav").is_some_and(|nav| prior.row.contains(Some(&nav)))
    {
        return;
    }
    let offset = if older {
        prior.offset.checked_add(1)
    } else {
        prior.offset.checked_sub(1)
    };
    if let Some(target) = offset.and_then(|offset| Failure.target(offset)) {
        target.show(Some(prior), top);
    }
}

impl Target {
    fn show(&self, prior: Option<Target>, origin: i32) {
        self.show_at(prior, origin, None);
    }

    fn show_at(&self, prior: Option<Target>, origin: i32, file: Option<&Element>) {
        let focus_row = file.unwrap_or(&self.row);
        let Some(summary) = focus_row
            .first_element_child()
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        else {
            return;
        };
        let reading = if self.kind == Failure {
            let Some(html) = SESSION.with_borrow(|s| s.chat.thread()?.failure_review(self.offset))
            else {
                return;
            };
            Some(html.into_string())
        } else {
            None
        };
        // The first reading position remains the return destination
        // across every failure and diff hop.
        if let Some(previous) = prior {
            previous.restore();
        }
        let _ = self.button.set_attribute(ORIGIN, &origin.to_string());
        if !self.row.has_attribute("open") {
            let _ = self.button.set_attribute(FOLDED, "");
            let _ = self.row.set_attribute("open", "");
        }
        if let Some(html) = reading {
            let _ = self.button.set_attribute(OFFSET, &self.offset.to_string());
            let _ = summary.insert_adjacent_html("afterend", &html);
        }
        if self.kind == Failure {
            evidence::show_failure(self);
        }
        if let Some(file) = file {
            evidence::open_file(file);
        }
        self.button.set_text_content(Some("Back · Esc"));
        let _ = summary.focus();
        let delta =
            focus_row.get_bounding_client_rect().top() - self.feed.get_bounding_client_rect().top();
        self.feed.set_scroll_top(
            self.feed
                .scroll_top()
                .saturating_add(scroll_units(&self.feed, delta)),
        );
    }
}
