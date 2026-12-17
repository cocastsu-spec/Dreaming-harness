//! Preferences are presentation only. Browser data never goes to the host;
//! the incognito desktop persists the same enums through its private adapter.
use super::*;
use dreaming_ui_contract::appearance::{Appearance, ChatTextSize, Motion, Theme, DESKTOP_PATH};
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
        theme: Theme::System, motion: Motion::System, chat_text_size: ChatTextSize::Standard,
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

fn set_visible(id: &str, visible: bool) {
    if let Some(el) = element(id) {
        let _ = if visible {
            el.remove_attribute("hidden")
        } else {
            el.set_attribute("hidden", "")
        };
    }
}

pub(super) fn action(button: &Element, name: &str, trusted: bool) {
    if !active()
        || !trusted
        || button
            .closest("#app-settings[open]")
            .ok()
            .flatten()
            .is_none()
    {
        return;
    }
    match (name, button.id().as_str()) {
        ("settings.close", "settings-close") => close(),
        ("settings.reset", "settings-reset") => reset(),
        ("settings.appearance", "settings-appearance-tab") => switch_pane(false),
        ("settings.shortcuts", "settings-shortcuts-tab") => switch_pane(true),
        ("settings.shortcuts.clear", "settings-shortcut-clear") => {
            if let Some(field) = element("settings-shortcut-search")
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                field.set_value("");
                filter_shortcuts("");
                let _ = field.focus();
            }
        }
        _ => {}
    }
}

fn switch_pane(shortcuts: bool) {
    for (id, selected) in [
        ("settings-appearance-tab", !shortcuts),
        ("settings-shortcuts-tab", shortcuts),
    ] {
        if let Some(tab) = element(id) {
            let _ = tab.set_attribute("aria-pressed", if selected { "true" } else { "false" });
        }
    }
    set_visible("settings-appearance-pane", !shortcuts);
    set_visible("settings-shortcuts-pane", shortcuts);
    set_visible("settings-reset", !shortcuts);
    if shortcuts {
        if let Some(field) =
            element("settings-shortcut-search").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        {
            filter_shortcuts(&field.value());
            let _ = field.focus();
        }
    } else {
        focus("settings-appearance-tab");
    }
}

pub(super) fn search_input(target: &Element) -> bool {
    if target.id() != "settings-shortcut-search" || !active() {
        return false;
    }
    if let Some(field) = target.dyn_ref::<HtmlInputElement>() {
        filter_shortcuts(&field.value());
    }
    true
}

fn filter_shortcuts(query: &str) {
    let filtered: String = query.chars().take(128).collect();
    let matches = view::shortcuts::matching(&filtered, SESSION.with_borrow(|s| s.desktop));
    let Some(container) = element("settings-shortcut-list") else {
        return;
    };
    let Ok(rows) = container.query_selector_all("[data-shortcut]") else {
        return;
    };
    for row in (0..rows.length())
        .filter_map(|i| rows.item(i))
        .filter_map(|n| n.dyn_into::<Element>().ok())
    {
        let visible = row
            .get_attribute("data-shortcut")
            .and_then(|id| id.parse::<usize>().ok())
            .is_some_and(|i| matches.contains(&i));
        let _ = if visible {
            row.remove_attribute("hidden")
        } else {
            row.set_attribute("hidden", "")
        };
    }
    if let Some(count) = element("settings-shortcut-count") {
        let label = match matches.len() {
            1 => "1 shortcut".into(),
            n => format!("{n} shortcuts"),
        };
        count.set_text_content(Some(&label));
    }
    set_visible("settings-shortcut-empty", matches.is_empty());
    set_visible("settings-shortcut-clear", !filtered.is_empty());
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
    let size = match CURRENT.get().chat_text_size {
        ChatTextSize::Standard => "standard",
        ChatTextSize::Large => "large",
    };
    if let Some(html) = document().document_element() {
        let _ = html.set_attribute("data-app-theme", theme);
        let _ = html.set_attribute("data-app-motion", motion);
        let _ = html.set_attribute("data-app-chat-text", size);
    }
    if !active() {
        return;
    }
    select("app-theme", theme);
    select("app-motion", motion);
    select("app-chat-text", size);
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
    if !matches!(field.as_str(), "app-theme" | "app-motion" | "app-chat-text")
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
        ("app-chat-text", "standard") => prefs.chat_text_size = ChatTextSize::Standard,
        ("app-chat-text", "large") => prefs.chat_text_size = ChatTextSize::Large,
        _ => {
            update();
            return true;
        }
    }
    save(prefs);
    true
}

fn reset() {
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
