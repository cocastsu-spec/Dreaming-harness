//! A project-scoped Git inventory, not a terminal or checkout switch.
//! Opening and refreshing only read Git metadata. Explicit confirmation
//! routes one creation through the existing checkout writer.
use super::*;
use maud::{html, Html};
use serde::Deserialize;
use web_sys::HtmlDialogElement;

mod observations;
use observations::{Aliases, Change, Difference, Labels, Observation, Snapshot};

const ID: &str = "worktree-manager";
const MAX_FILTER: usize = 96;
const PREVIEW_PASSED: &str = "preview-passed";

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    project: String,
    revision: u64,
    pairing: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Report {
    repository: String,
    can_create_worktree: bool,
    #[serde(default)]
    local_bases: LocalBases,
    primary: Row,
    linked: Vec<Row>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalBases {
    available: bool,
    truncated: bool,
    branches: Vec<NamedBase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedBase {
    id: String,
    label: String,
    commit: String,
}

struct BasePick {
    label: String,
    commit: String,
    reference: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: String,
    branch: Option<String>,
    head: Option<String>,
    locked: bool,
    prunable: bool,
    missing: bool,
    #[serde(rename = "verifiedCreation")]
    verified_creation: bool,
    #[serde(rename = "cleanupState")]
    cleanup_state: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reply {
    project_id: String,
    revision: u64,
    inventory: Option<Report>,
}

struct View {
    dialog: HtmlDialogElement,
    scope: Scope,
    report: Option<Report>,
    aliases: Aliases,
    created: Option<String>,
    preview: Option<PreviewSummary>,
    confirm: bool,
    busy: bool,
}

thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
}

fn scope() -> Option<Scope> {
    if rebind::preparing() {
        return None;
    }
    SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        (s.paired && s.ready && !s.start_stale).then(|| Scope {
            project: w.project_id.clone(),
            revision: w.revision,
            pairing: PAIRING.get(),
        })
    })
}

fn markup() -> Html {
    html! {
        dialog #worktree-manager.git-view aria-labelledby="worktree-title" aria-describedby="worktree-help" {
            div.title {
                h2 #worktree-title { "Worktrees" }
                button #worktree-close type="button" data-action="worktree-manager.close" autofocus { "Close" }
            }
            p.meta #worktree-help { "See Git’s registered checkouts for this project. Viewing this list never switches your chat or changes files." }
            div.worktree-actions {
                button #worktree-refresh type="button" data-action="worktree-manager.refresh" { "Refresh worktrees" }
                button #worktree-preview type="button" data-action="worktree-manager.preview" disabled { "Preview cleanup" }
                button #worktree-create type="button" data-action="worktree-manager.prepare" disabled aria-expanded="false" aria-controls="worktree-confirm" { "Create worktree…" }
            }
            p.meta #worktree-status role="status" aria-live="polite" {}
            p.meta #worktree-preview-summary role="status" hidden {}
            div.meta #worktree-observed-changes hidden {}
            section #worktree-confirm.worktree-confirm aria-labelledby="worktree-confirm-title" hidden {
                h3 #worktree-confirm-title { "Create a linked checkout?" }
                div #worktree-base-choice {}
                p.meta #worktree-base role="status" {}
                p.meta { "Dreaming creates a local branch and a checkout in its private storage. This won’t switch your project or grant access. Closing this window after confirmation won’t cancel Git." }
                div.worktree-actions {
                    button #worktree-cancel type="button" data-action="worktree-manager.cancel" { "Cancel" }
                    button #worktree-create-now.primary type="button" data-action="worktree-manager.create" { "Create checkout" }
                }
            }
            div.worktree-filter-tools role="group" aria-label="Filter worktrees" {
                div.worktree-filter-field {
                    label for="worktree-filter" { "Find worktrees" }
                    input #worktree-filter type="search" maxlength=(MAX_FILTER) autocomplete="off" spellcheck="false"
                        aria-controls="worktree-inventory" placeholder="Branch or commit" disabled;
                }
                div.worktree-filter-field {
                    label for="worktree-status-filter" { "Status" }
                    select #worktree-status-filter aria-controls="worktree-inventory" disabled {
                        option value="all" { "All statuses" }
                        option value="primary" { "Primary checkout" }
                        option value="linked" { "Linked branch" }
                        option value="detached" { "Detached HEAD" }
                        option value="locked" { "Locked" }
                        option value="stale" { "Missing or stale" }
                    }
                }
                button #worktree-filter-clear type="button" data-action="worktree-manager.clear-filter" disabled {
                    "Clear filters"
                }
                p #worktree-match-count.meta role="status" aria-atomic="true" {}
            }
            div #worktree-inventory.worktree-inventory aria-busy="false" {}
        }
    }
}

fn reason(state: &str) -> &'static str {
    match state {
        "primary" => "Kept: this is the primary checkout.",
        "missing" => "Kept: the checkout is missing or its registration is stale.",
        "locked" => "Kept: the checkout is locked.",
        "unverified" => "Kept: no verified Dreaming creation receipt.",
        "changed_identity" => "Kept: the stored receipt no longer matches this checkout.",
        "metadata_unsupported" => "Kept: safe cleanup preview is unavailable on this platform.",
        "not_reviewed" => "Use Preview cleanup to inspect this checkout.",
        "active" => "Kept: there is active or resumable work in this project.",
        "profile_reference" => "Kept: a saved profile refers to this checkout.",
        "ref_changed" => "Kept: a branch or commit changed or could not be verified.",
        "git_busy" => "Kept: Git reports an ongoing operation or lock.",
        "status_unknown" => "Kept: file status could not be safely verified.",
        "config_unsupported" => {
            "Kept: Git configuration is not supported for safe file inspection."
        }
        "dirty" => "Kept: tracked or untracked changes are present.",
        "ignored_or_dirty" => "Kept: ignored or changed files are present.",
        "not_included" => "Kept: checkout commits are not proven included in the local base.",
        "read_only_candidate" => "Preview passed. Removal is not available.",
        _ => "Kept: cleanup status is unavailable.",
    }
}

