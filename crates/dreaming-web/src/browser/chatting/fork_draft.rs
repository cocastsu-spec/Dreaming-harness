//! A two-read desktop-only review that opens a local, unsent text draft.
//! A late reply never selects a chat or changes a draft after cancellation.
use super::*;
use dreaming_ui_contract::fork_draft::{digest_text, Anchor, Listing, Query, Receipt, Role, Source, ROUTE};
use maud::html;
use serde::de::DeserializeOwned;
use web_sys::HtmlDialogElement;

const DIALOG: &str = "fork-draft-dialog";
const OPEN: &str = "thread-fork-draft";
const STAGE: &str = "fork-draft-stage";
const STATUS: &str = "fork-draft-status";
const SELECT: &str = "fork-draft-message";
const INCLUDE: &str = "fork-draft-context";
const PREVIEW: &str = "fork-draft-preview";
const CONFIRM: &str = "fork-draft-confirm";
const CURRENT: &str = "fork-draft-confirm-current";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    New,
    Current,
}

// The witness is local-only, never serialized; a remount, changed view or
// changed workspace cannot adopt into a different or newly edited field.
#[derive(Clone)]
struct CurrentTarget {
    binding: chat::fork_draft::CurrentIdentity,
    navigation: u32,
    pairing: u32,
    field: HtmlTextAreaElement,
    form: Element,
}

struct Review {
    token: u32,
    pairing: u32,
    listed: Vec<usize>,
    receipt: Option<Receipt>,
    current: Option<CurrentTarget>,
    pending: bool,
}

thread_local! {
    static SERIAL: Cell<u32> = const { Cell::new(0) };
    static REVIEW: RefCell<Option<Review>> = const { RefCell::new(None) };
    // Deliberately not reset on pairing or review changes. An admitted
    // metadata request may outlive the browser wait for its response.
    static METADATA: RefCell<chat::fork_draft::MetadataPending> =
        const { RefCell::new(chat::fork_draft::MetadataPending::new()) };
}

// An exact owner ticket created synchronously BEFORE the existing metadata
// POST, not a new request or a blocker of the existing mutation UI.
pub(super) struct MetadataMutation {
    scope: Option<chat::fork_draft::MetadataScope>,
    expected: u32,
    nonmutation: bool,
}

pub(super) fn track_metadata(
    project: &str, thread: &str, kind: chat::fork_draft::MetadataKind, expected: u32,
) -> MetadataMutation {
    let scope = SESSION.with_borrow(|s| s.desktop).then(|| {
        METADATA.with_borrow_mut(|pending| pending.begin(project, thread, kind))
    });
    MetadataMutation { scope, expected, nonmutation: false }
}

impl MetadataMutation {
    // The trusted native metadata routes return 409/422 only as a terminal
    // nonmutation rejection (CAS/validation, or rollback before returning).
    // native::run awaits its blocking apply before either status is emitted.
    // A 200 still needs a later positive revision; no transport failure,
    // denial, malformed reply, timeout or canceled renderer wait qualifies.
    pub(super) fn actual_status(&mut self, status: u16) {
        self.nonmutation = matches!(status, 409 | 422);
    }
}

impl Drop for MetadataMutation {
    fn drop(&mut self) {
        if let Some(scope) = self.scope.as_ref() {
            METADATA.with_borrow_mut(|pending| {
                pending.finish(scope, self.expected, self.nonmutation);
            });
        }
    }
}

fn workspace(s: &Session) -> Option<&Workspace> {
    if !s.desktop || !s.paired || s.start_stale || s.pending_revision.is_some() {
        return None;
    }
    s.data.as_ref()
}

fn allowed() -> bool {
    !rebind::preparing() && !patch::reviewing()
}

