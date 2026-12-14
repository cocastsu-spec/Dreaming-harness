//! Keep the readback on one live control only. Any grant/turn signal, project
//! change, new command or navigation destroys this DOM identity and its data.
use super::*;

pub(super) fn clear() {
    if let Some(root) = element("git-check") {
        root.set_text_content(None);
    }
}

pub(super) fn sync() {
    if let Some(root) = element("git-check").filter(|el| el.first_element_child().is_none()) {
        SESSION.with_borrow(|s| {
            if let Some(w) = s
                .data
                .as_ref()
                .filter(|_| s.desktop && s.paired && !s.start_stale)
            {
                root.set_inner_html(&chat::changes::button(&s.chat, w).into_string());
            }
        });
    }
}

pub(super) fn check() {
    let (Some(button), Some(result)) = (element("chat-git"), element("git-result")) else {
        return;
    };
    if button.has_attribute("aria-disabled") {
        return;
    }
    // Only the next click on this exact report may compare it; release our
    // reference even on errors. The label has no authority or file data.
    let previous = result.get_attribute("data-check");
    let _ = result.remove_attribute("data-check");
    let Some(query) = SESSION
        .with_borrow(chat::changes::query)
        .filter(|_| !BUSY.get())
    else {
        result.set_text_content(Some("Wait for the current workspace to refresh."));
        return;
    };
    let pairing = PAIRING.get();
    let _ = button.set_attribute("aria-disabled", "true");
    result.set_text_content(Some("Checking this project…"));
    spawn_local(async move {
        let mut request = query.clone();
        if let Some(id) = previous {
            request["previousCheck"] = serde_json::Value::String(id);
        }
        let reply = picker::post("/api/v1/chat/changes", &request).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if PAIRING.get() != pairing || !button.is_connected() || !result.is_connected() {
            return;
        }
        let _ = button.remove_attribute("aria-disabled");
        if SESSION.with_borrow(chat::changes::query).as_ref() != Some(&query) {
            return clear();
        }
        let now = js_sys::Date::new_0();
        let time = format!(
            "{:02}:{:02}:{:02}",
            now.get_hours(),
            now.get_minutes(),
            now.get_seconds()
        );
        let receipt = reply.as_ref().ok().and_then(|data| {
            SESSION.with_borrow(|s| chat::changes::receipt(&s.chat, &request, data, &time))
        });
        if let Some(html) = receipt {
            result.set_inner_html(&html.into_string());
            if let Some(id) = reply.as_ref().ok().and_then(|r| r["checkId"].as_str()) {
                let _ = result.set_attribute("data-check", id);
            }
        } else {
            result.set_text_content(Some(match reply {
                Err(409) => "Project or access changed. Refresh and check again when idle.",
                Err(429) => "Another check is running. Try again shortly.",
                _ => "Git status unavailable. No changes verified.",
            }));
        }
        mark("dreaming:git-report");
    });
}