fn base_picker(report: &Report) -> Html {
    html! {
        label for="worktree-base-ref" { "Branch from" }
        select #worktree-base-ref aria-describedby="worktree-base" {
            option value="head" { "Current checkout · HEAD" }
            @for item in &report.local_bases.branches {
                option value=(item.id) {
                    (item.label) " · " (item.commit.get(..12).unwrap_or(&item.commit))
                }
            }
        }
        @if report.local_bases.truncated {
            p.meta { "Showing eligible branches among the first 96 local refs. Refresh to check the latest list." }
        } @else if !report.local_bases.available {
            p.meta { "Local branches aren’t available. You can still use the current commit." }
        }
    }
}

fn selected_base(report: &Report) -> Option<BasePick> {
    let choice = element("worktree-base-ref")?
        .dyn_into::<HtmlSelectElement>()
        .ok()?
        .value();
    if choice == "head" {
        return Some(BasePick {
            label: "current local HEAD".into(),
            commit: report.primary.head.clone()?,
            reference: None,
        });
    }
    let mut matching = report
        .local_bases
        .branches
        .iter()
        .filter(|r| r.id == choice);
    let one = matching.next()?;
    matching.next().is_none().then(|| BasePick {
        label: one.label.clone(),
        commit: one.commit.clone(),
        reference: Some(one.id.clone()),
    })
}

pub(super) fn base_changed() {
    let selected = VIEW.with_borrow(|slot| {
        let v = slot
            .as_ref()
            .filter(|v| !v.busy && v.confirm && v.dialog.open())?;
        selected_base(v.report.as_ref().filter(|r| r.can_create_worktree)?)
    });
    set_disabled("worktree-create-now", selected.is_none());
    if let Some(p) = element("worktree-base") {
        match selected {
            Some(base) => p.set_text_content(Some(&format!(
                "Start from {} at the displayed local commit {}.",
                base.label, base.commit,
            ))),
            None => p.set_text_content(Some(
                "Choose a listed local branch or the current checkout.",
            )),
        }
    }
}

fn label(row: &Row) -> &str {
    row.branch
        .as_deref()
        .filter(|b| !b.is_empty())
        .unwrap_or("Detached HEAD")
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Primary,
    Linked,
    Detached,
    Locked,
    Stale,
}

impl Group {
    fn from_row(row: &Row, primary: bool) -> Self {
        if primary {
            Self::Primary
        } else if row.missing || row.prunable {
            Self::Stale
        } else if row.locked {
            Self::Locked
        } else if row.branch.as_deref().is_none_or(str::is_empty) {
            Self::Detached
        } else {
            Self::Linked
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Primary => "Primary checkout",
            Self::Linked => "Linked branches",
            Self::Detached => "Detached checkouts",
            Self::Locked => "Locked checkouts",
            Self::Stale => "Missing or stale checkouts",
        }
    }
}

fn folded(value: &str) -> String {
    value.chars().flat_map(char::to_lowercase).collect()
}

// Only an actual, current Preview response can supply the read-only
// projection. Do not turn a row label or an ordinary inventory into a
// positive result, reservation, Git capability or removal permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreviewSummary {
    passed: usize,
    linked: usize,
}

fn has_commit(row: &Row) -> bool {
    row.head.as_ref().is_some_and(|oid| oid.bytes().any(|b| b != b'0'))
}

fn preview_passed(row: &Row) -> bool {
    row.cleanup_state == "read_only_candidate"
        && row.verified_creation
        && !row.locked && !row.prunable && !row.missing
        && row.branch.as_ref().is_some_and(|name| !name.is_empty())
        && has_commit(row)
}

impl PreviewSummary {
    fn accepted(report: &Report, preview: bool, validated: Option<&Snapshot>) -> Option<Self> {
        if !preview || validated.is_none() || report.primary.cleanup_state != "primary" {
            return None;
        }
        let mut passed = 0;
        for row in &report.linked {
            match row.cleanup_state.as_str() {
                "read_only_candidate" if preview_passed(row) && has_commit(&report.primary) => {
                    passed += 1;
                }
                "missing" | "locked" | "unverified" | "changed_identity" | "metadata_unsupported"
                | "active" | "profile_reference" | "ref_changed" | "git_busy" | "status_unknown"
                | "config_unsupported" | "dirty" | "ignored_or_dirty" | "not_included" => {}
                // Unknown, ordinary not_reviewed, incorrect primary or a
                // contradictory candidate cannot support a count.
                _ => return None,
            }
        }
        Some(Self { passed, linked: report.linked.len() })
    }

    fn message(self) -> String {
        format!("Preview reported {} of {} linked checkouts passed at the time checked. Removal is not available.",
            self.passed, self.linked)
    }
}

fn preview_status(value: &str, available: bool) -> &str {
    if !available && value == PREVIEW_PASSED { "all" } else { value }
}

