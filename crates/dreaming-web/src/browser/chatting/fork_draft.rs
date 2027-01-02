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
const OLDER: &str = "fork-draft-older";
const NEWER: &str = "fork-draft-newer";

#[derive(Clone, Copy)]
enum BrowseStep {
    Older,
    Newer,
}

impl BrowseStep {
    fn selector(self) -> &'static str {
        match self {
            Self::Older => "#fork-draft-older",
            Self::Newer => "#fork-draft-newer",
        }
    }
}

// Listing order is the host's descending, unique message ordinals. It is
// not a locally inferred transcript history or a wrapping index.
fn adjacent(listing: &Listing, source: &Source, step: BrowseStep) -> Option<u32> {
    if !listing.valid() || !source.valid() || listing.anchor != source.anchor() {
        return None;
    }
    let at = listing.choices.iter().position(|choice| choice.message_index == source.message_index)?;
    let index = match step {
        BrowseStep::Older => at.checked_add(1)?,
        BrowseStep::Newer => at.checked_sub(1)?,
    };
    listing.choices.get(index).map(|choice| choice.message_index)
}

fn picker_markup(listing: &Listing, selected: Option<u32>) -> maud::Markup {
    html! {
        label for="fork-draft-message" { "Choose a recent user message" }
        select #fork-draft-message {
            option value="" { "Choose a message" }
            @for choice in &listing.choices {
                option value=(choice.message_index) selected[selected == Some(choice.message_index)] { (choice.label) }
            }
        }
        button #fork-draft-preview type="button" data-action="fork-draft.preview" {
            "Review earlier dialogue"
        }
    }
}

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ReviewScope {
    token: u32,
    pairing: u32,
    navigation: u32,
}

impl ReviewScope {
    fn live(token: u32) -> Self {
        Self { token, pairing: PAIRING.get(), navigation: NAVIGATION.get() }
    }
}

#[derive(Clone)]
struct Mount {
    scope: ReviewScope,
    dialog: HtmlDialogElement,
    stage: Element,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ownership { Foreign, RetiredNavigation, Current }

// Equal chat/anchor/receipt text is not evidence that the same navigation
// still owns the request: a palette switch to the same chat is navigation.
fn ownership(
    opened: ReviewScope, recorded: Option<(ReviewScope, bool)>, live: ReviewScope,
    pending: bool, exact_mount: bool,
) -> Ownership {
    if !exact_mount || recorded != Some((opened, pending))
        || live.token != opened.token || live.pairing != opened.pairing
    {
        Ownership::Foreign
    } else if live.navigation != opened.navigation {
        Ownership::RetiredNavigation
    } else {
        Ownership::Current
    }
}

struct Review {
    mount: Mount,
    // The accepted bounded labels are retained only until this review closes.
    listing: Option<Listing>,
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
    let dialog = unique("#fork-draft-dialog")?.dyn_into::<HtmlDialogElement>().ok()?;
    dialog.open().then_some(dialog)
}

fn mounted() -> Option<Mount> {
    REVIEW.with_borrow(|r| r.as_ref().map(|v| v.mount.clone()))
}

impl Mount {
    fn same_nodes(&self) -> bool {
        unique("#fork-draft-dialog").is_some_and(|node| node.is_same_node(Some(&self.dialog)))
            && unique("#fork-draft-stage").as_ref() == Some(&self.stage)
            && self.stage.parent_element().is_some_and(|node| node.is_same_node(Some(&self.dialog)))
            && self.dialog.parent_element().is_some_and(|node| {
                document().body().is_some_and(|body| node.is_same_node(Some(&body)))
            })
    }

