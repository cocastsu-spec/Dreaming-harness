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
            @if s.desktop {
                section.workspace-help aria-labelledby="project-knowledge-title" {
                    h3 #project-knowledge-title { "Project knowledge" }
                    p { "Read saved Mission and Task objectives. No files or chat history are searched." }
                    p { button type="button" #project-knowledge-list { "List records" } }
                    form #project-knowledge-search {
                        label for="project-knowledge-query" { "Literal search" }
                        " "
                        input #project-knowledge-query type="search" maxlength="256" autocomplete="off"
                            aria-describedby="project-knowledge-hint";
                        " "
                        button type="submit" #project-knowledge-submit { "Search" }
                    }
                    p #project-knowledge-hint { "Matches exact, case-sensitive text." }
                    p #project-knowledge-state role="status" { "Choose List records or search for exact text." }
                    div #project-knowledge-results {}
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

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct KnowledgeReport {
    pub(crate) status: &'static str,
    pub(crate) markup: Html,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn knowledge_report(
    reply: &Value,
    project: &str,
    revision: u64,
    query: Option<&str>,
) -> Option<KnowledgeReport> {
    if reply["projectId"].as_str()? != project || reply["revision"].as_u64()? != revision {
        return None;
    }
    let search = query.is_some();
    if reply["mode"].as_str()? != if search { "search" } else { "inventory" } {
        return None;
    }
    let result = reply["result"].as_object()?;
    let rows = result
        .get(if search { "matches" } else { "items" })?
        .as_array()?;
    if rows.len() > 32 {
        return None;
    }
    let coverage = if search {
        if result.get("hasMore")?.as_bool()? {
            if rows.is_empty() {
                return None;
            }
            Some("More matches were not shown. Narrow your search.".into())
        } else {
            None
        }
    } else {
        let total = result.get("total")?.as_u64()?;
        if total > 128 || rows.len() != total.min(32) as usize {
            return None;
        }
        Some(format!("Showing {} of {total} records.", rows.len()))
    };
    fn digest(value: &str, prefix: &str) -> bool {
        value.strip_prefix(prefix).is_some_and(|tail| {
            tail.len() == 64
                && tail
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    }
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let source = row["sourceId"].as_str()?;
        let (kind, prefix) = match (row["kind"].as_str()?, row.get("taskId")?) {
            ("missionObjective", Value::Null) => ("Mission objective", "mission:sha256:"),
            ("taskObjective", Value::String(task)) if task == source => {
                ("Task objective", "task:sha256:")
            }
            _ => return None,
        };
        if !digest(source, prefix) || !digest(row["missionId"].as_str()?, "sha256:") {
            return None;
        }
        let (line, text, clipped) = if let Some(query) = query {
            let text = row["excerpt"]
                .as_str()
                .filter(|text| text.contains(query))?;
            let line = row["line"].as_u64().filter(|n| (1..=4096).contains(n))?;
            (Some(line), Some(text), row["excerptTruncated"].as_bool()?)
        } else {
            let text = match row.get("displayLine")? {
                Value::Null => None,
                Value::String(text) => Some(text.as_str()),
                _ => return None,
            };
            (None, text, row["displayTruncated"].as_bool()?)
        };
        if text.is_some_and(|text| text.len() > 384) || clipped && text.is_none() {
            return None;
        }
        entries.push((kind, source, line, text, clipped));
    }
    let status = match (search, rows.is_empty()) {
        (true, true) => "No visible records contain that exact text.",
        (false, true) => "No Mission or Task records are available.",
        (true, false) => "Literal search results.",
        (false, false) => "Saved project records.",
    };
    Some(KnowledgeReport {
        status,
        markup: html! {
            p { strong { "Project revision " (revision) } }
            @if let Some(query) = query {
                p { "Exact text: " bdi { (query) } }
            }
            @if let Some(coverage) = coverage {
                p { (coverage) }
            }
            @if !entries.is_empty() {
                ul {
                    @for (kind, source, line, text, clipped) in entries {
                        li {
                            strong { (kind) }
                            @if let Some(line) = line {
                                " · Line " (line)
                            }
                            p { "Source " bdi { code { (source) } } }
                            @if let Some(text) = text {
                                p { bdi { (text) } }
                            } @else {
                                p { "No displayable text." }
                            }
                            @if clipped {
                                p { "Excerpt clipped." }
                            }
                        }
                    }
                }
            }
        },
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
    assert!(!page.contains("Project knowledge"));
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
            && native.contains("Project knowledge")
            && native.contains("Literal search")
    );
    session.deny_access("refresh", 403);
    assert!(dialog(&session).is_none());
}

#[test]
fn knowledge_report_escapes_text_and_refuses_foreign_or_mismatched_receipts() {
    let mut reply = json!({
        "projectId": "project-a", "revision": 7, "mode": "search",
        "result": {"hasMore": false, "matches": [{
            "kind": "taskObjective", "missionId": format!("sha256:{}", "a".repeat(64)),
            "sourceId": format!("task:sha256:{}", "b".repeat(64)),
            "taskId": format!("task:sha256:{}", "b".repeat(64)),
            "line": 2, "excerpt": "<img onerror=bad> [x]", "excerptTruncated": false,
        }]}
    });
    let rendered = knowledge_report(&reply, "project-a", 7, Some("[x]")).unwrap();
    let markup = rendered.markup.into_string();
    assert!(markup.contains("&lt;img") && !markup.contains("<img"));
    assert!(markup.contains("Project revision 7") && markup.contains("Task objective"));
    assert!(knowledge_report(&reply, "project-b", 7, Some("[x]")).is_none());
    assert!(knowledge_report(&reply, "project-a", 8, Some("[x]")).is_none());
    assert!(knowledge_report(&reply, "project-a", 7, None).is_none());
    assert!(knowledge_report(&reply, "project-a", 7, Some("other")).is_none());
    reply["result"]["matches"][0]["taskId"] = Value::Null;
    assert!(knowledge_report(&reply, "project-a", 7, Some("[x]")).is_none());
    reply["result"]["matches"] = json!([]);
    assert_eq!(
        knowledge_report(&reply, "project-a", 7, Some("other"))
            .unwrap()
            .status,
        "No visible records contain that exact text."
    );
}