fn preview_option() -> Html {
    html! { option #worktree-preview-passed-option value=(PREVIEW_PASSED) { "Preview passed (read-only)" } }
}

#[derive(Default)]
struct Filter {
    query: String,
    status: Option<Group>,
    preview_passed: bool,
}

impl Filter {
    fn controls(preview: bool) -> Self {
        let query = element("worktree-filter")
            .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            .map(|e| folded(&e.value().chars().take(MAX_FILTER).collect::<String>()))
            .unwrap_or_default();
        let status = element("worktree-status-filter")
            .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
            .map(|e| e.value());
        Self::from_controls(query, status.as_deref().unwrap_or("all"), preview)
    }

    fn from_controls(query: String, status: &str, preview: bool) -> Self {
        let status = preview_status(status, preview);
        Self {
            query,
            status: match status {
                "primary" => Some(Group::Primary),
                "linked" => Some(Group::Linked),
                "detached" => Some(Group::Detached),
                "locked" => Some(Group::Locked),
                "stale" => Some(Group::Stale),
                _ => None,
            },
            preview_passed: status == PREVIEW_PASSED,
        }
    }

    fn active(&self) -> bool {
        self.preview_passed || self.status.is_some() || !self.query.trim().is_empty()
    }

    fn matches(&self, row: &Row, group: Group, repo_label: &str) -> bool {
        if self.preview_passed && (group != Group::Linked || !preview_passed(row)) {
            return false;
        }
        if self.status.is_some_and(|selected| {
            selected != group
                && !(selected == Group::Detached && group == Group::Primary && row.branch.is_none())
                && !(selected == Group::Locked && group == Group::Stale && row.locked)
        }) {
            return false;
        }
        if self.query.trim().is_empty() {
            return true;
        }
        let branch = folded(label(row));
        let head = row.head.as_deref().map(folded).unwrap_or_default();
        let status = folded(group.title());
        self.query.split_whitespace().all(|word| {
            branch.contains(word)
                || head.contains(word)
                || status.contains(word)
                || repo_label.contains(word)
                || (word == "locked" && row.locked)
        })
    }
}

fn registration_label(id: &str, labels: &Labels) -> Html {
    html! {
        @if let Some(number) = labels.get(id) {
            span.worktree-kind { (format!("Registration {number}")) }
        }
    }
}

fn row(r: &Row, primary: bool, created: Option<&str>, labels: &Labels) -> Html {
    html! {
        li.worktree-row {
            div.worktree-branch {
                bdi { (label(r)) }
                (registration_label(&r.id, labels))
                @if r.verified_creation {
                    span.worktree-kind { "Dreaming creation verified" }
                }
                @if created == Some(r.id.as_str()) {
                    span.worktree-kind { "Created" }
                }
            }
            div.worktree-meta {
                @if let Some(head) = &r.head {
                    code.worktree-head title=(head) aria-label=(format!("Commit {head}")) {
                        (head)
                    }
                } @else { small { "No commit yet" } }
                @if primary {
                    span.worktree-kind { "Primary checkout" }
                } @else if !r.prunable && !r.missing {
                    span.worktree-kind {
                        @if r.locked { "Locked" }
                        @else { "Linked checkout" }
                    }
                }
                // Keep the independent Git registration and directory
                // availability facts distinct. Neither proves deletion.
                @if r.prunable {
                    span.worktree-kind { "Git marks registration prunable" }
                }
                @if r.missing {
                    span.worktree-kind { "Checkout directory unavailable" }
                }
                @if !primary && r.locked && (r.prunable || r.missing) {
                    span.worktree-kind { "Locked" }
                }
            }
            p.meta.worktree-reason { (reason(&r.cleanup_state)) }
        }
    }
}

fn inventory(
    report: &Report,
    created: Option<&str>,
    filter: &Filter,
    labels: &Labels,
) -> (Html, usize) {
    let primary = filter.matches(&report.primary, Group::Primary, &folded(&report.repository));
    let mut linked = report
        .linked
        .iter()
        .filter_map(|row| {
            let group = Group::from_row(row, false);
            filter.matches(row, group, "").then_some((group, row))
        })
        .collect::<Vec<_>>();
    linked.sort_by_cached_key(|(group, row)| (*group, folded(label(row))));
    let matched = usize::from(primary) + linked.len();
    let markup = html! {
        @if !primary {
            p.meta { "Repository: " (report.repository) }
        }
        @if primary {
            section aria-labelledby="worktree-primary" {
                h3 #worktree-primary { (report.repository) " · Local base" }
                ul.worktree-list { (row(&report.primary, true, created, labels)) }
            }
        }
        @if !linked.is_empty() || (report.linked.is_empty() && !filter.active()) {
            section aria-labelledby="worktree-linked" {
                h3 #worktree-linked { "Linked checkouts" }
                @if linked.is_empty() {
                    p.meta { "No linked checkouts in this repository." }
                }
                @for group in [Group::Linked, Group::Detached, Group::Locked, Group::Stale] {
                    @if linked.iter().any(|(kind, _)| *kind == group) {
                        div.worktree-group role="group" aria-label=(group.title()) {
                            h4.meta { (group.title()) }
                            ul.worktree-list {
                                @for (kind, item) in &linked {
                                    @if *kind == group { (row(item, false, created, labels)) }
                                }
                            }
                        }
                    }
                }
            }
        }
        @if matched == 0 {
            p.meta { "No worktrees match. Try a shorter search or clear the filters." }
        }
        @if !labels.is_empty() {
            p.meta { "Labels distinguish registrations while this Worktrees list is open; not paths or filesystem identities." }
        }
        @if !report.can_create_worktree {
            p.meta { "Creation needs a local commit, an eligible Git configuration and space for another checkout." }
        }
        p.meta { "Cleanup preview is read-only. It never removes checkouts, branches or conversation history." }
    };
    (markup, matched)
}

#[cfg(test)]
fn preview_fixture() -> Report {
    let row = |n: usize, branch: &str, state: &str, verified_creation: bool| Row {
        id: format!("wt-{n:064x}"),
        branch: Some(branch.into()),
        head: Some("a".repeat(40)),
        locked: false,
        prunable: false,
        missing: false,
        verified_creation,
        cleanup_state: state.into(),
    };
    Report {
        repository: "Fixture".into(),
        can_create_worktree: true,
        local_bases: LocalBases::default(),
        primary: row(0, "main", "primary", false),
        linked: vec![row(1, "clean-β", "read_only_candidate", true),
            row(2, "dirty-β", "ignored_or_dirty", true),
            row(3, "other", "status_unknown", false)],
    }
}

#[cfg(test)]
#[test]
fn preview_pass_filter_uses_only_current_positive_reported_linked_rows() {
    let report = preview_fixture();
    let snapshot = observations(&report).unwrap();
    let summary = PreviewSummary::accepted(&report, true, Some(&snapshot)).unwrap();
    assert_eq!(summary, PreviewSummary { passed: 1, linked: 3 });
    assert_eq!(summary.message(), "Preview reported 1 of 3 linked checkouts passed at the time checked. Removal is not available.");
    let labels = Labels::new();
    for (query, status, count) in [("", "all", 4), ("", "linked", 3),
        ("", PREVIEW_PASSED, 1), ("β", PREVIEW_PASSED, 1),
        ("dirty", PREVIEW_PASSED, 0), ("main", PREVIEW_PASSED, 0)]
    {
        let filter = Filter::from_controls(folded(query), status, true);
        let (rendered, matched) = inventory(&report, None, &filter, &labels);
        assert_eq!(matched, count);
        let text = rendered.into_string();
        assert_eq!(text.matches("class=\"worktree-row\"").count(), count);
        if status == PREVIEW_PASSED && count == 1 {
            assert!(text.contains("clean-β") && !text.contains("dirty-β") && !text.contains("other"));
            assert!(text.contains("Preview passed. Removal is not available."));
        }
        assert!(!text.contains(&report.primary.id) && !text.contains(&report.linked[0].id));
        assert!(!text.contains("data-action="));
    }
    let mut none = preview_fixture();
    none.linked[0].cleanup_state = "active".into();
    let snapshot = observations(&none).unwrap();
    assert_eq!(PreviewSummary::accepted(&none, true, Some(&snapshot)), Some(PreviewSummary { passed: 0, linked: 3 }));
}

#[cfg(test)]
#[test]
fn preview_pass_witness_refuses_ordinary_unknown_duplicate_and_contradictory_reports() {
    let report = preview_fixture();
    let snapshot = observations(&report).unwrap();
    assert_eq!(PreviewSummary::accepted(&report, false, Some(&snapshot)), None);
    assert_eq!(PreviewSummary::accepted(&report, true, None), None);
    for fault in 0..10 {
        let mut changed = preview_fixture();
        match fault {
            0 => changed.linked[0].locked = true,
            1 => changed.linked[0].missing = true,
            2 => changed.linked[0].prunable = true,
            3 => changed.linked[0].verified_creation = false,
            4 => changed.linked[0].head = None,
            5 => changed.linked[0].branch = None,
            6 => changed.linked[1].cleanup_state = "not_reviewed".into(),
            7 => changed.linked[1].cleanup_state = "future_unknown".into(),
            8 => changed.linked[1].id = changed.linked[0].id.clone(),
            9 => changed.primary.head = None,
            _ => unreachable!(),
        }
        let snapshot = observations(&changed);
        assert_eq!(PreviewSummary::accepted(&changed, true, snapshot.as_ref()), None, "{fault}");
    }
}

#[cfg(test)]
#[test]
fn preview_pass_option_requires_witness_and_retirement_preserves_ordinary_filters() {
    let normal = markup().into_string();
    assert!(!normal.contains("Preview passed (read-only)"));
    assert!(normal.contains("id=\"worktree-preview-summary\" role=\"status\" hidden"));
    let option = preview_option().into_string();
    assert!(option.contains("value=\"preview-passed\""));
    assert!(option.contains("Preview passed (read-only)"));
    assert!(!option.contains("selected") && !option.contains("data-action="));
    for status in ["all", "primary", "linked", "detached", "locked", "stale", PREVIEW_PASSED] {
        let shown = Filter::from_controls("β".into(), status, true);
        let retired = Filter::from_controls("β".into(), status, false);
        assert_eq!(shown.query, retired.query);
        assert!(shown.status == retired.status);
        assert_eq!(shown.preview_passed, status == PREVIEW_PASSED);
        assert!(!retired.preview_passed);
        assert_eq!(preview_status(status, true), status);
        assert_eq!(preview_status(status, false), if status == PREVIEW_PASSED { "all" } else { status });
    }
    assert!(!Filter::from_controls(String::new(), PREVIEW_PASSED, false).active());
    assert!(Filter::from_controls(String::new(), PREVIEW_PASSED, true).active());
}

#[cfg(test)]
#[test]
fn cleanup_row_marks_git_prunable_and_missing_directory_independently() {
    let badge = |label: &str| format!("<span class=\"worktree-kind\">{label}</span>");
    for (prunable, missing) in [(false, false), (true, false), (false, true), (true, true)] {
        let r = Row {
            id: "fixture-private-registration".into(),
            branch: Some("topic <exact>".into()),
            head: Some("a".repeat(40)),
            locked: false,
            prunable,
            missing,
            verified_creation: true,
            cleanup_state: (if prunable || missing { "missing" } else { "not_reviewed" }).into(),
        };
        let rendered = row(&r, false, None, &Labels::new()).into_string();
        assert_eq!(rendered.contains(&badge("Git marks registration prunable")), prunable);
        assert_eq!(rendered.contains(&badge("Checkout directory unavailable")), missing);
        assert_eq!(rendered.contains(&badge("Linked checkout")), !prunable && !missing);
        assert!(!rendered.contains(&badge("Missing or stale")));
        assert!(rendered.contains("topic &lt;exact&gt;"));
        assert!(rendered.contains("Dreaming creation verified"));
        assert!(rendered.contains(reason(&r.cleanup_state)));
        assert!(!rendered.contains(&r.id) && !rendered.contains("data-action"));
        assert!(Group::from_row(&r, false) == if prunable || missing { Group::Stale } else { Group::Linked });
    }
}

#[cfg(test)]
#[test]
fn cleanup_row_retains_lock_and_primary_labels_without_removal_action() {
    let mut r = Row {
        id: "fixture-private-registration".into(),
        branch: None,
        head: None,
        locked: true,
        prunable: true,
        missing: true,
        verified_creation: false,
        cleanup_state: "missing".into(),
    };
    let labels = Labels::new();
    for (primary, group) in [(false, Group::Stale), (true, Group::Primary)] {
        r.cleanup_state = (if primary { "primary" } else { "missing" }).into();
        let rendered = row(&r, primary, None, &labels).into_string();
        assert!(rendered.contains("Git marks registration prunable"));
        assert!(rendered.contains("Checkout directory unavailable"));
        assert_eq!(rendered.contains("<span class=\"worktree-kind\">Locked</span>"), !primary);
        assert_eq!(rendered.contains("<span class=\"worktree-kind\">Primary checkout</span>"), primary);
        assert!(rendered.contains("No commit yet") && rendered.contains(reason(&r.cleanup_state)));
        assert!(!rendered.contains("data-action") && !rendered.contains(&r.id));
        assert!(Group::from_row(&r, primary) == group);
    }
    r.prunable = false;
    r.missing = false;
    r.cleanup_state = "locked".into();
    let rendered = row(&r, false, None, &labels).into_string();
    assert!(rendered.contains("<span class=\"worktree-kind\">Locked</span>"));
    assert!(!rendered.contains("Git marks registration prunable"));
    assert!(!rendered.contains("Checkout directory unavailable"));
    assert!(Group::from_row(&r, false) == Group::Locked);
}

#[cfg(test)]
#[test]
fn repository_context_survives_hiding_the_primary_row() {
    let row = |id: &str, branch: &str, state: &str| Row {
        id: id.into(),
        branch: Some(branch.into()),
        head: Some("a".repeat(40)),
        locked: false,
        prunable: false,
        missing: false,
        verified_creation: false,
        cleanup_state: state.into(),
    };
    let report = Report {
        repository: "Repo <scope>".into(),
        can_create_worktree: true,
        local_bases: LocalBases::default(),
        primary: row("primary", "main", "primary"),
        linked: vec![row("linked", "topic", "not_reviewed")],
    };
    let linked = Filter {
        status: Some(Group::Linked),
        ..Filter::default()
    };
    let absent = Filter {
        query: "absent".into(),
        ..Filter::default()
    };
    for (filter, expected, primary) in [
        (Filter::default(), 2, true),
        (linked, 1, false),
        (absent, 0, false),
    ] {
        let (rendered, matched) = inventory(&report, None, &filter, &Labels::new());
        let text = rendered.into_string();
        assert_eq!(matched, expected);
        assert_eq!(
            text.matches("class=\"worktree-row\"").count(),
            expected
        );
        assert_eq!(text.matches("Repo &lt;scope&gt;").count(), 1);
        assert!(!text.contains("Repo <scope>"));
        assert_eq!(text.contains("id=\"worktree-primary\""), primary);
        assert_eq!(text.contains("Repository: "), !primary);
    }
}

#[cfg(test)]
#[test]
fn registration_labels_correlate_equal_detached_rows_without_altering_the_render() {
    let key = |n: usize| format!("wt-{n:064x}");
    let row = |n, branch: Option<&str>, state: &str| Row {
        id: key(n),
        branch: branch.map(str::to_owned),
        head: Some("a".repeat(40)),
        locked: false,
        prunable: false,
        missing: false,
        verified_creation: false,
        cleanup_state: state.into(),
    };
    let mut report = Report {
        repository: "Fixture".into(),
        can_create_worktree: true,
        local_bases: LocalBases::default(),
        primary: row(0, Some("main"), "primary"),
        linked: vec![row(1, None, "unverified"), row(2, None, "unverified")],
    };
    let mut aliases = Aliases::default();
    let before = observations(&report).unwrap();
    aliases.accept(Some(&before));
    let marker = |number| format!("<span class=\"worktree-kind\">Registration {number}</span>");
    let (initial, count) = inventory(&report, None, &Filter::default(), aliases.current());
    let initial = initial.into_string();
    assert_eq!(count, 3);
    assert!(initial.contains(&marker(2)) && initial.contains(&marker(3)));

    // External observation: one same-HEAD sibling remains, the other vanishes
    // and a new, otherwise indistinguishable sibling arrives.
    report.linked[1] = row(3, None, "unverified");
    let after = observations(&report).unwrap();
    let union = aliases.accept(Some(&after));
    let diff = before.compare(&after).unwrap();
    let changes = observed_changes(&diff, &union).into_string();
    let empty = Labels::new();
    assert!(changes.contains(&marker(4)) && changes.contains(&marker(3)));
    assert_eq!(
        changes.replace(&marker(4), "").replace(&marker(3), ""),
        observed_changes(&diff, &empty).into_string()
    );
    assert!(changes.contains("No longer listed") && !changes.contains("Deleted"));
    let detached = Filter {
        status: Some(Group::Detached),
        ..Filter::default()
    };
    let absent = Filter {
        query: "absent".into(),
        ..Filter::default()
    };
    let legend = concat!(
        "<p class=\"meta\">Labels distinguish registrations while this Worktrees list is open; ",
        "not paths or filesystem identities.</p>"
    );
    let assigned = aliases.current().clone();
    for (filter, expected) in [(detached, 2), (absent, 0), (Filter::default(), 3)] {
        let (labelled, matched) = inventory(&report, None, &filter, aliases.current());
        let (plain, plain_count) = inventory(&report, None, &filter, &empty);
        let labelled = labelled.into_string();
        assert_eq!((matched, plain_count), (expected, expected));
        assert!(!labelled.contains(&marker(3)));
        assert_eq!(labelled.contains(&marker(2)), expected != 0);
        assert_eq!(labelled.contains(&marker(4)), expected != 0);
        let stripped = labelled
            .replace(&marker(1), "")
            .replace(&marker(2), "")
            .replace(&marker(4), "")
            .replace(legend, "");
        assert_eq!(stripped, plain.into_string());
        for n in 0..4 {
            assert!(!labelled.contains(&key(n)) && !changes.contains(&key(n)));
        }
    }
    assert_eq!(aliases.current(), &assigned);
}

// Only these facts appear in both ordinary and cleanup-preview inventory.
fn observation(row: &Row, primary: bool) -> (String, Observation) {
    (
        row.id.clone(),
        Observation {
            primary,
            branch: row.branch.clone(),
            head: row.head.clone(),
            locked: row.locked,
            stale: row.missing || row.prunable,
        },
    )
}

fn observations(report: &Report) -> Option<Snapshot> {
    Snapshot::new(
        std::iter::once(observation(&report.primary, true))
            .chain(report.linked.iter().map(|row| observation(row, false))),
    )
}

fn observation_row(row: &Observation) -> Html {
    html! {
        span.worktree-meta {
            @if row.primary { strong { "Primary ·" } }
            bdi { (row.branch.as_deref().unwrap_or("Detached HEAD")) }
            @if let Some(head) = row.head.as_deref() {
                code.worktree-observation-commit title=(head) aria-label=(format!("Commit {head}")) {
                    (head)
                }
            } @else { small { "No commit yet" } }
            @if row.locked { span.worktree-kind { "Locked" } }
            @if row.stale { span.worktree-kind { "Missing or stale" } }
        }
    }
}

fn observed_changes(diff: &Difference, labels: &Labels) -> Html {
    const DETAIL_LIMIT: usize = 24;
    if diff.items.is_empty() {
        return html! { small { "No registration changes since the previous list." } };
    }
    html! {
        details #worktree-observation-diff {
            summary {
                "Changes since the previous list · " (diff.items.len())
            }
            p { (diff.updated) " updated · " (diff.newly_listed) " newly listed · "
                (diff.no_longer_listed) " no longer listed" }
            p { "Compares Git’s registered checkouts only. A missing entry does not verify deletion. Files and commit ancestry were not compared." }
            ul aria-label="Worktree registration changes" {
                @for item in diff.items.iter().take(DETAIL_LIMIT) {
                    li.worktree-change-entry {
                        (registration_label(item.id(), labels))
                        @match item {
                            Change::NewlyListed(_, row) => {
                                strong { "Newly listed" } (observation_row(row))
                            },
                            Change::NoLongerListed(_, row) => {
                                strong { "No longer listed" } (observation_row(row))
                            },
                            Change::Updated { before, after, .. } => {
                                strong { "Updated" }
                                div { small { "Before" } (observation_row(before)) }
                                div { small { "Now" } (observation_row(after)) }
                            }
                        }
                    }
                }
            }
            @if diff.items.len() > DETAIL_LIMIT {
                p { "Showing the first " (DETAIL_LIMIT) " changed entries." }
            }
        }
    }
}