    fn current(&self, pending: bool) -> bool {
        let recorded = REVIEW.with_borrow(|r| {
            let v = r.as_ref()?;
            (v.mount.dialog == self.dialog && v.mount.stage == self.stage)
                .then_some((v.mount.scope, v.pending))
        });
        match ownership(self.scope, recorded, ReviewScope::live(SERIAL.get()), pending,
            self.dialog.open() && self.same_nodes()) {
            Ownership::Current => true,
            Ownership::Foreign => false,
            Ownership::RetiredNavigation => {
                // No close()/focus()/status on a later view. Remove only the
                // connected sibling this exact Review owns, not an ID lookup.
                REVIEW.take();
                self.dialog.remove();
                false
            }
        }
    }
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
    let Some(review) = REVIEW.take() else { return };
    let mount = review.mount;
    let same_view = mount.scope == ReviewScope::live(SERIAL.get()) && mount.same_nodes();
    if same_view && mount.dialog.open() {
        mount.dialog.close();
    }
    mount.dialog.remove();
    if restore && same_view && mount.scope == ReviewScope::live(SERIAL.get())
        && matches!(document().query_selector("dialog[open], [aria-modal=true]"), Ok(None))
    {
        focus(OPEN);
    }
}

pub(in crate::browser) fn closed(event: &Event) {
    if let Some(mount) = mounted() {
        if event.target().and_then(|e| e.dyn_into::<HtmlDialogElement>().ok()).as_ref() == Some(&mount.dialog)
            && !mount.dialog.open()
        {
            close(true);
        }
    }
}

pub(super) fn invalidate() {
    if REVIEW.with_borrow(Option::is_some) {
        let same_view = mounted().is_some_and(|m| {
            m.scope == ReviewScope::live(SERIAL.get()) && m.same_nodes()
        });
        close(true);
        if same_view {
            outer_status("The workspace changed. Review again. No draft was opened.");
        }
    }
}

fn open() -> Option<()> {
    if !allowed() || REVIEW.with_borrow(Option::is_some) || element(DIALOG).is_some() {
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
    let scope = ReviewScope::live(SERIAL.get().checked_add(1)?);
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
    let Some(stage) = unique("#fork-draft-stage").filter(|stage| {
        stage.parent_element().is_some_and(|node| node.is_same_node(Some(&dialog)))
    }) else {
        dialog.remove();
        return None;
    };
    if dialog.show_modal().is_err() {
        dialog.remove();
        return None;
    }
    SERIAL.set(scope.token);
    let mount = Mount { scope, dialog, stage };
    REVIEW.set(Some(Review {
        mount: mount.clone(),
        listing: None,
        receipt: None,
        current,
        pending: true,
    }));
    if !mount.current(true) { return None; }
    outer_status("");
    spawn_local(async move {
        if !mount.current(true) { return; }
        let result = exchange::<Listing>(Query::Choices {
            anchor: anchor.clone(),
        })
        .await;
        if !mount.current(true) { return; }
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
                mount.stage.set_inner_html(&picker_markup(&listing, None).into_string());
                REVIEW.with_borrow_mut(|r| {
                    if let Some(review) = r.as_mut() {
                        review.listing = Some(listing);
                    }
                });
                status("");
                if document().active_element().is_some_and(|el| mount.dialog.contains(Some(&el))) {
                    focus(SELECT);
                }
            }
            Ok(_) => status("The workspace or chat changed. No draft was opened."),
            Err(message) => status(message),
        }
    });
    Some(())
}

