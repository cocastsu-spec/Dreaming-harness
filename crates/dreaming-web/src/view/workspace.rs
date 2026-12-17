//! A project-scoped launcher, not a command dispatcher. T3 Code bc0f04da:
//! Sidebar → project settings and the command palette's grouped destinations.
//! Only offer destinations actually backed by this workspace. Opening a folder,
//! selecting an executable and changing grants remain native menu operations.
use super::*;

const CHOICES: [(&str, &str, &str, &str); 7] = [
    (
        "palette",
        "Quick switch",
        "Search chats and missions by title or status",
        SEARCH_ICON,
    ),
    (
        "tasks",
        "Tasks",
        "See the mission team and worktrees",
        "M3 6l2 2 4-4m3 2h9M3 13l2 2 4-4m3 2h9M3 20h18",
    ),
    (
        "profiles",
        "Profiles",
        "Review roles, models, permissions and skills",
        PROFILES_ICON,
    ),
    (
        "supervisor",
        "Supervisor",
        "Review the adviser for this conversation",
        "M12 3 4 6v5q0 6 8 10 8-4 8-10V6l-8-3ZM9 12l2 2 4-4",
    ),
    (
        "router",
        "Cockpit",
        "Check the router, available models and usage",
        "M3 17a10 10 0 1 1 18 0M12 14l5-5M3 17h18M10 17a2 2 0 1 1 4 0",
    ),
    (
        "worktree-manager",
        "Worktrees",
        "See and create project checkouts",
        "M4 17h16M7 13V7m10 6V7M7 7h10",
    ),
    (
        "settings.open",
        "Settings",
        "Choose this device's theme and motion preferences",
        SETTINGS_ICON,
    ),
];

pub(crate) fn destination(name: &str) -> bool {
    CHOICES.iter().any(|choice| choice.0 == name)
}

pub(crate) fn dialog(s: &Session) -> Option<Html> {
    let w = s.data.as_ref().filter(|_| s.paired && s.ready)?;
    Some(html! {
        dialog #workspace-actions aria-labelledby="workspace-title" aria-describedby="workspace-path" {
            div.title {
                h2 #workspace-title { "Project actions" }
                button type="button" data-action="workspace.close" aria-label="Close project actions" title="Close (Esc)" autofocus { "Close" }
            }
            p.meta.workspace-path #workspace-path { bdi { (w.project_path) } }
            p.warning #workspace-warning role="status" hidden {}
            div.workspace-choices {
                @for (key, title, hint, path) in CHOICES {
                    button type="button" data-action="workspace.go" data-id=(key)
                            aria-labelledby=(format!("destination-{key}"))
                            aria-describedby=(format!("about-{key}")) {
                        (icon(path))
                        span {
                            strong id=(format!("destination-{key}")) { (title) }
                            small id=(format!("about-{key}")) { (hint) }
                        }
                        (icon("m9 6 6 6-6 6"))
                    }
                }
            }
            div.workspace-help {
                @if s.desktop {
                    p { "To switch folders, choose " strong { "Project → Open project folder…" } " or " strong { "Recent projects" } " in the window menu. Copy unsent drafts first." }
                    p { strong { "Providers" } " selects a trusted local CLI. Manage edit and Git status permissions separately under " strong { "Project" } "." }
                } @else {
                    p { "This browser is paired to one project. Folder selection and local access settings stay in the desktop app." }
                }
            }
        }
    })
}

#[test]
fn navigation_is_local_scoped_and_never_offers_native_authority() {
    let mut session = Session::default();
    assert!(dialog(&session).is_none());
    session.receive(Workspace {
        project_path: "<button>unsafe</button>".into(),
        ..Default::default()
    });
    let page = dialog(&session).unwrap().into_string();
    assert!(page.contains("&lt;button&gt;unsafe&lt;/button&gt;"));
    assert!(!page.contains("Open project folder"));
    assert_eq!(page.matches("data-action=\"workspace.go\"").count(), 7);
    for (key, _, _, _) in CHOICES {
        assert!(destination(key) && page.contains(&format!("data-id=\"{key}\"")));
    }
    for key in [
        "pair",
        "choose",
        "start",
        "stop",
        "chat.send",
        "profile.create",
        "chat.allow",
        "workspace.go",
    ] {
        assert!(!destination(key));
    }
    session.desktop = true;
    let native = dialog(&session).unwrap().into_string();
    assert!(
        native.contains("Project → Open project folder…")
            && !native.contains("data-action=\"choose\"")
    );
    session.deny_access("refresh", 403);
    assert!(dialog(&session).is_none());
}
