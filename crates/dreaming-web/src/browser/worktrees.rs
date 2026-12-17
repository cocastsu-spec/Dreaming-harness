//! A project-scoped Git inventory, not a terminal or checkout switch.
//! Opening and refreshing only read Git metadata. Explicit confirmation
//! routes one creation through the existing checkout writer.
use super::*;
use maud::{html, Html};
use serde::Deserialize;
use web_sys::HtmlDialogElement;

const ID: &str = "worktree-manager";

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

fn row(r: &Row, primary: bool, created: Option<&str>) -> Html {
    html! {
        li.worktree-row {
            div.worktree-branch {
                bdi { (r.branch.as_deref().filter(|b| !b.is_empty()).unwrap_or("Detached HEAD")) }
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
                        (head.get(..12).unwrap_or(head))
                    }
                } @else { small { "No commit yet" } }
                span.worktree-kind {
                    @if primary { "Primary checkout" }
                    @else if r.prunable || r.missing { "Missing or stale" }
                    @else if r.locked { "Locked" }
                    @else { "Linked checkout" }
                }
                @if !primary && r.locked && (r.prunable || r.missing) {
                    span.worktree-kind { "Locked" }
                }
            }
            p.meta.worktree-reason { (reason(&r.cleanup_state)) }
        }
    }
}

fn inventory(report: &Report, created: Option<&str>) -> Html {
    html! {
        section aria-labelledby="worktree-primary" {
            h3 #worktree-primary { (report.repository) " · Local base" }
            ul.worktree-list { (row(&report.primary, true, created)) }
        }
        section aria-labelledby="worktree-linked" {
            h3 #worktree-linked { "Linked checkouts" }
            @if report.linked.is_empty() {
                p.meta { "No linked checkouts in this repository." }
            } @else {
                ul.worktree-list {
                    @for r in &report.linked {
                        (row(r, false, created))
                    }
                }
            }
        }
        @if !report.can_create_worktree {
            p.meta { "Creation needs a local commit, an eligible Git configuration and space for another checkout." }
        }
        p.meta { "Cleanup preview is read-only. It never removes checkouts, branches or conversation history." }
    }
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
    if let Some(v) = VIEW.take() {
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
        VIEW.take();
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
        confirm: false,
        busy: false,
    }));
    if ready {
        request(None, false);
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
            v.report = None;
            v.confirm = false;
            v.busy = false;
            controls(v);
            set_disabled("worktree-refresh", true);
            set_disabled("worktree-preview", true);
            if let Some(e) = element("worktree-inventory") {
                e.set_text_content(None);
            }
            status("Workspace changed. Close Worktrees, refresh your workspace, then reopen.");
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
        ("worktree-manager.refresh", "worktree-refresh") => request(None, false),
        ("worktree-manager.preview", "worktree-preview") => request(None, true),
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
                request(Some((crypto.random_uuid(), base)), false);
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

fn request(create: Option<(String, BasePick)>, preview: bool) {
    let Some((dialog, binding)) = VIEW.with_borrow_mut(|slot| {
        let v = slot
            .as_mut()
            .filter(|v| !v.busy && v.confirm == create.is_some())?;
        v.busy = true;
        v.confirm = false;
        v.report = None;
        controls(v);
        Some((v.dialog.clone(), v.scope.clone()))
    }) else {
        return;
    };
    if let Some(el) = element("worktree-inventory") {
        el.set_text_content(None);
    }
    status(if create.is_some() {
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
        if let Some((id, base)) = create {
            let mut write = base_query.clone();
            write["requestId"] = json!(id);
            write["expectedBaseCommit"] = json!(base.commit);
            if let Some(reference) = base.reference {
                write["expectedBaseRef"] = json!(reference);
            }
            let result = exchange("/api/v1/worktrees", write).await;
            if !current(&dialog, &binding) {
                return workspace_changed();
            }
            let result = match result {
                Err(code @ (401 | 403)) => return editor_dom::denied(binding.pairing, code),
                other => other,
            };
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
                return present(&dialog, Err(hint), None, false);
            }
        }
        let response = exchange("/api/v1/worktree-inventory", base_query).await;
        if !current(&dialog, &binding) {
            return workspace_changed();
        }
        if let Err(code @ (401 | 403)) = response {
            return editor_dom::denied(binding.pairing, code);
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
        present(&dialog, report, created.as_deref(), preview);
    });
}

fn present(
    dialog: &HtmlDialogElement,
    result: Result<Option<Report>, &'static str>,
    created: Option<&str>,
    preview: bool,
) {
    VIEW.with_borrow_mut(|slot| {
        let Some(v) = slot.as_mut().filter(|v| &v.dialog == dialog) else { return; };
        v.busy = false;
        match result {
            Ok(Some(report)) => {
                if let Some(list) = element("worktree-inventory") {
                    list.set_inner_html(&inventory(&report, created).into_string());
                }
                let status_text = match created {
                    Some(id) if report.linked.iter().any(|r| r.id == id) => {
                        "Checkout created and verified in Git’s list."
                    }
                    Some(_) => "Git confirmed creation, but the checkout isn’t in the fresh list.",
                    None if preview => "Cleanup preview ready. Nothing was removed.",
                    None => "Worktree list updated.",
                };
                status(status_text);
                v.report = Some(report);
            }
            Ok(None) => status(if created.is_some() {
                "Checkout created. Git inventory is currently unavailable."
            } else {
                "Git inventory is unavailable for this project. Select an ordinary local Git repository with Git installed."
            }),
            Err(message) => status(message),
        }
        controls(v);
    });
}
