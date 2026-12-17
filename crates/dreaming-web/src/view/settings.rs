//! Device appearance, independent of workspace or provider configuration.
use super::*;
use dreaming_ui_contract::appearance::{Appearance, Motion, Theme};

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
            div.settings-scroll {
                section.settings-section aria-labelledby="settings-appearance" {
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
                    }
                }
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
        },
        false,
    )
    .into_string();
    assert!(html.contains("aria-labelledby=\"settings-title\""));
    assert!(html.contains("value=\"dark\" checked"));
    assert!(html.contains("value=\"reduce\" checked"));
    assert!(html.contains("These choices apply to this browser only."));
    assert!(!html.contains("worktree.create") && !html.contains("profile.create"));
}
