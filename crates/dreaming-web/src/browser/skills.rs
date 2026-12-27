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
        compare_all(None);
    }
}

// Use this dialog's already validated options as a short-lived index.
// No background lookup, permission change, or second copy of the catalog.
fn compare(row: &Element, choices: Option<&Element>) {
    let field = |selector| row.query_selector(selector).ok().flatten();
    let input = |s| field(s)?.dyn_into::<HtmlInputElement>().ok();
    let (Some(digest), Some(required), Some(note)) = (
        input("[data-field=digest]"),
        input("[data-field=required]"),
        field(".digest small"),
    ) else {
        return;
    };
    let text = installed::comparison(&digest.value(), required.checked(), |hex| {
        // Only a validated 64-digit lowercase hexadecimal value reaches here.
        let query = format!("option[value='sha256:{hex}']");
        Some(choices?.query_selector(&query).ok()?.is_some())
    });
    if note.text_content().as_deref() != Some(text) {
        note.set_text_content(Some(text));
    }
}

fn compare_all(choices: Option<&Element>) {
    let mut next = element("skill-items").and_then(|items| items.first_element_child());
    while let Some(row) = next {
        compare(&row, choices);
        next = row.next_element_sibling();
    }
}

fn current(choices: &Element) -> bool {
    let pin = choices.get_attribute("data-project").zip(
        choices
            .get_attribute("data-revision")
            .and_then(|v| v.parse().ok()),
    );
    pin.is_some() && pin == scope()
}

// These controls belong only to the originating, still-open, current
// editor's accepted list. They carry metadata, not an additional pin.
fn preview_fields(target: &Element) -> Option<(Element, Element)> {
    let dialog = element("profile-editor")?;
    let choices = element("skill-choices")?;
    let digest = element("installed-skill-digest")?;
    let note = element("installed-skill-selection-status")?;
    if !dialog.is_connected() || !dialog.has_attribute("open")
        || !target.is_connected() || element("installed-skill").as_ref() != Some(target)
        || !dialog.contains(Some(&choices)) || !choices.contains(Some(target))
        || !choices.contains(Some(&digest)) || !choices.contains(Some(&note))
        || !current(&choices) || !current(target)
        || !digest.is_connected() || !note.is_connected()
        || digest.tag_name() != "CODE" || digest.has_attribute("contenteditable")
        || digest.has_attribute("form")
        || choices.query_selector_all("#installed-skill-digest").ok()?.length() != 1
        || choices.query_selector_all("#installed-skill-selection-status").ok()?.length() != 1
        || choices.query_selector_all("#installed-skill").ok()?.length() != 1
    {
        return None;
    }
    Some((digest, note))
}

// Reuse the exact accepted option nodes; no second persistent catalog.
// Recheck their bounded canonical metadata and unique selected identity.
fn read_selection(target: &Element) -> Option<installed::VerifiedFile> {
    let select = target.dyn_ref::<HtmlSelectElement>()?;
    let options = target.query_selector_all("option").ok()?;
    if !(2..=257).contains(&options.length()) { return None; }
    let mut rows = Vec::new();
    for i in 0..options.length() {
        let option = options.item(i)?.dyn_into::<Element>().ok()?;
        if option.parent_element().as_ref() != Some(target) { return None; }
        let digest = option.get_attribute("value")?;
        if i == 0 {
            if !digest.is_empty() || option.has_attribute("data-bytes") { return None; }
            continue;
        }
        let raw_bytes = option.get_attribute("data-bytes")?;
        let bytes: u32 = raw_bytes.parse().ok()?;
        if bytes.to_string() != raw_bytes || option.get_attribute("title").as_ref() != Some(&digest) {
            return None;
        }
        rows.push(installed::VerifiedFile { digest, bytes });
    }
    installed::selected_metadata(&rows, &select.value(), current(target)).cloned()
}

fn refresh_selection(target: &Element) {
    let Some((shown, note)) = preview_fields(target) else { return; };
    shown.set_text_content(None);
    note.set_text_content(Some(installed::SELECTION_HINT));
    if let Some(row) = read_selection(target) {
        shown.set_text_content(Some(&row.digest));
        note.set_text_content(Some(&installed::size_note(&row)));
    }
}

pub(super) fn input(target: &Element) {
    if target.id() == "installed-skill" {
        if element("installed-skill").as_ref() == Some(target) {
            if !current(target) { invalidate(); }
            else { refresh_selection(target); }
        }
        return;
    }
    if !matches!(
        target.get_attribute("data-field").as_deref(),
        Some("digest" | "required")
    ) {
        return;
    }
    if let (Some(slot), Ok(Some(row))) = (
        element("skill-choices"),
        target.closest("#skill-items fieldset"),
    ) {
        compare(&row, current(&slot).then_some(&slot));
    }
}

fn clear(choices: &Element) {
    if let Ok(Some(shown)) = choices.query_selector("#installed-skill-digest") {
        shown.set_text_content(None);
    }
    if let Ok(Some(note)) = choices.query_selector("#installed-skill-selection-status") {
        note.set_text_content(None);
    }
    choices.set_inner_html("");
    let _ = choices.remove_attribute("data-project");
    let _ = choices.remove_attribute("data-revision");
    compare_all(None);
}

pub(super) fn invalidate() {
    if let Some(choices) = element("skill-choices") {
        clear(&choices);
        if let Some(note) = element("skill-status") {
            note.set_text_content(Some(STALE));
        }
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
    clear(&choices);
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
            let _ = choices.set_attribute("data-project", &project);
            let _ = choices.set_attribute("data-revision", &revision.to_string());
            compare_all(Some(&choices));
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
    if !current(&select) {
        invalidate();
        return;
    }
    let target: &Element = select.unchecked_ref();
    let Some((shown, review_note)) = preview_fields(target) else { return; };
    let Some(row) = read_selection(target) else {
        refresh_selection(target);
        note.set_text_content(Some("Choose a verified digest first."));
        return;
    };
    // Never add a different selection from the exact metadata presented
    // before this click. If an input event was missed, review first.
    if shown.text_content().as_deref() != Some(row.digest.as_str()) || review_note.text_content().as_deref()
        != Some(installed::size_note(&row).as_str())
    {
        refresh_selection(target);
        note.set_text_content(Some("Review the selected exact digest, then choose Add to profile again."));
        return;
    }
    let Some(rows) = editor_dom::entries(&root, false) else {
        return;
    };
    match installed::proposal(&row.digest, &rows) {
        Ok(markup) => {
            note.set_text_content(Some(
                "Added to this draft. Review the skill ID and version before saving.",
            ));
            editor_dom::append("skill-items", markup.into_string());
            if let Some(slot) = element("skill-choices") {
                compare_all(current(&slot).then_some(&slot));
            }
        }
        Err(message) => note.set_text_content(Some(message)),
    }
}