fn comparison_view(markup: Option<Html>) {
    if let Some(root) = element("worktree-observed-changes") {
        let _ = root.toggle_attribute_with_force("hidden", markup.is_none());
        root.set_inner_html(&markup.map(Html::into_string).unwrap_or_default());
    }
}

// Render/retire only inside the exact owned dialog, even after it is
// disconnected. Removing a preview-only option preserves ordinary status
// and query values; accepting a preview never chooses its filter.
fn sync_preview_filter(view: &View) {
    if let Some(select) = view.dialog.query_selector("#worktree-status-filter").ok().flatten()
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
    {
        let option = select.query_selector("#worktree-preview-passed-option").ok().flatten();
        if view.preview.is_some() {
            if option.is_none() {
                let _ = select.insert_adjacent_html("beforeend", &preview_option().into_string());
            }
        } else {
            let value = select.value();
            let retained = preview_status(&value, false);
            if retained != value.as_str() {
                select.set_value(retained);
            }
            if let Some(option) = option { option.remove(); }
        }
    }
    if let Some(note) = view.dialog.query_selector("#worktree-preview-summary").ok().flatten() {
        match view.preview {
            Some(summary) => {
                note.set_text_content(Some(&summary.message()));
                let _ = note.remove_attribute("hidden");
            }
            None => {
                note.set_text_content(None);
                let _ = note.set_attribute("hidden", "");
            }
        }
    }
}

