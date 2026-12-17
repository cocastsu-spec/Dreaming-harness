//! A desktop-only, visible earlier-dialogue handoff to an unsent new chat.
//! No model setting, provider session, profile or permission is transferred.
use super::*;
use dreaming_ui_contract::fork_draft::digest_text;
#[cfg(any(target_arch = "wasm32", test))]
use dreaming_ui_contract::fork_draft::{
    choice_label, offered_users, Anchor, Listing, Receipt, Source,
};

fn eligible<'a>(c: &'a Chat, w: &Workspace) -> Option<(&'a Snapshot, &'a Thread)> {
    let snapshot = c.snapshot.as_ref()?;
    let thread = c.thread()?;
    let unique = snapshot
        .threads
        .iter()
        .filter(|t| t.id == thread.id)
        .count()
        == 1;
    (c.open
        && !c.pending
        && c.error.is_none()
        && snapshot.local
        && !w.project_id.is_empty()
        && snapshot.project_id == w.project_id
        && snapshot
            .fork_draft_epoch_v1
            .as_deref()
            .is_some_and(digest_text)
        && unique
        && !thread.id.is_empty()
        && !thread.turn_id.is_empty()
        && !thread.archived
        && !thread.archive_blocked
        && thread.status == "completed"
        && thread.mode == "read-only"
        && thread.profile.is_none()
        && thread.cockpit_pin.is_none()
        && thread.supervisor_for.is_none()
        && !thread.stopping
        && thread.approval.is_none())
    .then_some((snapshot, thread))
}

#[cfg(any(target_arch = "wasm32", test))]
fn recent_users(thread: &Thread) -> impl Iterator<Item = (usize, &str)> {
    offered_users(
        thread
            .messages
            .iter()
            .enumerate()
            .map(|(i, m)| (i, m.role.as_str(), m.text.as_str())),
    )
}

#[cfg(any(target_arch = "wasm32", test))]
fn draft_free(chat: &Chat) -> bool {
    !chat.pending
        && chat.error.is_none()
        && chat.retry.is_none()
        && chat.relay_retry.is_none()
        && !chat.held_new()
        && chat.drafts.get(&None).is_none_or(String::is_empty)
}

