//! Scoped local navigation from an explicit failed-receipt jump. The deck
//! owns no host path, test verdict, provider ticket, or edit authority.
use super::*;
use maud::html;
use std::rc::Rc;

const PREFIX: &str = "h5-evidence:";
const LINKED: &str = "data-evidence-linked";
const OPENED: &str = "data-evidence-opened-file";

#[derive(Clone)]
struct Proof {
    nonce: u32,
    project: String,
    thread: String,
    turn: String,
    result: Rc<String>,
    patch: Rc<String>,
}

thread_local! {
    static NONCE: Cell<u32> = const { Cell::new(0) };
    static PROOF: RefCell<Option<Proof>> = const { RefCell::new(None) };
}

pub(super) fn clear() {
    PROOF.replace(None);
    if let Some(deck) = element("failure-evidence") {
        deck.remove();
    }
}

pub(super) fn show_failure(target: &Target) {
    let nonce = NONCE.get().wrapping_add(1);
    NONCE.set(nonce);
    let (proof, markup) = SESSION.with_borrow(|s| {
        let project = &s.data.as_ref()?.project_id;
        let thread = s.chat.thread()?;
        let view = thread.failure_evidence(target.offset)?;
        let proof = view.patch.as_ref().map(|(row, _)| Proof {
            nonce,
            project: project.clone(),
            thread: thread.id.clone(),
            turn: thread.turn_id.clone(),
            result: Rc::clone(&thread.messages[view.result].text),
            patch: Rc::clone(&thread.messages[*row].text),
        });
        let markup = html! {
            div #failure-evidence data-evidence-nonce=(nonce) {
                button #failure-evidence-toggle.link type="button" data-action="chat.patch"
                    data-id=(format!("{PREFIX}{nonce}:tray")) aria-expanded="false"
                    aria-controls="failure-evidence-body" { "Evidence for this turn" }
                div #failure-evidence-body hidden {
                p { "Reported command #" (view.command) ". A reported diff does not establish what this command changed." }
                @if let Some((_, files)) = view.patch {
                    button.link type="button" data-action="chat.patch"
                        data-id=(format!("{PREFIX}{nonce}:diff")) { "Open this turn’s reported diff" }
                    ul {
                        @for (i, path) in files.into_iter().enumerate() {
                            li {
                                button.link type="button" data-action="chat.patch"
                                    data-id=(format!("{PREFIX}{nonce}:{i}")) {
                                    "Open reported file " bdi dir="ltr" { (path) }
                                }
                            }
                        }
                    }
                } @else {
                    p { (view.note) }
                }
                p { "Independent test verification not shown. The command output is in this receipt." }
                }
            }
        };
        Some((proof, markup.into_string()))
    }).unwrap_or_default();
    if !markup.is_empty()
        && target
            .row
            .insert_adjacent_html("beforeend", &markup)
            .is_ok()
    {
        PROOF.replace(proof);
    }
}

fn current_deck() -> Option<(Target, i32, Element)> {
    let (target, origin) = current()?;
    if target.kind != Failure || drawer::covering() || !target.row.has_attribute("open") {
        return None;
    }
    let deck = element("failure-evidence")?;
    if !target.row.contains(Some(&deck)) {
        return None;
    }
    Some((target, origin, deck))
}

// The existing chat.patch action remains local. A reserved token from the
// mounted deck is consumed even if stale; never fall through to Latest diff.
pub(super) fn click(id: Option<&str>) -> bool {
    let Some(key) = id.and_then(|id| id.strip_prefix(PREFIX)) else {
        return false;
    };
    let _ = click_deck(key);
    true
}