fn retire_preview(view: &mut View) {
    view.preview = None;
    sync_preview_filter(view);
}

fn update_results(view: &View) {
    let filter = Filter::controls(view.preview.is_some());
    let count = element("worktree-match-count");
    set_disabled(
        "worktree-filter-clear",
        view.busy || view.confirm || view.report.is_none() || !filter.active(),
    );
    let Some(report) = &view.report else {
        if let Some(count) = count {
            count.set_text_content(None);
        }
        return;
    };
    let (markup, matched) = inventory(
        report,
        view.created.as_deref(),
        &filter,
        view.aliases.current(),
    );
    if let Some(list) = element("worktree-inventory") {
        list.set_inner_html(&markup.into_string());
    }
    let message = format!("Showing {matched} of {} checkouts", report.linked.len() + 1);
    if let Some(count) = count {
        // Do not repeat the same live-region announcement when results change
        // underneath a count that is numerically unchanged.
        if count.text_content().as_deref() != Some(&message) {
            count.set_text_content(Some(&message));
        }
    }
}

fn reset_filter() {
    if let Some(field) =
        element("worktree-filter").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
    {
        field.set_value("");
    }
    if let Some(field) =
        element("worktree-status-filter").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
    {
        field.set_value("all");
    }
}

pub(super) fn filter_changed(target: &Element) {
    VIEW.with_borrow(|slot| {
        if let Some(v) = slot.as_ref().filter(|v| {
            !v.busy
                && !v.confirm
                && v.dialog.open()
                && v.dialog.contains(Some(target))
                && scope().as_ref() == Some(&v.scope)
        }) {
            update_results(v);
        }
    });
}

