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

// Bind the chooser and the eventual byte delivery to the actual mounted
// controls. The same IDs in a replacement composer are not the same owner.
struct FileChoice {
    before: Draft,
    picker: HtmlInputElement,
    form: Element,
    controls: Element,
    note: Element,
    undo: Element,
    navigation: u32,
}

fn visible(el: &Element) -> bool {
    el.is_connected()
        && matches!(el.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))
        && el.dyn_ref::<HtmlElement>()
            .is_some_and(|el| el.offset_width() > 0 && el.offset_height() > 0)
}

impl FileChoice {
    fn capture(before: Draft) -> Option<Self> {
        let form = before.field.parent_element()?;
        let ticket = Self {
            before,
            picker: element("chat-file")?.dyn_into::<HtmlInputElement>().ok()?,
            form,
            controls: element("chat-controls")?,
            note: element("chat-file-note")?,
            undo: element("chat-file-undo")?,
            navigation: NAVIGATION.get(),
        };
        ticket.ready().then_some(ticket)
    }

    fn mounted(&self) -> bool {
        for (id, el) in [
            ("message", self.before.field.as_ref()),
            ("chat-file", self.picker.as_ref()),
            ("chat-controls", &self.controls),
            ("chat-file-note", &self.note),
            ("chat-file-undo", &self.undo),
        ] {
            if !el.is_connected() || element(id).as_ref() != Some(el)
                || document().query_selector_all(&format!("#{id}")).ok().map(|n| n.length()) != Some(1)
            {
                return false;
            }
        }
        self.form.matches("form.chat-composer[data-action='chat.send']").ok() == Some(true)
            && self.form.parent_element().as_ref() == Some(&self.controls)
            && self.before.field.parent_element().as_ref() == Some(&self.form)
            && self.form.contains(Some(&self.picker))
            && self.form.contains(Some(&self.note))
            && self.form.contains(Some(&self.undo))
    }

    fn ready(&self) -> bool {
        self.mounted()
            && self.navigation == NAVIGATION.get()
            && !rebind::preparing() && !settings::active()
            && SESSION.with_borrow(|s| s.pending_revision.is_none())
            && matches!(document().query_selector("dialog[open], [aria-modal=true]"), Ok(None))
            && self.picker.type_() == "file" && !self.picker.disabled()
            && !self.before.field.disabled() && !self.before.field.read_only()
            && visible(&self.picker) && visible(&self.before.field)
            && current().as_ref() == Some(&self.before)
    }

    fn active(&self) -> Option<Element> {
        let el = document().active_element()?;
        // A distinct live control in this same form is a proven owner focus
        // destination, not permission to pull focus back to the draft.
        (document().has_focus().ok() == Some(true)
            && self.form.contains(Some(&el))
            && visible(&el)
            && el.matches("button:enabled, select:enabled, textarea:enabled, input:enabled:not([type=hidden]), summary, a[href]").ok() == Some(true))
            .then_some(el)
    }

    fn draft_focus(&self, el: &Element) -> bool {
        el == self.picker.as_ref() || el == self.before.field.as_ref()
    }
}

enum Slot {
    Choosing(FileChoice),
    Reading(web_sys::Node),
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
    SLOT.with_borrow(|s| matches!(s, Some(Slot::Choosing(_) | Slot::Reading(_))))
}

pub(super) fn clear() {
    find_text::cancel_quote();
    if SLOT.take().is_some() {
        render("", false);
    }
}

pub(super) fn choose() -> bool {
    clear();
    let Some(choice) = current().and_then(FileChoice::capture) else {
        status("Refresh the chat or confirm the access mode first.", false);
        return false;
    };
    SLOT.set(Some(Slot::Choosing(choice)));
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

// The ordinary completion still uses the existing edit and reveal path.
// An off-picker completion updates the same draft and selection but must
// not call focus() or the scrolling status helper.
fn finish_file(before: Draft, text: String, end: u32, reveal: bool) {
    const NOTE: &str = "Not sent. Check for secrets before sharing this text with your provider.";
    if reveal {
        return apply_edit(before, text, end, NOTE);
    }
    let cursor = if before.cursor.0 == before.cursor.1 {
        (end, end, String::from("none"))
    } else {
        before.cursor.clone()
    };
    before.field.set_value(&text);
    chatting::input(&before.field);
    let _ = before.field.set_selection_range_with_direction(cursor.0, cursor.1, &cursor.2);
    chatting::remember_selection();
    SLOT.set(Some(Slot::Undo(before, text)));
    render(NOTE, true);
}

fn file_notice(text: &str, reveal: bool) {
    if reveal {
        status(text, false);
    } else {
        render(text, false);
        SLOT.set(Some(Slot::Notice));
    }
}

pub(super) fn picked(field: &HtmlInputElement) {
    let files = field.files();
    let file = files.filter(|f| f.length() == 1).and_then(|f| f.item(0));
    field.set_value("");
    // A delayed change from a retired input cannot consume a new chooser.
    if !SLOT.with_borrow(|s| matches!(s, Some(Slot::Choosing(c)) if &c.picker == field)) {
        return;
    }
    let Some(Slot::Choosing(choice)) = SLOT.take() else {
        return;
    };
    let Some(file) = file else { return };
    if !choice.mounted() {
        return;
    }
    let origin = choice.active().filter(|el| choice.draft_focus(el));
    if !choice.ready() || origin.is_none() {
        return file_notice(STALE, false);
    }
    // Native chooser return must have established actual focus. Do not
    // assume that BODY or an unrelated dialog means focus stayed with us.
    let origin = origin.unwrap();
    render("Reading locally…", false);
    let Some(token) = choice.note.first_child() else { return };
    SLOT.set(Some(Slot::Reading(token.clone())));
    spawn_local(async move {
        let result = read(file, &choice.before).await;
        if !SLOT.with_borrow(|s| matches!(s, Some(Slot::Reading(t)) if t == &token)) {
            return; // A different chooser/edit owns the slot now.
        }
        SLOT.take();
        if !choice.mounted() || choice.note.first_child().as_ref() != Some(&token) {
            return;
        }
        let Some(active) = choice.active() else {
            return file_notice(STALE, false);
        };
        if !choice.ready() || !origin.is_connected() {
            return file_notice(STALE, false);
        }
        let reveal = choice.draft_focus(&active);
        match result {
            Err(message) => file_notice(message, reveal),
            Ok((text, end)) => finish_file(choice.before, text, end, reveal),
        }
    });
}