fn current_binding() -> Option<chat::fork_draft::CurrentIdentity> {
    if !allowed() || BUSY.get() || super::LOADING.get() || super::DIRTY.get()
        || drawer::covering() || insert::pending()
    {
        return None;
    }
    SESSION.with_borrow(|s| {
        if !s.ready || s.nav || s.menu || s.notice.is_some() {
            return None;
        }
        let w = workspace(s)?;
        let binding = chat::fork_draft::current_identity(&s.chat, w)?;
        let pairing = PAIRING.get();
        let project = &binding.anchor.project_id;
        let thread = &binding.anchor.thread_id;
        // Existing Archive and Pin owner readback reservations still apply.
        // The independent metadata fence also survives their UI readback
        // reconciliation when a browser timeout left the native POST unknown.
        if METADATA.with_borrow_mut(|pending| pending.blocks(&binding))
            || super::archive::pending_for(pairing, project, thread)
            || super::pin::pending_for(pairing, project, thread)
        {
            return None;
        }
        Some(binding)
    })
}

fn unique(selector: &str) -> Option<Element> {
    let nodes = document().query_selector_all(selector).ok()?;
    if nodes.length() != 1 {
        return None;
    }
    nodes.item(0)?.dyn_into::<Element>().ok().filter(|el| el.is_connected())
}

// A visible same-chat ordinary send form must be positively bound to the
// selected rail row. The native modal can inert the background; it must not
// make a hidden/unsent-only/foreign field eligible.
fn live_current_composer(anchor: &Anchor) -> Option<(HtmlTextAreaElement, Element)> {
    let dialogs = document().query_selector_all("dialog[open], [aria-modal=true]").ok()?;
    if dialogs.length() > 1 {
        return None;
    }
    if dialogs.length() == 1 {
        let dialog = dialogs.item(0)?.dyn_into::<Element>().ok()?;
        if unique("#fork-draft-dialog").as_ref() != Some(&dialog) {
            return None;
        }
    }
    let row = unique("#chat-list button[data-action='chat.open'][aria-current=true]")?;
    if row.get_attribute("data-id").as_deref() != Some(anchor.thread_id.as_str())
        || row.has_attribute("data-archived")
    {
        return None;
    }
    let form = unique("#conversation #chat-controls > form.composer.chat-composer[data-action='chat.send']")?;
    let field = unique("#message")?.dyn_into::<HtmlTextAreaElement>().ok()?;
    if field.parent_element().as_ref() != Some(&form)
        || field.has_attribute("form")
        || field.disabled() || field.read_only()
        || !field.value().is_empty()
        || field.offset_width() == 0 || field.offset_height() == 0
        || !matches!(field.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))
    {
        return None;
    }
    Some((field, form))
}

impl CurrentTarget {
    fn capture() -> Option<Self> {
        let binding = current_binding()?;
        let (field, form) = live_current_composer(&binding.anchor)?;
        Some(Self {
            binding, field, form,
            navigation: NAVIGATION.get(), pairing: PAIRING.get(),
        })
    }

    fn valid(&self) -> bool {
        if NAVIGATION.get() != self.navigation || PAIRING.get() != self.pairing
            || current_binding().as_ref() != Some(&self.binding)
        {
            return false;
        }
        live_current_composer(&self.binding.anchor)
            .is_some_and(|(field, form)| field == self.field && form == self.form)
    }
}

fn current_target() -> Option<CurrentTarget> {
    REVIEW.with_borrow(|r| r.as_ref()?.current.clone())
}

fn listing_current(listing: &Listing) -> bool {
    let same_ready = current_target().is_some_and(|target| target.valid());
    SESSION.with_borrow(|s| {
        workspace(s).is_some_and(|w| {
            chat::fork_draft::accepts_listing(&s.chat, w, listing)
                || same_ready && chat::fork_draft::accepts_current_listing(&s.chat, w, listing)
        })
    })
}

fn active_dialog() -> Option<HtmlDialogElement> {
    let dialog = element(DIALOG)?.dyn_into::<HtmlDialogElement>().ok()?;
    dialog.open().then_some(dialog)
}

fn status(message: &str) {
    if let Some(node) = element(STATUS) {
        node.set_text_content((!message.is_empty()).then_some(message));
    }
}