fn status(text: &str) {
    if let Some(p) = element("worktree-status") {
        p.set_text_content(Some(text));
    }
}

fn set_disabled(id: &str, disabled: bool) {
    if let Some(e) = element(id) {
        if disabled {
            let _ = e.set_attribute("disabled", "");
        } else {
            let _ = e.remove_attribute("disabled");
        }
    }
}

fn controls(view: &View) {
    let eligible = view
        .report
        .as_ref()
        .is_some_and(|r| r.can_create_worktree && r.primary.head.is_some());
    set_disabled("worktree-refresh", view.busy || view.confirm);
    set_disabled(
        "worktree-preview",
        view.busy || view.confirm || !view.report.as_ref().is_some_and(|r| !r.linked.is_empty()),
    );
    set_disabled("worktree-create", view.busy || view.confirm || !eligible);
    let filters_disabled = view.busy || view.confirm || view.report.is_none();
    set_disabled("worktree-filter", filters_disabled);
    set_disabled("worktree-status-filter", filters_disabled);
    set_disabled(
        "worktree-filter-clear",
        filters_disabled || !Filter::controls(view.preview.is_some()).active(),
    );
    set_disabled(
        "worktree-create-now",
        view.busy || !view.confirm || !eligible,
    );
    if let Some(e) = element("worktree-inventory") {
        let _ = e.set_attribute("aria-busy", if view.busy { "true" } else { "false" });
    }
    if let Some(e) = element("worktree-create") {
        let _ = e.set_attribute("aria-expanded", if view.confirm { "true" } else { "false" });
    }
    if let Some(e) = element("worktree-confirm") {
        if view.confirm {
            let _ = e.remove_attribute("hidden");
        } else {
            let _ = e.set_attribute("hidden", "");
        }
    }
}

pub(super) fn modal() -> bool {
    VIEW.with_borrow(|v| {
        v.as_ref()
            .is_some_and(|v| v.dialog.is_connected() && v.dialog.open())
    })
}

fn restore_focus() {
    if drawer::covering() {
        drawer::sync();
    } else if document()
        .active_element()
        .is_none_or(|e| e.tag_name() == "BODY")
    {
        for id in ["project-actions", "toggle-nav", "toggle-rail"] {
            focus(id);
            if document().active_element().is_some_and(|e| e.id() == id) {
                break;
            }
        }
    }
}

