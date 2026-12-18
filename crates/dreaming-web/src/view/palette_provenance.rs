use super::{NEW_CHAT_ICON, NEW_ICON, PROFILES_ICON};
use maud::{html, Html};

/// Display metadata for existing, locally defined navigation actions.
/// Eligibility and dispatch remain with the palette and its existing guards.
pub(super) struct Starter {
    pub(super) label: &'static str,
    pub(super) icon: &'static str,
    pub(super) hint: &'static str,
    pub(super) effect: &'static str,
}

pub(super) fn starter(action: &str) -> Option<Starter> {
    let (label, icon, hint, effect) = match action {
        "chat.new" => (
            "New chat",
            NEW_CHAT_ICON,
            "Alt C",
            "Opens a draft without sending a message.",
        ),
        "profiles" => (
            "Project profiles",
            PROFILES_ICON,
            "",
            "Opens the project profiles view.",
        ),
        "new" => (
            "New mission",
            NEW_ICON,
            "Alt N",
            "Opens a draft without starting a mission.",
        ),
        _ => return None,
    };
    Some(Starter {
        label,
        icon,
        hint,
        effect,
    })
}

pub(super) fn disclosure() -> Html {
    html! {
        details #palette-provenance.runtime-note {
            summary { "Command sources" }
            p.notice {
                "Built-in actions come with Dreaming. This describes their source, not whether an action is available. Chat and mission results are navigation, not commands."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_results_do_not_acquire_builtin_provenance() {
        for action in ["", "mission", "palette.chat", "chat.send", "extension.new"] {
            assert!(starter(action).is_none(), "{action}");
        }
        for action in ["chat.new", "profiles", "new"] {
            assert!(starter(action).is_some(), "{action}");
        }
    }

    #[test]
    fn disclosure_has_no_dispatch_target_or_extra_control() {
        let info = disclosure().into_string();
        assert!(info.contains("<summary>Command sources</summary>"));
        assert!(info.contains("not whether an action is available"));
        assert!(!info.contains("data-action") && !info.contains("<button"));
    }
}
