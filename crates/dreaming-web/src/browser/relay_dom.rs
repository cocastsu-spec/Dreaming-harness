use super::*;

fn field(id: &str) -> Option<String> {
    let el = element(id)?;
    if let Some(v) = el.dyn_ref::<HtmlInputElement>() {
        return Some(v.value());
    }
    if let Some(v) = el.dyn_ref::<HtmlSelectElement>() {
        return Some(v.value());
    }
    el.dyn_ref::<HtmlTextAreaElement>().map(|v| v.value())
}
fn checked(id: &str) -> bool {
    element(id)
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .is_some_and(|e| e.checked())
}
pub(super) fn action(action: &str) {
    if SESSION.with_borrow(|s| s.desktop || !s.paired) {
        return;
    }
    if action == "relay.expand" {
        if let Some(el) = element("workspace") {
            let _ = el.toggle_attribute("data-expanded");
        }
    } else {
        chatting::request(action);
    }
}

pub(super) fn command(s: &Session, action: &str) -> Option<Value> {
    let project = &s.data.as_ref()?.project_id;
    let source = relay::source(s)?;
    let a = relay::attachment(s);
    let generation = a.and_then(|x| x["generation"].as_u64()).unwrap_or_default();
    let pane = element("relay")?;
    if pane.get_attribute("data-source")? != source
        || pane.get_attribute("data-generation")? != generation.to_string()
    {
        return None;
    }
    let mut body = json!({"projectId":project,"threadId":source,"generation":generation});
    match action {
        "relay.configure" | "relay.disable" => {
            let enabled = action == "relay.configure";
            let mut selected = Vec::new();
            if let Some(m) = s.mission() {
                body["missionId"] = json!(m.id);
                let inputs = document()
                    .query_selector_all("input[name=relay-actor]:checked")
                    .ok()?;
                let actors = relay::actors(m);
                for i in 0..inputs.length() {
                    let value = inputs.item(i)?.dyn_into::<HtmlInputElement>().ok()?.value();
                    if !actors.contains(&value.as_str()) {
                        return None;
                    }
                    selected.push(value);
                }
            }
            body["actors"] = json!(selected);
            body["enabled"] = json!(enabled);
            if enabled {
                body["provider"] = json!(field("relay-provider")?);
                body["model"] = json!(field("relay-model").filter(|m| !m.is_empty()));
                body["systemPrompt"] = json!(field("relay-prompt")?);
            } else {
                for key in ["provider", "model", "systemPrompt"] {
                    body[key] = a?[key].clone();
                }
            }
            for key in [
                "observeTranscript",
                "observeTools",
                "observeFiles",
                "allowSend",
            ] {
                body[key] = json!(enabled && checked(key));
            }
        }
        "relay.ask" if a?["enabled"] == true => body["prompt"] = json!(field("relay-question")?),
        "relay.peer" | "relay.advice" => {
            let supervisor = action == "relay.advice";
            let key = if supervisor { "advice" } else { "peer" };
            let sender = if supervisor {
                if a?["allowSend"] != true || a?["enabled"] != true {
                    return None;
                }
                relay::private(s)?
            } else {
                s.chat
                    .thread()
                    .filter(|t| t.status == "completed" && t.cockpit_pin.is_none())?
            };
            let recipient = field(&format!("{key}-recipient"))?;
            body = json!({"projectId":project,"senderThreadId":sender.id,"recipientThreadId":recipient,
                        "prompt":field(&format!("{key}-request"))?});
            if supervisor {
                body["generation"] = json!(generation);
            } else if s.chat.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.project_id == *project && snapshot.thread_archive_v1
            }) {
                let revision = if recipient == "external" {
                    None
                } else {
                    let mut rows = s.chat.threads().iter().filter(|t| t.id == recipient);
                    let row = rows.next()?;
                    if row.archived || row.supervisor_for.is_some() || rows.next().is_some() {
                        return None;
                    }
                    Some(row.archive_revision)
                };
                body["expectedArchiveV1"] = json!({"senderRevision":sender.archive_revision,
                                                  "recipientRevision":revision});
            }
        }
        _ => return None,
    }
    Some(body)
}

// Equal snapshots normally leave the panel alone. Restore only the read-only
// projections cleared by an earlier failure, never the user's editable DOM.
pub(super) fn recover_receipts(origin: Option<&str>) {
    let Some(pane) = element("relay").filter(|e| e.has_attribute("data-receipts-unavailable"))
    else {
        return;
    };
    SESSION.with_borrow(|s| {
        let Some(source) = relay::source(s) else {
            return;
        };
        if !s.paired
            || s.desktop
            || !s.inspect
            || s.panel != Panel::Supervisor
            || s.notice.is_some()
            || s.chat.error.is_some()
            || origin != Some(source)
            || pane.get_attribute("data-source").as_deref() != Some(source)
            || !s.data.as_ref().zip(s.chat.snapshot.as_ref())
                .is_some_and(|(w, snap)| w.project_id == snap.project_id)
        {
            return;
        }
        let generation = relay::attachment(s)
            .and_then(|a| a["generation"].as_u64())
            .unwrap_or_default()
            .to_string();
        if pane.get_attribute("data-generation").as_deref() != Some(generation.as_str()) {
            return;
        }
        if let Some(thread) = s.chat.thread().filter(|_| s.chat.open) {
            if let Some(body) = element("relay-inbox-body") {
                body.set_inner_html(&relay::inbox_body(s, thread).into_string());
            }
            if let Some(body) = element("relay-outgoing-receipts") {
                body.set_inner_html(&relay::exchange_receipts(s, thread, false).into_string());
            }
        }
        if let Some((body, thread)) = element("relay-supervisor-receipts").zip(relay::private(s)) {
            body.set_inner_html(&relay::exchange_receipts(s, thread, true).into_string());
        }
        if let Some(error) = element("relay-error") {
            error.set_text_content(None);
        }
        let _ = pane.remove_attribute("data-receipts-unavailable");
    });
}