pub(super) fn button(c: &Chat, w: &Workspace) -> Html {
    html! {
        @if eligible(c,w).is_some_and(|(_,t)| !t.messages.is_empty()) {
            button #thread-fork-draft type="button" data-action="fork-draft.open"
                aria-haspopup="dialog" { "Draft from this message" }
            small #fork-draft-feedback role="status" {}
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn anchor(c: &Chat, w: &Workspace) -> Option<Anchor> {
    let (snapshot, thread) = eligible(c, w)?;
    if !draft_free(c) {
        return None;
    }
    let anchor = Anchor {
        project_id: snapshot.project_id.clone(),
        read_epoch: snapshot.fork_draft_epoch_v1.clone()?,
        thread_id: thread.id.clone(),
        turn_id: thread.turn_id.clone(),
        archive_revision: thread.archive_revision,
    };
    anchor.valid().then_some(anchor)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn source(c: &Chat, w: &Workspace, index: usize) -> Option<Source> {
    let anchor = anchor(c, w)?;
    let (i, text) = recent_users(c.thread()?).find(|(i, _)| *i == index)?;
    let result = Source {
        project_id: anchor.project_id,
        read_epoch: anchor.read_epoch,
        thread_id: anchor.thread_id,
        turn_id: anchor.turn_id,
        archive_revision: anchor.archive_revision,
        message_index: u32::try_from(i).ok()?,
        text: text.to_owned(),
    };
    result.valid().then_some(result)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn accepts_listing(c: &Chat, w: &Workspace, listing: &Listing) -> bool {
    if !listing.valid() || anchor(c, w).as_ref() != Some(&listing.anchor) {
        return false;
    }
    let Some(thread) = c.thread() else {
        return false;
    };
    recent_users(thread)
        .map(|(i, text)| (i, choice_label(i as u32, text)))
        .eq(listing
            .choices
            .iter()
            .map(|choice| (choice.message_index as usize, choice.label.clone())))
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn adopt(c: &mut Chat, w: &Workspace, receipt: &Receipt, include_earlier: bool) -> bool {
    let Some(source) = source(c, w, receipt.material.source.message_index as usize) else {
        return false;
    };
    if source != receipt.material.source || !digest_text(&receipt.preview_digest) {
        return false;
    }
    let Some(draft) = receipt.material.draft_text(include_earlier) else {
        return false;
    };
    // Selected source chat and its existing draft/caret are intentionally
    // kept. Only the empty, ordinary new-chat slot is populated; its
    // destination must be chosen independently.
    c.choice = Choice::Read;
    c.profile = None;
    c.local = Local::default();
    c.provider.clear();
    c.confirm_provider = true;
    c.model.clear();
    c.effort.clear();
    c.route = None;
    c.review_settings = false;
    c.draft_positions.remove(&None);
    c.drafts.insert(None, draft);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_ui_contract::fork_draft::{Material, Omitted, Quote, Role};

    fn fixture() -> (Chat, Workspace) {
        let mut snapshot: Snapshot = serde_json::from_value(json!({
            "projectId":"p","forkDraftEpochV1":format!("sha256:{}", "a".repeat(64)),
            "providers":[{"provider":"codex","available":true,"detail":"test"}],
            "threads":[{"id":"source","provider":"codex","title":"test","turnId":"turn-4",
                        "status":"completed","stopping":false,"archiveRevision":2,
            "messages":[{"role":"user","text":"earlier"},
                        {"role":"assistant","text":"earlier <b>text</b>"},
                        {"role":"user","text":"selected 🦀"},
                        {"role":"assistant","text":"secret-following"},
                        {"role":"user","text":"selected 🦀"}]}]
        }))
        .unwrap();
        snapshot.local = true;
        let mut c = Chat {
            open: true,
            snapshot: Some(snapshot),
            selected: Some("source".into()),
            provider: "External".into(),
            route: Some("old route".into()),
            model: "old model".into(),
            effort: "high".into(),
            profile: Some(("old profile".into(), 1)),
            choice: Choice::Edit,
            ..Chat::default()
        };
        c.drafts
            .insert(Some("source".into()), "original unsent".into());
        c.draft_positions
            .insert(Some("source".into()), (1, 3, "forward".into()));
        (
            c,
            Workspace {
                project_id: "p".into(),
                ..Workspace::default()
            },
        )
    }

    fn receipt(c: &Chat, w: &Workspace) -> Receipt {
        Receipt {
            material: Material {
                source: source(c, w, 2).unwrap(),
                earlier: vec![Quote {
                    role: Role::Assistant,
                    text: "earlier <b>text</b>".into(),
                }],
                omitted: Omitted {
                    limit: 1,
                    ..Omitted::default()
                },
            },
            preview_digest: format!("sha256:{}", "b".repeat(64)),
        }
    }

    #[test]
    fn adoption_copies_only_approved_visible_text_and_never_inherits_destination() {
        let (mut c, w) = fixture();
        let p = receipt(&c, &w);
        assert!(adopt(&mut c, &w, &p, true));
        assert_eq!(c.selected.as_deref(), Some("source"));
        assert_eq!(c.drafts[&Some("source".into())], "original unsent");
        assert_eq!(
            c.draft_positions[&Some("source".into())],
            (1, 3, "forward".into())
        );
        let draft = &c.drafts[&None];
        assert!(draft.contains("> earlier <b>text</b>") && draft.ends_with("selected 🦀"));
        assert!(!draft.contains("secret-following"));
        assert!(
            c.route.is_none() && c.profile.is_none() && c.model.is_empty() && c.effort.is_empty()
        );
        assert!(c.provider.is_empty() && c.confirm_provider && c.choice == Choice::Read);
        c.selected = None;
        assert!(c
            .command(&w, "chat.send", "would be premature", "id")
            .is_none());
    }

    #[test]
    fn a_second_draft_stale_scope_and_paired_browser_all_fail_without_overwrite() {
        let (mut c, w) = fixture();
        let p = receipt(&c, &w);
        c.drafts.insert(None, "existing new chat draft".into());
        assert!(!adopt(&mut c, &w, &p, false));
        assert_eq!(c.drafts[&None], "existing new chat draft");
        c.drafts.remove(&None);
        c.snapshot.as_mut().unwrap().threads[0].archive_revision += 1;
        assert!(!adopt(&mut c, &w, &p, false));
        c.snapshot.as_mut().unwrap().threads[0].archive_revision -= 1;
        c.snapshot.as_mut().unwrap().local = false;
        assert!(source(&c, &w, 2).is_none());
        assert!(!button(&c, &w).into_string().contains("thread-fork-draft"));
        assert!(!c.drafts.contains_key(&None));
    }
}
