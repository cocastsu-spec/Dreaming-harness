//! A project-scoped launcher, not a command dispatcher. T3 Code bc0f04da:
//! Sidebar → project settings and the command palette's grouped destinations.
//! Only offer destinations actually backed by this workspace. Opening a folder,
//! selecting an executable and changing grants remain native menu operations.
use super::*;
pub(crate) mod project_notes;
pub(crate) mod agent_enrollment;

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
            @if agent_enrollment::available(s) {
                (agent_enrollment::entry())
                (agent_enrollment::panel())
            }
            @if s.desktop {
                section.workspace-help aria-labelledby="project-knowledge-title" {
                    h3 #project-knowledge-title { "Project knowledge" }
                    p { "List shows a preview of the first displayable line of each saved Mission or Task objective. Search shows matching excerpts. No files or chat history are searched." }
                    p { button type="button" #project-knowledge-list { "List records" } }
                    form #project-knowledge-search {
                        label for="project-knowledge-query" { "Literal search" }
                        " "
                        input #project-knowledge-query type="search" maxlength="256" autocomplete="off"
                            aria-describedby="project-knowledge-hint";
                        " "
                        button type="submit" #project-knowledge-submit { "Search" }
                    }
                    p #project-knowledge-hint { "Matches exact, case-sensitive text across all records." }
                    p #project-knowledge-state role="status" { "Choose List records or search for exact text." }
                    div #project-knowledge-pages role="group" aria-label="Inventory pages" hidden {
                        button type="button" #project-knowledge-previous aria-disabled="true" { "Previous" }
                        " "
                        button type="button" #project-knowledge-next aria-disabled="true" { "Next" }
                    }
                    div #project-knowledge-results {}
                }
            }
            @if project_notes::available(s) {
                (project_notes::section())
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

// Actual per-modal Knowledge state. Enrollment must check the same Rc
// retained by the Knowledge listeners, never infer pending from DOM alone.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
pub(crate) struct KnowledgeState {
    pub(crate) pending: bool,
    pub(crate) retired: bool,
    pub(crate) last_page: Option<InventoryPage>,
    pub(crate) visible_page: Option<InventoryPage>,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn knowledge_blocks_enrollment(state: Option<&std::cell::RefCell<KnowledgeState>>, busy_marker: bool) -> bool {
    // Missing/mismatched/partially installed or reentrantly borrowed
    // bindings fail closed; a removed aria-busy marker cannot release an
    // actual in-flight request. A positive marker is extra UI defense.
    busy_marker || state.and_then(|s| s.try_borrow().ok()).is_none_or(|s| s.pending)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct KnowledgeReport {
    pub(crate) status: &'static str,
    pub(crate) markup: Html,
    pub(crate) inventory: Option<InventoryPage>,
}

#[cfg(any(target_arch = "wasm32", test))]
const KNOWLEDGE_PAGE_SIZE: u64 = 32;

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InventoryPage {
    offset: u64,
    total: u64,
}

#[cfg(any(target_arch = "wasm32", test))]
impl InventoryPage {
    fn checked(offset: u64, total: u64, count: usize) -> Option<Self> {
        (total <= 128
            && offset.is_multiple_of(KNOWLEDGE_PAGE_SIZE)
            && (offset == 0 || offset < total)
            && count as u64 == (total - offset).min(KNOWLEDGE_PAGE_SIZE))
        .then_some(Self { offset, total })
    }

    pub(crate) fn offset(self) -> u64 {
        self.offset
    }

    pub(crate) fn previous(self) -> Option<u64> {
        self.offset.checked_sub(KNOWLEDGE_PAGE_SIZE)
    }

    pub(crate) fn next(self) -> Option<u64> {
        let next = self.offset + KNOWLEDGE_PAGE_SIZE;
        (next < self.total).then_some(next)
    }

    fn coverage(self) -> Option<String> {
        (self.total != 0).then(|| {
            format!(
                "Showing records {}–{} of {}.",
                self.offset + 1,
                (self.offset + KNOWLEDGE_PAGE_SIZE).min(self.total),
                self.total
            )
        })
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) enum KnowledgeRead<'a> {
    Inventory(u64),
    Search(&'a str),
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn knowledge_report(
    reply: &Value,
    project: &str,
    revision: u64,
    read: KnowledgeRead<'_>,
) -> Option<KnowledgeReport> {
    if reply["projectId"].as_str()? != project || reply["revision"].as_u64()? != revision {
        return None;
    }
    let (query, offset) = match read {
        KnowledgeRead::Inventory(offset) => (None, Some(offset)),
        KnowledgeRead::Search(query) => (Some(query), None),
    };
    let search = query.is_some();
    if reply["mode"].as_str()? != if search { "search" } else { "inventory" } {
        return None;
    }
    let result = reply["result"].as_object()?;
    let rows = result
        .get(if search { "matches" } else { "items" })?
        .as_array()?;
    if rows.len() > KNOWLEDGE_PAGE_SIZE as usize {
        return None;
    }
    let (inventory, coverage) = if let Some(expected) = offset {
        let offset = result.get("offset")?.as_u64()?;
        if offset != expected {
            return None;
        }
        let page = InventoryPage::checked(offset, result.get("total")?.as_u64()?, rows.len())?;
        (Some(page), page.coverage())
    } else {
        if result.contains_key("offset") {
            return None;
        }
        let coverage = if result.get("hasMore")?.as_bool()? {
            if rows.is_empty() {
                return None;
            }
            Some("More matches were not shown. Narrow your search.".into())
        } else {
            None
        };
        (None, coverage)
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
        let (kind, prefix, is_task) = match (row["kind"].as_str()?, row.get("taskId")?) {
            ("missionObjective", Value::Null) => ("Mission objective", "mission:sha256:", false),
            ("taskObjective", Value::String(task)) if task == source => {
                ("Task objective", "task:sha256:", true)
            }
            _ => return None,
        };
        let mission = row["missionId"].as_str()?;
        if !digest(source, prefix) || !digest(mission, "sha256:") {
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
        entries.push((kind, source, is_task.then_some(mission), line, text, clipped));
    }
    let status = match (search, rows.is_empty()) {
        (true, true) => "No visible records contain that exact text.",
        (false, true) => "No Mission or Task records are available.",
        (true, false) => "Literal search results.",
        (false, false) => "Saved project records.",
    };
    Some(KnowledgeReport {
        status,
        inventory,
        markup: html! {
            p { strong { "Project revision " (revision) } }
            @if let Some(query) = query {
                p { "Exact text: " bdi { (query) } }
                @if entries.is_empty() {
                    button #project-knowledge-edit-query type="button" { "Edit search" }
                }
            }
            @if let Some(coverage) = coverage {
                p { (coverage) }
            }
            @if !entries.is_empty() {
                ul {
                    @for (kind, source, parent_mission, line, text, clipped) in entries {
                        li {
                            strong { (kind) }
                            @if let Some(line) = line {
                                " · Line " (line)
                            }
                            p { "Source " bdi { code { (source) } } }
                            @if let Some(parent) = parent_mission {
                                p { "Parent Mission ID " bdi { code { (parent) } } }
                            }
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
fn project_knowledge_help_describes_preview_and_matching_excerpts() {
    let mut session = Session::default();
    session.receive(Workspace {
        project_path: "Fixture project".into(),
        ..Default::default()
    });
    session.desktop = true;
    let markup = dialog(&session).unwrap().into_string();
    assert!(markup.contains(concat!(
        "<p>List shows a preview of the first displayable line of each saved Mission or Task objective. ",
        "Search shows matching excerpts. ",
        "No files or chat history are searched.</p>",
    )));
}

#[test]
fn knowledge_report_escapes_text_and_refuses_foreign_or_mismatched_receipts() {
    use KnowledgeRead::{Inventory, Search};
    let mut reply = json!({
        "projectId": "project-a", "revision": 7, "mode": "search",
        "result": {"hasMore": false, "matches": [{
            "kind": "taskObjective", "missionId": format!("sha256:{}", "a".repeat(64)),
            "sourceId": format!("task:sha256:{}", "b".repeat(64)),
            "taskId": format!("task:sha256:{}", "b".repeat(64)),
            "line": 2, "excerpt": "<img onerror=bad> [x]", "excerptTruncated": false,
        }]}
    });
    let rendered = knowledge_report(&reply, "project-a", 7, Search("[x]")).unwrap();
    let markup = rendered.markup.into_string();
    assert!(markup.contains("&lt;img") && !markup.contains("<img"));
    assert!(markup.contains("Project revision 7") && markup.contains("Task objective"));
    assert!(knowledge_report(&reply, "project-b", 7, Search("[x]")).is_none());
    assert!(knowledge_report(&reply, "project-a", 8, Search("[x]")).is_none());
    assert!(knowledge_report(&reply, "project-a", 7, Inventory(0)).is_none());
    assert!(knowledge_report(&reply, "project-a", 7, Search("other")).is_none());
    reply["result"]["matches"][0]["taskId"] = Value::Null;
    assert!(knowledge_report(&reply, "project-a", 7, Search("[x]")).is_none());
    reply["result"]["matches"] = json!([]);
    assert_eq!(
        knowledge_report(&reply, "project-a", 7, Search("other"))
            .unwrap()
            .status,
        "No visible records contain that exact text."
    );
    reply["result"]["offset"] = json!(0);
    assert!(knowledge_report(&reply, "project-a", 7, Search("other")).is_none());
}

#[test]
fn edit_search_is_offered_only_for_an_empty_literal_search() {
    use KnowledgeRead::{Inventory, Search};

    let query = "cà phê & trà";
    let empty = json!({"projectId":"p","revision":7,"mode":"search",
                       "result":{"hasMore":false,"matches":[]}});
    let miss = knowledge_report(&empty, "p", 7, Search(query)).unwrap();
    let html = miss.markup.into_string();
    let control = "id=\"project-knowledge-edit-query\"";
    assert_eq!(miss.status, "No visible records contain that exact text.");
    assert!(html.contains(control));
    assert!(html.contains("type=\"button\"") && html.contains("Edit search"));
    assert!(html.contains("cà phê &amp; trà"));

    let mut hit = empty;
    hit["result"]["matches"] = json!([{
        "kind":"missionObjective","taskId":null,"missionId":format!("sha256:{}", "a".repeat(64)),
        "sourceId":format!("mission:sha256:{}", "b".repeat(64)),
        "line":1,"excerpt":query,"excerptTruncated":false
    }]);
    let found = knowledge_report(&hit, "p", 7, Search(query)).unwrap();
    assert!(!found.markup.into_string().contains(control));

    let inventory = json!({"projectId":"p","revision":7,"mode":"inventory",
                           "result":{"offset":0,"total":0,"items":[]}});
    let list = knowledge_report(&inventory, "p", 7, Inventory(0)).unwrap();
    assert_eq!(list.status, "No Mission or Task records are available.");
    assert!(!list.markup.into_string().contains(control));
}

#[test]
fn inventory_receipts_bind_offset_count_and_directions() {
    let row = |id: u64| {
        json!({
            "kind": "missionObjective", "missionId": format!("sha256:{id:064x}"),
            "sourceId": format!("mission:sha256:{id:064x}"), "taskId": null,
            "displayLine": "Persisted", "displayTruncated": false
        })
    };
    let render = |result: Value, offset| {
        knowledge_report(
            &json!({"projectId":"p","revision":9,"mode":"inventory","result":result}),
            "p",
            9,
            KnowledgeRead::Inventory(offset),
        )
    };
    let initial = render(
        json!({"offset":0,"total":33,"items":(0..32).map(row).collect::<Vec<_>>()}),
        0,
    )
    .unwrap();
    let first = initial.inventory.unwrap();
    assert_eq!(
        (first.offset(), first.previous(), first.next()),
        (0, None, Some(32))
    );
    assert!(initial
        .markup
        .into_string()
        .contains("Showing records 1–32 of 33."));
    let last_reply = json!({"offset":32,"total":33,"items":[row(32)]});
    let last = render(last_reply.clone(), 32).unwrap();
    let page = last.inventory.unwrap();
    assert_eq!(
        (page.offset(), page.previous(), page.next()),
        (32, Some(0), None)
    );
    assert!(last
        .markup
        .into_string()
        .contains("Showing records 33–33 of 33."));
    assert!(render(last_reply, 0).is_none());
    for (offset, total, items) in [
        (1, 33, vec![row(32)]),
        (32, 32, vec![]),
        (32, 33, vec![]),
        (64, 0, vec![]),
        (0, 129, vec![]),
    ] {
        assert!(render(json!({"offset":offset,"total":total,"items":items}), offset).is_none());
    }
    assert!(render(json!({"total":0,"items":[]}), 0).is_none());
    let empty = render(json!({"offset":0,"total":0,"items":[]}), 0).unwrap();
    assert_eq!(empty.status, "No Mission or Task records are available.");
    let empty_page = empty.inventory.unwrap();
    assert_eq!((empty_page.previous(), empty_page.next()), (None, None));
}

#[test]
fn task_objective_parent_provenance_remains_bound_to_validated_rows() {
    const TEXT: &str = "Same objective [x]";
    const QUERY: &str = "[x]";

    fn read(search: bool) -> KnowledgeRead<'static> {
        if search {
            KnowledgeRead::Search(QUERY)
        } else {
            KnowledgeRead::Inventory(0)
        }
    }

    fn fields(mut row: Value, search: bool, clipped: bool) -> Value {
        if search {
            row["line"] = json!(2);
            row["excerpt"] = json!(TEXT);
            row["excerptTruncated"] = json!(clipped);
        } else {
            row["displayLine"] = json!(TEXT);
            row["displayTruncated"] = json!(clipped);
        }
        row
    }

    fn assert_labeled_digest(row: &str, label: &str, digest: &str) {
        let exact = format!("<p>{label} <bdi><code>{digest}</code></bdi></p>");
        assert_eq!(row.matches(exact.as_str()).count(), 1, "wrong {label} pairing");
        assert_eq!(row.matches(label).count(), 1, "duplicate {label}");
    }

    for search in [false, true] {
        let task_row = |id: char, parent: char, clipped| {
            let task = format!("task:sha256:{}", id.to_string().repeat(64));
            fields(
                json!({
                    "kind":"taskObjective",
                    "missionId":format!("sha256:{}", parent.to_string().repeat(64)),
                    "sourceId":task.clone(),"taskId":task
                }),
                search,
                clipped,
            )
        };
        let rows = [
            task_row('a', 'c', true),
            task_row('b', 'd', false),
            fields(
                json!({"kind":"missionObjective","taskId":null,
                    "missionId":format!("sha256:{}", "e".repeat(64)),
                    "sourceId":format!("mission:sha256:{}", "e".repeat(64))}),
                search,
                false,
            ),
        ];
        let reply = if search {
            json!({"projectId":"p","revision":7,"mode":"search",
                "result":{"hasMore":false,"matches":rows}})
        } else {
            json!({"projectId":"p","revision":7,"mode":"inventory",
                "result":{"offset":0,"total":3,"items":rows}})
        };
        let result = knowledge_report(&reply, "p", 7, read(search)).unwrap();
        let markup = result.markup.into_string();
        let rows: Vec<_> = markup
            .split("<li>")
            .skip(1)
            .map(|r| r.split_once("</li>").expect("record row").0)
            .collect();
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert!(row.contains(TEXT));
            if search {
                assert_eq!(row.matches(" · Line ").count(), 1);
                assert!(row.contains("</strong> · Line 2<p>Source "));
            } else {
                assert!(!row.contains(" · Line "));
            }
        }

        for (index, (task_id, parent_id, other_parent)) in
            [('a', 'c', 'd'), ('b', 'd', 'c')].into_iter().enumerate()
        {
            let row = rows[index];
            let source = format!("task:sha256:{}", task_id.to_string().repeat(64));
            let parent = format!("sha256:{}", parent_id.to_string().repeat(64));
            let other = format!("sha256:{}", other_parent.to_string().repeat(64));
            assert!(row.contains("<strong>Task objective</strong>"));
            assert_labeled_digest(row, "Source", &source);
            assert_labeled_digest(row, "Parent Mission ID", &parent);
            assert!(!row.contains(other.as_str()));
            let unrelated = format!("sha256:{}", "e".repeat(64));
            assert!(!row.contains(unrelated.as_str()));
            assert_eq!(row.contains("Excerpt clipped."), index == 0);
        }

        let mission = rows[2];
        assert!(mission.contains("<strong>Mission objective</strong>"));
        assert_labeled_digest(mission, "Source", &format!("mission:sha256:{}", "e".repeat(64)));
        assert!(!mission.contains("Parent Mission ID"));
        assert!(!mission.contains("Excerpt clipped."));
        for parent in ['c', 'd'] {
            let unrelated = format!("sha256:{}", parent.to_string().repeat(64));
            assert!(!mission.contains(unrelated.as_str()));
        }

        assert!(markup.contains("Project revision 7"));
        if search {
            assert!(markup.contains("Exact text: ") && markup.contains(QUERY));
            assert!(!markup.contains("project-knowledge-edit-query"));
        } else {
            assert!(markup.contains("Showing records 1–3 of 3."));
        }
        for control in ["<button", "<a ", "<input", "<select", "<form", "data-action="] {
            assert!(!markup.contains(control), "unexpected control {control}");
        }

        let key = if search { "matches" } else { "items" };
        for invalid in [
            Some(Value::Null),
            Some(json!("sha256:short")),
            Some(json!(format!("sha256:{}", "A".repeat(64)))),
            Some(json!("raw-provider-or-mission-id")),
            None,
        ] {
            let mut bad = reply.clone();
            let row = bad["result"][key][1].as_object_mut().unwrap();
            match invalid {
                Some(v) => {
                    row.insert("missionId".into(), v);
                }
                None => {
                    row.remove("missionId");
                }
            }
            assert!(knowledge_report(&bad, "p", 7, read(search)).is_none());
        }
    }
}
