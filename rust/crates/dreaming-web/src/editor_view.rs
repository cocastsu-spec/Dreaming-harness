//! Presentation only. Choices owns which exact IDs may be selected or retained.
use crate::choices::{Choices, Item};
use maud::{html, Html};

fn picker(id: &str, label: &str, items: &[Item], note: Option<&str>) -> Html {
    let locked = !items.iter().any(|item| !item.disabled && !item.selected);
    html! {
        label for=(id) {
            (label)
            select id=(id) required[id=="model"] disabled[locked] aria-describedby=[note] {
                @for item in items {
                    option value=(item.id) selected[item.selected] disabled[item.disabled] {
                        (item.label)
                    }
                }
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

pub(crate) fn model_fields(c: &Choices) -> Html {
    html! {
        div.profile-grid.model-options {
            @let note = (!c.model_note.is_empty()).then_some("model-note");
            (picker("model", "Cockpit model", &c.model, note))
            (picker("reasoning", "Reasoning", &c.reasoning, note))
        }
        @if !c.model_note.is_empty() {
            p.meta #model-note role="status" { (c.model_note) }
        }
    }
}

pub(crate) fn launch_fields(c: &Choices) -> Html {
    html! {
        section.launch-setup {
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
            (picker("worktree", "Worktree", &c.worktree, (!c.worktree_note.is_empty()).then_some("worktree-note")))
            @if !c.worktree_note.is_empty() {
                p.meta #worktree-note role="status" { (c.worktree_note) }
            }
            @if c.can_create || c.create_pending {
                details #new-worktree open[c.create_pending] {
                    summary { "New worktree…" }
                    p.meta #checkout-effect {
                        "This creates a branch and checkout from HEAD now. Canceling the profile won’t remove them."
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
