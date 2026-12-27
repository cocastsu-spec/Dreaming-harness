//! Read-only map of implemented bindings, not a command dispatch list.
//! Scope wording follows browser/{composer_input,palette,find_text,diff_find}
//! and the native Project menu. Do not include OS/browser-only coincidences.
use super::*;
use dreaming_ui_contract::appearance::QuickSwitchShortcut;

#[derive(Clone, Copy)]
struct Shortcut {
    action: &'static str,
    keys: &'static str,
    context: &'static str,
    search: &'static str,
    desktop: bool,
}

fn quick_switch(shortcut: QuickSwitchShortcut) -> Shortcut {
    let (context, search) = match shortcut {
        QuickSwitchShortcut::Default => (
            "In the workspace. Press again to close Quick switch.",
            "control command meta palette search navigate",
        ),
        QuickSwitchShortcut::F8 => (
            "From a focused workspace control, outside text fields and dialogs. Close with Esc.",
            "palette search navigate function eight",
        ),
        QuickSwitchShortcut::Off => (
            "No keyboard shortcut. Use the visible Quick switch button.",
            "palette search navigate disabled unbound",
        ),
    };
    Shortcut {
        action: "Quick switch chats and missions",
        keys: shortcut.label(),
        context,
        search,
        desktop: false,
    }
}

