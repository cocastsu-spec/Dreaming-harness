//! The desktop list gives the editor a pin, not access to a local file.
//! Only the originating open dialog and current project may accept it.
use super::*;
use crate::editor::installed;

const STALE: &str = "Workspace changed. Refresh and reopen this profile.";
const FAILED: &str =
    "Couldn’t list verified skills. Retry, or enter the exact digest using + Skill.";

fn scope() -> Option<(String, u64)> {
    SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        (s.paired && s.desktop && !s.start_stale).then(|| (w.project_id.clone(), w.revision))
    })
}

pub(super) fn show() {
    if let (Some(_), Some(slot)) = (scope(), element("skill-source")) {
        slot.set_inner_html(&installed::controls().into_string());
    }
}

pub(super) fn list() {
    let (Some(button), Some(choices), Some(note)) = (
        element("skill-list"),
        element("skill-choices"),
        element("skill-status"),
    ) else {
        return;
    };
    if BUSY.get() || button.has_attribute("aria-disabled") {
        return;
    }
    choices.set_inner_html("");
    let Some((project, revision)) = scope() else {
        note.set_text_content(Some(STALE));
        return;
    };
    let _ = button.set_attribute("aria-disabled", "true");
    note.set_text_content(Some("Checking installed files…"));
    let pairing = PAIRING.get();
    let scroll = button
        .closest(".editor-body")
        .ok()
        .flatten()
        .map(|e| (e.scroll_top(), e));
    spawn_local(async move {
        let query =
            json!({"projectId":project,"expectedRevision":revision,"listInstalledSkills":true});
        let reply = picker::post("/api/v1/profile-options", &query).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if pairing != PAIRING.get()
            || !button.is_connected()
            || !choices.is_connected()
            || !note.is_connected()
        {
            return;
        }
        let _ = button.remove_attribute("aria-disabled");
        let result = if scope() != Some((project.clone(), revision)) || matches!(reply, Err(409)) {
            STALE
        } else if matches!(reply, Err(429)) {
            "Other checks are running. Try again shortly."
        } else if let Some((count, html)) = reply
            .ok()
            .and_then(|data| installed::list(&project, revision, data))
        {
            choices.set_inner_html(&html.into_string());
            if count == 0 {
                "No verified skills found. Install a file for this project, then check again."
            } else {
                "Newest first. Check the digest against your install dialog."
            }
        } else {
            FAILED
        };
        note.set_text_content(Some(result));
        // A delayed response must not steal attention from a different field.
        if let Some((top, panel)) = scroll {
            if panel.scroll_top() == top && document().active_element().as_ref() == Some(&button) {
                let viewport = panel.get_bounding_client_rect();
                let delta = (note.get_bounding_client_rect().bottom() + 8.0 - viewport.bottom())
                    .min(button.get_bounding_client_rect().top() - viewport.top());
                if delta > 0.0 {
                    panel.set_scroll_top(top + delta.ceil() as i32);
                }
            }
        }
    });
}

pub(super) fn add() {
    if BUSY.get() {
        return;
    }
    let (Some(root), Some(select), Some(note)) = (
        element("profile-editor"),
        element("installed-skill").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok()),
        element("skill-status"),
    ) else {
        return;
    };
    let pin = select.get_attribute("data-project").zip(
        select
            .get_attribute("data-revision")
            .and_then(|v| v.parse().ok()),
    );
    if pin.is_none() || pin != scope() {
        note.set_text_content(Some(STALE));
        return;
    }
    let Some(rows) = editor_dom::entries(&root, false) else {
        return;
    };
    match installed::proposal(&select.value(), &rows) {
        Ok(markup) => {
            note.set_text_content(Some(
                "Added to this draft. Review the skill ID and version before saving.",
            ));
            editor_dom::append("skill-items", markup.into_string());
        }
        Err(message) => note.set_text_content(Some(message)),
    }
}
