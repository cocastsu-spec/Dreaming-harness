//! A two-read desktop-only review that opens a local, unsent text draft.
//! A late reply never selects a chat or changes a draft after cancellation.
use super::*;
use dreaming_ui_contract::fork_draft::{digest_text, Listing, Query, Receipt, Role, Source, ROUTE};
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

struct Review {
    token: u32,
    pairing: u32,
    listed: Vec<usize>,
    receipt: Option<Receipt>,
    pending: bool,
}

thread_local! {
    static SERIAL: Cell<u32> = const { Cell::new(0) };
    static REVIEW: RefCell<Option<Review>> = const { RefCell::new(None) };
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
    let current = SESSION.with_borrow(|s| chat::fork_draft::anchor(&s.chat, workspace(s)?));
    let Some(anchor) = current else {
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
                "Open this request in an unsent New chat draft. The original conversation is unchanged."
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
                    && SESSION.with_borrow(|s| {
                        workspace(s).is_some_and(|w| {
                            chat::fork_draft::accepts_listing(&s.chat, w, &listing)
                        })
                    }) =>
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
    for id in [SELECT, INCLUDE, PREVIEW, CONFIRM] {
        if let Some(element) = element(id) {
            let _ = element.toggle_attribute_with_force("disabled", value);
        }
    }
}

fn show_receipt(receipt: &Receipt) -> Option<()> {
    let material = &receipt.material;
    let stage = element(STAGE)?;
    stage.set_inner_html(&html! {
        h3 { "Message to edit" }
        pre dir="auto" tabindex="0" { (material.source.text) }
        @if !material.earlier.is_empty() {
            details open {
                summary { "Earlier dialogue · quoted reference" }
                @for quote in &material.earlier {
                    p { @match quote.role { Role::User => {"Earlier user"}, Role::Assistant => {"Earlier assistant"} } }
                    pre dir="auto" tabindex="0" { (quote.text) }
                }
            }
            label {
                input #fork-draft-context type="checkbox";
                " Include this quoted dialogue in the editable draft"
            }
        }
        @if let Some(omitted) = material.omitted.count().filter(|n| *n > 0) {
            p {
                (omitted) " earlier items not included. Older, larger or internal messages are left out."
            }
        }
        p {
            "Nothing is sent now. Choose a provider separately. This does not resume the old session or carry its access."
        }
        button #fork-draft-confirm type="button" data-action="fork-draft.confirm" { "Open unsent draft" }
    }.into_string());
    focus(CONFIRM);
    Some(())
}

fn current_source(index: usize) -> Option<Source> {
    if !allowed() {
        return None;
    }
    SESSION.with_borrow(|s| chat::fork_draft::source(&s.chat, workspace(s)?, index))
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

fn request(confirmation: bool) -> Option<()> {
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
    let Some(source) = current_source(index) else {
        status("The current chat changed or New chat has a draft. Cancel and review again.");
        return None;
    };
    let include_earlier = confirmation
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
        if current_source(index).as_ref() != Some(&source) {
            status("The message, workspace or destination draft changed. Nothing was opened.");
            return;
        }
        match result {
            Ok(receipt) if confirmation => {
                if preview.as_ref() != Some(&receipt) {
                    status("The earlier dialogue changed. Cancel and review again.");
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
            let _ = request(false);
        }
        ("fork-draft.confirm", CONFIRM) => {
            let _ = request(true);
        }
        ("fork-draft.cancel", "fork-draft-cancel") => close(true),
        _ => {}
    }
}
