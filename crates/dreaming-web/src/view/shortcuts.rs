//! Read-only map of implemented bindings, not a command dispatch list.
//! Scope wording follows browser/{composer_input,palette,find_text,diff_find}
//! and the native Project menu. Do not include OS/browser-only coincidences.
use super::*;

struct Shortcut {
    action: &'static str,
    keys: &'static str,
    context: &'static str,
    search: &'static str,
    desktop: bool,
}

const SHORTCUTS: &[Shortcut] = &[
    Shortcut {
        action: "Quick switch chats and missions", keys: "Ctrl / Cmd + K",
        context: "In the workspace. Press again to close Quick switch.",
        search: "control command meta palette search navigate", desktop: false,
    },
    Shortcut {
        action: "Move through Quick switch results", keys: "↑ / ↓",
        context: "Focus the Quick switch search field; Enter opens the selected result.",
        search: "up down arrow select keyboard palette", desktop: false,
    },
    Shortcut {
        action: "New chat", keys: "Alt + C",
        context: "In the workspace. Conversation and draft checks still apply.",
        search: "option create direct conversation", desktop: false,
    },
    Shortcut {
        action: "New mission", keys: "Alt + N",
        context: "In the workspace. Opens the mission editor; does not start a run.",
        search: "option create objective team", desktop: false,
    },
    Shortcut {
        action: "Chats awaiting approval", keys: "Alt + A",
        context: "When the waiting indicator is present. Opens the list, not an approval.",
        search: "option waiting queue consent", desktop: false,
    },
    Shortcut {
        action: "Send a chat message", keys: "Ctrl / Cmd + Enter",
        context: "From the writable message field. Only sends if the intended chat can accept it.",
        search: "control command meta send composer submit", desktop: false,
    },
    Shortcut {
        action: "Start a mission", keys: "Ctrl / Cmd + Enter",
        context: "From the objective field. Existing eligibility and start checks still apply.",
        search: "control command meta objective start team run", desktop: false,
    },
    Shortcut {
        action: "Find in the current chat", keys: "Ctrl / Cmd + F",
        context: "Focus the chat transcript, its Find button, or its in-chat search field.",
        search: "control command meta transcript search message", desktop: false,
    },
    Shortcut {
        action: "Next or previous chat match", keys: "Enter / Shift + Enter",
        context: "From the in-chat search field. Shift moves to the previous match.",
        search: "search forward backward find transcript", desktop: false,
    },
    Shortcut {
        action: "Browse matching files in a diff", keys: "↑ / ↓",
        context: "From the diff search field or a result’s file heading. Enter from the field opens a result.",
        search: "up down arrow diff file code search", desktop: false,
    },
    Shortcut {
        action: "Undo the last draft insertion", keys: "Ctrl / Cmd + Z",
        context: "From the chat composer, immediately after inserting file text into the current draft.",
        search: "control command meta file insert editing remove", desktop: false,
    },
    Shortcut {
        action: "Close or return from the current view", keys: "Esc",
        context: "Closes the current dialog or returns from search, diff or Details. Unsaved changes may need a decision.",
        search: "escape close cancel dismiss back exit", desktop: false,
    },
    Shortcut {
        action: "Open a project folder", keys: "Ctrl + O",
        context: "Windows desktop only. Opens the trusted native Project picker.",
        search: "control browse choose local checkout directory", desktop: true,
    },
];

pub(crate) fn matching(query: &str, desktop: bool) -> Vec<usize> {
    let cleaned = query.trim().to_ascii_lowercase();
    let terms: Vec<_> = cleaned
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    SHORTCUTS
        .iter()
        .enumerate()
        .filter_map(|(idx, row)| {
            if (row.desktop && !desktop) || (!cleaned.is_empty() && terms.is_empty()) {
                return None;
            }
            let hay = format!("{} {} {} {}", row.action, row.keys, row.context, row.search)
                .to_ascii_lowercase();
            let words = hay.split(|ch: char| !ch.is_alphanumeric());
            terms
                .iter()
                .all(|term| {
                    if term.len() == 1 {
                        words.clone().any(|word| word == *term)
                    } else {
                        hay.contains(term)
                    }
                })
                .then_some(idx)
        })
        .collect()
}

pub(crate) fn help(desktop: bool) -> Html {
    let surface = if desktop {
        "Some bindings apply only to the Windows desktop app. Availability depends on where focus is."
    } else {
        "These are the workspace bindings for a paired browser. Native Windows shortcuts are not shown."
    };
    html! {
        section.settings-section #settings-shortcuts-pane aria-labelledby="settings-shortcuts" hidden {
            h3 #settings-shortcuts { "Keyboard shortcuts" }
            p.meta { (surface) }
            div.shortcut-search {
                label for="settings-shortcut-search" { "Search shortcuts" }
                div {
                    input #settings-shortcut-search type="search" maxlength="128" spellcheck="false"
                        autocomplete="off" placeholder="Action or keys, e.g. Ctrl+K" aria-controls="settings-shortcut-list";
                    button #settings-shortcut-clear type="button" data-action="settings.shortcuts.clear" hidden { "Clear" }
                }
            }
            p.meta #settings-shortcut-count role="status" {}
            dl.shortcut-list #settings-shortcut-list {
                @for (idx, row) in SHORTCUTS.iter().enumerate().filter(|(_, s)| desktop || !s.desktop) {
                    div.shortcut-row data-shortcut=(idx) {
                        dt { (row.action) }
                        dd {
                            kbd { (row.keys) }
                            @if row.desktop { span.shortcut-scope { "Windows desktop" } }
                            p.meta { (row.context) }
                        }
                    }
                }
            }
            p.meta #settings-shortcut-empty hidden { "No matching shortcuts." }
        }
    }
}

#[test]
fn matches_modified_key_and_scope_without_fuzzy_single_letters() {
    assert_eq!(matching("", false).len(), 12);
    assert_eq!(matching("", true).len(), 13);
    assert!(matching("ctrl+o", false).is_empty());
    let native = matching(" Ctrl+o  ", true);
    assert_eq!(native.len(), 1);
    assert!(SHORTCUTS[native[0]].desktop);
    assert_eq!(matching("cmd k", false).len(), 1);
    assert_eq!(matching("command enter", false).len(), 2);
    assert!(matching("▚", false).is_empty());
    assert!(matching("không", true).is_empty());
}