fn outer_status(message: &str) {
    if let Some(node) = element("fork-draft-feedback") {
        node.set_text_content(Some(message));
    }
}

fn close(restore: bool) {
    REVIEW.take();
    if let Some(dialog) = element(DIALOG).and_then(|d| d.dyn_into::<HtmlDialogElement>().ok()) {
        if dialog.open() {
            dialog.close();
        }
        dialog.remove();
    }
    if restore {
        focus(OPEN);
    }
}

pub(in crate::browser) fn closed(event: &Event) {
    if let Some(dialog) = element(DIALOG) {
        if event.target().as_ref().and_then(|e| e.dyn_ref::<Element>()) == Some(&dialog)
            && !dialog.has_attribute("open")
        {
            close(true);
        }
    }
}

pub(super) fn invalidate() {
    if REVIEW.with_borrow(Option::is_some) {
        close(true);
        outer_status("The workspace changed. Review again. No draft was opened.");
    }
}

fn open() -> Option<()> {
    if !allowed() || REVIEW.with_borrow(Option::is_some) {
        return None;
    }
    let new = SESSION.with_borrow(|s| chat::fork_draft::anchor(&s.chat, workspace(s)?));
    let current = CurrentTarget::capture();
    let Some(anchor) = new.or_else(|| current.as_ref().map(|target| target.binding.anchor.clone())) else {
        outer_status(
            "Wait for this chat to settle, and save or clear any existing New chat draft.",
        );
        return None;
    };
    let token = SERIAL.get().checked_add(1)?;
    let content = html! {
        dialog #fork-draft-dialog aria-labelledby="fork-draft-title" aria-describedby="fork-draft-description" {
            h2 #fork-draft-title { "Draft from this message" }
            p #fork-draft-description {
                "Review a recent user message. Open an unsent New chat draft or reuse only this message in the empty current chat when available. Nothing is sent."
            }
            section #fork-draft-stage {}
            p #fork-draft-status role="status" { "Verifying recent user messages…" }
            button #fork-draft-cancel type="button" data-action="fork-draft.cancel" { "Cancel" }
        }
    };
    document()
        .body()?
        .insert_adjacent_html("beforeend", &content.into_string())
        .ok()?;
    let dialog = element(DIALOG)?.dyn_into::<HtmlDialogElement>().ok()?;
    if dialog.show_modal().is_err() {
        dialog.remove();
        return None;
    }
    SERIAL.set(token);
    let pairing = PAIRING.get();
    REVIEW.set(Some(Review {
        token,
        pairing,
        listed: Vec::new(),
        receipt: None,
        current,
        pending: true,
    }));
    outer_status("");
    spawn_local(async move {
        let result = exchange::<Listing>(Query::Choices {
            anchor: anchor.clone(),
        })
        .await;
        if PAIRING.get() != pairing
            || active_dialog().is_none()
            || !REVIEW.with_borrow(|r| r.as_ref().is_some_and(|v| v.token == token && v.pending))
        {
            return;
        }
        REVIEW.with_borrow_mut(|r| {
            if let Some(review) = r.as_mut() {
                review.pending = false;
            }
        });
        match result {
            Ok(listing)
                if listing.anchor == anchor
                    && allowed()
                    && listing_current(&listing) =>
            {
                let Some(stage) = element(STAGE) else {
                    return;
                };
                stage.set_inner_html(
                    &html! {
                        label for="fork-draft-message" { "Choose a recent user message" }
                        select #fork-draft-message {
                            option value="" { "Choose a message" }
                            @for choice in &listing.choices {
                                option value=(choice.message_index) { (choice.label) }
                            }
                        }
                        button #fork-draft-preview type="button" data-action="fork-draft.preview" {
                            "Review earlier dialogue"
                        }
                    }
                    .into_string(),
                );
                REVIEW.with_borrow_mut(|r| {
                    if let Some(review) = r.as_mut() {
                        review.listed = listing
                            .choices
                            .iter()
                            .map(|row| row.message_index as usize)
                            .collect();
                    }
                });
                status("");
                focus(SELECT);
            }
            Ok(_) => status("The workspace or chat changed. No draft was opened."),
            Err(message) => status(message),
        }
    });
    Some(())
}

