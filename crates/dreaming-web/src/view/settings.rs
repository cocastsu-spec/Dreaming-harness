//! Device appearance, independent of workspace or provider configuration.
use super::*;
use dreaming_ui_contract::appearance::{Appearance, ChatTextSize, Motion, Theme};

// Report only facts available to this UI, not a probe of the host or its tools.
fn ui_environment(desktop: bool) -> Html {
    html! {
        details #settings-ui-environment.identities {
            summary { "UI environment" }
            dl {
                dt { "Interface mode" }
                dd { @if desktop { "Desktop" } @else { "Browser" } }
                dt { "Dreaming UI version" }
                dd { code { (env!("CARGO_PKG_VERSION")) } }
            }
            p.meta { "This is the version of the interface, not the host or its installed tools." }
            p { "For reported chat and mission activity, close Settings and look under Details → Tasks → Runtime activity. This section appears when workspace information is available." }
        }
    }
}

// The guide takes no project/provider inputs and has no report action.
fn bug_report_guide() -> Html {
    html! {
        details #bug-report-guide.identities {
            summary #bug-report-guide-summary { "Prepare a bug report" }
            p { strong { "Preparation guide only." } " Nothing is collected, saved or sent." }
            p { "Compiled Dreaming UI crate version: " code { (env!("CARGO_PKG_VERSION")) } }
            p { "In your own report, include:" }
            ol {
                li { "The shortest steps to reproduce the problem. Use a disposable project if possible." }
                li { "What you expected and what happened instead." }
                li { "The exact on-screen error, with private details removed." }
            }
            p { "Before sharing separately, remove project paths, private repository URLs, account details, keys, pairing codes and chat or file contents. Review images and logs too." }
        }
    }
}

// Search only settings the current dialog actually implements. The
// fixed result acts as local focus/navigation, not a setting write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingTarget {
    Theme,
    Motion,
    ChatText,
    ResetAppearance,
    QuickSwitch,
    ShortcutReference,
    Environment,
    BugReport,
}

const SETTING_TARGETS: [SettingTarget; 8] = [
    SettingTarget::Theme,
    SettingTarget::Motion,
    SettingTarget::ChatText,
    SettingTarget::ResetAppearance,
    SettingTarget::QuickSwitch,
    SettingTarget::ShortcutReference,
    SettingTarget::Environment,
    SettingTarget::BugReport,
];

impl SettingTarget {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Theme => "settings-find-theme",
            Self::Motion => "settings-find-motion",
            Self::ChatText => "settings-find-chat-text",
            Self::ResetAppearance => "settings-find-reset",
            Self::QuickSwitch => "settings-find-quick-switch",
            Self::ShortcutReference => "settings-find-shortcuts",
            Self::Environment => "settings-find-environment",
            Self::BugReport => "settings-find-bug-report",
        }
    }
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        SETTING_TARGETS.into_iter().find(|target| target.id() == id)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Theme => "Color theme",
            Self::Motion => "Motion",
            Self::ChatText => "Chat text size",
            Self::ResetAppearance => "Reset appearance",
            Self::QuickSwitch => "Customize Quick switch",
            Self::ShortcutReference => "Keyboard shortcuts",
            Self::Environment => "UI environment",
            Self::BugReport => "Prepare a bug report",
        }
    }
    pub(crate) fn shortcuts(self) -> bool {
        matches!(self, Self::QuickSwitch | Self::ShortcutReference)
    }
    fn section(self) -> &'static str {
        if self.shortcuts() { "Keyboard shortcuts" } else { "Appearance" }
    }
    fn offered(self, desktop: bool) -> bool {
        self != Self::BugReport || desktop
    }
    fn keywords(self) -> &'static str {
        match self {
            Self::Theme => "system light dark color colour theme giao diện màu sáng tối",
            Self::Motion => "system reduce animation transition high contrast chuyển động",
            Self::ChatText => "standard large font size typography message text chữ cỡ",
            Self::ResetAppearance => "restore defaults reset appearance khôi phục mặc định",
            Self::QuickSwitch => "remap shortcut palette ctrl cmd k f8 off search chats missions",
            Self::ShortcutReference => "keys bindings command keyboard search alt enter escape arrows phím tắt",
            Self::Environment => "interface version desktop browser runtime activity information",
            Self::BugReport => "support preparation guide report error privacy version lỗi",
        }
    }
}

