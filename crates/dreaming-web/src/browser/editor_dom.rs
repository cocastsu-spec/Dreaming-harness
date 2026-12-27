//! Keep owner-edit data scoped to the open native dialog only.
use super::*;
use crate::editor;
use web_sys::HtmlDialogElement;

fn field(root: &Element, selector: &str) -> Option<Element> {
    root.query_selector(selector).ok().flatten()
}
fn value(root: &Element, selector: &str) -> Option<String> {
    let input = field(root, selector)?;
    if let Some(x) = input.dyn_ref::<HtmlInputElement>() {
        return Some(x.value());
    }
    if let Some(x) = input.dyn_ref::<HtmlTextAreaElement>() {
        return Some(x.value());
    }
    input.dyn_ref::<HtmlSelectElement>().map(|x| x.value())
}
fn checked(root: &Element, selector: &str) -> Option<bool> {
    Some(
        field(root, selector)?
            .dyn_into::<HtmlInputElement>()
            .ok()?
            .checked(),
    )
}
// Keep the keyboard in the edited section. The new row precedes the add
// button in tab order; removing its active control would otherwise focus body.
pub(super) fn add(action: &str) {
    let (list, markup) = match action {
        "add-grant" => ("grant-items", editor::grant(&Value::Null)),
        "add-skill" => ("skill-items", editor::skill(&Value::Null)),
        _ => return,
    };
    append(list, markup.into_string());
}

pub(super) fn append(list: &str, markup: String) {
    if let Some(items) = element(list) {
        if items.insert_adjacent_html("beforeend", &markup).is_ok() {
            if let Some(first) = items
                .last_element_child()
                .and_then(|row| field(&row, "[data-field]"))
                .and_then(|el| el.dyn_into::<HtmlElement>().ok())
            {
                let _ = first.focus();
            }
        }
    }
}

pub(super) fn remove(button: &Element) {
    if let Ok(Some(row)) = button.closest("fieldset") {
        let Some(list) = row.parent_element() else {
            return;
        };
        let target = match list.id().as_str() {
            "grant-items" => "add-grant",
            "skill-items" => "add-skill",
            _ => return,
        };
        row.remove();
        focus(target);
    }
}

pub(super) fn entries(root: &Element, permission: bool) -> Option<Vec<Value>> {
    let mut child = field(
        root,
        if permission {
            "#grant-items"
        } else {
            "#skill-items"
        },
    )?
    .first_element_child();
    let mut entries = Vec::new();
    while let Some(row) = child {
        let entry = if permission {
            json!({"resource":value(&row,"[data-field=resource]")?,"capability":value(&row,"[data-field=grant-type]")?})
        } else {
            json!({"id":value(&row,"[data-field=id]")?,"version":value(&row,"[data-field=version]")?,
                "digest":value(&row,"[data-field=digest]")?,"required":checked(&row,"[data-field=required]")?})
        };
        entries.push(entry);
        child = row.next_element_sibling();
    }
    Some(entries)
}

fn collect(action: &str) -> Option<(String, Value)> {
    let root = element("profile-editor")?;
    let id = if action == "profile.create" {
        value(&root, "#new-id")?
    } else {
        field(&root, "form")?.get_attribute("data-id")?
    };
    let mut body = json!({});
    if action != "profile.archive" {
        body["name"] = json!(value(&root, "#profile-name")?);
    }
    if action == "profile.duplicate" {
        body["destination"] = json!(value(&root, "#new-id")?);
    }
    if matches!(action, "profile.create" | "profile.edit") {
        let reasoning = value(&root, "#reasoning")?;
        let prompt = field(&root, "#profile-prompt")?;
        // Browser textarea.value normalizes CRLF. An untouched field must retain
        // the exact server string, not the browser's display representation.
        let instructions = if action == "profile.edit" && !prompt.has_attribute("data-edited") {
            prompt.text_content()?
        } else {
            value(&root, "#profile-prompt")?
        };
        body["profile"] = json!({
            "role":value(&root,"[data-field=profile-role]")?,
            "mode":value(&root,"[data-field=profile-mode]")?,
            "provider_instance":value(&root,"#provider_instance")?,
            "runtime":value(&root,"input[name=runtime]:checked")?,
            "model":value(&root,"#model")?,
            "reasoning":(!reasoning.is_empty()).then_some(reasoning),
            "environment":value(&root,"#environment")?,
            "worktree":value(&root,"#worktree")?,
            "system_prompt":instructions,
            "supervisor_default":checked(&root,"#profile-supervises")?,
            "grants":entries(&root,true)?,
            "skills":entries(&root,false)?
        });
    }
    Some((id, body))
}

