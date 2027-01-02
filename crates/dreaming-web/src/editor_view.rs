//! Presentation only. Choices owns which exact IDs may be selected or retained.
use crate::choices::{native_profile_effort, Choices, Item};
use maud::{html, Html};

pub(crate) fn options(items: &[Item]) -> Html {
    html! {
        @for item in items {
            option value=(item.id) selected[item.selected] disabled[item.disabled] {
                (item.label)
            }
        }
    }
}

pub(crate) fn locked(items: &[Item]) -> bool {
    !items.iter().any(|item| !item.disabled && !item.selected)
}

// Initial markup and mounted replacement must agree about temporary locks.
pub(crate) fn picker_disabled(items: &[Item], busy: bool) -> bool {
    busy || locked(items)
}

fn picker(id: &str, label: &str, items: &[Item], note: &str, busy: bool) -> Html {
    html! {
        label for=(id) {
            (label)
            select id=(id) required[id=="model"] disabled[picker_disabled(items, busy)] aria-describedby=(note) {
                (options(items))
            }
        }
    }
}

pub(crate) fn fixed_fields(c: &Choices) -> Html {
    html! {
        section {
            div.profile-grid {
                label { "Provider instance"
                    input #provider_instance required spellcheck="false" value=(c.provider_instance);
                }
                label { "Environment"
                    input #environment required spellcheck="false" value=(c.environment);
                }
            }
            p.meta { "Use IDs, not credentials. Saving a profile does not connect a provider." }
        }
    }
}

// Keep the native select for a short list and use the same choices for
// search. Bound duplicate DOM work even on the longest supported catalog.
pub(crate) fn model_results(c: &Choices, query: &str, start: usize) -> Html {
    const LIMIT: usize = 20;
    let query = query.trim().to_lowercase();
    let matches = c.catalog_details().filter(|(id, label, levels, _)| {
        if query.is_empty() {
            return true;
        }
        let text = format!("{label} {id} {}", levels.join(" ")).to_lowercase();
        query.split_whitespace().all(|part| text.contains(part))
    });
    // Keep the first page as a fallback until the requested offset is
    // actually reached. A stale offset must not invent matches or an empty
    // page, and counting needs no second scan or unbounded list.
    let mut page = Vec::new();
    let mut count = 0usize;
    for entry in matches {
        if count == start {
            page.clear();
        }
        if page.len() < LIMIT {
            page.push(entry);
        }
        count += 1;
    }
    let start = if start >= count { 0 } else { start };
    let end = start + page.len();
    html! {
        small #profile-model-count role="status" {
            @match count {
                0 => { "No matches. Try another name or reasoning level." }
                1 => { "1 model" }
                n if n > LIMIT => { (start + 1) "–" (end) " of " (n) " models" }
                _ => { (count) " models" }
            }
        }
        div.profile-model-list #profile-model-list {
            @for (id, label, levels, default) in page {
                button.profile-model-choice type="button" data-action="profile.choose-model"
                    data-id=(id) aria-pressed=(id == c.model_id()) {
                    span dir="auto" {
                        (label)
                        @if c.local.is_some() && label != id { " · " (id) }
                    }
                    small {
                        @if c.native() && c.local.is_none() {
                            @if levels.is_empty() { "No Cockpit reasoning levels listed" }
                            @else { "Cockpit advertised reasoning: " (levels.join(" · ")) }
                            @let selectable = levels.iter()
                                .filter(|level| native_profile_effort(level.as_str()))
                                .map(String::as_str).collect::<Vec<_>>();
                            @if selectable.is_empty() { " · No selectable named levels" }
                            @else { " · Selectable named levels: " (selectable.join(" · ")) }
                            " · Not specified available. Local Codex compatibility unconfirmed."
                        } @else {
                            @if levels.is_empty() { "No reasoning levels listed" }
                            @else { "Reasoning: " (levels.join(" · ")) }
                            @if c.local.is_some() {
                                @if let Some(effort) = default {
                                    " · CLI default: " (effort)
                                } @else { " · CLI default not listed" }
                            }
                        }
                    }
                }
            }
        }
        @if count > LIMIT {
            div.profile-model-pages {
                button type="button" data-action="profile.models-page" data-offset=(start.saturating_sub(LIMIT))
                    disabled[start == 0] { "Previous models" }
                button type="button" data-action="profile.models-page" data-offset=(end)
                    disabled[end == count] { "Next models" }
            }
        }
    }
}

