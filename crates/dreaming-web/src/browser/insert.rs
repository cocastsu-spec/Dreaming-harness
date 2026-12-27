//! Local draft-only file input. No URLs, filename receipts, command or transport.
use super::*;
use chat::insert::{block, LARGE, LIMIT};

const STALE: &str = "Draft or access changed. No text inserted.";
const FAILED: &str = "Couldn’t read this file. Choose a local text file.";

#[derive(PartialEq)]
pub(super) struct Draft {
    field: HtmlTextAreaElement,
    value: String,
    cursor: (u32, u32, String),
    pairing: u32,
    project: String,
    revision: u64,
    thread: Option<String>,
    mode: chat::Choice,
    profile: Option<(String, u64)>,
}

fn current() -> Option<Draft> {
    if BUSY.get() || patch::reviewing() || drawer::covering() {
        return None;
    }
    let field = input_text("message")?;
    SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        let c = &s.chat;
        if !s.paired
            || s.nav
            || s.menu
            || s.start_stale
            || !c.open
            || c.pending
            || c.error.is_some()
            || !c.access_valid(w)
            || (c.selected.is_some() && !c.thread().is_some_and(|t| t.status == "completed"))
        {
            return None;
        }
        Some(Draft {
            value: field.value(),
            cursor: (
                field.selection_start().ok()??,
                field.selection_end().ok()??,
                field.selection_direction().ok()??,
            ),
            field,
            pairing: PAIRING.get(),
            project: w.project_id.clone(),
            revision: w.revision,
            thread: c.selected.clone(),
            mode: c.choice,
            profile: c.profile.clone(),
        })
    })
}

enum Slot {
    Choosing(Draft),
    Reading,
    Notice,
    Undo(Draft, String),
}

thread_local! {
    static SLOT: RefCell<Option<Slot>> = const { RefCell::new(None) };
}

fn render(text: &str, undo: bool) {
    if let Some(el) = element("chat-file-note") {
        el.set_text_content(Some(text));
    }
    if let Some(button) = element("chat-file-undo") {
        let _ = button.toggle_attribute_with_force("hidden", !undo);
    }
}

fn status(text: &str, undo: bool) {
    render(text, undo);
    if !undo {
        SLOT.set(Some(Slot::Notice));
    }
    if let (Some(note), Some(panel)) = (element("chat-file-note"), element("chat-controls")) {
        let viewport = panel.get_bounding_client_rect();
        let rect = note.get_bounding_client_rect();
        let delta = if rect.top() < viewport.top() {
            (rect.top() - viewport.top() - 6.0).floor()
        } else {
            (rect.bottom() - viewport.bottom() + 6.0).max(0.0).ceil()
        };
        if delta != 0.0 {
            panel.set_scroll_top(panel.scroll_top() + scroll_units(&panel, delta));
        }
    }
}

pub(super) fn pending() -> bool {
    SLOT.with_borrow(|s| matches!(s, Some(Slot::Choosing(_) | Slot::Reading)))
}

pub(super) fn clear() {
    find_text::cancel_quote();
    if SLOT.take().is_some() {
        render("", false);
    }
}

pub(super) fn choose() -> bool {
    clear();
    let Some(draft) = current() else {
        status("Refresh the chat or confirm the access mode first.", false);
        return false;
    };
    SLOT.set(Some(Slot::Choosing(draft)));
    true
}

fn apply(draft: &Draft, text: &str, cursor: &(u32, u32, String)) {
    let field = &draft.field;
    field.set_value(text);
    chatting::input(field);
    let _ = field.focus();
    let _ = field.set_selection_range_with_direction(cursor.0, cursor.1, &cursor.2);
    chatting::remember_selection();
}

pub(super) fn may_quote() -> bool {
    !pending()
        && !patch::reviewing()
        && !rebind::preparing()
        && SESSION.with_borrow(|s| {
            !s.start_stale
                && s.pending_revision.is_none()
                && s.data.as_ref().is_some_and(|w| s.chat.can_send(w))
        })
}

