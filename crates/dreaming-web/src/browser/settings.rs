//! Preferences are presentation only. Browser data never goes to the host;
//! the incognito desktop persists the same enums through its private adapter.
use super::*;
use dreaming_ui_contract::appearance::{Appearance, Motion, Theme, DESKTOP_PATH};
use web_sys::HtmlDialogElement;

const STORAGE: &str = "dreaming.appearance.v1";
const ID: &str = "app-settings";

#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
enum Save {
    #[default]
    Idle,
    Loading,
    Writing(Appearance),
    Saved,
    Unavailable,
}

thread_local! {
    static CURRENT: Cell<Appearance> = const { Cell::new(Appearance {
        theme: Theme::System, motion: Motion::System,
    }) };
    static SAVE: Cell<Save> = const { Cell::new(Save::Idle) };
}

fn dialog() -> Option<HtmlDialogElement> {
    element(ID)?.dyn_into().ok()
}

pub(super) fn open() {
    let (allowed, desktop, nav) =
        SESSION.with_borrow(|s| (s.paired && s.ready && s.data.is_some(), s.desktop, s.nav));
    if !allowed
        || rebind::preparing()
        || document()
            .query_selector("dialog[open]")
            .ok()
            .flatten()
            .is_some()
    {
        return;
    }
    if nav {
        toggle_navigation(false);
        drawer::sync();
    }
    let Some(body) = document().body() else {
        return;
    };
    if body
        .insert_adjacent_html(
            "beforeend",
            &view::settings::dialog(CURRENT.get(), desktop).into_string(),
        )
        .is_err()
    {
        return;
    }
    if let Some(dialog) = dialog() {
        if dialog.show_modal().is_err() {
            dialog.remove();
        } else {
            update();
        }
    }
}

pub(super) fn active() -> bool {
    dialog().is_some_and(|d| d.open())
}

fn return_focus() {
    if drawer::covering() {
        drawer::sync();
    } else if document()
        .active_element()
        .is_none_or(|el| el.tag_name() == "BODY")
    {
        for id in [
            "app-settings-open",
            "project-title",
            "toggle-nav",
            "toggle-rail",
        ] {
            focus(id);
            if document().active_element().is_some_and(|el| el.id() == id) {
                break;
            }
        }
    }
}

pub(super) fn close() {
    if let Some(d) = dialog() {
        d.close();
        d.remove();
        return_focus();
    }
}

pub(super) fn closed(ev: &Event) {
    if let Some(d) = ev
        .target()
        .and_then(|t| t.dyn_into::<HtmlDialogElement>().ok())
    {
        if d.id() == ID && d.is_connected() && !d.open() {
            d.remove();
            return_focus();
        }
    }
}

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub(super) fn load(desktop: bool) {
    if desktop {
        SAVE.set(Save::Loading);
        spawn_local(async {
            let result = native(None).await;
            if let Some(prefs) = result {
                CURRENT.set(prefs);
                SAVE.set(Save::Idle);
            } else {
                SAVE.set(Save::Unavailable);
            }
            update();
        });
    } else if let Some(prefs) = local_storage()
        .and_then(|s| s.get_item(STORAGE).ok().flatten())
        .and_then(|raw| Appearance::decode(raw.as_bytes()))
    {
        CURRENT.set(prefs);
        update();
    }
}

fn select(name: &str, option: &str) {
    if let Ok(Some(input)) =
        document().query_selector(&format!("#{ID} input[name='{name}'][value='{option}']"))
    {
        if let Ok(input) = input.dyn_into::<HtmlInputElement>() {
            input.set_checked(true);
        }
    }
}

