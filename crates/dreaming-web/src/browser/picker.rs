//! Preload just the open editor's authorized choices, not every workspace
//! readback. Switching a model never fetches, recreates the dialog or touches
//! user-written instructions, permissions and skills.
use super::*;
use crate::{choices::Choices, editor_view};

/// Keep existing skills, text, model and name intact. Never replace an
/// existing permission table or opt the owner out of a Supervisor.
pub(super) fn workspace_preset() {
    let (Some(container), Some(grants), Some(supervisor)) = (
        element("launch-options"),
        element("grant-items"),
        element("profile-supervises").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()),
    ) else {
        return;
    };
    if BUSY.get() || grants.first_element_child().is_some() || supervisor.checked() {
        editor_dom::report("Keep your current permissions, or remove them and turn off Supervisor by default before applying this preset.");
        return;
    }
    let applied = OPEN.with_borrow_mut(|state| {
        let Some(c) = state else { return false };
        if !c.workspace_preset() {
            return false;
        }
        container.set_inner_html(&editor_view::launch_fields(c).into_string());
        true
    });
    if !applied {
        return;
    }
    for (key, value) in [("profile-role", "engineer"), ("profile-mode", "ask")] {
        if let Ok(Some(el)) =
            document().query_selector(&format!("#profile-editor [data-field={key}]"))
        {
            if let Some(field) = el.dyn_ref::<HtmlSelectElement>() {
                field.set_value(value);
            }
        }
    }
    for (key, value) in [("provider_instance", "codex"), ("environment", "project")] {
        if let Some(el) = element(key).and_then(|e| e.dyn_into::<HtmlInputElement>().ok()) {
            el.set_value(value);
        }
    }
    let mut rows = String::new();
    for (capability, resource) in [
        ("read", "host-readable"),
        ("write", "project"),
        ("shell", "sandbox"),
    ] {
        rows.push_str(
            &crate::editor::grant(&json!({"capability":capability, "resource":resource}))
                .into_string(),
        );
    }
    grants.set_inner_html(&rows);
    enable_save(can_save());
    editor_dom::report(
        "Workspace preset applied. Review the model, instructions and permissions before saving.",
    );
    focus("model");
}

thread_local! {
    static OPEN: RefCell<Option<Choices>> = const {RefCell::new(None)};
}

pub(super) fn retire_catalog() {
    OPEN.with_borrow_mut(|open| {
        if let Some(c) = open {
            if c.retire_catalog() {
                if c.native() {
                    // Preserve the typed CLI ID and its selection. Only the
                    // suggestions and reasoning levels came from Cockpit.
                    if let Some(catalog) = element("profile-catalog") {
                        catalog.remove();
                    }
                    if let Some(suggestions) = element("profile-models") {
                        suggestions.remove();
                    }
                    if let Some(level) = element("reasoning") {
                        level.set_inner_html(&editor_view::options(&c.reasoning).into_string());
                        let _ = level.toggle_attribute_with_force(
                            "disabled",
                            editor_view::locked(&c.reasoning),
                        );
                    }
                    note("model-note", c.visible_model_note());
                } else if let Some(container) = element("model-options") {
                    container.set_inner_html(&editor_view::model_fields(c).into_string());
                }
            }
        }
    });
}

pub(super) fn clear() {
    OPEN.replace(None);
}

pub(super) fn open(profile: &Value) {
    OPEN.replace(Some(Choices::loading(profile)));
    load(false);
}

pub(super) fn can_save() -> bool {
    OPEN.with_borrow(|state| {
        // Duplicate/archive have no picker. An invalidated create/edit
        // dialog still has its empty container and must remain unsavable.
        state.as_ref().map_or_else(
            || element("launch-options").is_none(),
            |c| {
                !c.loading
                    && !c.create_pending
                    && !c.local_pending
                    && (c.native() || c.model.iter().any(|m| m.selected && !m.id.is_empty()))
            },
        )
    })
}

fn enable_save(enabled: bool) {
    if let Ok(Some(button)) = document().query_selector("#profile-editor button[type=submit]") {
        if enabled {
            let _ = button.remove_attribute("disabled");
        } else {
            let _ = button.set_attribute("disabled", "");
        }
    }
}

pub(super) fn invalidate() {
    if OPEN.take().is_some() {
        if let Some(container) = element("launch-options") {
            container.set_text_content(None);
        }
        enable_save(false);
        editor_dom::report(
            "Workspace changed. Reopen this profile after refreshing the workspace.",
        );
    }
}

