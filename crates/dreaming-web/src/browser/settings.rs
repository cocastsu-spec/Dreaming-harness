//! Preferences are presentation only. Browser data never goes to the host;
//! the incognito desktop persists the same enums through its private adapter.
use super::*;
use dreaming_ui_contract::appearance::{
    Appearance, ChatTextSize, Motion, QuickSwitchShortcut, Theme, DESKTOP_PATH,
};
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
        quick_switch_key: QuickSwitchShortcut::Default,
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
            // If the rail became hidden while Settings was open, return
            // to the mobile control that can reopen the rail.
            "toggle-nav",
            "project-title",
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
        ("settings.find.clear", "settings-find-clear")
            if element("settings-find-clear").as_ref() == Some(button) => clear_settings_finder(),
        ("settings.find.goto", _) => go_to_setting(button),
        ("settings.shortcuts.reset", "reset-quick-switch") if writable() => {
            let mut prefs = CURRENT.get();
            prefs.quick_switch_key = QuickSwitchShortcut::Default;
            save(prefs);
            focus("quick-switch-default");
        }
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

// The finder shares the existing modal and its trusted click boundary.
// It only changes local visibility and focus; never a setting value.
fn settings_find_field() -> Option<HtmlInputElement> {
    element("settings-find-input")?.dyn_into().ok()
}

fn filter_settings_finder(query: &str) {
    let bounded: String = query.chars().take(128).collect();
    let show = !bounded.trim().is_empty();
    let choices = view::settings::matching_settings(
        &bounded, SESSION.with_borrow(|s| s.desktop),
    );
    let Some(results) = element("settings-find-results") else { return; };
    let Ok(rows) = results.query_selector_all("[data-setting-result]") else { return; };
    for row in (0..rows.length()).filter_map(|i| rows.item(i))
        .filter_map(|n| n.dyn_into::<Element>().ok())
    {
        let visible = row.get_attribute("data-setting-result")
            .as_deref().and_then(view::settings::SettingTarget::from_id)
            .is_some_and(|target| choices.contains(&target));
        let _ = if visible { row.remove_attribute("hidden") }
            else { row.set_attribute("hidden", "") };
    }
    set_visible("settings-find-results", show);
    set_visible("settings-find-clear", show);
    set_visible("settings-find-empty", show && choices.is_empty());
    if let Some(count) = element("settings-find-count") {
        let label = match choices.len() {
            1 => "1 matching setting".into(),
            n => format!("{n} matching settings"),
        };
        count.set_text_content(show.then_some(label.as_str()));
    }
}

fn clear_settings_finder() {
    if let Some(field) = settings_find_field() {
        field.set_value("");
        filter_settings_finder("");
        let _ = field.focus();
    }
}

fn focus_setting(target: view::settings::SettingTarget) {
    use view::settings::SettingTarget::*;
    let Some(modal) = dialog().filter(|d| d.open() && d.is_connected()) else { return; };
    let (selector, disclosure) = match target {
        Theme => ("#settings-theme-target", None),
        Motion => ("#settings-motion-target", None),
        ChatText => ("#settings-chat-text-target", None),
        ResetAppearance => ("#settings-reset", None),
        QuickSwitch => ("#quick-switch-remap > summary", Some("quick-switch-remap")),
        ShortcutReference => ("#settings-shortcut-search", None),
        Environment => ("#settings-ui-environment > summary", Some("settings-ui-environment")),
        BugReport => ("#bug-report-guide-summary", Some("bug-report-guide")),
    };
    if let Some(id) = disclosure {
        let Some(details) = element(id).filter(|d| d.is_connected() && modal.contains(Some(d))) else { return; };
        if details.set_attribute("open", "").is_err() { return; }
    }
    if let Ok(Some(control)) = modal.query_selector(selector) {
        if control.is_connected() && matches!(control.closest("[inert], [hidden]"), Ok(None)) {
            if let Ok(control) = control.dyn_into::<HtmlElement>() {
                // When a preference is temporarily disabled the existing
                // pane tab remains the focus fallback; no forced selection.
                let _ = control.focus();
            }
        }
    }
}