fn click_deck(key: &str) -> Option<()> {
    let (prior, origin, deck) = current_deck()?;
    let (nonce, choice) = key.split_once(':')?;
    if deck.get_attribute("data-evidence-nonce").as_deref() != Some(nonce) {
        return None;
    }
    let body = deck
        .query_selector(":scope > #failure-evidence-body")
        .ok()??;
    let toggle = deck
        .query_selector(":scope > #failure-evidence-toggle")
        .ok()??;
    if choice == "tray" {
        let show = body.has_attribute("hidden");
        let _ = body.toggle_attribute_with_force("hidden", !show);
        let _ = toggle.set_attribute("aria-expanded", if show { "true" } else { "false" });
        return Some(());
    }
    if body.has_attribute("hidden")
        || toggle.get_attribute("aria-expanded").as_deref() != Some("true")
    {
        return None;
    }
    let proof = PROOF.with_borrow(|p| p.clone())?;
    if nonce != proof.nonce.to_string() {
        return None;
    }
    let pick = if choice == "diff" {
        None
    } else {
        let value = choice.parse::<usize>().ok()?;
        if value.to_string() != choice {
            return None;
        }
        Some(value)
    };
    let (index, names) = SESSION.with_borrow(|s| {
        let thread = s.chat.thread()?;
        // Recompute the bounded turn and check exact bytes even when a
        // stale same-turn DOM replacement would retain row count and kind.
        if s.data.as_ref()?.project_id != proof.project
            || thread.id != proof.thread
            || thread.turn_id != proof.turn
        {
            return None;
        }
        let view = thread.failure_evidence(prior.offset)?;
        let (index, files) = view.patch?;
        if thread.messages[view.result].text != proof.result
            || thread.messages[index].text != proof.patch
        {
            return None;
        }
        let names = files.into_iter().map(str::to_owned).collect::<Vec<_>>();
        Some((index, names))
    })?;
    let patch = Patch.target(0)?;
    let actual = element("chat-history")?
        .children()
        .item(index.try_into().ok()?)?;
    if actual != patch.row {
        return None;
    }
    let bodies = actual
        .query_selector_all(":scope > code, :scope > .diff-file > code")
        .ok()?;
    let mut body = String::new();
    for n in 0..bodies.length() {
        body.push_str(&bodies.item(n)?.text_content()?);
    }
    if body != proof.patch.strip_prefix("Diff\n")? {
        return None;
    }
    let file = if let Some(pick) = pick {
        let name = names.get(pick)?;
        let sections = actual.query_selector_all(":scope > .diff-file").ok()?;
        let result = if names.len() == 1 && sections.length() == 0 {
            actual.clone()
        } else {
            if sections.length() as usize != names.len() {
                return None;
            }
            sections
                .item(pick.try_into().ok()?)?
                .dyn_into::<Element>()
                .ok()?
        };
        if result.has_attribute("hidden")
            || result
                .query_selector(":scope > summary bdi")
                .ok()??
                .text_content()?
                != *name
        {
            return None;
        }
        (result != actual).then_some(result)
    } else {
        None
    };
    patch.show_at(Some(prior), origin, file.as_ref());
    if patch.button.has_attribute(ORIGIN) {
        patch.button.set_attribute(LINKED, nonce).ok()?;
        patch.row.set_attribute(LINKED, nonce).ok()?;
    }
    Some(())
}

pub(super) fn current_matches(target: &Target) -> bool {
    target
        .button
        .get_attribute(LINKED)
        .is_none_or(|nonce| target.row.get_attribute(LINKED).as_deref() == Some(&nonce))
}

pub(super) fn return_focus(target: &Target) -> Option<&'static str> {
    (target.kind == Patch && target.button.has_attribute(LINKED)).then_some("chat-failure")
}

pub(super) fn open_file(file: &Element) {
    if !file.has_attribute("open") {
        let _ = file.set_attribute(OPENED, "");
        let _ = file.set_attribute("open", "");
    }
}

pub(super) fn restore_patch(target: &Target) {
    let _ = target.button.remove_attribute(LINKED);
    let _ = target.row.remove_attribute(LINKED);
    if let Ok(Some(file)) = target
        .row
        .query_selector(":scope > .diff-file[data-evidence-opened-file]")
    {
        let _ = file.remove_attribute(OPENED);
        let _ = file.remove_attribute("open");
    }
}