pub(super) fn create() {
    if BUSY.get()
        || !OPEN.with_borrow(|p| {
            p.as_ref()
                .is_some_and(|c| c.can_create && !c.create_pending && !c.local_pending)
        })
    {
        return;
    }
    load(true);
}

fn load(create: bool) {
    let Some(container) = element("launch-options") else {
        return;
    };
    let Some(mut query) = SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        (s.paired && !s.start_stale)
            .then(|| json!({"projectId":w.project_id,"expectedRevision":w.revision}))
    }) else {
        return invalidate();
    };
    let path = if create {
        let Ok(crypto) = web_sys::window().unwrap_throw().crypto() else {
            return;
        };
        query["requestId"] = json!(crypto.random_uuid());
        OPEN.with_borrow_mut(|state| {
            if let Some(c) = state {
                c.create_pending = true;
                container.set_inner_html(&editor_view::launch_fields(c).into_string());
            }
        });
        "/api/v1/worktrees"
    } else {
        "/api/v1/profile-options"
    };
    enable_save(false);
    mark("dreaming:choices-request");
    let pairing = PAIRING.get();
    spawn_local(async move {
        let observation = cockpit::begin();
        let mut reply = post(path, &query).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if pairing != PAIRING.get() {
            return;
        }
        if let Ok(data) = reply.as_mut() {
            if data["projectId"] == query["projectId"]
                && data["revision"] == query["expectedRevision"]
                && data.get("router").is_some()
            {
                observation.observe(&mut data["router"], true);
            }
        }
        // A closed/reopened editor is a new permission snapshot even if it
        // refers to the same profile/version. Never paint into a replacement.
        if !container.is_connected() || OPEN.with_borrow(Option::is_none) {
            return;
        }
        let current = reply.as_ref().ok().filter(|data| {
            data["projectId"] == query["projectId"]
                && data["revision"] == query["expectedRevision"]
                && data["runtimes"].is_array()
                && data["worktrees"].is_array()
                && (!create || Choices::confirmed_worktree(data).is_some())
        });
        let Some(data) = current else {
            if matches!(reply, Err(409)) {
                SESSION.with_borrow_mut(|s| s.start_stale = true);
                chatting::session_info::retire();
                update_start_info();
            }
            // Delivery may have failed *after* a real checkout was created.
            // Retire the whole choice snapshot, not the owner's typed draft.
            // Reopening reads fresh options. Never retry the write here.
            OPEN.take();
            container.set_text_content(None);
            enable_save(false);
            editor_dom::report(if create {
                "Worktree creation unconfirmed. Check the project and reopen this profile before trying again."
            } else {
                "Could not load current options. Refresh the workspace and reopen this profile."
            });
            return;
        };
        let focus_id = document().active_element().and_then(|e| {
            if create && (e.tag_name() == "BODY" || e.id() == "create-worktree") {
                Some("worktree".to_owned())
            } else {
                container.contains(Some(&e)).then(|| e.id())
            }
        });
        OPEN.with_borrow_mut(|state| {
            if let Some(c) = state {
                c.apply(data);
                container.set_inner_html(&editor_view::launch_fields(c).into_string());
            }
        });
        enable_save(can_save());
        if let Some(id) = focus_id {
            focus(&id);
        }
        mark("dreaming:choices-dom");
    });
}

pub(super) async fn post(path: &str, query: &Value) -> Result<Value, u16> {
    let r = fetch(path, Some(query.to_string()))
        .await
        .map_err(|_| 0_u16)?;
    if !r.ok() {
        return Err(r.status());
    }
    let p = r.text().map_err(|_| 0_u16)?;
    let body = JsFuture::from(p)
        .await
        .map_err(|_| 0_u16)?
        .as_string()
        .ok_or(0_u16)?;
    serde_json::from_str(&body).map_err(|_| 0_u16)
}

