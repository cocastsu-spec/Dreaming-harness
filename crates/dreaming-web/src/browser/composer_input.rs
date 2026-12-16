//! Recognize explicit composer intent without intercepting native editing.
use super::*;

pub(super) fn shortcut(key: &KeyboardEvent) -> Option<&'static str> {
    if key.default_prevented()
        || key.is_composing()
        || key.key_code() == 229
        || key.repeat()
        || key.ctrl_key() == key.meta_key()
        || key.alt_key()
        || key.shift_key()
        || key.get_modifier_state("AltGraph")
    {
        return None;
    }
    let field = key.target()?.dyn_into::<HtmlTextAreaElement>().ok()?;
    let active = document().active_element()?;
    if !field.is_same_node(Some(&active)) || field.disabled() || field.read_only() {
        return None;
    }
    let form = field.closest("form[data-action]").ok()??;
    match (
        field.id().as_str(),
        form.get_attribute("data-action").as_deref(),
    ) {
        ("message", Some("chat.send")) => Some("chat.send"),
        ("objective", Some("start")) => Some("start"),
        _ => None,
    }
}

pub(super) fn send_button(button: &Element) {
    if button.has_attribute("disabled") {
        return;
    }
    if let Some(form) = button
        .closest("form[data-action='chat.send']")
        .ok()
        .flatten()
        .and_then(|form| form.dyn_into::<web_sys::HtmlFormElement>().ok())
    {
        if form.report_validity() {
            action("chat.send", None);
        }
    }
}
