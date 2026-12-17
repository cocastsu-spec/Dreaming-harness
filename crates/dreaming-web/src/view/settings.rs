//! Device appearance, independent of workspace or provider configuration.
use super::*;
use dreaming_ui_contract::appearance::{Appearance, ChatTextSize, Motion, Theme};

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
                }
                (super::shortcuts::help(desktop, current.quick_switch_key))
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
