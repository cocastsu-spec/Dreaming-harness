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
                section.settings-section #settings-appearance-pane aria-labelledby="settings-appearance" {
                    h3 #settings-appearance { "Appearance" }
                    p.meta {
                        @if desktop { "These choices apply to Dreaming on this computer." }
                        @else { "These choices apply to this browser only." }
                    }
                    fieldset #settings-fields {
                        fieldset.settings-choice {
                            legend { "Color theme" }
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
                            legend { "Motion" }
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
                            legend { "Chat text size" }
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