pub(crate) fn matching_settings(query: &str, desktop: bool) -> Vec<SettingTarget> {
    let cleaned = query.chars().take(128).collect::<String>().to_lowercase();
    let terms: Vec<_> = cleaned.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty()).collect();
    if terms.is_empty() { return Vec::new(); }
    SETTING_TARGETS.into_iter().filter(|target| {
        if !target.offered(desktop) { return false; }
        let hay = format!("{} {} {}", target.label(), target.section(), target.keywords()).to_lowercase();
        terms.iter().all(|word| {
            if word.chars().count() == 1 {
                hay.split(|c: char| !c.is_alphanumeric()).any(|part| part == *word)
            } else {
                hay.contains(*word)
            }
        })
    }).collect()
}

fn settings_finder(desktop: bool) -> Html {
    html! {
        div.shortcut-search {
            label for="settings-find-input" { "Find settings" }
            div {
                input #settings-find-input type="search" maxlength="128"
                    spellcheck="false" autocomplete="off"
                    placeholder="Theme, motion, Quick switch…"
                    aria-controls="settings-find-results";
                button #settings-find-clear type="button" data-action="settings.find.clear"
                    aria-label="Clear settings search" hidden { "Clear" }
            }
        }
        div.shortcut-list #settings-find-results hidden {
            p.meta #settings-find-count role="status" {}
            @for target in SETTING_TARGETS.into_iter().filter(|t| t.offered(desktop)) {
                div.shortcut-row data-setting-result=(target.id()) hidden {
                    button id=(target.id()) type="button" data-action="settings.find.goto"
                        aria-label=(format!("Go to {}",target.label())) { (target.label()) }
                    span.meta { (target.section()) }
                }
            }
            p.meta #settings-find-empty hidden { "No matching settings." }
        }
    }
}

pub(crate) fn dialog(current: Appearance, desktop: bool) -> Html {
    html! {
        dialog #app-settings.settings-dialog aria-labelledby="settings-title" {
            div.title.settings-header {
                div {
                    h2 #settings-title { "Settings" }
                    p.meta { "Device preferences" }
                }
                button #settings-close type="button" data-action="settings.close" autofocus { "Close" }
            }
            nav.settings-nav aria-label="Settings sections" {
                button #settings-appearance-tab type="button" data-action="settings.appearance"
                    aria-pressed="true" aria-controls="settings-appearance-pane" { "Appearance" }
                button #settings-shortcuts-tab type="button" data-action="settings.shortcuts"
                    aria-pressed="false" aria-controls="settings-shortcuts-pane" { "Keyboard shortcuts" }
            }
            div.settings-scroll {
                (settings_finder(desktop))
                section.settings-section #settings-appearance-pane aria-labelledby="settings-appearance" {
                    h3 #settings-appearance { "Appearance" }
                    p.meta {
                        @if desktop { "These choices apply to Dreaming on this computer." }
                        @else { "These choices apply to this browser only." }
                    }
                    fieldset #settings-fields {
                        fieldset.settings-choice {
                            legend #settings-theme-target tabindex="-1" { "Color theme" }
                            @for (id, name, option) in [
                                ("system", "Follow system", Theme::System),
                                ("light", "Light", Theme::Light),
                                ("dark", "Dark", Theme::Dark),
                            ] {
                                label {
                                    input type="radio" name="app-theme" value=(id) checked[current.theme == option];
                                    span { (name) }
                                }
                            }
                        }
                        fieldset.settings-choice aria-describedby="settings-motion-note" {
                            legend #settings-motion-target tabindex="-1" { "Motion" }
                            @for (id, name, option) in [
                                ("system", "Follow system", Motion::System),
                                ("reduce", "Reduce motion", Motion::Reduce),
                            ] {
                                label {
                                    input type="radio" name="app-motion" value=(id) checked[current.motion == option];
                                    span { (name) }
                                }
                            }
                        }
                        p.meta #settings-motion-note { "System reduced-motion and high-contrast settings always take precedence." }
                        fieldset.settings-choice aria-describedby="settings-chat-size-note" {
                            legend #settings-chat-text-target tabindex="-1" { "Chat text size" }
                            @for (id, label, size) in [
                                ("standard", "Standard", ChatTextSize::Standard),
                                ("large", "Large", ChatTextSize::Large),
                            ] {
                                label {
                                    input type="radio" name="app-chat-text" value=(id) checked[current.chat_text_size == size];
                                    span { (label) }
                                }
                            }
                        }
                        p.meta #settings-chat-size-note { "Changes sent and received messages. Menus and the message editor stay the same." }
                        p #settings-chat-text-sample { "Preview: Your chat messages appear at this size." }
                    }
                    (ui_environment(desktop))
                }
                (super::shortcuts::help(desktop, current.quick_switch_key))
                @if desktop { (bug_report_guide()) }
            }
            div.settings-footer {
                p.meta #settings-status role="status" {}
                button #settings-reset type="button" data-action="settings.reset" { "Reset appearance" }
            }
        }
    }
}

