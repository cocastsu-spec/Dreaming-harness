//! Reversible local jumps. The origin lives only on the current control;
//! replacing the controls, changing thread or losing access drops it. No path,
//! scroll target, message text or permission is taken from the provider.
use super::*;
use std::rc::Rc;
mod evidence;

const ORIGIN: &str = "data-reader-top";
const OFFSET: &str = "data-failure-offset";
const RESULT_OFFSET: &str = "data-result-offset";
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
        let (index, count, result_raw) = SESSION.with_borrow(|s| {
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
                    if offset == 0 {
                        thread.commands()?.latest_result?
                    } else {
                        thread.complete_results()?.0.get(offset)?.0
                    }
                }
                _ => return None,
            };
            let result_raw = (self == CommandResult)
                .then(|| Rc::clone(&thread.messages[index].text));
            Some((index, thread.messages.len(), result_raw))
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
        if let Some(raw) = result_raw {
            // Check the exact owned code body, not its clipped summary.
            // HTML normalizes CR/CRLF; use the same one-way comparison
            // already used for the verified visible assistant line.
            let bodies = row.query_selector_all(":scope > code").ok()?;
            if bodies.length() != 1 || !chat::insert::same_answer(
                raw.strip_prefix("Result\n")?, &bodies.item(0)?.text_content()?
            ) {
                return None;
            }
        }
        Some(Target {
            kind: self,
            offset,
            index,
            button,
            feed: element("feed")?,
            row,
        })
    }
}

struct Target {
    kind: Destination,
    offset: usize,
    index: usize,
    button: Element,
    feed: Element,
    row: Element,
}

// One ephemeral reading set; the original turn's Rc bodies are shared,
// never copied. Tainted/replaced or same-project ABA state cannot retarget
// a Previous/Next control to a newly loaded receipt.
struct ResultBrowse {
    pairing: u32,
    navigation: u32,
    revision: u64,
    project: String,
    thread: String,
    turn: String,
    rows: Vec<(usize, usize, Rc<String>)>,
    omitted: usize,
    offset: usize,
    button: Element,
    row: Element,
    nav: Option<Element>,
}
thread_local! {
    static RESULT_BROWSE: RefCell<Option<ResultBrowse>> = const { RefCell::new(None) };
}

fn unique_result_element(id: &str) -> Option<Element> {
    let nodes = document().query_selector_all(&format!("#{id}")).ok()?;
    if nodes.length() != 1 { return None; }
    let node=nodes.item(0)?.dyn_into::<Element>().ok()?;
    node.is_connected().then_some(node)
}

impl ResultBrowse {
    fn capture(target: &Target) -> Option<(Self,String)> {
        if target.kind != CommandResult
            || unique_result_element("chat-command-result").as_ref()!=Some(&target.button)
            || target.button.parent_element()!=unique_result_element("command-report")
        { return None; }
        SESSION.with_borrow(|s| {
            let w=s.data.as_ref()?;
            let thread=s.chat.thread()?;
            if !s.paired || !s.ready || !s.chat.open || s.start_stale || s.pending_revision.is_some()
                || s.chat.error.is_some() || s.chat.pending || s.nav || s.menu
                || chatting::role_transport_busy()
                || s.chat.snapshot.as_ref()?.project_id != w.project_id
            {
                return None;
            }
            let (rows,omitted)=thread.complete_results()?;
            if rows.get(target.offset)?.0 != target.index { return None; }
            let markup=thread.complete_result_controls(target.offset,&rows,omitted)?.into_string();
            Some((Self {
                pairing:PAIRING.get(), navigation:NAVIGATION.get(), revision:w.revision,
                project:w.project_id.clone(), thread:thread.id.clone(), turn:thread.turn_id.clone(),
                rows, omitted, offset:target.offset, button:target.button.clone(), row:target.row.clone(),
                nav:None,
            },markup))
        })
    }

    fn matches(&self, target: &Target) -> bool {
        target.kind==CommandResult && target.offset==self.offset
            && self.button==target.button && self.row==target.row
            && PAIRING.get()==self.pairing && NAVIGATION.get()==self.navigation
            && SESSION.with_borrow(|s| {
                s.paired && s.ready && s.chat.open && !s.start_stale
                    && s.pending_revision.is_none() && s.chat.error.is_none() && !s.chat.pending && !s.nav && !s.menu
                    && !chatting::role_transport_busy()
                    && s.data.as_ref().is_some_and(|w| w.project_id==self.project && w.revision==self.revision)
                    && s.chat.snapshot.as_ref().is_some_and(|w| w.project_id==self.project)
                    && s.chat.thread().is_some_and(|t| {
                        t.complete_results_match(&self.thread,&self.turn,&self.rows,self.omitted)
                    })
            })
    }

