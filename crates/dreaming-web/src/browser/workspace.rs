//! Modal navigation and native read-only project records. Never forward
//! arbitrary DOM strings to action().
use super::*;
use crate::view::workspace::{InventoryPage, KnowledgeRead};
use std::rc::Rc;
use web_sys::HtmlDialogElement;

const ID: &str = "workspace-actions";
const KNOWLEDGE_ROUTE: &str = "/api/v1/project-knowledge";
const KNOWLEDGE_CHANGED: &str = "Project changed. Close and reopen Project actions.";
type Listener = Closure<dyn FnMut(Event)>;

struct KnowledgeListeners {
    dialog: HtmlDialogElement,
    click: Listener,
    submit: Listener,
}

impl Drop for KnowledgeListeners {
    fn drop(&mut self) {
        let _ = self
            .dialog
            .remove_event_listener_with_callback("click", self.click.as_ref().unchecked_ref());
        let _ = self
            .dialog
            .remove_event_listener_with_callback("submit", self.submit.as_ref().unchecked_ref());
    }
}

thread_local! {
    static KNOWLEDGE_LISTENERS: RefCell<Option<KnowledgeListeners>> = const { RefCell::new(None) };
}

// A whole-workspace redraw bypasses the dialog's close event. Do not
// retain its detached node (including local query and result text).
pub(super) fn detached() {
    if KNOWLEDGE_LISTENERS.with_borrow(|v| v.as_ref().is_some_and(|v| !v.dialog.is_connected())) {
        KNOWLEDGE_LISTENERS.take();
    }
}