const SHORTCUTS: &[Shortcut] = &[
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
        context: "Focus the transcript, Find button, or search field. Find searches displayed user messages and answers in the current settled direct chat, not tool output or unsent drafts. With Find closed, choose a numbered Tool in Jump in chat, use the Jump button, then expand the tool’s summary to inspect its recorded details.",
        search: "control command meta transcript search message visible answers settled", desktop: false,
    },
    Shortcut {
        action: "Next or previous chat match", keys: "Enter / Shift + Enter",
        context: "From the in-chat search field. Shift moves to the previous match.",
        search: "search forward backward find transcript", desktop: false,
    },
    Shortcut {
        action: "Browse matching files in a diff", keys: "↑ / ↓",
        context: "Arrow keys focus matches from the search field or a file heading. In ‘Find a file in this diff’, Enter opens the first match and Shift+Enter opens the last.",
        search: "up down arrow diff file code search first last shift enter", desktop: false,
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

fn entries(shortcut: QuickSwitchShortcut) -> impl Iterator<Item = (usize, Shortcut)> {
    std::iter::once(quick_switch(shortcut))
        .chain(SHORTCUTS.iter().copied())
        .enumerate()
}

pub(crate) fn matching(query: &str, desktop: bool, shortcut: QuickSwitchShortcut) -> Vec<usize> {
    let cleaned = query.trim().to_ascii_lowercase();
    // These are literal keys displayed in the reference, not separators.
    let up = cleaned.contains('↑');
    let down = cleaned.contains('↓');
    let terms: Vec<_> = cleaned
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    entries(shortcut)
        .filter_map(|(idx, row)| {
            if (row.desktop && !desktop)
                || (!cleaned.is_empty() && terms.is_empty() && !up && !down)
                || (up && !row.keys.contains('↑'))
                || (down && !row.keys.contains('↓'))
            {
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

pub(crate) fn rows(desktop: bool, shortcut: QuickSwitchShortcut) -> Html {
    html! {
        @for (idx, row) in entries(shortcut).filter(|(_, s)| desktop || !s.desktop) {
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
}

pub(crate) fn help(desktop: bool, shortcut: QuickSwitchShortcut) -> Html {
    let surface = if desktop {
        "Some bindings apply only to the Windows desktop app. Availability depends on where focus is."
    } else {
        "These are the workspace bindings for a paired browser. Native Windows shortcuts are not shown."
    };
    html! {
        section.settings-section #settings-shortcuts-pane aria-labelledby="settings-shortcuts" hidden {
            h3 #settings-shortcuts { "Keyboard shortcuts" }
            p.meta { (surface) }
            details #quick-switch-remap {
                summary {
                    "Customize Quick switch"
                    small.meta #quick-switch-current { (shortcut.label()) }
                }
                fieldset.settings-choice #quick-switch-choices aria-describedby="quick-switch-scope" disabled {
                    legend { "Quick switch shortcut" }
                    @for (value, label) in [
                        (QuickSwitchShortcut::Default, "Ctrl / Cmd + K (default)"),
                        (QuickSwitchShortcut::F8, "F8"),
                        (QuickSwitchShortcut::Off, "Off"),
                    ] {
                        label {
                            input id=(format!("quick-switch-{}", value.id())) type="radio"
                                name="app-quick-switch" value=(value.id()) checked[shortcut == value];
                            span { (label) }
                        }
                    }
                }
                p.meta #quick-switch-scope {
                    "F8 applies only in the focused workspace, outside text fields, menus and dialogs. "
                    "The Quick switch button always works. Your browser or keyboard may reserve a key."
                }
                div.shortcut-pref-footer {
                    button #reset-quick-switch type="button" data-action="settings.shortcuts.reset" disabled { "Reset shortcut" }
                    p.meta #shortcut-save-status role="status" {}
                }
            }
            div.shortcut-search {
                label for="settings-shortcut-search" { "Search shortcuts" }
                div {
                    input #settings-shortcut-search type="search" maxlength="128" spellcheck="false"
                        autocomplete="off" placeholder="Action or keys, e.g. Alt+N" aria-controls="settings-shortcut-list";
                    button #settings-shortcut-clear type="button" data-action="settings.shortcuts.clear" hidden { "Clear" }
                }
            }
            p.meta #settings-shortcut-count role="status" {}
            dl.shortcut-list #settings-shortcut-list data-quick-switch=(shortcut.id()) {
                (rows(desktop, shortcut))
            }
            p.meta #settings-shortcut-empty hidden { "No matching shortcuts." }
        }
    }
}

#[test]
fn matches_modified_key_and_scope_without_fuzzy_single_letters() {
    let standard = QuickSwitchShortcut::Default;
    assert_eq!(matching("", false, standard).len(), 12);
    assert_eq!(matching("", true, standard).len(), 13);
    assert!(matching("ctrl+o", false, standard).is_empty());
    let native = matching(" Ctrl+o  ", true, standard);
    assert_eq!(native.len(), 1);
    assert!(entries(standard).nth(native[0]).unwrap().1.desktop);
    assert_eq!(matching("cmd k", false, standard), vec![0]);
    assert_eq!(matching("command enter", false, standard).len(), 2);
    assert!(matching("▚", false, standard).is_empty());
    assert!(matching("không", true, standard).is_empty());
    assert!(matching("ctrl+k", true, QuickSwitchShortcut::F8).is_empty());
    assert_eq!(matching("f8", false, QuickSwitchShortcut::F8), vec![0]);
    assert!(matching("f8", true, QuickSwitchShortcut::Off).is_empty());
    assert_eq!(
        matching("quick switch chats", false, QuickSwitchShortcut::Off),
        vec![0]
    );
}

#[test]
fn displayed_arrow_keys_are_searchable_without_widening_other_queries() {
    for desktop in [false, true] {
        for preset in [
            QuickSwitchShortcut::Default,
            QuickSwitchShortcut::F8,
            QuickSwitchShortcut::Off,
        ] {
            for query in ["↑", "↓", "↑ / ↓", "  ↑ / ↓  "] {
                assert_eq!(matching(query, desktop, preset), vec![1, 9]);
            }
            // Text terms must still match when a displayed key is present.
            assert_eq!(matching("quick switch ↑", desktop, preset), vec![1]);
            assert_eq!(matching("↓ diff", desktop, preset), vec![9]);
            assert!(matching("ctrl ↑", desktop, preset).is_empty());
            assert!(matching("↓ new", desktop, preset).is_empty());
            assert!(matching("←", desktop, preset).is_empty());
            assert!(matching(" / + ", desktop, preset).is_empty());
            assert_eq!(
                matching("   ", desktop, preset).len(),
                if desktop { 13 } else { 12 }
            );
            assert_eq!(
                matching("ctrl+o", desktop, preset).len(),
                usize::from(desktop)
            );
        }
    }
}