fn close() {
    if let Some(mut v) = VIEW.take() {
        retire_preview(&mut v);
        v.dialog.close();
        v.dialog.remove();
        restore_focus();
    }
}

pub(super) fn closed(ev: &Event) {
    let Some(dialog) = ev
        .target()
        .and_then(|t| t.dyn_into::<HtmlDialogElement>().ok())
    else {
        return;
    };
    // An old close event must never dismiss a reopened view.
    if VIEW.with_borrow(|v| {
        v.as_ref()
            .is_some_and(|v| v.dialog == dialog && !dialog.open())
    }) {
        close();
    }
}

pub(super) fn detached() {
    if VIEW.with_borrow(|v| v.as_ref().is_some_and(|v| !v.dialog.is_connected())) {
        if let Some(mut v) = VIEW.take() {
            retire_preview(&mut v);
        }
    }
}

pub(super) fn open() {
    if modal()
        || document()
            .query_selector("dialog[open]")
            .ok()
            .flatten()
            .is_some()
        || rebind::preparing()
        || !SESSION.with_borrow(|s| s.paired && s.ready && s.data.is_some())
    {
        return;
    }
    let Some(root) = element("workspace") else {
        return;
    };
    if root
        .insert_adjacent_html("beforeend", &markup().into_string())
        .is_err()
    {
        return;
    }
    let Some(dialog) = element(ID).and_then(|e| e.dyn_into::<HtmlDialogElement>().ok()) else {
        return;
    };
    if dialog.show_modal().is_err() {
        dialog.remove();
        return;
    }
    // Even a known stale workspace can show an explanatory dialog, but
    // cannot display the prior project or dispatch a Git action.
    let binding = scope();
    let ready = binding.is_some();
    let scope = binding.unwrap_or(Scope {
        project: String::new(),
        revision: 0,
        pairing: PAIRING.get(),
    });
    VIEW.replace(Some(View {
        dialog,
        scope,
        report: None,
        aliases: Aliases::default(),
        created: None,
        preview: None,
        confirm: false,
        busy: false,
    }));
    if ready {
        request(Read::Open);
    } else {
        workspace_changed();
    }
}

pub(super) fn workspace_changed() {
    VIEW.with_borrow_mut(|slot| {
        if let Some(v) = slot
            .as_mut()
            .filter(|v| v.dialog.is_connected() && v.dialog.open())
        {
            if scope().as_ref() == Some(&v.scope) {
                return;
            }
            // Disabling a focused search or select otherwise drops focus to
            // the document. Keep the retiring modal usable without stealing
            // focus from any other surface.
            let refocus_close = document().active_element().is_none_or(|active| {
                active.tag_name() == "BODY" || v.dialog.contains(Some(&active))
            });
            retire_preview(v);
            v.report = None;
            v.aliases.reset();
            v.created = None;
            v.confirm = false;
            v.busy = false;
            reset_filter();
            comparison_view(None);
            controls(v);
            update_results(v);
            set_disabled("worktree-refresh", true);
            set_disabled("worktree-preview", true);
            for id in [
                "worktree-inventory",
                "worktree-base-choice",
                "worktree-base",
            ] {
                if let Some(e) = element(id) {
                    e.set_text_content(None);
                }
            }
            status("Workspace changed. Close Worktrees, refresh your workspace, then reopen.");
            if refocus_close {
                focus("worktree-close");
            }
        }
    });
}

pub(super) fn escape(key: &KeyboardEvent) {
    if key.key() == "Escape" && VIEW.with_borrow(|v| v.as_ref().is_some_and(|v| v.confirm)) {
        key.prevent_default();
        cancel();
    }
}

fn cancel() {
    VIEW.with_borrow_mut(|slot| {
        if let Some(v) = slot.as_mut() {
            v.confirm = false;
            controls(v);
        }
    });
    focus("worktree-create");
}

pub(super) fn click(name: &str, button: &Element) {
    if !modal()
        || button.has_attribute("disabled")
        || !element(ID).is_some_and(|d| d.contains(Some(button)))
    {
        return;
    }
    if name == "worktree-manager.close" && button.id() == "worktree-close" {
        return close();
    }
    if !VIEW.with_borrow(|v| {
        v.as_ref()
            .is_some_and(|v| scope().as_ref() == Some(&v.scope))
    }) {
        return workspace_changed();
    }
    match (name, button.id().as_str()) {
        ("worktree-manager.refresh", "worktree-refresh") => request(Read::Refresh),
        ("worktree-manager.preview", "worktree-preview") => request(Read::Preview),
        ("worktree-manager.clear-filter", "worktree-filter-clear") => {
            reset_filter();
            filter_changed(button);
            focus("worktree-filter");
        }
        ("worktree-manager.cancel", "worktree-cancel") => cancel(),
        ("worktree-manager.prepare", "worktree-create") => {
            let opened = VIEW.with_borrow_mut(|slot| {
                let Some(v) = slot.as_mut().filter(|v| !v.busy && !v.confirm) else {
                    return false;
                };
                let Some(report) = &v.report else {
                    return false;
                };
                if !report.can_create_worktree || report.primary.head.is_none() {
                    return false;
                }
                let Some(choice) = element("worktree-base-choice") else {
                    return false;
                };
                choice.set_inner_html(&base_picker(report).into_string());
                v.confirm = true;
                controls(v);
                true
            });
            if opened {
                base_changed();
                focus("worktree-cancel");
            }
        }
        ("worktree-manager.create", "worktree-create-now") => {
            let base = VIEW.with_borrow(|slot| {
                let v = slot.as_ref().filter(|v| !v.busy && v.confirm)?;
                selected_base(v.report.as_ref().filter(|r| r.can_create_worktree)?)
            });
            if let Some(base) = base {
                let Some(crypto) = web_sys::window().and_then(|w| w.crypto().ok()) else {
                    return;
                };
                request(Read::Create(crypto.random_uuid(), base));
            }
        }
        _ => {}
    }
}

async fn exchange(path: &str, body: serde_json::Value) -> Result<serde_json::Value, u16> {
    let deadline = ReadbackDeadline::arm().map_err(|_| 0u16)?;
    let res = send(path, Some(body.to_string()), Some(&deadline))
        .await
        .map_err(|_| 0u16)?;
    if res.status() != 200 {
        return Err(res.status());
    }
    let raw = JsFuture::from(res.text().map_err(|_| 0u16)?)
        .await
        .ok()
        .and_then(|s| s.as_string())
        .filter(|s| s.len() <= 512 * 1024)
        .ok_or(0u16)?;
    serde_json::from_str(&raw).map_err(|_| 0u16)
}