fn go_to_setting(button: &Element) {
    use view::settings::SettingTarget;
    let Some(target) = SettingTarget::from_id(&button.id()) else { return; };
    let Some(modal) = dialog().filter(|d| d.open() && d.is_connected()) else { return; };
    let (Some(field), Some(results)) = (settings_find_field(), element("settings-find-results"))
        else { return; };
    let (allowed, desktop) = SESSION.with_borrow(|s| (
        s.paired && s.ready && s.data.is_some(), s.desktop,
    ));
    // Re-resolve only a current, visible fixed result from this very
    // dialog and query. Do not act on a stale/hidden/foreign result.
    if !allowed || rebind::preparing() || !button.is_connected()
        || !field.is_connected() || !results.is_connected()
        || !modal.contains(Some(&field)) || !modal.contains(Some(&results))
        || element(target.id()).as_ref() != Some(button)
        || !results.contains(Some(button)) || results.has_attribute("hidden")
        || !matches!(button.closest("[inert], [hidden]"), Ok(None))
        || !view::settings::matching_settings(&field.value(), desktop).contains(&target)
    { return; }
    field.set_value("");
    filter_settings_finder("");
    switch_pane(target.shortcuts());
    focus_setting(target);
}

pub(super) fn search_input(target: &Element) -> bool {
    if target.id() == "settings-find-input" && active()
        && element("settings-find-input").as_ref() == Some(target)
    {
        if let Some(field) = target.dyn_ref::<HtmlInputElement>() {
            filter_settings_finder(&field.value());
        }
        return true;
    }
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
    let matches = view::shortcuts::matching(
        &filtered,
        SESSION.with_borrow(|s| s.desktop),
        CURRENT.get().quick_switch_key,
    );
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

// The documented legacy Ctrl/Cmd+K path retains its original scope.
pub(super) fn default_quick_switch(key: &KeyboardEvent) -> bool {
    CURRENT.get().quick_switch_key == QuickSwitchShortcut::Default
        && (key.ctrl_key() ^ key.meta_key())
        && !key.alt_key()
        && !key.shift_key()
        && !key.get_modifier_state("AltGraph")
        && !key.default_prevented()
        && !key.repeat()
        && !key.is_composing()
        && key.key_code() != 229
        && key.key().eq_ignore_ascii_case("k")
}

// No OS registration or key capture. F8 is opt-in and works only on a
// focused workspace control, never in inputs, IME or an open modal/menu.
pub(super) fn workspace_f8(key: &KeyboardEvent) -> bool {
    if CURRENT.get().quick_switch_key != QuickSwitchShortcut::F8
        || key.key() != "F8"
        || !key.is_trusted()
        || key.default_prevented()
        || key.repeat()
        || key.is_composing()
        || key.key_code() == 229
        || key.ctrl_key()
        || key.meta_key()
        || key.shift_key()
        || key.alt_key()
        || key.get_modifier_state("AltGraph")
        || rebind::preparing()
        || drawer::covering()
        || !SESSION.with_borrow(|s| s.paired && s.ready && !s.nav && !s.menu)
        || !document()
            .query_selector("dialog[open]")
            .is_ok_and(|dialog| dialog.is_none())
    {
        return false;
    }
    document().active_element().is_some_and(|el| {
        element("workspace").is_some_and(|root| root.contains(Some(&el)))
            && el.closest(
                "input, textarea, select, [contenteditable], [inert], [role=textbox], [role=menu], [role=listbox]",
            ).is_ok_and(|protected| protected.is_none())
    })
}

fn sync_shortcut_hints() {
    let preset = CURRENT.get().quick_switch_key;
    let compact = match preset {
        QuickSwitchShortcut::Default => "Ctrl K",
        QuickSwitchShortcut::F8 => "F8",
        QuickSwitchShortcut::Off => "",
    };
    for (id, title) in [
        ("quick-switch-rail", "Quick switch"),
        ("quick-switch-header", "Search chats and missions"),
    ] {
        if let Some(button) = element(id) {
            if let Some(keys) = preset.aria_keys() {
                let _ = button.set_attribute("aria-keyshortcuts", keys);
                let _ = button.set_attribute("title", &format!("{title} ({compact})"));
            } else {
                let _ = button.remove_attribute("aria-keyshortcuts");
                let _ = button.set_attribute("title", title);
            }
            if let Ok(Some(hint)) = button.query_selector("kbd") {
                hint.set_text_content(Some(compact));
                let _ = if compact.is_empty() {
                    hint.set_attribute("hidden", "")
                } else {
                    hint.remove_attribute("hidden")
                };
            }
        }
    }
}

pub(super) fn restore_shortcut_hints() {
    // Default labels are already in the build-time markup. Do no extra DOM
    // work on a normal workspace render unless the owner opted in.
    if CURRENT.get().quick_switch_key != QuickSwitchShortcut::Default {
        sync_shortcut_hints();
    }
}

fn set_disabled(id: &str, disabled: bool) {
    if let Some(el) = element(id) {
        let _ = if disabled {
            el.set_attribute("disabled", "")
        } else {
            el.remove_attribute("disabled")
        };
    }
}

fn update_shortcuts(preset: QuickSwitchShortcut, state: Save) {
    select("app-quick-switch", preset.id());
    set_disabled("quick-switch-choices", state == Save::Loading);
    set_disabled(
        "reset-quick-switch",
        preset == QuickSwitchShortcut::Default || state == Save::Loading,
    );
    if let Some(label) = element("quick-switch-current") {
        label.set_text_content(Some(preset.label()));
    }
    if let Some(list) = element("settings-shortcut-list") {
        if list.get_attribute("data-quick-switch").as_deref() != Some(preset.id()) {
            list.set_inner_html(
                &view::shortcuts::rows(SESSION.with_borrow(|s| s.desktop), preset).into_string(),
            );
            let _ = list.set_attribute("data-quick-switch", preset.id());
            if let Some(field) = element("settings-shortcut-search")
                .and_then(|field| field.dyn_into::<HtmlInputElement>().ok())
            {
                filter_shortcuts(&field.value());
            }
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
    sync_shortcut_hints();
    if !active() {
        return;
    }
    select("app-theme", theme);
    select("app-motion", motion);
    select("app-chat-text", size);
    let state = SAVE.get();
    set_disabled("settings-fields", state == Save::Loading);
    set_disabled("settings-reset", state == Save::Loading);
    update_shortcuts(CURRENT.get().quick_switch_key, state);
    let message = match state {
        Save::Idle => None,
        Save::Loading => Some("Loading your preferences…"),
        Save::Writing(_) => Some("Saving…"),
        Save::Saved => Some("Saved on this device."),
        Save::Unavailable => Some("Applied for this session. Permanent storage is unavailable."),
    };
    for id in ["settings-status", "shortcut-save-status"] {
        if let Some(status) = element(id) {
            status.set_text_content(message);
        }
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
    if !matches!(
        field.as_str(),
        "app-theme" | "app-motion" | "app-chat-text" | "app-quick-switch"
    ) || target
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
        ("app-quick-switch", "default") => prefs.quick_switch_key = QuickSwitchShortcut::Default,
        ("app-quick-switch", "f8") => prefs.quick_switch_key = QuickSwitchShortcut::F8,
        ("app-quick-switch", "off") => prefs.quick_switch_key = QuickSwitchShortcut::Off,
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
        save(Appearance {
            quick_switch_key: CURRENT.get().quick_switch_key,
            ..Appearance::default()
        });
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