pub(crate) fn model_fields(c: &Choices) -> Html {
    html! {
        @if c.native() {
            button #discover-local type="button" data-action="profile.discover-local"
                aria-describedby="model-note" disabled[c.local_pending || c.create_pending] {
                @if c.local_pending { "Checking Codex…" }
                @else if c.local.is_some() || !c.local_note.is_empty() { "Refresh local models" }
                @else { "Read local Codex models" }
            }
        }
        @let count = c.catalog().count();
        @if count > 0 {
            details #profile-catalog {
                summary #profile-catalog-toggle {
                    @if c.local.is_some() { "Browse local Codex models" }
                    @else if c.native() { "Browse Cockpit suggestions" }
                    @else { "Browse Cockpit models" }
                    " · " (count)
                }
                input #profile-model-search type="search" aria-label="Search models"
                    aria-controls="profile-model-results" maxlength="256" spellcheck="false"
                    placeholder="Name, model ID or reasoning level";
                div #profile-model-results { (model_results(c, "", 0)) }
            }
        }
        div.profile-grid.model-options {
            @let note = "model-note";
            @if c.native() && c.local.is_some() {
                (picker("model", "Local Codex model", &c.local_models(), note, c.local_pending))
            } @else if c.native() {
                label { "Native model ID"
                    input #model list=[c.local_note.is_empty().then_some("profile-models")] value=(c.model_id()) maxlength="256" required autocomplete="off" spellcheck="false" placeholder="Exact model ID" disabled[c.local_pending];
                    @if c.local_note.is_empty() {
                        datalist #profile-models { (options(&c.model)) }
                    }
                }
            } @else { (picker("model", "Cockpit model", &c.model, note, false)) }
            (picker("reasoning", "Reasoning", &c.reasoning, note, c.local_pending))
        }
        @if c.native() {
            p.meta #model-note role="status" { (c.visible_model_note()) }
            details.team-help {
                summary { "Set up a Codex team" }
                p { "Use one Lead, one Engineer and one Reviewer. Choose the mission worktree and the project environment for all three." }
                p { "Give each role the same Read permissions, one tracked file per row, for example " code { "tracked:src/lib.rs" } ". Add matching Write permissions for the Engineer. Supervised mode asks before applying each change." }
                p { "Shell, tools, network permissions and automatic Supervisor attachment are unavailable for this team." }
            }
        } @else { p.meta #model-note role="status" hidden[c.model_note.is_empty()] { (c.model_note) } }
    }
}


#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn profile_worktree_base_picker(catalog: &crate::choices::WorktreeBases) -> Html {
    html! {
        @if catalog.truncated {
            p.meta { "Showing eligible branches among the first 96 local refs." }
        }
        @if catalog.branches.is_empty() {
            p.meta role="status" { "No eligible local starting branches were listed." }
        } @else {
            label for="profile-worktree-base-ref" { "Branch from"
                select #profile-worktree-base-ref aria-describedby="profile-worktree-base-note" {
                    option value="" selected disabled { "Choose a local branch" }
                    @for branch in &catalog.branches {
                        option value=(branch.id) {
                            (branch.label) " · " (branch.commit.get(..12).unwrap_or(&branch.commit))
                        }
                    }
                }
            }
            p.meta #profile-worktree-base-note role="status" { "Select a branch to review its exact starting commit." }
            button #profile-worktree-create-base type="button" data-action="profile.worktree-create-base"
                disabled aria-describedby="profile-worktree-base-note" { "Create from selected branch" }
        }
    }
}