// The preview is bound to the actual editor, authority epoch, thread,
// revision, profile and selection. Never replace the selected text.
pub(super) fn quote_target() -> Option<Draft> {
    if !may_quote() {
        return None;
    }
    let draft = current()?;
    let field = &draft.field;
    (draft.thread.is_some()
        && !field.read_only()
        && !field.disabled()
        && field
            .matches("form[data-action='chat.send'] > #message")
            .unwrap_or(false)
        && field.offset_height() > 0)
        .then_some(draft)
}

pub(super) fn quote(before: Draft, line: &str) {
    if quote_target().as_ref() != Some(&before) {
        return;
    }
    match chat::insert::quote(line, &before.value, before.cursor.1) {
        Ok((text, end)) => {
            apply_edit(before, text, end, "Quote added to draft. Not sent.");
        }
        Err(why) => status(why, false),
    }
}

fn apply_edit(before: Draft, text: String, end: u32, note: &str) {
    let mut cursor = before.cursor.clone();
    if cursor.0 == cursor.1 {
        cursor = (end, end, String::from("none"));
    }
    apply(&before, &text, &cursor);
    SLOT.set(Some(Slot::Undo(before, text)));
    status(note, true);
}

pub(super) fn undo() -> bool {
    if !SLOT.with_borrow(|s| matches!(s, Some(Slot::Undo(..)))) {
        return false;
    }
    let Some(Slot::Undo(before, expected)) = SLOT.take() else {
        return false;
    };
    render("", false);
    if let Some(mut now) = current() {
        if now.value != expected {
            return true;
        }
        // A normal edit, redraw or scope transition clears this one action.
        // Moving the caret after insertion is harmless.
        now.value.clone_from(&before.value);
        now.cursor.clone_from(&before.cursor);
        if before == now {
            apply(&before, &before.value, &before.cursor);
        }
    }
    true
}

async fn read(file: web_sys::File, before: &Draft) -> Result<(String, u32), &'static str> {
    // The chooser's accept attribute is a convenience only. Validate the
    // actual bytes without needing a path, basename, extension or MIME type.
    let size = file.size();
    if !(0.0..=LIMIT as f64).contains(&size) {
        return Err(LARGE);
    }
    let piece = file
        .slice_with_i32_and_i32(0, LIMIT as i32)
        .map_err(|_| FAILED)?;
    let raw = JsFuture::from(piece.array_buffer())
        .await
        .map_err(|_| FAILED)?;
    let bytes = js_sys::Uint8Array::new(&raw);
    if bytes.length() as f64 != size {
        return Err(FAILED);
    }
    block(&bytes.to_vec(), &before.value, before.cursor.1)
}

pub(super) fn picked(field: &HtmlInputElement) {
    let files = field.files();
    let file = files.filter(|f| f.length() == 1).and_then(|f| f.item(0));
    field.set_value("");
    if !SLOT.with_borrow(|s| matches!(s, Some(Slot::Choosing(_)))) {
        return;
    }
    let Some(Slot::Choosing(before)) = SLOT.take() else {
        return;
    };
    let Some(file) = file else { return };
    if current().as_ref() != Some(&before) {
        return status(STALE, false);
    }
    let Some(note) = element("chat-file-note") else {
        return;
    };
    render("Reading locally…", false);
    let token = note.first_child();
    SLOT.set(Some(Slot::Reading));
    spawn_local(async move {
        let result = read(file, &before).await;
        if !note.is_connected() || token != note.first_child() {
            return;
        }
        SLOT.take();
        if current().as_ref() != Some(&before) {
            return status(STALE, false);
        }
        match result {
            Err(message) => status(message, false),
            Ok((text, end)) => apply_edit(
                before,
                text,
                end,
                "Not sent. Check for secrets before sharing this text with your provider.",
            ),
        }
    });
}
