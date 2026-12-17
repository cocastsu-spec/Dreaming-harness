//! Presentation only. Choices owns which exact IDs may be selected or retained.
use crate::choices::{Choices, Item};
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

fn picker(id: &str, label: &str, items: &[Item], note: &str, busy: bool) -> Html {
    html! {
        label for=(id) {
            (label)
            select id=(id) required[id=="model"] disabled[busy || locked(items)] aria-describedby=(note) {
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
    let mut matches = c.catalog().filter(|(id, label, levels)| {
        if query.is_empty() {
            return true;
        }
        let text = format!("{label} {id} {}", levels.join(" ")).to_lowercase();
        query.split_whitespace().all(|part| text.contains(part))
    });
    let page: Vec<_> = matches.by_ref().skip(start).take(LIMIT).collect();
    let end = start + page.len();
    let count = end + matches.count();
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
            @for (id, label, levels) in page {
                button.profile-model-choice type="button" data-action="profile.choose-model"
                    data-id=(id) aria-pressed=(id == c.model_id()) {
                    span dir="auto" {
                        (label)
                        @if c.local.is_some() && label != id { " · " (id) }
                    }
                    small {
                        @if levels.is_empty() { "No reasoning levels listed" }
                        @else { "Reasoning: " (levels.join(" · ")) }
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
            p.meta #model-note role="status" {
                @if c.local.is_some() { (c.model_note) }
                @else if !c.local_note.is_empty() { (c.local_note) }
                @else {
                    "Read models starts your configured Codex CLI without sending a prompt. Suggestions here are from Cockpit until you request local models."
                }
            }
            details.team-help {
                summary { "Set up a Codex team" }
                p { "Use one Lead, one Engineer and one Reviewer. Choose the mission worktree and the project environment for all three." }
                p { "Give each role the same Read permissions, one tracked file per row, for example " code { "tracked:src/lib.rs" } ". Add matching Write permissions for the Engineer. Supervised mode asks before applying each change." }
                p { "Shell, tools, network permissions and automatic Supervisor attachment are unavailable for this team." }
            }
        } @else { p.meta #model-note role="status" hidden[c.model_note.is_empty()] { (c.model_note) } }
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
            (picker("worktree", "Worktree", &c.worktree, "worktree-note", false))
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
                }
            }
        }
    }
}