/// Only the explicit button can start discovery. The replacement button is
/// also a request identity: closing, switching runtime, or replacing the
/// editor invalidates late replies, even for the same project and revision.
pub(super) fn discover_local() {
    if BUSY.get() {
        return;
    }
    let scope = || {
        SESSION.with_borrow(|s| {
            let w = s.data.as_ref()?;
            (s.paired && !s.start_stale).then(|| (w.project_id.clone(), w.revision))
        })
    };
    let (Some((project, revision)), Some(container)) = (scope(), element("model-options")) else {
        return;
    };
    let started = OPEN.with_borrow_mut(|state| {
        let Some(c) = state else { return false };
        if !c.begin_discovery() {
            return false;
        }
        container.set_inner_html(&editor_view::model_fields(c).into_string());
        true
    });
    if !started {
        return;
    }
    let Some(button) = element("discover-local") else {
        return invalidate();
    };
    enable_save(false);
    let pairing = PAIRING.get();
    spawn_local(async move {
        let query =
            json!({"projectId":project, "expectedRevision":revision, "discoverLocalCodex":true});
        let reply = post("/api/v1/profile-options", &query).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if pairing != PAIRING.get() || !button.is_connected() {
            return;
        }
        if matches!(reply, Err(409)) || scope() != Some((project.clone(), revision)) {
            return invalidate();
        }
        // The loading button was replaced at the explicit discovery click.
        // Only recover focus which is still on BODY before and after this
        // exact owned repaint. A user may have moved to the prompt or another
        // control while waiting, including one inside the model container.
        let body_focus = container.is_connected()
            && element("model-options").as_ref() == Some(&container)
            && container.contains(Some(&button))
            && document().active_element().is_some_and(|el| el.tag_name() == "BODY");
        let painted = OPEN.with_borrow_mut(|state| {
            if let Some(c) = state {
                let current = c.local_pending && c.native();
                c.finish_discovery(&reply.unwrap_or(Value::Null), &project, revision);
                container.set_inner_html(&editor_view::model_fields(c).into_string());
                current
            } else {
                false
            }
        });
        enable_save(can_save());
        if body_focus && painted
            && container.is_connected()
            && element("model-options").as_ref() == Some(&container)
            && document().active_element().is_some_and(|el| el.tag_name() == "BODY")
        {
            // A verified singleton can lock both native selects. Focus the
            // next usable control in the same mounted options, without
            // opening Browse, choosing a model, or submitting anything.
            for selector in [
                "input#model, select#model",
                "select#reasoning",
                "details#profile-catalog > summary#profile-catalog-toggle:first-child",
            ] {
                let Ok(Some(el)) = container.query_selector(selector) else { continue; };
                if !el.is_connected() || el.has_attribute("disabled")
                    || el.matches(":disabled").ok() != Some(false)
                    || !matches!(el.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))
                {
                    continue;
                }
                if let Some(el) = el.dyn_ref::<HtmlElement>()
                    .filter(|el| el.offset_width() > 0 && el.offset_height() > 0)
                {
                    let _ = el.focus();
                    break;
                }
            }
        }
    });
}

// The editor is a nested scroller. Reveal newly opened results rather
// than leaving the first choice obscured by its sticky Save footer.
pub(super) fn reveal_catalog(event: &Event) {
    let Some(details) = event
        .target()
        .and_then(|e| e.dyn_into::<Element>().ok())
        .filter(|el| el.id() == "profile-catalog" && el.has_attribute("open"))
    else {
        return;
    };
    let Ok(Some(body)) = details.closest(".editor-body") else {
        return;
    };
    let panel = body.get_bounding_client_rect();
    let row = details.get_bounding_client_rect();
    if row.top() < panel.bottom() && row.top() >= panel.top() {
        let delta = (row.bottom() + 8.0 - panel.bottom()).min(row.top() - panel.top());
        if delta > 0.0 {
            body.set_scroll_top(body.scroll_top() + scroll_units(&body, delta.ceil()));
        }
    }
}

pub(super) fn filter_models(page: Option<&Element>) {
    // A synchronous display expiry retires the Cockpit list, not a
    // previously verified local CLI catalog.
    cockpit::check();
    let (Some(input), Some(results)) = (
        element("profile-model-search").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()),
        element("profile-model-results"),
    ) else {
        return;
    };
    let start = if let Some(button) = page {
        if !results.contains(Some(button)) || button.has_attribute("disabled") {
            return;
        }
        let Some(start) = button
            .get_attribute("data-offset")
            .and_then(|s| s.parse::<usize>().ok())
        else {
            return;
        };
        start
    } else {
        0
    };
    OPEN.with_borrow(|state| {
        if let Some(c) = state {
            results.set_inner_html(
                &editor_view::model_results(c, &input.value(), start).into_string(),
            );
        }
    });
    if page.is_some() {
        if let Some(first) = element("profile-model-list")
            .and_then(|list| list.first_element_child())
            .and_then(|row| row.dyn_into::<HtmlElement>().ok())
        {
            let _ = first.focus();
        }
    }
}