    fn owned_nav(&self, target: &Target) -> Option<Element> {
        let report=unique_result_element("command-report")?;
        let nav=unique_result_element("command-result-nav")?;
        (self.nav.as_ref()==Some(&nav) && nav.parent_element().as_ref()==Some(&report)
            && target.button.parent_element().as_ref()==Some(&report)
            && self.matches(target)).then_some(nav)
    }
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
        let _ = self.button.remove_attribute(RESULT_OFFSET);
        self.button.set_text_content(Some(match self.kind {
            Patch => "Latest diff",
            Failure => "Show last failure",
            CommandResult => chat::Thread::LATEST_RESULT_CAPTION,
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
                Patch => 0,
                Failure => button.get_attribute(OFFSET)?.parse().ok()?,
                CommandResult => match button.get_attribute(RESULT_OFFSET) {
                    None => 0,
                    Some(raw) => {
                        let value:usize=raw.parse().ok()?;
                        if value.to_string()!=raw || !RESULT_BROWSE.with_borrow(|slot| {
                            slot.as_ref().map_or(value==0,|proof| proof.offset==value && proof.button==button)
                        }) {return None;}
                        value
                    }
                },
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
        let browse = target.kind==CommandResult && RESULT_BROWSE.with_borrow(|slot| {
            slot.as_ref().and_then(|proof| proof.owned_nav(&target))
                .is_some_and(|nav| nav.contains(Some(&active)))
        });
        if active == target.button || target.row.contains(Some(&active)) || browse {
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
    retire_result_browse();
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

// Release private Rc witnesses on intentional navigation or detached
// remount, not merely when another evidence jump is requested.
pub(super) fn retire_result_browse() {
    RESULT_BROWSE.take();
    if let Some(nav)=element("command-result-nav") { nav.remove(); }
}

fn reset_result_button(button: &Element) {
    let _ = button.remove_attribute(RESULT_OFFSET);
    let _ = button.remove_attribute(ORIGIN);
    let _ = button.remove_attribute(FOLDED);
    button.set_text_content(Some(chat::Thread::LATEST_RESULT_CAPTION));
}

// A corrected settled turn can keep all message roles and the old report,
// while the latest raw receipt becomes unavailable (or complete again).
// Reconcile only this exact direct child; never replace the composer or a
// failure control, move focus/scroll, or derive targets from raw text.
fn reconcile_result_opener(marker: &Element) -> Option<()> {
    let report = unique_result_element("command-report")?;
    let nodes = document().query_selector_all(
        "#chat-command-result, #chat-command-result-unavailable"
    ).ok()?;
    if nodes.length() != 1
        || &nodes.item(0)?.dyn_into::<Element>().ok()? != marker
        || marker.parent_element().as_ref() != Some(&report)
    {
        return None;
    }
    let was_complete = marker.id() == "chat-command-result";
    if was_complete {
        if marker.tag_name() != "BUTTON"
            || marker.get_attribute("type").as_deref() != Some("button")
            || marker.get_attribute("data-action").as_deref() != Some("chat.command-result")
        {
            return None;
        }
    } else if marker.tag_name() != "SPAN" || marker.has_attribute("data-action") {
        return None;
    }
    let (complete, markup) = SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        let snapshot = s.chat.snapshot.as_ref()?;
        let thread = s.chat.thread()?;
        if !s.paired || !s.chat.open || s.chat.error.is_some()
            || w.project_id != snapshot.project_id || thread.id.is_empty()
            || thread.turn_id.is_empty() || thread.approval.is_some()
            || marker.get_attribute("data-result-thread").as_deref() != Some(thread.id.as_str())
            || marker.get_attribute("data-id").as_deref() != Some(thread.turn_id.as_str())
            || snapshot.threads.iter().filter(|t| t.id == thread.id || t.turn_id == thread.turn_id)
                .count() != 1
        {
            return None;
        }
        let report = thread.commands();
        let complete = report.as_ref().is_some_and(|r| r.latest_result.is_some());
        Some((complete, (complete != was_complete).then(||
            thread.latest_result_opener(report.as_ref()).into_string())))
    })?;
    // Drop only this opener's transient browse proof, not an unrelated
    // failure or diff navigation. An old disclosure is left where it was.
    if RESULT_BROWSE.with_borrow(|slot| slot.as_ref().is_some_and(|p| &p.button == marker)) {
        if let Some(proof) = RESULT_BROWSE.take() {
            if let Some(nav) = proof.nav { nav.remove(); }
        }
    }
    if let Some(markup) = markup {
        let inserted = marker.insert_adjacent_html("beforebegin", &markup).is_ok();
        // A failed DOM insertion must not leave a known-invalid action.
        if inserted || !complete { marker.remove(); }
        if !inserted { return None; }
    } else if complete && (marker.has_attribute(ORIGIN) || marker.has_attribute(RESULT_OFFSET)
        || marker.has_attribute(FOLDED)) {
        reset_result_button(marker);
    }
    Some(())
}

pub(super) fn reconcile_latest_result() {
    let marker = element("chat-command-result")
        .or_else(|| element("chat-command-result-unavailable"));
    if let Some(marker) = marker {
        let _ = reconcile_result_opener(&marker);
    }
}

pub(super) fn retire_detached_result_browse() {
    let stale=RESULT_BROWSE.with_borrow(|slot| slot.as_ref().is_some_and(|p| {
        !p.button.is_connected() || !p.row.is_connected()
            || p.nav.as_ref().is_some_and(|nav| !nav.is_connected())
            || PAIRING.get()!=p.pairing || NAVIGATION.get()!=p.navigation
            || !current().is_some_and(|(target,_)| p.matches(&target))
    }));
    if stale {
        if let Some(proof)=RESULT_BROWSE.take() {
            // A partial readback may keep the old control but replace its
            // receipt. Retire its stale Back marker without jumping the
            // reader, closing another disclosure or touching the draft.
            if proof.button.is_connected() {
                // Menus/busy/navigation may retire a browse without changing
                // the accepted raw receipt. Reconcile its current opener
                // against the accepted model, not against transient focus.
                let same_scope = SESSION.with_borrow(|s| {
                    s.data.as_ref().is_some_and(|w| w.project_id == proof.project)
                        && s.chat.thread().is_some_and(|t| t.id == proof.thread && t.turn_id == proof.turn)
                });
                if !same_scope || reconcile_result_opener(&proof.button).is_none() {
                    reset_result_button(&proof.button);
                }
            }
            if let Some(nav)=proof.nav { nav.remove(); }
        }
    }
}

// The two local browse controls are in the existing command report so
// the retained receipt body stays untouched. Recheck the complete set,
// current turn, current native DOM and the exact live control each time.
pub(super) fn step_result(id: Option<&str>, older: bool) {
    let Some((prior, top)) = current() else { return; };
    if prior.kind != CommandResult || drawer::covering()
        || !prior.row.has_attribute("open") || prior.button.get_attribute("data-id").as_deref()!=id
    {
        return;
    }
    let offset=if older { prior.offset.checked_add(1) } else { prior.offset.checked_sub(1) };
    let Some(offset)=offset else {return;};
    let admitted=RESULT_BROWSE.with_borrow(|slot| {
        let proof=slot.as_ref()?;
        let nav=proof.owned_nav(&prior)?;
        // A current sibling control is required; no arbitrary DOM ID,
        // provider output, or stale hidden button chooses a receipt.
        let name=if older {"command-result-previous"} else {"command-result-next"};
        let control=unique_result_element(name)?;
        if control.parent_element().as_ref()!=Some(&nav) || control.has_attribute("disabled")
            || control.get_attribute("data-id").as_deref()!=id
            || control.get_attribute("data-action").as_deref()!=Some(if older {"chat.previous-result"} else {"chat.next-result"})
            || document().active_element().as_ref()!=Some(&control)
        { return None; }
        Some(proof.rows.get(offset)?.0)
    });
    if let Some(target)=admitted.and_then(|index| CommandResult.target(offset)
        .filter(|target| target.index==index)) {
        target.show(Some(prior),top);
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
        let browse = ResultBrowse::capture(self);
        if self.kind==CommandResult && self.offset!=0 && browse.is_none() {
            return;
        }
        // The first reading position remains the return destination
        // across every failure, result and diff hop.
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
        } else if self.kind == CommandResult {
            let _ = self.button.set_attribute(RESULT_OFFSET,&self.offset.to_string());
            if let Some((mut proof,markup))=browse {
                if unique_result_element("command-result-nav").is_none()
                    && self.button.insert_adjacent_html("afterend",&markup).is_ok()
                {
                    if let Some(nav)=unique_result_element("command-result-nav") {
                        proof.nav=Some(nav);
                    }
                }
                // Back still owns this exact row even if the optional
                // navigator could not be mounted; no further browse.
                RESULT_BROWSE.replace(Some(proof));
            }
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