fn busy(value: bool) {
    for id in [SELECT, INCLUDE, PREVIEW, CONFIRM, CURRENT] {
        if let Some(element) = element(id) {
            let _ = element.toggle_attribute_with_force("disabled", value);
        }
    }
}

fn show_receipt(receipt: &Receipt) -> Option<()> {
    let material = &receipt.material;
    let index = material.source.message_index as usize;
    let new = current_source(index).as_ref() == Some(&material.source);
    let current = same_source(index).as_ref() == Some(&material.source);
    if !new && !current { return None; }
    let stage = element(STAGE)?;
    let dialog = active_dialog();
    let fallback = |dialog: &HtmlDialogElement, active: &Element| {
        active.is_same_node(Some(dialog))
            || document().body().is_some_and(|body| active.is_same_node(Some(&body)))
    };
    // Cancel is outside the stage and remains the same live control. Move
    // focus only if the replaced content owned it (or it already fell back).
    let move_focus = dialog.as_ref().is_some_and(|dialog| {
        dialog.is_connected()
            && stage.is_connected()
            && dialog.contains(Some(&stage))
            && document().active_element().is_some_and(|active| {
                stage.contains(Some(&active)) || fallback(dialog, &active)
            })
    });
    stage.set_inner_html(&html! {
        h3 #fork-draft-review-heading tabindex="-1" { "Message to edit" }
        pre dir="auto" tabindex="0" { (material.source.text) }
        @if !material.earlier.is_empty() {
            details open {
                summary { "Earlier dialogue · quoted reference" }
                @for quote in &material.earlier {
                    p { @match quote.role { Role::User => {"Earlier user"}, Role::Assistant => {"Earlier assistant"} } }
                    pre dir="auto" tabindex="0" { (quote.text) }
                }
            }
            @if new {
                label {
                    input #fork-draft-context type="checkbox";
                    " Include this quoted dialogue in the New chat draft"
                }
            }
        }
        @if let Some(omitted) = material.omitted.count().filter(|n| *n > 0) {
            p {
                (omitted) " earlier items not included. Older, larger or internal messages are left out."
            }
        }
        @if new {
            p {
                "Nothing is sent now. Choose a provider separately. This does not resume the old session or carry its access."
            }
            button #fork-draft-confirm type="button" data-action="fork-draft.confirm" { "Open unsent draft" }
        }
        @if current {
            p {
                "Reuse only the selected message in this empty chat composer. No earlier dialogue is added and nothing is sent."
            }
            button #fork-draft-confirm-current type="button" data-action="fork-draft.confirm-current" {
                "Reuse message in this chat"
            }
        }
    }.into_string());
    // Focus is optional: never let a missing target reject the receipt.
    // Recheck the same dialog and do not take a new, unrelated focus.
    if move_focus
        && dialog.as_ref().is_some_and(|dialog| {
            dialog.is_connected()
                && dialog.open()
                && stage.is_connected()
                && dialog.contains(Some(&stage))
                && active_dialog().is_some_and(|current| current.is_same_node(Some(dialog)))
                && document().active_element().is_some_and(|active| {
                    active.is_same_node(Some(&stage)) || fallback(dialog, &active)
                })
        })
    {
        if let Ok(targets) = document().query_selector_all("#fork-draft-review-heading") {
            if targets.length() == 1 {
                if let Some(heading) = targets
                    .item(0)
                    .and_then(|node| node.dyn_into::<HtmlElement>().ok())
                {
                    if heading.is_connected() && stage.contains(Some(&heading)) {
                        let _ = heading.focus();
                    }
                }
            }
        }
    }
    Some(())
}

fn current_source(index: usize) -> Option<Source> {
    if !allowed() {
        return None;
    }
    SESSION.with_borrow(|s| chat::fork_draft::source(&s.chat, workspace(s)?, index))
}