pub(super) fn choose_model(button: &Element) {
    cockpit::check();
    if BUSY.get() || !button.is_connected() || !SESSION.with_borrow(|s| s.paired && !s.start_stale)
    {
        return;
    }
    let (Some(id), Some(catalog), Some(field)) = (
        button.get_attribute("data-id"),
        element("profile-catalog"),
        element("model"),
    ) else {
        return;
    };
    if !catalog.has_attribute("open")
        || !catalog.contains(Some(button))
        || !OPEN.with_borrow(|state| {
            state
                .as_ref()
                .is_some_and(|c| c.catalog().any(|(available, _, _)| available == id))
        })
    {
        return;
    }
    // Use the ordinary editor change path. Re-selecting the same model,
    // like clicking its native option, must keep an explicit effort.
    if let Some(select) = field.dyn_ref::<HtmlSelectElement>() {
        if select.value() != id {
            select.set_value(&id);
            change(&field);
        }
    } else if let Some(input) = field.dyn_ref::<HtmlInputElement>() {
        if input.value() != id {
            input.set_value(&id);
            change(&field);
        }
    } else {
        return;
    }
    let _ = catalog.remove_attribute("open");
    if element("reasoning").is_some_and(|e| !e.has_attribute("disabled")) {
        focus("reasoning");
    } else if element("model").is_some_and(|e| !e.has_attribute("disabled")) {
        focus("model");
    } else {
        // A single selected model may have no reasoning choices either.
        focus("profile-catalog-toggle");
    }
}

pub(super) fn change(target: &Element) {
    let (field, value) = if let Some(el) = target
        .dyn_ref::<HtmlInputElement>()
        .filter(|e| e.name() == "runtime" && e.checked())
    {
        ("runtime".to_owned(), el.value())
    } else if let Some(el) = target
        .dyn_ref::<HtmlInputElement>()
        .filter(|e| e.id() == "model")
    {
        (el.id(), el.value())
    } else if let Some(el) = target
        .dyn_ref::<HtmlSelectElement>()
        .filter(|e| matches!(e.id().as_str(), "model" | "reasoning" | "worktree"))
    {
        (el.id(), el.value())
    } else {
        return;
    };
    OPEN.with_borrow_mut(|state| {
        let Some(c) = state else {
            return;
        };
        if !c.choose(&field, &value) {
            return;
        }
        if field == "runtime" {
            if let Some(input) =
                element("provider_instance").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                if matches!(input.value().as_str(), "local" | "codex") && c.cli_configured {
                    input.set_value(if c.native() { "codex" } else { "local" });
                }
            }
            if let Some(el) =
                element("worktree").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
            {
                el.set_inner_html(&editor_view::options(&c.worktree).into_string());
                el.set_disabled(editor_view::picker_disabled(&c.worktree, c.create_pending));
                note("worktree-note", &c.worktree_note);
            }
            if let Some(node) = element("model-options") {
                node.set_inner_html(&editor_view::model_fields(c).into_string());
            }
        } else if field == "worktree" {
            note("worktree-note", &c.worktree_note);
        } else {
            // Keep the model select and keyboard focus in place. Forcing focus
            // inside "change" can synchronously dispatch another change when
            // a previously edited text field blurs.
            if field == "model" {
                // Keep result buttons attached across a manual-ID blur so
                // the click that moved focus still reaches its intended row.
                let mut row =
                    element("profile-model-list").and_then(|list| list.first_element_child());
                while let Some(button) = row {
                    let pressed = button.get_attribute("data-id").as_deref() == Some(c.model_id());
                    let _ = button
                        .set_attribute("aria-pressed", if pressed { "true" } else { "false" });
                    row = button.next_element_sibling();
                }
                if let Some(el) =
                    element("reasoning").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
                {
                    el.set_inner_html(&editor_view::options(&c.reasoning).into_string());
                    el.set_disabled(editor_view::locked(&c.reasoning));
                }
            }
            note("model-note", c.visible_model_note());
        }
    });
    enable_save(can_save());
    mark("dreaming:choice-change");
}

fn note(id: &str, text: &str) {
    if let Some(node) = element(id).and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        node.set_hidden(text.is_empty());
        node.set_text_content(Some(text));
    }
}