pub(super) fn open() {
    if rebind::preparing()
        || document()
            .query_selector("dialog[open]")
            .ok()
            .flatten()
            .is_some()
    {
        return;
    }
    let Some(markup) = SESSION.with_borrow(view::workspace::dialog) else {
        return;
    };
    let Some(root) = element("workspace") else {
        return;
    };
    if root
        .insert_adjacent_html("beforeend", &markup.into_string())
        .is_err()
    {
        return;
    }
    if let Some(dialog) = element(ID).and_then(|el| el.dyn_into::<HtmlDialogElement>().ok()) {
        if dialog.show_modal().is_err() {
            dialog.remove();
        } else {
            bind_knowledge(dialog);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct KnowledgeScope {
    project: String,
    revision: u64,
    pairing: u32,
}

#[derive(Default)]
struct KnowledgeState {
    pending: bool,
    retired: bool,
    last_page: Option<InventoryPage>,
    visible_page: Option<InventoryPage>,
}

#[derive(Clone, Copy)]
enum KnowledgeAction {
    List,
    Search,
    Previous,
    Next,
}

fn knowledge_scope() -> Option<KnowledgeScope> {
    if BUSY.get() || rebind::preparing() {
        return None;
    }
    SESSION.with_borrow(|session| {
        let w = session.data.as_ref()?;
        (session.desktop
            && session.paired
            && session.ready
            && !session.start_stale
            && session.pending_revision.is_none())
        .then(|| KnowledgeScope {
            project: w.project_id.clone(),
            revision: w.revision,
            pairing: PAIRING.get(),
        })
    })
}

fn current_dialog(dialog: &HtmlDialogElement) -> bool {
    dialog.open()
        && dialog.is_connected()
        && element(ID).is_some_and(|el| dialog.is_same_node(Some(&el)))
}

fn inside(dialog: &HtmlDialogElement, selector: &str) -> Option<Element> {
    dialog.query_selector(selector).ok().flatten()
}

fn knowledge_status(dialog: &HtmlDialogElement, value: &str) {
    if let Some(el) = inside(dialog, "#project-knowledge-state") {
        el.set_text_content(Some(value));
    }
}

fn bind_knowledge(dialog: HtmlDialogElement) {
    KNOWLEDGE_LISTENERS.take();
    if inside(&dialog, "#project-knowledge-list").is_none() {
        return;
    }
    let Some(scope) = knowledge_scope() else {
        knowledge_status(&dialog, KNOWLEDGE_CHANGED);
        return;
    };
    let state = Rc::new(RefCell::new(KnowledgeState::default()));
    let listener = |search: bool| {
        let state = Rc::clone(&state);
        let scope = scope.clone();
        Closure::wrap(Box::new(move |event: Event| {
            if !event.is_trusted() {
                return;
            }
            let Some((dialog, target)) = event
                .current_target()
                .and_then(|t| t.dyn_into::<HtmlDialogElement>().ok())
                .zip(event.target().and_then(|t| t.dyn_into::<Element>().ok()))
            else {
                return;
            };
            let action = if search {
                (target.id() == "project-knowledge-search").then_some(KnowledgeAction::Search)
            } else {
                target
                    .closest("button")
                    .ok()
                    .flatten()
                    .filter(|button| dialog.contains(Some(button)))
                    .and_then(|button| match button.id().as_str() {
                        "project-knowledge-list" => Some(KnowledgeAction::List),
                        "project-knowledge-previous" => Some(KnowledgeAction::Previous),
                        "project-knowledge-next" => Some(KnowledgeAction::Next),
                        _ => None,
                    })
            };
            if let Some(action) = action {
                event.prevent_default();
                request_knowledge(dialog, scope.clone(), Rc::clone(&state), action);
            }
        }) as Box<dyn FnMut(Event)>)
    };
    let bindings = KnowledgeListeners {
        dialog,
        click: listener(false),
        submit: listener(true),
    };
    if bindings
        .dialog
        .add_event_listener_with_callback("click", bindings.click.as_ref().unchecked_ref())
        .is_ok()
        && bindings
            .dialog
            .add_event_listener_with_callback("submit", bindings.submit.as_ref().unchecked_ref())
            .is_ok()
    {
        KNOWLEDGE_LISTENERS.replace(Some(bindings));
    }
}

fn knowledge_pages(dialog: &HtmlDialogElement, page: Option<InventoryPage>, pending: bool) {
    let previous = page.and_then(InventoryPage::previous);
    let next = page.and_then(InventoryPage::next);
    if let Some(pages) = inside(dialog, "#project-knowledge-pages") {
        if previous.is_some() || next.is_some() {
            let _ = pages.remove_attribute("hidden");
        } else {
            let _ = pages.set_attribute("hidden", "");
        }
    }
    for (id, direction) in [
        ("#project-knowledge-previous", previous),
        ("#project-knowledge-next", next),
    ] {
        if let Some(button) = inside(dialog, id) {
            let _ = button.set_attribute(
                "aria-disabled",
                if pending || direction.is_none() {
                    "true"
                } else {
                    "false"
                },
            );
        }
    }
}

fn retire_knowledge(state: &RefCell<KnowledgeState>, dialog: &HtmlDialogElement) {
    *state.borrow_mut() = KnowledgeState {
        retired: true,
        ..Default::default()
    };
    knowledge_pages(dialog, None, false);
    if let Some(result) = inside(dialog, "#project-knowledge-results") {
        result.set_text_content(None);
        let _ = result.remove_attribute("aria-busy");
    }
    for (selector, flag) in [
        ("#project-knowledge-list", "aria-disabled"),
        ("#project-knowledge-submit", "aria-disabled"),
        ("#project-knowledge-query", "readonly"),
    ] {
        if let Some(el) = inside(dialog, selector) {
            let _ = el.set_attribute(flag, "true");
        }
    }
}

fn knowledge_busy(dialog: &HtmlDialogElement, result: &Element, busy: bool) {
    for (el, attr) in [
        (Some(result.clone()), "aria-busy"),
        (inside(dialog, "#project-knowledge-list"), "aria-disabled"),
        (inside(dialog, "#project-knowledge-submit"), "aria-disabled"),
        (inside(dialog, "#project-knowledge-query"), "readonly"),
    ] {
        if let Some(el) = el {
            if busy {
                let _ = el.set_attribute(attr, "true");
            } else {
                let _ = el.remove_attribute(attr);
            }
        }
    }
}

fn reveal_knowledge(dialog: &HtmlDialogElement, item: &Element) {
    let bounds = dialog.get_bounding_client_rect();
    let row = item.get_bounding_client_rect();
    let top = inside(dialog, ":scope > .title")
        .map(|title| title.get_bounding_client_rect().bottom())
        .unwrap_or_else(|| bounds.top())
        .max(bounds.top())
        + 6.0;
    let bottom = bounds.bottom() - 6.0;
    if bottom <= top {
        return;
    }
    // Only move the modal's own viewport, by the smallest amount. Keep
    // keyboard focus on the input or button that requested the result.
    let movement = if row.height() > bottom - top || row.top() < top {
        row.top() - top
    } else {
        (row.bottom() - bottom).max(0.0)
    };
    let pixels = scroll_units(dialog, movement);
    if pixels != 0 {
        dialog.set_scroll_top(dialog.scroll_top().saturating_add(pixels));
    }
}

fn knowledge_feedback(dialog: &HtmlDialogElement, value: &str) {
    if !current_dialog(dialog) {
        return;
    }
    if let Some(status) = inside(dialog, "#project-knowledge-state") {
        status.set_text_content(Some(value));
        reveal_knowledge(dialog, &status);
    }
}

fn request_knowledge(
    dialog: HtmlDialogElement,
    scope: KnowledgeScope,
    state: Rc<RefCell<KnowledgeState>>,
    action: KnowledgeAction,
) {
    if !current_dialog(&dialog) {
        return;
    }
    let (offset, active_page) = {
        let state = state.borrow();
        if state.pending || state.retired {
            return;
        }
        let offset = match action {
            KnowledgeAction::List => Some(state.last_page.map_or(0, InventoryPage::offset)),
            KnowledgeAction::Search => None,
            KnowledgeAction::Previous => state.visible_page.and_then(InventoryPage::previous),
            KnowledgeAction::Next => state.visible_page.and_then(InventoryPage::next),
        };
        if offset.is_none() && !matches!(action, KnowledgeAction::Search) {
            return;
        }
        (offset, state.visible_page)
    };
    let Some(result) = inside(&dialog, "#project-knowledge-results") else {
        return;
    };
    result.set_text_content(None);
    if knowledge_scope().as_ref() != Some(&scope) {
        retire_knowledge(&state, &dialog);
        return knowledge_feedback(&dialog, KNOWLEDGE_CHANGED);
    }
    let query = if offset.is_none() {
        state.borrow_mut().visible_page = None;
        knowledge_pages(&dialog, None, false);
        let Some(input) = inside(&dialog, "#project-knowledge-query")
            .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        else {
            return;
        };
        let value = input.value();
        if value.trim().is_empty()
            || value.len() > 256
            || value.chars().any(|c| c.is_control() && c != '\t')
        {
            return knowledge_feedback(&dialog, "Enter one line of text, up to 256 UTF-8 bytes.");
        }
        Some(value)
    } else {
        None
    };
    state.borrow_mut().pending = true;
    knowledge_pages(
        &dialog,
        if offset.is_some() { active_page } else { None },
        true,
    );
    knowledge_busy(&dialog, &result, true);
    knowledge_status(&dialog, "Reading this project's records…");
    spawn_local(async move {
        // The task may start after the owner dismissed the dialog; do not
        // initiate even a read if it no longer owns this view.
        let reply = if current_dialog(&dialog) && knowledge_scope().as_ref() == Some(&scope) {
            let mut input = json!({"projectId": scope.project, "expectedRevision": scope.revision});
            if let Some(query) = &query {
                input["query"] = json!(query);
            } else if let Some(offset) = offset {
                input["offset"] = json!(offset);
            }
            read_knowledge(input).await
        } else {
            Err(409)
        };
        state.borrow_mut().pending = false;
        if !current_dialog(&dialog) || !result.is_connected() || !dialog.contains(Some(&result)) {
            return;
        }
        knowledge_busy(&dialog, &result, false);
        if knowledge_scope().as_ref() != Some(&scope) {
            retire_knowledge(&state, &dialog);
            return knowledge_feedback(&dialog, KNOWLEDGE_CHANGED);
        }
        let read = match (offset, query.as_deref()) {
            (Some(page), None) => KnowledgeRead::Inventory(page),
            (None, Some(query)) => KnowledgeRead::Search(query),
            _ => return,
        };
        let message = match reply {
            Ok(value) => match view::workspace::knowledge_report(
                &value,
                &scope.project,
                scope.revision,
                read,
            ) {
                Some(report) => {
                    let mut state = state.borrow_mut();
                    state.visible_page = report.inventory;
                    if let Some(page) = report.inventory {
                        state.last_page = Some(page);
                    }
                    knowledge_pages(&dialog, report.inventory, false);
                    result.set_inner_html(&report.markup.into_string());
                    if let Ok(Some(first)) = result.query_selector("li") {
                        knowledge_status(&dialog, report.status);
                        reveal_knowledge(&dialog, &first);
                    } else {
                        knowledge_feedback(&dialog, report.status);
                    }
                    return;
                }
                None => {
                    retire_knowledge(&state, &dialog);
                    return knowledge_feedback(
                        &dialog,
                        "Could not verify a response for this project.",
                    );
                }
            },
            Err(401 | 403) => {
                retire_knowledge(&state, &dialog);
                return knowledge_feedback(&dialog, "Project knowledge access was denied.");
            }
            Err(409) => {
                retire_knowledge(&state, &dialog);
                return knowledge_feedback(&dialog, KNOWLEDGE_CHANGED);
            }
            Err(429) => "Project knowledge is busy. No records were shown.",
            Err(422) => "These records or this search exceed the supported limits.",
            _ => "Project knowledge is unavailable. No records were shown.",
        };
        state.borrow_mut().visible_page = None;
        knowledge_pages(&dialog, None, false);
        knowledge_feedback(&dialog, message);
    });
}

async fn read_knowledge(input: Value) -> Result<Value, u16> {
    let deadline = ReadbackDeadline::arm().map_err(|_| 0_u16)?;
    let response = send(KNOWLEDGE_ROUTE, Some(input.to_string()), Some(&deadline))
        .await
        .map_err(|_| 0_u16)?;
    if !response.ok() {
        return Err(response.status());
    }
    let body = JsFuture::from(response.text().map_err(|_| 0_u16)?)
        .await
        .map_err(|_| 0_u16)?
        .as_string()
        .ok_or(0_u16)?;
    // The host caps output separately; do not decode an unexpectedly
    // oversized response into a new document.
    if body.len() > 128 * 1024 {
        return Err(0);
    }
    serde_json::from_str(&body).map_err(|_| 0_u16)
}

fn restore_focus() {
    // A responsive layout can remove the launcher while this dialog is open.
    if drawer::covering() {
        drawer::sync();
    } else if document()
        .active_element()
        .is_none_or(|el| el.tag_name() == "BODY")
    {
        for id in ["project-actions", "toggle-nav", "toggle-rail"] {
            focus(id);
            if document().active_element().is_some_and(|el| el.id() == id) {
                break;
            }
        }
    }
}

pub(super) fn close() {
    if let Some(dialog) = element(ID).and_then(|el| el.dyn_into::<HtmlDialogElement>().ok()) {
        KNOWLEDGE_LISTENERS.take();
        dialog.close();
        dialog.remove();
        restore_focus();
    }
}

// Browser-initiated dismissals, including platform Back, need the same cleanup.
// A late close notification must never remove a newly opened dialog.
pub(super) fn closed(ev: &Event) {
    if let Some(dialog) = ev
        .target()
        .and_then(|t| t.dyn_into::<HtmlDialogElement>().ok())
    {
        if dialog.id() == ID && dialog.is_connected() && !dialog.open() {
            KNOWLEDGE_LISTENERS.take();
            dialog.remove();
            restore_focus();
        }
    }
}

// Switching panes can otherwise erase a private question or an unsaved
// Supervisor configuration. Compare fields in place: never copy them into
// the launcher, cache them, or carry a draft across conversations.
fn editing() -> bool {
    let Some(panel) = element("detail-content") else {
        return false;
    };
    let Ok(fields) = panel.query_selector_all("textarea, input, select") else {
        return true;
    };
    (0..fields.length()).any(|i| {
        let Some(field) = fields.item(i) else {
            return true;
        };
        if let Some(area) = field.dyn_ref::<HtmlTextAreaElement>() {
            area.default_value()
                .ok()
                .is_none_or(|prior| prior != area.value())
        } else if let Some(input) = field.dyn_ref::<HtmlInputElement>() {
            // The HTML default checkbox value is "on" even when no value
            // attribute is present. Compare checkedness, not that payload.
            match input.type_().as_str() {
                "checkbox" | "radio" => input.checked() != input.default_checked(),
                _ => input.value() != input.default_value(),
            }
        } else if let Some(select) = field.dyn_ref::<HtmlSelectElement>() {
            let selected = select
                .query_selector("option[selected]")
                .ok()
                .flatten()
                .or_else(|| select.query_selector("option:enabled").ok().flatten());
            selected.is_some_and(|option| {
                option
                    .get_attribute("value")
                    .or_else(|| option.text_content())
                    .as_deref()
                    != Some(&select.value())
            })
        } else {
            true
        }
    })
}

// Order matters: dismissing a navigation drawer or palette does not replace
// Details. Do not block those operations or other unrelated shortcuts.
pub(super) fn guard_panel_change(name: &str) -> bool {
    if !matches!(
        name,
        "tasks"
            | "profiles"
            | "router"
            | "inspect"
            | "dismiss"
            | "supervisor"
            | "scope-primary"
            | "scope-mission"
    ) || !SESSION.with_borrow(|s| {
        s.inspect && s.panel == Panel::Supervisor && !s.menu && (name != "dismiss" || !s.nav)
    }) || !editing()
    {
        return false;
    }
    if SESSION.with_borrow(|s| s.nav) {
        toggle_navigation(false);
        drawer::sync();
    }
    let same_scope = name.starts_with("scope-")
        && element(name)
            .is_some_and(|el| el.get_attribute("aria-pressed").as_deref() == Some("true"));
    if name == "supervisor"
        || same_scope
        || (name == "dismiss"
            && element("detail-unsaved").is_some_and(|el| !el.has_attribute("hidden")))
    {
        keep_editing();
        return true;
    }
    // Only a view destination is kept in the DOM, never the edited fields.
    if let (Some(warning), Some(message), Some(discard)) = (
        element("detail-unsaved"),
        element("detail-unsaved-message"),
        element("detail-discard"),
    ) {
        message.set_text_content(Some("You have unsaved changes in Supervisor."));
        discard.set_text_content(Some(if matches!(name, "inspect" | "dismiss") {
            "Discard and close Details"
        } else {
            "Discard and switch"
        }));
        let _ = discard.set_attribute("data-destination", name);
        let _ = warning.remove_attribute("hidden");
        focus("detail-keep");
    }
    true
}

pub(super) fn keep_editing() {
    if let Some(warning) = element("detail-unsaved") {
        let _ = warning.set_attribute("hidden", "");
    }
    if let Some(discard) = element("detail-discard") {
        let _ = discard.remove_attribute("data-destination");
    }
    focus("detail-tab-supervisor");
}

pub(super) fn discard_panel_draft(button: &Element) {
    if button.id() == "detail-discard"
        && SESSION.with_borrow(|s| {
            s.paired && s.ready && s.inspect && !s.menu && !s.nav && s.panel == Panel::Supervisor
        })
        && element("detail-unsaved").is_some_and(|el| !el.has_attribute("hidden"))
    {
        if let Some(name) = button.get_attribute("data-destination").filter(|s| {
            matches!(
                s.as_str(),
                "tasks"
                    | "profiles"
                    | "router"
                    | "inspect"
                    | "dismiss"
                    | "scope-primary"
                    | "scope-mission"
            )
        }) {
            // Do not serialize the draft or keep it when replacing Details.
            // The legacy question field is otherwise preserved by redraw.
            if let Some(question) = input_text("question") {
                question.set_value("");
            }
            let _ = button.remove_attribute("data-destination");
            perform_action(&name, None);
        }
    }
}

pub(super) fn go(id: Option<&str>) {
    let Some(name) = id.filter(|id| view::workspace::destination(id)) else {
        return;
    };
    if !element(ID).is_some_and(|el| el.has_attribute("open"))
        || rebind::preparing()
        || !SESSION.with_borrow(|s| s.paired && s.ready && s.data.is_some())
    {
        return;
    }
    if name != "settings.open" && editing() {
        if let Some(warning) = element("workspace-warning") {
            warning.set_text_content(Some(
                "Finish or copy unsaved changes in Details before switching views.",
            ));
            let _ = warning.remove_attribute("hidden");
            if let Some(dialog) = element(ID) {
                dialog.set_scroll_top(0);
            }
        }
        return;
    }
    close();
    if SESSION.with_borrow(|s| s.nav) {
        toggle_navigation(false);
    }
    action(name, None);
}