fn same_source(index: usize) -> Option<Source> {
    if !current_target()?.valid() {
        return None;
    }
    SESSION.with_borrow(|s| chat::fork_draft::current_source(&s.chat, workspace(s)?, index))
}

fn source_for(index: usize, destination: Option<Destination>) -> Option<Source> {
    match destination {
        Some(Destination::New) => current_source(index),
        Some(Destination::Current) => same_source(index),
        None => current_source(index).or_else(|| same_source(index)),
    }
}

// The identical existing Confirm receipt is required before this is called.
// No synthetic DOM event, send, navigation, composer remount or destination
// reset: use the ordinary local input path on the exact retained empty field.
fn accept_current(receipt: &Receipt) -> bool {
    let Some(target) = current_target().filter(CurrentTarget::valid) else {
        return false;
    };
    let Some(text) = SESSION.with_borrow(|s| {
        chat::fork_draft::confirmed_current_text(&s.chat, workspace(s)?, receipt)
    }) else {
        return false;
    };
    if !target.valid() {
        return false;
    }
    // No await or callback between this fence and the local input update.
    // Admitted raw text has no CR/NUL, so browser textarea normalization must
    // not change it. Keep the previously empty field if it unexpectedly does.
    let field = target.field;
    field.set_value(&text);
    if field.value() != text {
        field.set_value("");
        return false;
    }
    super::input(&field);
    close(false);
    if field.is_connected() && element("message").is_some_and(|node| node.is_same_node(Some(&field))) {
        let _ = field.focus();
        let end = text.encode_utf16().count() as u32;
        let _ = field.set_selection_range_with_direction(end, end, "none");
        super::remember_selection();
    }
    true
}

async fn exchange<T: DeserializeOwned>(query: Query) -> Result<T, &'static str> {
    let unconfirmed = "No preview was confirmed. No draft was opened.";
    let deadline = ReadbackDeadline::arm().map_err(|_| unconfirmed)?;
    let body = serde_json::to_string(&query).map_err(|_| unconfirmed)?;
    let response = send(ROUTE, Some(body), Some(&deadline))
        .await
        .map_err(|_| unconfirmed)?;
    match response.status() {
        200 => {}
        401 | 403 => {
            return Err("This preview is available only in the authorized desktop workspace.")
        }
        409 => {
            return Err("The selected message or workspace changed. Cancel and reopen the preview.")
        }
        422 => {
            return Err("This chat has no verified direct-owner messages available for a draft.")
        }
        _ => return Err(unconfirmed),
    }
    let text = JsFuture::from(response.text().map_err(|_| unconfirmed)?)
        .await
        .map_err(|_| unconfirmed)?
        .as_string()
        .ok_or(unconfirmed)?;
    if text.len() > 96 * 1024 {
        return Err(unconfirmed);
    }
    serde_json::from_str(&text).map_err(|_| unconfirmed)
}

