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
            "Opens a draft without sending a message. Close Quick switch before using Alt+C in the workspace, when available.",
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
            "Opens a draft without starting a mission. Close Quick switch before using Alt+N in the workspace, when available.",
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
            p.meta {
                "With focus in Quick switch search, use the arrow keys and Enter to choose an available result, or click a result. Workspace Alt shortcuts shown beside actions are for outside this dialog, when available."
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

    #[test]
    fn starter_shortcuts_explain_scope_without_changing_search_labels() {
        use crate::Session;
        use dreaming_ui_contract::{Eligibility, ProfileRow, Workspace};
        use serde_json::json;

        let mut s = Session {
            offer_starters: true,
            ..Default::default()
        };
        assert!(s.receive(Workspace {
            project_id: "fixture".into(),
            capabilities: vec!["start".into(), "profile.detail".into()],
            profiles: vec![ProfileRow {
                id: "lead".into(),
                role: "Lead".into(),
                eligibility: Some(Eligibility {
                    can_start: true,
                    reason: "planning_only".into(),
                    runtime: "planning".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }));
        s.chat.snapshot = Some(
            serde_json::from_value(json!({
                "projectId":"fixture", "providers":[], "threads":[]
            }))
            .unwrap(),
        );
        let visible = super::super::palette(&s, s.data.as_ref().unwrap()).into_string();

        for (index, label, keys, hint) in [
            (0, "New chat", "Alt+C", "Alt C"),
            (2, "New mission", "Alt+N", "Alt N"),
        ] {
            let start = format!("id=\"action-result-{index}\"");
            let row = visible.split_once(start.as_str()).unwrap().1;
            let row = row.split_once("</button>").unwrap().0;
            assert!(row.contains(&format!("title=\"{label}\" aria-label=\"{label}\"")));
            assert!(row.contains(&format!("aria-describedby=\"action-origin-{index}\"")));
            let origin = format!("id=\"action-origin-{index}\"");
            let description = row.split_once(origin.as_str()).unwrap().1;
            let description = description.split_once('>').unwrap().1;
            let description = description.split_once("</span>").unwrap().0;
            assert!(description.starts_with("Built-in. Opens a draft without "));
            assert!(description.contains(&format!(
                "Close Quick switch before using {keys} in the workspace, when available."
            )));
            assert!(row.contains(&format!("<kbd aria-hidden=\"true\">{hint}</kbd>")));
            assert!(!row.contains("aria-description="));
        }
        assert_eq!(starter("profiles").unwrap().hint, "");
        assert!(visible.contains("With focus in Quick switch search"));
        assert!(visible.contains("or click a result."));
        s.start_stale = true;
        let stale = super::super::palette(&s, s.data.as_ref().unwrap()).into_string();
        assert!(!stale.contains("data-action=\"palette.start\""));
    }
}