pub(super) fn save(action: &str) {
    // Native implicit submission (including an IME commit) while
    // filtering models is never consent to save this profile.
    if BUSY.get()
        || !picker::can_save()
        || document()
            .active_element()
            .is_some_and(|e| e.id() == "profile-model-search")
    {
        return;
    }
    let Some((id, fields)) = collect(action) else {
        return;
    };
    // Validate the exact collected string, including untouched server CRLF.
    // Keep the open draft in place; never rewrite or truncate instructions.
    if matches!(action, "profile.create" | "profile.edit") {
        if let Some(problem) = fields["profile"]["system_prompt"]
            .as_str()
            .and_then(editor::profile_prompt_error)
        {
            report(&problem);
            focus("profile-prompt");
            return;
        }
    }
    let Ok(crypto) = web_sys::window().unwrap_throw().crypto() else {
        return;
    };
    let command =
        SESSION.with_borrow(|s| s.profile_command(crypto.random_uuid(), action, &id, fields));
    match command {
        Ok(c) => submit(
            action.into(),
            Some(serde_json::to_string(&c).unwrap_throw()),
        ),
        Err(e) => report(e),
    }
}
pub(super) fn report(message: &str) {
    if let Some(el) = element("editor-notice") {
        el.set_text_content(Some(message));
    }
}
pub(super) fn close() {
    picker::clear();
    if let Some(dialog) = element("profile-editor") {
        if let Some(modal) = dialog.dyn_ref::<HtmlDialogElement>() {
            modal.close();
        }
        dialog.remove();
    }
    mission_approval_sync();
}
pub(super) fn show(action: &str, row: &ProfileRow, details: &Value) {
    close();
    let markup = editor::dialog(action, row, details).into_string();
    if let Some(root) = element("app") {
        let _ = root.insert_adjacent_html("beforeend", &markup);
        if let (Some(prompt), Some(raw)) =
            (element("profile-prompt"), details["system_prompt"].as_str())
        {
            prompt.set_text_content(Some(raw));
        }
        if let Some(el) =
            element("profile-editor").and_then(|e| e.dyn_into::<HtmlDialogElement>().ok())
        {
            if el.show_modal().is_ok() && matches!(action, "profile.create" | "profile.edit") {
                skills::show();
                picker::open(details);
            }
        }
    }
    mission_approval_sync();
}

// Denials invalidate the pairing even if this dialog has been closed or
// superseded. Conversely, an old reply must not sign out a new pairing.
pub(super) fn denied(pairing: u32, status: u16) {
    if pairing == PAIRING.get() {
        SEQUENCE.set(SEQUENCE.get().wrapping_add(1));
        BUSY.set(false);
        SESSION.with_borrow_mut(|s| s.deny_access("refresh", status));
        draw();
    }
}

pub(super) fn open(action: &str, id: &str) {
    if BUSY.get() {
        return;
    }
    if !SESSION.with_borrow(|s| s.allowed(action)) {
        return;
    }
    if action == "profile.create" {
        return show(
            action,
            &ProfileRow::default(),
            &json!({"role":"lead","provider_instance":"local",
            "model":"unavailable","runtime":"planning","mode":"supervised","environment":"project","worktree":"none"}),
        );
    }
    let Some(row) = SESSION.with_borrow(|s| {
        s.data
            .as_ref()?
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }) else {
        return;
    };
    if action != "profile.edit" {
        return show(action, &row, &Value::Null);
    }
    let Ok(query) = SESSION.with_borrow(|s| s.profile_query(id)) else {
        return;
    };
    BUSY.set(true);
    mission_approval_sync();
    if let Some(el) = element("busy") {
        el.set_text_content(Some("Reading profile…"));
    }
    let seq = SEQUENCE.get().wrapping_add(1);
    SEQUENCE.set(seq);
    let pairing = PAIRING.get();
    spawn_local(async move {
        let result = details(&query).await;
        if let Err(status @ (401 | 403)) = result {
            return denied(pairing, status);
        }
        if seq != SEQUENCE.get() {
            return;
        }
        BUSY.set(false);
        if let Some(el) = element("busy") {
            el.set_text_content(None);
        }
        match result {
            Ok(p)
                if SESSION.with_borrow(|s| {
                    s.inspect
                        && !s.menu
                        && s.panel == Panel::Profiles
                        && s.profile_query(&row.id).as_ref() == Ok(&query)
                }) =>
            {
                show("profile.edit", &row, &p)
            }
            Ok(_) => {}
            Err(status) => {
                SESSION.with_borrow_mut(|s| {
                    if status == 409 {
                        s.start_stale = true;
                    }
                    s.notice =
                        Some("Could not open the current profile. Refresh and try again.".into());
                });
                if status == 409 {
                    chatting::session_info::retire();
                }
                draw();
            }
        }
        mission_approval_sync();
    });
}

async fn details(query: &Value) -> Result<Value, u16> {
    let r = fetch("/api/v1/profile-detail", Some(query.to_string()))
        .await
        .map_err(|_| 0_u16)?;
    if !r.ok() {
        return Err(r.status());
    }
    let body = JsFuture::from(r.text().map_err(|_| 0_u16)?)
        .await
        .map_err(|_| 0_u16)?
        .as_string()
        .ok_or(0_u16)?;
    serde_json::from_str(&body).map_err(|_| 0_u16)
}