fn request(destination: Option<Destination>) -> Option<()> {
    let confirmation = destination.is_some();
    if !allowed() || active_dialog().is_none() {
        return None;
    }
    let current = REVIEW.with_borrow(|r| {
        let review = r
            .as_ref()
            .filter(|r| !r.pending && r.pairing == PAIRING.get())?;
        Some((
            review.token,
            review.pairing,
            review.listed.clone(),
            review.receipt.clone(),
        ))
    })?;
    let (ticket, pairing, listed, preview) = current;
    let index = if confirmation {
        preview.as_ref()?.material.source.message_index as usize
    } else {
        if preview.is_some() {
            return None;
        }
        let chosen = element(SELECT)?
            .dyn_into::<HtmlSelectElement>()
            .ok()?
            .value();
        let Some(index) = chosen.parse::<usize>().ok().filter(|i| listed.contains(i)) else {
            status("Choose a user message first.");
            return None;
        };
        index
    };
    let Some(source) = source_for(index, destination) else {
        status("The selected chat or destination draft changed. Cancel and review again.");
        return None;
    };
    let include_earlier = destination == Some(Destination::New)
        && element(INCLUDE)
            .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            .is_some_and(|e| e.checked());
    let query = if confirmation {
        let receipt = preview.as_ref()?;
        if receipt.material.source != source {
            status("The message or workspace changed. Cancel and review again.");
            return None;
        }
        Query::Confirm {
            source: source.clone(),
            preview_digest: receipt.preview_digest.clone(),
        }
    } else {
        Query::Preview {
            source: source.clone(),
        }
    };
    REVIEW.with_borrow_mut(|r| {
        if let Some(review) = r.as_mut() {
            review.pending = true;
        }
    });
    busy(true);
    status(if confirmation {
        "Rechecking the unsent draft…"
    } else {
        "Checking earlier dialogue…"
    });
    spawn_local(async move {
        let result = exchange::<Receipt>(query).await.and_then(|receipt| {
            if receipt.material.source == source
                && receipt.material.valid()
                && digest_text(&receipt.preview_digest)
            {
                Ok(receipt)
            } else {
                Err("No exact draft preview was confirmed. Nothing was opened.")
            }
        });
        if PAIRING.get() != pairing
            || active_dialog().is_none()
            || !REVIEW.with_borrow(|r| r.as_ref().is_some_and(|v| v.token == ticket && v.pending))
        {
            return;
        }
        REVIEW.with_borrow_mut(|r| {
            if let Some(review) = r.as_mut() {
                review.pending = false;
            }
        });
        busy(false);
        if source_for(index, destination).as_ref() != Some(&source) {
            status("The message, workspace or destination draft changed. Nothing was opened.");
            return;
        }
        match result {
            Ok(receipt) if confirmation => {
                if preview.as_ref() != Some(&receipt) {
                    status("The earlier dialogue changed. Cancel and review again.");
                    return;
                }
                if destination == Some(Destination::Current) {
                    if !accept_current(&receipt) {
                        status("The current empty composer changed. No message was inserted.");
                    }
                    return;
                }
                let accepted = SESSION.with_borrow_mut(|s| {
                    if !s.desktop || !s.paired || s.start_stale || s.pending_revision.is_some() {
                        return false;
                    }
                    let Some(w) = s.data.as_ref() else {
                        return false;
                    };
                    chat::fork_draft::adopt(&mut s.chat, w, &receipt, include_earlier)
                });
                if accepted {
                    close(false);
                    // Existing New chat navigation, not chat.send. It
                    // retains the old composer and does an ordinary readback.
                    super::action("chat.new", None);
                } else {
                    status("The draft could not be opened without replacing existing work.");
                }
            }
            Ok(receipt) => {
                if show_receipt(&receipt).is_some() {
                    REVIEW.with_borrow_mut(|r| {
                        if let Some(review) = r.as_mut() {
                            review.receipt = Some(receipt);
                        }
                    });
                    status("");
                }
            }
            Err(message) => status(message),
        }
    });
    Some(())
}

pub(in crate::browser) fn click(kind: &str, button: &Element) {
    if !button.is_connected() || button.has_attribute("disabled") {
        return;
    }
    if kind == "fork-draft.open" && button.id() == OPEN && element(OPEN).as_ref() == Some(button) {
        let _ = open();
        return;
    }
    let Some(dialog) = active_dialog() else {
        return;
    };
    if !dialog.contains(Some(button)) {
        return;
    }
    match (kind, button.id().as_str()) {
        ("fork-draft.preview", PREVIEW) => {
            let _ = request(None);
        }
        ("fork-draft.confirm", CONFIRM) => {
            let _ = request(Some(Destination::New));
        }
        ("fork-draft.confirm-current", CURRENT) => {
            if unique("#fork-draft-confirm-current").as_ref() == Some(button)
                && button.parent_element().as_ref() == element(STAGE).as_ref()
            {
                let _ = request(Some(Destination::Current));
            }
        }
        ("fork-draft.cancel", "fork-draft-cancel") => close(true),
        _ => {}
    }
}