#[test]
fn modal_names_real_controls_and_never_exposes_authority() {
    let html = dialog(
        Appearance {
            theme: Theme::Dark,
            motion: Motion::Reduce,
            chat_text_size: ChatTextSize::Large,
            quick_switch_key: dreaming_ui_contract::appearance::QuickSwitchShortcut::F8,
        },
        false,
    )
    .into_string();
    assert!(html.contains("aria-labelledby=\"settings-title\""));
    assert!(html.contains("value=\"dark\" checked"));
    assert!(html.contains("value=\"reduce\" checked"));
    assert!(html.contains("value=\"large\" checked") && html.contains("Chat text size"));
    assert!(html.contains("value=\"f8\" checked") && html.contains("Customize Quick switch"));
    assert!(html.contains("These choices apply to this browser only."));
    assert!(!html.contains("worktree.create") && !html.contains("profile.create"));
    assert!(!html.contains("Open a project folder"));
    let native = dialog(Appearance::default(), true).into_string();
    assert!(native.contains("Open a project folder") && native.contains("Windows desktop only."));
}

#[test]
fn support_guide_is_local_and_has_no_report_handler() {
    let plain = dialog(Appearance::default(), false).into_string();
    assert!(!plain.contains("bug-report-guide"));
    let guide = bug_report_guide().into_string();
    assert!(guide.contains("Preparation guide only."));
    assert!(guide.contains(&format!("<code>{}</code>", env!("CARGO_PKG_VERSION"))));
    assert!(guide.contains("Nothing is collected, saved or sent."));
    for forbidden in [
        "href=",
        "data-action=",
        "<form",
        "<input",
        "<button",
        "<textarea",
        "contenteditable",
    ] {
        assert!(!guide.contains(forbidden));
    }
}

#[test]
fn settings_show_interface_facts_in_both_modes_without_a_runtime_probe() {
    for (desktop, expected, other) in [(true, "Desktop", "Browser"), (false, "Browser", "Desktop")]
    {
        let modal = dialog(Appearance::default(), desktop).into_string();
        let (_, panel) = modal.split_once("id=\"settings-ui-environment\"").unwrap();
        let (panel, _) = panel.split_once("</details>").unwrap();
        assert!(panel.contains("<summary>UI environment</summary>"));
        assert!(panel.contains(&format!("<dt>Interface mode</dt><dd>{expected}</dd>")));
        assert!(!panel.contains(&format!("<dd>{other}</dd>")));
        assert!(panel.contains(&format!(
            "<dt>Dreaming UI version</dt><dd><code>{}</code></dd>",
            env!("CARGO_PKG_VERSION")
        )));
        assert!(panel.contains("Details → Tasks → Runtime activity"));
        assert!(panel.contains("not the host"));
        for control in ["data-action=", "href=", "<input", "<form", "<button"] {
            assert!(!panel.contains(control));
        }
    }
}

#[test]
fn settings_finder_matches_only_current_supported_targets() {
    use SettingTarget::*;
    for (query, expected) in [
        (" DARK ", Theme),
        ("reduce motion", Motion),
        ("chat text size", ChatText),
        ("reset appearance", ResetAppearance),
        (" F8 ", QuickSwitch),
        ("Ctrl+K", QuickSwitch),
        ("runtime", Environment),
        ("giao diện", Theme),
        ("cỡ chữ", ChatText),
    ] {
        assert_eq!(matching_settings(query, false), vec![expected], "{query}");
    }
    assert_eq!(matching_settings("keyboard shortcuts", false), vec![QuickSwitch, ShortcutReference]);
    assert_eq!(matching_settings("bug report", true), vec![BugReport]);
    assert!(matching_settings("bug report", false).is_empty());
    for query in ["", "   ", "!?_", "MCP server", "provider login",
        "create worktree", "automatic upload", "z"] {
        assert!(matching_settings(query, true).is_empty(), "{query}");
    }
    // Only a whole single-letter key token matches, not arbitrary letters
    // in the setting label. Bounded search ignores text past 128 chars.
    assert_eq!(matching_settings("k", false), vec![QuickSwitch]);
    assert!(matching_settings(&format!("{}theme", " ".repeat(128)), true).is_empty());
    for target in SETTING_TARGETS {
        assert_eq!(SettingTarget::from_id(target.id()), Some(target));
    }
    assert_eq!(SettingTarget::from_id("settings-find-provider"), None);
}