fn current(dialog: &HtmlDialogElement, expected: &Scope) -> bool {
    dialog.is_connected()
        && dialog.open()
        && scope().as_ref() == Some(expected)
        && VIEW.with_borrow(|v| {
            v.as_ref()
                .is_some_and(|v| &v.dialog == dialog && &v.scope == expected)
        })
}

enum Read {
    Open,
    Refresh,
    Preview,
    Create(String, BasePick),
}

fn request(read: Read) {
    let creating = matches!(read, Read::Create(_, _));
    let preview = matches!(read, Read::Preview);
    let refreshing = matches!(read, Read::Refresh);
    let Some((dialog, binding, before)) = VIEW.with_borrow_mut(|slot| {
        let v = slot.as_mut().filter(|v| !v.busy && v.confirm == creating)?;
        retire_preview(v);
        let previous = v.report.take();
        let before = if refreshing {
            previous.as_ref().and_then(observations)
        } else {
            None
        };
        v.busy = true;
        v.confirm = false;
        v.created = None;
        controls(v);
        update_results(v);
        Some((v.dialog.clone(), v.scope.clone(), before))
    }) else {
        return;
    };
    comparison_view(None);
    if let Some(el) = element("worktree-inventory") {
        el.set_text_content(None);
    }
    status(if creating {
        "Creating checkout…"
    } else if preview {
        "Checking cleanup safety without changing Git…"
    } else {
        "Reading Git worktrees…"
    });
    // Don't leave focus on a button that is now disabled or hidden.
    focus("worktree-close");
    spawn_local(async move {
        let mut created = None;
        let mut base_query =
            json!({"projectId":binding.project, "expectedRevision":binding.revision});
        if preview {
            base_query["previewCleanup"] = json!(true);
        }
        if let Read::Create(id, base) = read {
            let mut write = base_query.clone();
            write["requestId"] = json!(id);
            write["expectedBaseCommit"] = json!(base.commit);
            if let Some(reference) = base.reference {
                write["expectedBaseRef"] = json!(reference);
            }
            let result = exchange("/api/v1/worktrees", write).await;
            // A denial belongs to the original pairing, not this dialog.
            // The shared denial handler ignores replies from older pairings.
            let result = match result {
                Err(code @ (401 | 403)) => return editor_dom::denied(binding.pairing, code),
                other => other,
            };
            if !current(&dialog, &binding) {
                return workspace_changed();
            }
            created = result.as_ref().ok().and_then(|r| {
                if r["projectId"] != binding.project || r["revision"] != binding.revision {
                    return None;
                }
                let id = r["createdWorktree"].as_str()?;
                let mut matches = r["worktrees"]
                    .as_array()?
                    .iter()
                    .filter(|row| row["id"] == id);
                matches.next()?;
                matches.next().is_none().then(|| id.to_owned())
            });
            if created.is_none() {
                let hint = if result == Err(409) {
                    "Git or the workspace changed. Refresh before trying again. No retry was sent."
                } else {
                    "Creation wasn’t confirmed. Refresh the list to see whether Git created the checkout. No retry was sent."
                };
                return present(&dialog, Err(hint), None, false, None);
            }
        }
        let response = exchange("/api/v1/worktree-inventory", base_query).await;
        // A closed or superseded dialog does not retire its pairing.
        if let Err(code @ (401 | 403)) = response {
            return editor_dom::denied(binding.pairing, code);
        }
        if !current(&dialog, &binding) {
            return workspace_changed();
        }
        let report = response
            .ok()
            .and_then(|r| serde_json::from_value::<Reply>(r).ok())
            .filter(|r| r.project_id == binding.project && r.revision == binding.revision)
            .map(|r| r.inventory)
            .ok_or(if created.is_some() {
                "Checkout created. The fresh list is unavailable. Use Refresh worktrees to check."
            } else {
                "Worktree inventory unavailable. Refresh to try again."
            });
        present(&dialog, report, created.as_deref(), preview, before);
    });
}

fn present(
    dialog: &HtmlDialogElement,
    result: Result<Option<Report>, &'static str>,
    created: Option<&str>,
    preview: bool,
    before: Option<Snapshot>,
) {
    VIEW.with_borrow_mut(|slot| {
        let Some(v) = slot.as_mut().filter(|v| &v.dialog == dialog) else { return; };
        retire_preview(v);
        v.busy = false;
        match result {
            Ok(Some(report)) => {
                let status_text = match created {
                    Some(id) if report.linked.iter().any(|r| r.id == id) => {
                        "Checkout created and verified in Git’s list."
                    }
                    Some(_) => "Git confirmed creation, but the checkout isn’t in the fresh list.",
                    None if preview => "Cleanup preview ready. Nothing was removed.",
                    None => "Worktree list updated.",
                };
                status(status_text);
                // Keep aliases for the accepted previous full list while a
                // read is pending. Allocate only here, from validated rows.
                let current = observations(&report);
                v.preview = PreviewSummary::accepted(&report, preview, current.as_ref());
                let comparison_labels = v.aliases.accept(current.as_ref());
                let summary = if let Some(previous) = before {
                    current.as_ref()
                        .and_then(|current| previous.compare(current))
                        .map(|diff| observed_changes(&diff, &comparison_labels))
                        .or_else(|| Some(html! {
                            small { "Could not compare these lists. Refresh to start a new comparison." }
                        }))
                } else {
                    Some(html! { small { "Refresh worktrees to compare with this list." } })
                };
                comparison_view(summary);
                v.report = Some(report);
                v.created = created.map(str::to_owned);
                sync_preview_filter(v);
                update_results(v);
            }
            Ok(None) => {
                v.aliases.reset();
                status(if created.is_some() {
                    "Checkout created. Git inventory is currently unavailable."
                } else {
                    "Git inventory is unavailable for this project. Select an ordinary local Git repository with Git installed."
                });
            }
            Err(message) => {
                v.aliases.reset();
                status(message);
            }
        }
        controls(v);
    });
}
