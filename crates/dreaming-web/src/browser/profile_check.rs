//! This is a diagnostic about the saved version, not a permission check.
//! Results live only on the originating row. Re-rendering cancels them.
use super::*;

const STALE: &str = "Workspace changed. Refresh before checking this profile.";
const FAILED: &str = "Couldn’t check this profile. Try again.";

pub(super) fn invalidate() {
    invalidate_draft();
    if let Ok(rows) = document().query_selector_all(".desktop-check [role=status]:not(:empty)") {
        for i in 0..rows.length() {
            if let Some(row) = rows.item(i) {
                row.set_text_content(Some(STALE));
            }
        }
    }
}

// A grant may have been revoked and restored by the time a reply arrives.
// Emptying the live note retires its pending text node, even when the form
// and selected profile survive an in-place chat refresh.
pub(super) fn invalidate_draft() {
    if let Some(note) = element("chat-profile-result") {
        note.set_text_content(None);
        if let Some(button) = element("chat-profile-check") {
            let _ = button.remove_attribute("aria-disabled");
        }
    }
}

pub(super) fn start(button: Element) {
    if BUSY.get() || button.has_attribute("aria-disabled") {
        return;
    }
    let Some(id) = button.get_attribute("data-id") else {
        return;
    };
    let Some(note) = button.next_element_sibling() else {
        return;
    };
    let draft = button.id() == "chat-profile-check";
    let scope = move || {
        SESSION.with_borrow(|s| {
            if draft {
                return s.composer_profile_query(&id);
            }
            (s.paired && s.inspect && s.panel == Panel::Profiles && !s.start_stale)
                .then(|| s.profile_query(&id).ok())
                .flatten()
        })
    };
    let Some(query) = scope() else {
        note.set_text_content(Some(STALE));
        return;
    };
    let _ = button.set_attribute("aria-disabled", "true");
    note.set_text_content(Some("Checking this saved version…"));
    let pending = note.first_child();
    let panel = element(if draft {
        "chat-controls"
    } else {
        "detail-content"
    })
    .map(|el| (el.scroll_top(), el));
    let pairing = PAIRING.get();
    spawn_local(async move {
        let body = json!({"projectId":query["projectId"],"expectedRevision":query["expectedRevision"],
            "checkDesktopProfile":{"id":query["id"],"version":query["profileVersion"]}});
        let reply = picker::post("/api/v1/profile-options", &body).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if PAIRING.get() != pairing || !button.is_connected() || !note.is_connected() {
            return;
        }
        if draft && pending != note.first_child() {
            return;
        }
        let _ = button.remove_attribute("aria-disabled");
        let message = if scope().as_ref() != Some(&query) || matches!(reply, Err(409)) {
            STALE.into()
        } else {
            match reply {
                Ok(data) => {
                    editor::desktop_check(&query, &data, SESSION.with_borrow(|s| s.desktop))
                        .unwrap_or_else(|| FAILED.into())
                }
                Err(429) => "Other checks are running. Try again shortly.".into(),
                Err(_) => FAILED.into(),
            }
        };
        let message = if draft {
            format!("Last check: {message}")
        } else {
            message
        };
        note.set_text_content(Some(&message));
        if let Some((top, panel)) = panel {
            reveal_result(&panel, top, &button, &note);
        }
        mark("dreaming:desktop-profile-check");
    });
}

// Checking a row near the fold can put its result entirely below the pane.
// Move only this inspector, never the chat, and only while the owner is
// still on the button at the same scroll position as the initial click.
fn reveal_result(panel: &Element, top: i32, button: &Element, note: &Element) {
    if panel.scroll_top() != top
        || document()
            .active_element()
            .is_some_and(|e| e != *button && e.tag_name() != "BODY")
    {
        return;
    }
    let viewport = panel.get_bounding_client_rect();
    let trigger = button.get_bounding_client_rect();
    if trigger.top() >= viewport.bottom() || trigger.bottom() <= viewport.top() {
        return;
    }
    let overflow = (note.get_bounding_client_rect().bottom() + 6.0 - viewport.bottom())
        .min(trigger.top() - viewport.top());
    if overflow > 0.0 {
        panel.set_scroll_top(top + overflow.ceil() as i32);
    }
}