fn update() {
    let theme = match CURRENT.get().theme {
        Theme::System => "system",
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    let motion = match CURRENT.get().motion {
        Motion::System => "system",
        Motion::Reduce => "reduce",
    };
    if let Some(html) = document().document_element() {
        let _ = html.set_attribute("data-app-theme", theme);
        let _ = html.set_attribute("data-app-motion", motion);
    }
    if !active() {
        return;
    }
    select("app-theme", theme);
    select("app-motion", motion);
    let state = SAVE.get();
    if let Some(fields) = element("settings-fields") {
        if state == Save::Loading {
            let _ = fields.set_attribute("disabled", "");
        } else {
            let _ = fields.remove_attribute("disabled");
        }
    }
    if let Some(reset) = element("settings-reset") {
        if state == Save::Loading {
            let _ = reset.set_attribute("disabled", "");
        } else {
            let _ = reset.remove_attribute("disabled");
        }
    }
    if let Some(status) = element("settings-status") {
        status.set_text_content(match state {
            Save::Idle => None,
            Save::Loading => Some("Loading your preferences…"),
            Save::Writing(_) => Some("Saving…"),
            Save::Saved => Some("Saved on this device."),
            Save::Unavailable => {
                Some("Applied for this session. Permanent storage is unavailable.")
            }
        });
    }
}

fn writable() -> bool {
    active()
        && SAVE.get() != Save::Loading
        && SESSION.with_borrow(|s| s.paired && s.ready && s.data.is_some())
        && !rebind::preparing()
}

pub(super) fn change(ev: &Event, target: &Element) -> bool {
    let Some(input) = target.dyn_ref::<HtmlInputElement>() else {
        return false;
    };
    let field = input.name();
    if !matches!(field.as_str(), "app-theme" | "app-motion")
        || target
            .closest("#app-settings[open]")
            .ok()
            .flatten()
            .is_none()
    {
        return false;
    }
    if !ev.is_trusted() || !input.checked() || !writable() {
        update();
        return true;
    }
    let mut prefs = CURRENT.get();
    match (field.as_str(), input.value().as_str()) {
        ("app-theme", "system") => prefs.theme = Theme::System,
        ("app-theme", "light") => prefs.theme = Theme::Light,
        ("app-theme", "dark") => prefs.theme = Theme::Dark,
        ("app-motion", "system") => prefs.motion = Motion::System,
        ("app-motion", "reduce") => prefs.motion = Motion::Reduce,
        _ => {
            update();
            return true;
        }
    }
    save(prefs);
    true
}

pub(super) fn reset() {
    if writable() {
        save(Appearance::default());
    }
}

fn save(prefs: Appearance) {
    CURRENT.set(prefs);
    if SESSION.with_borrow(|s| s.desktop) {
        if !matches!(SAVE.get(), Save::Writing(_)) {
            SAVE.set(Save::Writing(prefs));
            spawn_local(write_desktop(prefs));
        }
    } else {
        let saved = local_storage().is_some_and(|s| {
            serde_json::to_string(&prefs).is_ok_and(|json| s.set_item(STORAGE, &json).is_ok())
        });
        SAVE.set(if saved {
            Save::Saved
        } else {
            Save::Unavailable
        });
    }
    update();
}

async fn write_desktop(mut value: Appearance) {
    // Writes never run concurrently. Coalesce later deliberate selections,
    // not retries of an unconfirmed write. The reply must match what was sent.
    loop {
        let confirmed = native(Some(value)).await == Some(value);
        let latest = CURRENT.get();
        if value == latest {
            SAVE.set(if confirmed {
                Save::Saved
            } else {
                Save::Unavailable
            });
            update();
            break;
        }
        value = latest;
        SAVE.set(Save::Writing(value));
    }
}

async fn native(value: Option<Appearance>) -> Option<Appearance> {
    let body = if let Some(prefs) = value {
        Some(serde_json::to_string(&prefs).ok()?)
    } else {
        None
    };
    let deadline = ReadbackDeadline::arm().ok()?;
    let r = send(DESKTOP_PATH, body, Some(&deadline)).await.ok()?;
    if !r.ok() {
        return None;
    }
    let raw = JsFuture::from(r.text().ok()?).await.ok()?.as_string()?;
    Appearance::decode(raw.as_bytes())
}