pub(super) fn update(action: &str, origin: Option<&str>, configure: bool) {
    let Some(content) = element("detail-content").filter(|_| {
        SESSION.with_borrow(|s| s.inspect && s.panel == Panel::Supervisor && !s.desktop)
    }) else {
        return;
    };
    if SESSION.with_borrow(|s| relay::source(s).is_none()) {
        // A readback can archive or remove the selected chat. Do not keep
        // the previous source's controls or receipt contents on screen.
        if element("relay").is_some() {
            SESSION.with_borrow(|s| content.set_inner_html(&relay::panel(s).into_string()));
        }
        return;
    }
    if let Some(reason) = SESSION.with_borrow(|s| s.chat.error.clone()) {
        if let Some(el) = element("relay-error") {
            el.set_text_content(Some(&reason));
        }
        if let Some(pane) = element("relay") {
            let _ = pane.set_attribute("data-receipts-unavailable", "");
        }
        // The general chat view keeps its previous snapshot for recovery.
        // Do not leave old receipt rows mounted for a failed relay readback.
        if let Some(body) = element("relay-inbox-body") {
            body.set_text_content(Some(relay::INBOX_UNAVAILABLE));
        }
        for id in ["relay-outgoing-receipts", "relay-supervisor-receipts"] {
            if let Some(body) = element(id) {
                body.set_text_content(None);
            }
        }
        return;
    }
    let same = SESSION.with_borrow(|s| {
        !configure
            && origin == relay::source(s)
            && element("relay").and_then(|e| e.get_attribute("data-generation"))
                == Some(
                    relay::attachment(s)
                        .and_then(|a| a["generation"].as_u64())
                        .unwrap_or_default()
                        .to_string(),
                )
    });
    // Never carry private drafts or grant edits to a different source or generation.
    let mut keep = Vec::new();
    let mut grants = Vec::new();
    let mut opened = Vec::new();
    if same {
        for id in [
            "relay-provider",
            "relay-model",
            "relay-prompt",
            "relay-question",
            "peer-request",
            "advice-request",
            "peer-recipient",
            "advice-recipient",
        ] {
            if matches!(
                (action, id),
                ("relay.ask", "relay-question")
                    | ("relay.peer", "peer-request")
                    | ("relay.advice", "advice-request")
            ) {
                continue;
            }
            if let Some(value) = field(id) {
                keep.push((id, value));
            }
        }
        if let Ok(items) = content.query_selector_all("input[type=checkbox]") {
            for i in 0..items.length() {
                if let Some(el) = items
                    .item(i)
                    .and_then(|n| n.dyn_into::<HtmlInputElement>().ok())
                {
                    grants.push((el.id(), el.value(), el.checked()));
                }
            }
        }
        for id in [
            "relay-grants",
            "relay-observations",
            "relay-peers",
            "relay-inbox",
        ] {
            if let Some(el) = element(id) {
                opened.push((id, el.has_attribute("open")));
            }
        }
    }
    let focus_id = document()
        .active_element()
        .filter(|e| content.contains(Some(e)))
        .map(|e| e.id());
    let scroll = content.scroll_top();
    SESSION.with_borrow(|s| content.set_inner_html(&relay::panel(s).into_string()));
    for (id, value) in keep {
        if let Some(el) = element(id) {
            if let Some(x) = el.dyn_ref::<HtmlTextAreaElement>() {
                x.set_value(&value);
            }
            if let Some(x) = el.dyn_ref::<HtmlSelectElement>() {
                x.set_value(&value);
            }
            if let Some(x) = el.dyn_ref::<HtmlInputElement>() {
                x.set_value(&value);
            }
        }
    }
    if let Ok(items) = content.query_selector_all("input[type=checkbox]") {
        for i in 0..items.length() {
            if let Some(el) = items
                .item(i)
                .and_then(|n| n.dyn_into::<HtmlInputElement>().ok())
            {
                if let Some((_, _, checked)) = grants
                    .iter()
                    .find(|(id, v, _)| *id == el.id() && *v == el.value())
                {
                    el.set_checked(*checked);
                }
            }
        }
    }
    for (id, open) in opened {
        if let Some(el) = element(id) {
            let _ = el.toggle_attribute_with_force("open", open);
        }
    }
    if let Some(el) = element("private-history") {
        el.set_scroll_top(el.scroll_height());
    }
    if let Some(id) = focus_id {
        if !id.is_empty() {
            focus(&id);
        }
    }
    content.set_scroll_top(scroll);
}