fn busy(value: bool) {
    for id in [SELECT, INCLUDE, PREVIEW, CONFIRM, CURRENT, OLDER, NEWER] {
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
    let (older, newer) = REVIEW.with_borrow(|r| {
        r.as_ref().and_then(|review| review.listing.as_ref()).map(|listing| {
            (
                adjacent(listing, &material.source, BrowseStep::Older).is_some(),
                adjacent(listing, &material.source, BrowseStep::Newer).is_some(),
            )
        })
    }).unwrap_or((false, false));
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
        @if older || newer {
            p { "Choose another message to review. Nothing is inserted or sent." }
            @if older {
                button #fork-draft-older type="button" data-action="fork-draft.older" {
                    "Choose older message"
                }
            }
            @if newer {
                button #fork-draft-newer type="button" data-action="fork-draft.newer" {
                    "Choose newer message"
                }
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

// From an accepted preview, return to the existing picker with one other
// exact listed ordinal selected. No preview/confirm exchange or draft edit.
fn browse(step: BrowseStep, button: &Element) -> Option<()> {
    let mount = mounted()?;
    if !mount.current(false) { return None; }
    let stage = &mount.stage;
    if unique(step.selector()).as_ref() != Some(button)
        || button.parent_element().as_ref() != Some(stage)
        || unique("#fork-draft-review-heading").as_ref().and_then(|node| node.parent_element()).as_ref() != Some(stage)
    {
        return None;
    }
    let (listing, receipt) = REVIEW.with_borrow(|r| {
        let review = r.as_ref()?;
        Some((review.listing.clone()?, review.receipt.clone()?))
    })?;
    let index = receipt.material.source.message_index as usize;
    if !allowed()
        || !listing_current(&listing)
        || source_for(index, None).as_ref() != Some(&receipt.material.source)
        || !receipt.material.valid()
        || !digest_text(&receipt.preview_digest)
    {
        close(true);
        outer_status("The workspace or chat changed. Review again. No draft was opened.");
        return None;
    }
    let selected = adjacent(&listing, &receipt.material.source, step)?;
    // The same live review is still owned. Retire the old receipt before
    // replacing its preview and optional quoted-context checkbox.
    REVIEW.with_borrow_mut(|r| {
        let review = r.as_mut().filter(|review| {
            !review.pending
                && review.mount.scope == mount.scope
                && review.listing.as_ref() == Some(&listing)
                && review.receipt.as_ref() == Some(&receipt)
        })?;
        review.receipt = None;
        Some(())
    })?;
    stage.set_inner_html(&picker_markup(&listing, Some(selected)).into_string());
    status("");
    if unique("#fork-draft-message").as_ref().and_then(|node| node.parent_element()).as_ref() == Some(stage) {
        focus(SELECT);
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
    let mount = mounted()?;
    if !mount.current(false) || !allowed() { return None; }
    let (listing, preview) = REVIEW.with_borrow(|r| {
        let review = r.as_ref()?;
        Some((review.listing.clone(), review.receipt.clone()))
    })?;
    let index = if confirmation {
        preview.as_ref()?.material.source.message_index as usize
    } else {
        if preview.is_some() {
            return None;
        }
        let Some(listing) = listing.as_ref().filter(|listing| listing_current(listing)) else {
            status("The workspace or chat changed. Cancel and review again.");
            return None;
        };
        let chosen = element(SELECT)?
            .dyn_into::<HtmlSelectElement>()
            .ok()?
            .value();
        let Some(index) = chosen.parse::<u32>().ok().filter(|i| {
            listing.choices.iter().any(|choice| choice.message_index == *i)
        }) else {
            status("Choose a user message first.");
            return None;
        };
        index as usize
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
        if !mount.current(true) { return; }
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
        if !mount.current(true) { return; }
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
                if show_receipt(&receipt).is_some() && mount.current(false) {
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
    let stage_button = |id: &str| {
        unique(&format!("#{id}")).as_ref() == Some(button)
            && button.parent_element().as_ref() == unique("#fork-draft-stage").as_ref()
    };
    match (kind, button.id().as_str()) {
        ("fork-draft.preview", PREVIEW) if stage_button(PREVIEW) => {
            let _ = request(None);
        }
        ("fork-draft.older", OLDER) => {
            let _ = browse(BrowseStep::Older, button);
        }
        ("fork-draft.newer", NEWER) => {
            let _ = browse(BrowseStep::Newer, button);
        }
        ("fork-draft.confirm", CONFIRM) if stage_button(CONFIRM) => {
            let _ = request(Some(Destination::New));
        }
        ("fork-draft.confirm-current", CURRENT) => {
            if stage_button(CURRENT) {
                let _ = request(Some(Destination::Current));
            }
        }
        ("fork-draft.cancel", "fork-draft-cancel") if mounted().is_some_and(|m| {
            m.dialog == dialog && m.same_nodes()
                && unique("#fork-draft-cancel").as_ref() == Some(button)
        }) => close(true),
        _ => {}
    }
}

#[cfg(test)]
mod review_navigation_tests {
    use super::*;
    use dreaming_ui_contract::fork_draft::Choice;

    fn fixture() -> (Listing, Source) {
        let anchor = Anchor {
            project_id: "project".into(),
            read_epoch: format!("sha256:{}", "a".repeat(64)),
            thread_id: "chat".into(),
            turn_id: "turn".into(),
            archive_revision: 3,
        };
        let prompt = "same 🦀 <owner>";
        let listing = Listing {
            anchor: anchor.clone(),
            choices: [9, 4, 1].into_iter().map(|message_index| Choice {
                message_index,
                label: dreaming_ui_contract::fork_draft::choice_label(message_index, prompt),
            }).collect(),
        };
        let source = Source {
            project_id: anchor.project_id,
            read_epoch: anchor.read_epoch,
            thread_id: anchor.thread_id,
            turn_id: anchor.turn_id,
            archive_revision: anchor.archive_revision,
            message_index: 4,
            text: prompt.into(),
        };
        (listing, source)
    }

    #[test]
    fn review_navigation_only_moves_to_adjacent_offered_ordinal_without_wrap() {
        let (mut listing, mut source) = fixture();
        assert_eq!(adjacent(&listing, &source, BrowseStep::Older), Some(1));
        assert_eq!(adjacent(&listing, &source, BrowseStep::Newer), Some(9));
        source.message_index = 9;
        assert_eq!(adjacent(&listing, &source, BrowseStep::Newer), None);
        assert_eq!(adjacent(&listing, &source, BrowseStep::Older), Some(4));
        source.message_index = 1;
        assert_eq!(adjacent(&listing, &source, BrowseStep::Older), None);
        assert_eq!(adjacent(&listing, &source, BrowseStep::Newer), Some(4));
        // Same raw text is not an identity witness for unoffered rows.
        source.message_index = 8;
        assert_eq!(adjacent(&listing, &source, BrowseStep::Older), None);
        source.message_index = 4;
        source.archive_revision += 1;
        assert_eq!(adjacent(&listing, &source, BrowseStep::Older), None);
        source.archive_revision -= 1;
        source.read_epoch = format!("sha256:{}", "b".repeat(64));
        assert_eq!(adjacent(&listing, &source, BrowseStep::Newer), None);
        source.read_epoch = listing.anchor.read_epoch.clone();
        listing.choices[0].message_index = 4;
        assert_eq!(adjacent(&listing, &source, BrowseStep::Older), None);
    }

    #[test]
    fn review_navigation_returns_to_explicit_review_with_exact_selection_only() {
        let (listing, source) = fixture();
        let selected = adjacent(&listing, &source, BrowseStep::Older);
        let original = picker_markup(&listing, None).into_string();
        let returned = picker_markup(&listing, selected).into_string();
        assert_eq!(returned.replace("value=\"1\" selected", "value=\"1\""), original);
        assert!(returned.contains("value=\"1\" selected"));
        assert_eq!(returned.matches(" selected").count(), 1);
        assert!(returned.contains("Choose a recent user message"));
        assert!(returned.contains("data-action=\"fork-draft.preview\""));
        assert!(returned.contains("Review earlier dialogue"));
        assert!(!returned.contains("fork-draft.confirm"));
        assert!(!returned.contains("fork-draft-context"));
        assert!(!returned.contains("<owner>"));
    }

    #[test]
    fn review_navigation_same_chat_reentry_retires_owned_idle_and_held_replies() {
        let at_open = ReviewScope { token: 7, pairing: 11, navigation: 23 };
        let same_chat_again = ReviewScope { navigation: 24, ..at_open };
        for pending in [false, true] {
            let recorded = Some((at_open, pending));
            assert_eq!(ownership(at_open, recorded, at_open, pending, true), Ownership::Current);
            assert_eq!(ownership(at_open, recorded, same_chat_again, pending, true),
                Ownership::RetiredNavigation);
        }
    }

    #[test]
    fn review_navigation_stale_callback_cannot_retire_a_foreign_mount_or_pending_phase() {
        let opened = ReviewScope { token: 7, pairing: 11, navigation: 23 };
        let later = ReviewScope { navigation: 24, ..opened };
        let reissued = ReviewScope { token: 8, ..later };
        let repaired = ReviewScope { pairing: 12, ..later };
        for (recorded, live, dom) in [
            (None, later, true),
            (Some((reissued, true)), reissued, true),
            (Some((opened, true)), reissued, true),
            (Some((opened, true)), repaired, true),
            (Some((opened, false)), later, true),
            (Some((opened, true)), later, false),
        ] {
            assert_eq!(ownership(opened, recorded, live, true, dom), Ownership::Foreign);
        }
    }
}