#[test]
fn settings_finder_markup_is_local_complete_and_initially_inert() {
    for desktop in [false,true] {
        let html=dialog(Appearance::default(),desktop).into_string();
        assert!(html.contains("for=\"settings-find-input\""));
        assert!(html.contains("id=\"settings-find-input\""));
        assert!(html.contains("aria-controls=\"settings-find-results\""));
        let element_tag=|id:&str| {
            let needle=format!("id=\"{id}\"");
            let (prefix,suffix)=html.split_once(needle.as_str()).unwrap();
            format!("{}{}{}",prefix.rsplit_once('<').unwrap().1,needle,suffix.split_once('>').unwrap().0)
        };
        assert!(element_tag("settings-find-count").contains("role=\"status\""));
        assert!(html.contains("id=\"settings-find-clear\"") && html.contains("settings.find.clear"));
        assert!(element_tag("settings-find-results").contains(" hidden"));
        assert!(element_tag("settings-find-clear").contains("aria-label=\"Clear settings search\""));
        let offered=SETTING_TARGETS.into_iter().filter(|t|t.offered(desktop)).collect::<Vec<_>>();
        assert_eq!(html.matches("data-action=\"settings.find.goto\"").count(),offered.len());
        for target in offered {
            let row=format!("data-setting-result=\"{}\"",target.id());
            assert!(html.contains(&row));
            let button=format!("id=\"{}\"",target.id());
            assert!(html.contains(&button));
            assert!(element_tag(target.id()).contains(&format!("aria-label=\"Go to {}\"",target.label())));
        }
        if !desktop {assert!(!html.contains("settings-find-bug-report"));}
        for id in ["settings-theme-target","settings-motion-target","settings-chat-text-target"] {
            assert!(element_tag(id).contains("tabindex=\"-1\""));
        }
        // The same old controls remain; no finder result dispatches their
        // mutation or adds any authority, provider or workspace operation.
        assert_eq!(html.matches("id=\"settings-reset\"").count(),1);
        assert_eq!(html.matches("id=\"settings-shortcut-search\"").count(),1);
        assert!(html.contains("autofocus"));
        assert!(!html.contains("workspace.open") && !html.contains("worktree.create"));
    }
}

#[test]
fn settings_finder_wiring_uses_current_trusted_visible_result_and_focus_not_save() {
    // Source wiring oracle, not a real WebView or keyboard receipt.
    let source=include_str!("../browser/settings.rs");
    let dispatch=source.split_once("pub(super) fn action(").unwrap().1
        .split_once("fn switch_pane").unwrap().0;
    assert!(dispatch.contains("!trusted") && dispatch.contains("closest(\"#app-settings[open]\")"));
    assert!(dispatch.contains("(\"settings.find.goto\", _) => go_to_setting(button)"));
    let go=source.split_once("fn go_to_setting(").unwrap().1
        .split_once("pub(super) fn search_input(").unwrap().0;
    for marker in ["rebind::preparing()", "modal.contains(Some(&field))",
        "modal.contains(Some(&results))", "element(target.id()).as_ref() != Some(button)",
        "results.has_attribute(\"hidden\")", "matching_settings(&field.value(), desktop).contains(&target)",
        "switch_pane(target.shortcuts());", "focus_setting(target);"]
    { assert!(go.contains(marker),"{marker}"); }
    let helpers=source.split_once("fn settings_find_field(").unwrap().1
        .split_once("pub(super) fn search_input(").unwrap().0;
    for forbidden in ["save(", "native(", "spawn_local(", "picker::post", "perform_action(",
        "SESSION.with_borrow_mut", "set_checked(", ".click(", "request("]
    { assert!(!helpers.contains(forbidden),"{forbidden}"); }
    let focus=source.split_once("fn focus_setting(").unwrap().1
        .split_once("fn go_to_setting(").unwrap().0;
    assert!(focus.contains("details.set_attribute(\"open\", \"\")") && focus.contains("control.focus()"));
    assert!(focus.contains("#settings-motion-target") && focus.contains("#quick-switch-remap > summary"));
    let inputs=source.split_once("pub(super) fn search_input(").unwrap().1
        .split_once("fn filter_shortcuts(").unwrap().0;
    assert!(inputs.contains("settings-find-input") && inputs.contains("settings-shortcut-search"));
    assert!(inputs.contains("filter_settings_finder(&field.value())") && inputs.contains("filter_shortcuts(&field.value())"));
}
