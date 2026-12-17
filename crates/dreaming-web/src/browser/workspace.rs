//! Modal navigation only. Never forward arbitrary DOM strings to action().
use super::*;
use web_sys::HtmlDialogElement;

const ID: &str = "workspace-actions";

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
        }
    }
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
