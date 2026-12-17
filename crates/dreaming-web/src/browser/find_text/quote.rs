//! Reply to one line of the current answer without putting the transcript
//! on the clipboard or handing any hidden context to the provider.
use super::*;
use web_sys::HtmlDialogElement;

const BUTTON: &str = "thread-quote";
const DIALOG: &str = "thread-quote-dialog";
thread_local! {
    static PREVIEW: RefCell<Option<(insert::Draft, String)>> = const { RefCell::new(None) };
}

pub(super) fn offer(found: Option<(&Element, &str, (usize, usize))>) {
    let Some(button) = element(BUTTON) else {
        return;
    };
    let eligible = found.is_some_and(|(p, text, (a, b))| {
        p.matches("#chat-history > .answer > p").unwrap_or(false)
            && chat::insert::answer_line(text, a, &text[a..b]).is_some()
            && element("message").is_some_and(|el| {
                el.matches("form[data-action='chat.send'] > #message")
                    .unwrap_or(false)
            })
            && insert::may_quote()
    });
    let _ = button.toggle_attribute_with_force("hidden", !eligible);
}

// Resolve the visible mark back to its exact message in the admitted snapshot.
// A stale match, a tool row or an unrelated DOM node cannot supply content.
fn source(reveal: bool) -> Option<String> {
    if !available() || rebind::preparing() {
        return None;
    }
    let hit = element("thread-hit")?;
    let p = hit.closest("#chat-history > .answer > p").ok()??;
    let row = p.parent_element()?;
    let history = element("chat-history")?.children();
    let idx = (0..history.length()).find(|&i| history.item(i).as_ref() == Some(&row))?;
    let begin = hit
        .previous_sibling()
        .and_then(|e| e.text_content())
        .unwrap_or_default()
        .len();
    let needle = hit.text_content()?;
    let rendered = p.text_content()?;
    let line = SESSION.with_borrow(|s| {
        let t = s.chat.thread()?;
        let message = t.messages.get(idx as usize)?;
        if message.role != "assistant" || !chat::insert::same_answer(&message.text, &rendered) {
            return None;
        }
        chat::insert::answer_line(&rendered, begin, &needle).map(str::to_owned)
    })?;
    let feed = element("feed")?;
    let mut area = hit.get_bounding_client_rect();
    let clip = feed.get_bounding_client_rect();
    if area.width() <= 0.0 || area.height() <= 0.0 || !feed.contains(Some(&hit)) {
        return None;
    }
    // Resizing can place the same highlighted line just outside the feed.
    // Only an explicit preview click may reveal it, after checking the exact
    // current assistant text. Confirming the preview never scrolls the feed.
    if reveal && (area.bottom() <= clip.top() || area.top() >= clip.bottom()) {
        bring_hit_into_view(&hit)?;
        area = hit.get_bounding_client_rect();
    }
    (area.bottom() > clip.top() && area.top() < clip.bottom()).then_some(line)
}

fn open() -> Option<()> {
    let before = insert::quote_target()?;
    let line = source(true)?;
    let content = html! {
        dialog #thread-quote-dialog aria-labelledby="quote-title" aria-describedby="quote-info" {
            h2 #quote-title { "Quote this answer?" }
            pre dir="auto" tabindex="0" { (line) }
            p #quote-info { "Add this line after your selection. Nothing is sent." }
            div {
                button #quote-cancel type="button" data-action="quote.cancel" autofocus { "Cancel" }
                button #quote-insert type="button" data-action="quote.insert" class="primary" { "Insert in draft" }
            }
        }
    };
    element(PANEL)?
        .insert_adjacent_html("beforeend", &content.into_string())
        .ok()?;
    let dialog = element(DIALOG)?.dyn_into::<HtmlDialogElement>().ok()?;
    if dialog.show_modal().is_err() {
        dialog.remove();
        return None;
    }
    PREVIEW.set(Some((before, line)));
    Some(())
}

pub(crate) fn dismiss() {
    PREVIEW.take();
    if let Some(dialog) = element(DIALOG).and_then(|el| el.dyn_into::<HtmlDialogElement>().ok()) {
        dialog.close();
        dialog.remove();
    }
}

// Browser Back / native close is not a bubbling keyboard event. A queued
// close from an old dialog must never dismiss a newer preview.
pub(crate) fn closed(event: Event) {
    if let Some(current) = element(DIALOG) {
        if event.target().as_ref().and_then(|t| t.dyn_ref::<Element>()) == Some(&current)
            && !current.has_attribute("open")
        {
            dismiss();
        }
    }
}

pub(crate) fn modal() -> bool {
    PREVIEW.with_borrow(Option::is_some)
}

pub(crate) fn click(button: &Element) {
    if !modal() {
        if button.id() == BUTTON && !button.has_attribute("hidden") {
            let _ = open();
        }
        return;
    }
    if button.id() == "quote-insert" {
        if let Some((before, line)) = PREVIEW.take() {
            let unchanged = source(false).as_ref() == Some(&line)
                && element(DIALOG)
                    .and_then(|el| el.query_selector("pre").ok().flatten())
                    .and_then(|el| el.text_content())
                    .as_ref()
                    == Some(&line)
                && insert::quote_target().as_ref() == Some(&before);
            dismiss();
            if unchanged && close().is_some() {
                insert::quote(before, &line);
            }
        }
    } else if button.id() == "quote-cancel" {
        dismiss();
    }
}