pub(crate) fn launch_fields(c: &Choices) -> Html {
    html! {
        section.launch-setup {
            @if c.cli_configured {
                details.team-help open {
                    summary { "Direct coding · desktop" }
                    p { "Local Codex can read files your account can access, including outside this project. It can write in this project and run sandboxed commands without separate approval. No tool network access." }
                    button type="button" data-action="workspace-preset" disabled[c.create_pending] {
                        "Use workspace Engineer preset"
                    }
                    p.meta { "Ask applies to the desktop workspace grant. Requests beyond it are declined, never escalated. Saving does not authorize a run." }
                    p.meta { "Instructions and pinned skills are sent as additional context on each turn, not as system permissions." }
                }
            }
            fieldset #runtime {
                legend { "Runtime" }
                div.runtime-options {
                    @for (i, item) in c.runtime.iter().enumerate() {
                        label {
                            input type="radio" name="runtime" id=(format!("runtime-{i}"))
                                value=(item.id) checked[item.selected] disabled[item.disabled]
                                aria-describedby=[(!c.runtime_note.is_empty()).then_some("runtime-note")];
                            span { (item.label) }
                        }
                    }
                }
            }
            @if c.loading {
                p.meta role="status" { "Checking runtimes, models and worktrees…" }
            }
            @if !c.runtime_note.is_empty() {
                p.meta #runtime-note { (c.runtime_note) }
            }
            div #model-options { (model_fields(c)) }
            (picker("worktree", "Worktree", &c.worktree, "worktree-note", c.create_pending))
            p.meta #worktree-note role="status" hidden[c.worktree_note.is_empty()] { (c.worktree_note) }
            @if c.can_create || c.create_pending {
                details #new-worktree open[c.create_pending] {
                    summary { "New profile worktree…" }
                    p.meta #checkout-effect {
                        "Creates a branch and checkout from HEAD now. Canceling the profile won’t remove them. "
                        "In the desktop app, this checkout is private. Ctrl+O can’t open it for direct chat."
                    }
                    button #create-worktree type="button" data-action="worktree.create"
                        disabled[c.create_pending] aria-describedby="checkout-effect" {
                        @if c.create_pending { "Creating worktree…" } @else { "Create worktree" }
                    }
                    p.meta { "Or choose a local starting branch without leaving this profile." }
                    button #profile-worktree-bases-read type="button" data-action="profile.worktree-bases"
                        disabled[c.create_pending || c.local_pending || !c.can_create] { "Read local starting branches" }
                    div #profile-worktree-bases-pane role="group" aria-label="Local starting branch options" aria-live="polite" {}
                }
            } @else if !c.loading {
                p.meta #worktree-create-status role="status" {
                    "New profile worktree is unavailable in the current options. Review Project actions → Worktrees."
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn catalog(count: usize) -> Choices {
        let mut c = Choices::loading(&json!({
            "runtime":"planning","provider_instance":"local","worktree":"none",
            "model":"unavailable","reasoning":null,"environment":"project"
        }));
        let models: Vec<Value> = (0..count)
            .map(|i| json!({
                "id":format!("model-{i:03}"),
                "displayName":format!("Mô hình β {i:03}"),
                "reasoningEfforts":[if i % 2 == 0 {"high"} else {"low"}]
            }))
            .collect();
        c.apply(&json!({
            "runtimes":[
                {"id":"planning","label":"Local planning","available":true,"status":"local"},
                {"id":"codex","label":"Codex","available":true,"status":"cli_configured"},
                {"id":"claude","label":"Claude","available":true,"status":"transport_ready"}
            ],
            "router":{"instanceId":"fixture","schemaVersion":1,"source":"cockpit-tools",
                "status":"partial","catalog":{"stale":false,"error":null,"data":models}},
            "worktrees":[],"canCreateWorktree":true
        }));
        assert_eq!(c.catalog().count(), count);
        c
    }

    #[test]
    fn model_pages_count_actual_filtered_rows_and_recover_stale_offsets() {
        for count in [0usize, 1, 19, 20, 21, 40, 41] {
            let c = catalog(count);
            for (query, ids) in [
                ("", (0..count).collect::<Vec<_>>()),
                ("  Β HiGh  ", (0..count).filter(|i| i % 2 == 0).collect()),
                ("no matching model", Vec::new()),
            ] {
                let first = model_results(&c, query, 0).into_string();
                let total = ids.len();
                for requested in [0, 1, 19, 20, 21, 40, total, total + 1, usize::MAX] {
                    let markup = model_results(&c, query, requested).into_string();
                    let start = if requested >= total { 0 } else { requested };
                    let end = (start + 20).min(total);
                    if requested >= total {
                        assert_eq!(markup, first, "{query:?} count {total} offset {requested}");
                    }
                    assert_eq!(markup.matches("profile.choose-model").count(), end - start);
                    for i in 0..count {
                        assert_eq!(
                            markup.contains(&format!("data-id=\"model-{i:03}\"")),
                            ids[start..end].contains(&i),
                            "{query:?} count {total} offset {requested} row {i}"
                        );
                    }
                    let status = match total {
                        0 => "No matches. Try another name or reasoning level.".into(),
                        1 => "1 model".into(),
                        n if n > 20 => format!("{}–{end} of {n} models", start + 1),
                        n => format!("{n} models"),
                    };
                    assert!(markup.contains(&status), "{query:?} count {total} offset {requested}");
                    assert_eq!(markup.contains("profile.models-page"), total > 20);
                    if total > 20 {
                        let previous = format!(
                            "<button type=\"button\" data-action=\"profile.models-page\" data-offset=\"{}\"{}>Previous models</button>",
                            start.saturating_sub(20),
                            if start == 0 { " disabled" } else { "" },
                        );
                        let next = format!(
                            "<button type=\"button\" data-action=\"profile.models-page\" data-offset=\"{end}\"{}>Next models</button>",
                            if end == total { " disabled" } else { "" },
                        );
                        assert!(markup.contains(&previous), "{query:?} count {total} offset {requested}: previous");
                        assert!(markup.contains(&next), "{query:?} count {total} offset {requested}: next");
                    }
                }
            }
        }
    }

    #[test]
    fn native_reasoning_disclosure_is_only_for_current_cockpit_suggestions() {
        let mut c = catalog(2);
        let query = "model-000";
        let planning = model_results(&c, query, 0).into_string();
        assert!(planning.contains("<small>Reasoning: high</small>"));
        assert!(!planning.contains("Selectable named levels"));
        assert!(c.choose("runtime", "claude"));
        assert_eq!(planning, model_results(&c, query, 0).into_string());
        assert!(c.choose("runtime", "codex"));
        let native = model_results(&c, query, 0).into_string();
        assert!(native.contains("<small>Cockpit advertised reasoning: high · Selectable named levels: high · Not specified available. Local Codex compatibility unconfirmed.</small>"));
        assert!(c.begin_discovery());
        let pending = model_results(&c, query, 0).into_string();
        assert!(!pending.contains("profile.choose-model") && !pending.contains("Selectable named levels"));
        c.finish_discovery(&json!({"projectId":"p","revision":3,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":123,
            "models":[{"id":"model-000","displayName":"Local model","reasoning":["high"],
                "defaultReasoning":"high"}]}}), "p", 3);
        let observed = model_results(&c, query, 0).into_string();
        assert!(observed.contains("<small>Reasoning: high · CLI default: high</small>"));
        assert!(!observed.contains("Cockpit advertised") && !observed.contains("Selectable named levels"));
        assert!(c.begin_discovery());
        c.finish_discovery(&Value::Null, "p", 3);
        let failed = model_results(&c, query, 0).into_string();
        assert!(!failed.contains("profile.choose-model") && !failed.contains("Selectable named levels"));
    }

    #[test]
    fn obsolete_page_keeps_local_defaults_and_existing_selection() {
        let mut c = catalog(2);
        assert!(c.workspace_preset() && c.begin_discovery());
        let models: Vec<Value> = (0..21)
            .map(|i| json!({
                "id":format!("local-{i:03}"),
                "displayName":format!("Local β {i:03}"),
                "reasoning":["low","high"],
                "defaultReasoning":if i == 20 {"high"} else {"low"}
            }))
            .collect();
        c.finish_discovery(
            &json!({"projectId":"p","revision":3,"localCodex":{
                "source":"codex-app-server","status":"available","observedAtMs":123,"models":models}}),
            "p",
            3,
        );
        assert_eq!(c.catalog().count(), 21);
        assert!(c.choose("model", "local-003") && c.choose("reasoning", "high"));
        let first = model_results(&c, "Β HIGH", 0).into_string();
        assert_eq!(first.matches("CLI default: low").count(), 20);
        assert!(first.contains("1–20 of 21 models"));
        assert!(first.contains("data-id=\"local-003\" aria-pressed=\"true\">"));
        assert_eq!(first.matches("aria-pressed=\"true\"").count(), 1);
        assert_eq!(first.matches("aria-pressed=\"false\"").count(), 19);
        let last = model_results(&c, "Β HIGH", 20).into_string();
        assert_eq!(last.matches("profile.choose-model").count(), 1);
        assert!(last.contains("CLI default: high") && last.contains("21–21 of 21 models"));
        assert!(!last.contains("CLI default: low"));
        assert!(last.contains("data-id=\"local-020\" aria-pressed=\"false\">"));
        assert_eq!(last.matches("aria-pressed=\"true\"").count(), 0);
        assert_eq!(last.matches("aria-pressed=\"false\"").count(), 1);
        for requested in [21, 40, usize::MAX] {
            assert_eq!(model_results(&c, "Β HIGH", requested).into_string(), first);
        }
        assert_eq!(c.model_id(), "local-003");
        assert!(c.reasoning.iter().any(|item| item.id == "high" && item.selected));
    }


    #[test]
    fn profile_worktree_creation_unavailable_explains_current_options_without_replacing_selection() {
        let profile = json!({
            "runtime":"planning","provider_instance":"local","worktree":"wt-ready",
            "model":"unavailable","reasoning":null,"environment":"project"
        });
        let mut c = Choices::loading(&profile);
        const NOTICE: &str = "New profile worktree is unavailable in the current options. Review Project actions → Worktrees.";
        const STATUS: &str = "id=\"worktree-create-status\"";
        const CREATE: &str = "id=\"create-worktree\"";
        let loading = launch_fields(&c).into_string();
        assert!(!loading.contains(NOTICE) && !loading.contains(STATUS) && !loading.contains(CREATE));

        let mut reply = json!({
            "runtimes":[{"id":"planning","label":"Local planning","available":true,"status":"local"}],
            "worktrees":[{"id":"wt-ready","label":"topic/one"}],
            "canCreateWorktree":false
        });
        c.apply(&reply);
        let tree_options = options(&c.worktree).into_string();
        let selection_note = c.worktree_note.clone();
        assert!(c.worktree.iter().any(|row| row.id == "wt-ready" && row.selected && !row.disabled));
        assert!(selection_note.contains("Profile only: topic/one"));
        let unavailable = launch_fields(&c).into_string();
        assert!(unavailable.contains(&tree_options) && unavailable.contains(&selection_note));
        assert!(unavailable.contains(&format!("{STATUS} role=\"status\">{NOTICE}</p>")));
        assert!(!unavailable.contains(CREATE) && !unavailable.contains("data-action=\"worktree.create\""));

        // Pending remains the existing disabled creation control, even
        // if the last options did not list creation as available.
        c.create_pending = true;
        let pending = launch_fields(&c).into_string();
        assert!(!pending.contains(STATUS) && !pending.contains(NOTICE));
        let create_tag = pending.split_once(CREATE).unwrap().1.split_once('>').unwrap().0;
        assert!(create_tag.contains("disabled") && pending.contains("Creating worktree…"));
        assert!(pending.contains(&tree_options) && pending.contains(&selection_note));

        // A fresh positive options response clears the status without
        // replacing the existing exact linked checkout or its note.
        reply["canCreateWorktree"] = json!(true);
        c.apply(&reply);
        let available = launch_fields(&c).into_string();
        assert!(!available.contains(STATUS) && !available.contains(NOTICE));
        assert!(available.contains(CREATE) && available.contains("New profile worktree…"));
        let create_tag = available.split_once(CREATE).unwrap().1.split_once('>').unwrap().0;
        assert!(!create_tag.contains("disabled"));
        assert_eq!(options(&c.worktree).into_string(), tree_options);
        assert_eq!(c.worktree_note, selection_note);

        reply["canCreateWorktree"] = json!(false);
        c.apply(&reply);
        assert!(launch_fields(&c).into_string().contains(NOTICE));
        reply["canCreateWorktree"] = json!(true);
        c.apply(&reply);
        assert!(!launch_fields(&c).into_string().contains(NOTICE));
        assert_eq!(options(&c.worktree).into_string(), tree_options);
        assert_eq!(c.worktree_note, selection_note);
    }
}
