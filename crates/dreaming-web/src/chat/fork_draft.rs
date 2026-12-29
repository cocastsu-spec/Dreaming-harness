//! A desktop-only, visible earlier-dialogue handoff to an unsent new chat.
//! No model setting, provider session, profile or permission is transferred.
use super::*;
use dreaming_ui_contract::fork_draft::{digest_text, offered_users};
#[cfg(any(target_arch = "wasm32", test))]
use dreaming_ui_contract::fork_draft::{choice_label, Anchor, Listing, Receipt, Source};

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

// None means there is no feedback row; Some means the existing feedback
// row belongs to this settled source, whether or not it offers a request.
pub(crate) fn opener_state(c: &Chat, w: &Workspace) -> Option<bool> {
    let (_, thread) = eligible(c, w)?;
    (!thread.messages.is_empty()).then(|| recent_users(thread).next().is_some())
}

pub(crate) fn opener_markup() -> Html {
    html! {
        button #thread-fork-draft type="button" data-action="fork-draft.open"
            aria-haspopup="dialog" { "Draft from this message" }
    }
}

// Only a same-source, settled correction between two existing feedback
// rows can be patched in place. Ordinary reads need an actual offer delta.
// A current coalesced trailing read may repair an earlier skipped opener
// even if another message body changed; the DOM witness decides whether
// its desired state actually requires an edit.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn opener_reconcile(
    changed: bool,
    trailing: bool,
    before: Option<bool>,
    previous: &Thread,
    c: &Chat,
    w: &Workspace,
) -> Option<bool> {
    let before = before?;
    let current = c.thread()?;
    if previous.id != current.id
        || previous.turn_id != current.turn_id
        || previous.provider != current.provider
        || previous.status != "completed"
        || current.status != "completed"
    {
        return None;
    }
    let after = opener_state(c, w)?;
    (trailing || (changed && before != after)).then_some(after)
}

pub(super) fn button(c: &Chat, w: &Workspace) -> Html {
    html! {
        @if let Some(visible) = opener_state(c,w) {
            @if visible { (opener_markup()) }
            small #fork-draft-feedback role="status" {}
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
fn anchor_for(snapshot: &Snapshot, thread: &Thread) -> Option<Anchor> {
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
pub(crate) fn anchor(c: &Chat, w: &Workspace) -> Option<Anchor> {
    let (snapshot, thread) = eligible(c, w)?;
    draft_free(c).then(|| anchor_for(snapshot, thread)).flatten()
}

// Same-chat reuse is a separate destination. It requires the existing
// ordinary Direct read-only composer to be eligible, not the New slot.
// Browser code must additionally witness the actual empty current textarea.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn current_anchor(c: &Chat, w: &Workspace) -> Option<Anchor> {
    let (snapshot, thread) = eligible(c, w)?;
    if c.retry.is_some()
        || c.relay_retry.is_some()
        || c.local.pending.is_some()
        || c.pending_feedback().is_some()
        || c.stop_uncertain()
        || !c.held.empty()
        || c.choice != Choice::Read
        || c.profile.is_some()
        || !matches!(thread.provider.as_str(), "codex" | "claude")
        || snapshot.providers.iter().filter(|p| p.provider == thread.provider).count() != 1
        || !c.can_send(w)
        || c.drafts.get(&c.selected).is_some_and(|text| !text.is_empty())
    {
        return None;
    }
    anchor_for(snapshot, thread)
}

// The existing read receipt binds the source/turn/archive epoch. Reusing
// in the current composer also requires the local accepted destination
// metadata to stay identical; never extend the wire source or New-chat slot.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CurrentIdentity {
    pub(crate) anchor: Anchor,
    pub(crate) workspace_revision: u64,
    pub(crate) provider: String,
    pub(crate) title_revision: u32,
    pub(crate) pin_revision: u32,
    pub(crate) title: String,
    pub(crate) pinned: bool,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn current_identity(c: &Chat, w: &Workspace) -> Option<CurrentIdentity> {
    let anchor = current_anchor(c, w)?;
    let t = c.thread()?;
    Some(CurrentIdentity {
        anchor,
        workspace_revision: w.revision,
        provider: t.provider.clone(),
        title_revision: t.title_revision,
        pin_revision: t.pin_revision,
        title: t.title.clone(),
        pinned: t.pinned,
    })
}

// A browser timeout only ends the wait, not the host mutation. The current
// draft path must not infer a terminal POST from an equal fresh GET. Keep
// exact project/thread/kind evidence for the lifetime of this renderer, even
// if its pairing or review changes. No authorization or outbound request
// is created here. Distinct mutation kinds have distinct monotonic CAS axes.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MetadataKind {
    Archive,
    Pin,
    Title,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MetadataScope {
    project: String,
    thread: String,
    kind: MetadataKind,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
struct MetadataFence {
    active: usize,
    unresolved: Option<u32>,
    // Never silently release a fence if the accounting invariant is lost.
    poisoned: bool,
}

#[cfg(any(target_arch = "wasm32", test))]
impl MetadataFence {
    fn blocked(&self) -> bool {
        self.poisoned || self.active != 0 || self.unresolved.is_some()
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
pub(crate) struct MetadataPending {
    rows: BTreeMap<MetadataScope, MetadataFence>,
}

#[cfg(any(target_arch = "wasm32", test))]
impl MetadataPending {
    pub(crate) const fn new() -> Self {
        Self { rows: BTreeMap::new() }
    }

    pub(crate) fn begin(&mut self, project: &str, thread: &str, kind: MetadataKind) -> MetadataScope {
        let scope = MetadataScope { project: project.into(), thread: thread.into(), kind };
        let fence = self.rows.entry(scope.clone()).or_default();
        if let Some(active) = fence.active.checked_add(1) {
            fence.active = active;
        } else {
            fence.poisoned = true;
        }
        scope
    }

    // A particular terminal rejection can release only that ticket. An
    // earlier unknown delivery stays unresolved. Even a confirmed mutation
    // stays unresolved until its accepted metadata advances.
    pub(crate) fn finish(&mut self, scope: &MetadataScope, expected: u32, nonmutation: bool) {
        let fence = self.rows.entry(scope.clone()).or_default();
        if let Some(active) = fence.active.checked_sub(1) {
            fence.active = active;
        } else {
            fence.poisoned = true;
        }
        if !nonmutation {
            fence.unresolved = Some(fence.unresolved.map_or(expected, |old| old.max(expected)));
        }
        if !fence.blocked() {
            self.rows.remove(scope);
        }
    }

    // Caller supplies an exact, settled, accepted ordinary current chat
    // identity. Only a strictly higher revision on the SAME CAS axis can
    // make every old unknown intent on that axis inadmissible at the host.
    // No sequence counter, read count, time, pairing or other-axis change
    // can clear an unresolved intent. Retain at most one maximum per axis.
    pub(crate) fn blocks(&mut self, current: &CurrentIdentity) -> bool {
        let mut blocked = false;
        for (kind, accepted) in [
            (MetadataKind::Archive, current.anchor.archive_revision),
            (MetadataKind::Pin, current.pin_revision),
            (MetadataKind::Title, current.title_revision),
        ] {
            let scope = MetadataScope {
                project: current.anchor.project_id.clone(),
                thread: current.anchor.thread_id.clone(),
                kind,
            };
            let Some(fence) = self.rows.get_mut(&scope) else { continue };
            if fence.unresolved.is_some_and(|old| accepted > old) {
                fence.unresolved = None;
            }
            if fence.blocked() {
                blocked = true;
            } else {
                self.rows.remove(&scope);
            }
        }
        blocked
    }
}

#[cfg(any(target_arch = "wasm32", test))]
fn source_for(c: &Chat, anchor: Anchor, index: usize) -> Option<Source> {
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
pub(crate) fn source(c: &Chat, w: &Workspace, index: usize) -> Option<Source> {
    source_for(c, anchor(c, w)?, index)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn current_source(c: &Chat, w: &Workspace, index: usize) -> Option<Source> {
    source_for(c, current_anchor(c, w)?, index)
}

#[cfg(any(target_arch = "wasm32", test))]
fn listing_matches(c: &Chat, anchor: Option<Anchor>, listing: &Listing) -> bool {
    if !listing.valid() || anchor.as_ref() != Some(&listing.anchor) {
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
pub(crate) fn accepts_listing(c: &Chat, w: &Workspace, listing: &Listing) -> bool {
    listing_matches(c, anchor(c, w), listing)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn accepts_current_listing(c: &Chat, w: &Workspace, listing: &Listing) -> bool {
    listing_matches(c, current_anchor(c, w), listing)
}

// Called only after the existing Confirm exchange returned an identical
// receipt. This never mutates the session, settings, any draft or selection.
// The browser must insert the returned RAW text into its witnessed live
// empty current composer through the ordinary local input path.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn confirmed_current_text(c: &Chat, w: &Workspace, receipt: &Receipt) -> Option<String> {
    let source = current_source(c, w, receipt.material.source.message_index as usize)?;
    if source != receipt.material.source || !digest_text(&receipt.preview_digest) {
        return None;
    }
    receipt.material.draft_text(false)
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
    put_reviewed_new_draft(c, draft);
    true
}

#[cfg(any(target_arch = "wasm32", test))]
fn put_reviewed_new_draft(c: &mut Chat, draft: String) {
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
}

// The project-notes dialog is the only caller. A local destination witness,
// never a provider grant or a receipt for the note. The dialog must own a
// fresh exact note Read and retain its own current navigation/DOM witness.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct OwnerNoteTarget {
    project: String,
    revision: u64,
    epoch: String,
    selected: Option<(String, String, u32)>,
    choice: Choice,
    profile: Option<(String, u64)>,
    provider: String,
    model: String,
    effort: String,
    route: Option<String>,
    confirm_provider: bool,
    review_settings: bool,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn owner_note_target(c: &Chat, w: &Workspace) -> Option<OwnerNoteTarget> {
    let snapshot = c.snapshot.as_ref()?;
    let epoch = snapshot.fork_draft_epoch_v1.as_ref().filter(|e| digest_text(e))?;
    if !c.open || c.archive_open || !draft_free(c) || c.local.pending.is_some()
        || !snapshot.local || w.project_id.is_empty() || snapshot.project_id != w.project_id
    {
        return None;
    }
    let selected = if c.selected.is_some() {
        let (_, thread) = eligible(c, w)?;
        Some((thread.id.clone(), thread.turn_id.clone(), thread.archive_revision))
    } else {
        None
    };
    Some(OwnerNoteTarget {
        project: w.project_id.clone(),
        revision: w.revision,
        epoch: epoch.clone(),
        selected,
        choice: c.choice,
        profile: c.profile.clone(),
        provider: c.provider.clone(),
        model: c.model.clone(),
        effort: c.effort.clone(),
        route: c.route.clone(),
        confirm_provider: c.confirm_provider,
        review_settings: c.review_settings,
    })
}

#[cfg(any(target_arch = "wasm32", test))]
fn owner_note_text(body: &str) -> Option<String> {
    if !dreaming_ui_contract::project_notes::valid_body(body) {
        return None;
    }
    // Ordinary user draft, not a system instruction. Preserve each literal
    // line (including blank/trailing lines), quoting the owner's statement.
    let mut draft = String::from("Owner-saved project note (unverified context):\n");
    for line in body.split('\n') {
        draft.push_str("> ");
        draft.push_str(line);
        draft.push('\n');
    }
    draft.push('\n');
    (draft.len() <= 64 * 1024).then_some(draft)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn adopt_owner_note(
    c: &mut Chat, w: &Workspace, target: &OwnerNoteTarget, body: &str,
) -> bool {
    if owner_note_target(c, w).as_ref() != Some(target) {
        return false;
    }
    let Some(draft) = owner_note_text(body) else { return false; };
    put_reviewed_new_draft(c, draft);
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

    fn row(role: &str, text: &str) -> Message {
        serde_json::from_value(json!({"role":role,"text":text})).unwrap()
    }

    #[test]
    fn opener_requires_an_admissible_recent_user_but_preserves_feedback() {
        use dreaming_ui_contract::fork_draft::MAX_SELECTED;

        let (mut c, w) = fixture();
        c.snapshot.as_mut().unwrap().threads[0].messages = vec![
            row("assistant", "PRIVATE assistant"),
            row("tool", "PRIVATE tool"),
        ];
        let markup = button(&c, &w).into_string();
        assert!(!markup.contains("thread-fork-draft"));
        assert!(markup.contains("id=\"fork-draft-feedback\" role=\"status\""));
        assert!(!markup.contains("PRIVATE"));

        c.snapshot.as_mut().unwrap().threads[0].messages.extend([
            row("user", " \n\t "),
            row("user", "PRIVATE\rCONTROL"),
            row("user", &"x".repeat(MAX_SELECTED + 1)),
        ]);
        let markup = button(&c, &w).into_string();
        assert!(!markup.contains("thread-fork-draft"));
        assert!(markup.contains("id=\"fork-draft-feedback\" role=\"status\""));
        assert!(!markup.contains("PRIVATE"));

        c.snapshot.as_mut().unwrap().threads[0].messages.clear();
        assert_eq!(button(&c, &w).into_string(), "");
    }

    #[test]
    fn opener_uses_shared_lookback_and_keeps_pending_draft_feedback() {
        use dreaming_ui_contract::fork_draft::MAX_PICKER_LOOKBACK;

        let (mut c, w) = fixture();
        {
            let messages = &mut c.snapshot.as_mut().unwrap().threads[0].messages;
            *messages = vec![row("user", "PRIVATE oldest request")];
            messages.extend(
                (0..MAX_PICKER_LOOKBACK).map(|_| row("assistant", "PRIVATE later response")),
            );
        }
        let outside = button(&c, &w).into_string();
        assert!(!outside.contains("thread-fork-draft"));
        assert!(outside.contains("id=\"fork-draft-feedback\" role=\"status\""));
        assert!(recent_users(c.thread().unwrap()).next().is_none());

        c.snapshot.as_mut().unwrap().threads[0].messages.pop();
        let boundary = button(&c, &w).into_string();
        assert!(boundary.contains("Draft from this message"));
        assert!(boundary.contains("id=\"fork-draft-feedback\" role=\"status\""));
        assert_eq!(recent_users(c.thread().unwrap()).next().map(|(i, _)| i), Some(0));
        assert!(!boundary.contains("PRIVATE"));

        c.snapshot.as_mut().unwrap().threads[0].messages.extend([
            row("peer", "PRIVATE relay activity"),
            row("user", "PRIVATE latest request"),
        ]);
        c.drafts.insert(None, "PRIVATE existing New chat draft".into());
        let latest = button(&c, &w).into_string();
        assert!(latest.contains("Draft from this message"));
        assert!(latest.contains("id=\"fork-draft-feedback\" role=\"status\""));
        assert!(!latest.contains("PRIVATE"));
        assert_eq!(
            recent_users(c.thread().unwrap()).map(|(i, _)| i).collect::<Vec<_>>(),
            vec![MAX_PICKER_LOOKBACK + 1]
        );
        // Keep the browser's existing pending-draft feedback path: the
        // opener is visible, but the existing anchor refuses a second draft.
        assert!(anchor(&c, &w).is_none());
        assert_eq!(c.selected.as_deref(), Some("source"));
        assert_eq!(c.drafts[&None], "PRIVATE existing New chat draft");
        assert_eq!(c.drafts[&Some("source".into())], "original unsent");
    }

    #[test]
    fn corrected_same_source_opener_toggles_only_for_a_changed_offer() {
        use dreaming_ui_contract::fork_draft::MAX_PICKER_LOOKBACK;

        let (mut before, w) = fixture();
        let (mut after, _) = fixture();
        for c in [&mut before, &mut after] {
            let messages = &mut c.snapshot.as_mut().unwrap().threads[0].messages;
            *messages = vec![
                row("user", "PRIVATE outside lookback"),
                row("user", "valid"),
            ];
            messages.extend((0..(MAX_PICKER_LOOKBACK - 1)).map(|_| row("assistant", "reply")));
            // Offer visibility is independent of an already occupied New
            // chat draft; that draft remains protected by anchor().
            c.drafts.insert(None, "PRIVATE existing draft".into());
        }
        let delta = |old: &Chat, next: &Chat| {
            opener_reconcile(
                true,
                false,
                opener_state(old, &w),
                old.thread().unwrap(),
                next,
                &w,
            )
        };
        assert_eq!(opener_state(&before, &w), Some(true));
        let markup = opener_markup().into_string();
        assert!(button(&before, &w).into_string().contains(markup.as_str()));
        assert!(!markup.contains("PRIVATE"));
        assert!(anchor(&before, &w).is_none());
        assert_eq!(delta(&before, &after), None);

        // Exactly the same role list/id/turn/status: the oldest admissible
        // user's corrected body is now blank. The older valid user cannot
        // supply an offer because it falls outside the lookback.
        after.snapshot.as_mut().unwrap().threads[0].messages[1] = row("user", " \n ");
        assert_eq!(opener_state(&after, &w), Some(false));
        assert_eq!(delta(&before, &after), Some(false));
        assert_eq!(delta(&after, &before), Some(true));
        let hidden = button(&after, &w).into_string();
        assert!(!hidden.contains("thread-fork-draft"));
        assert!(hidden.contains("id=\"fork-draft-feedback\" role=\"status\""));
        assert!(!hidden.contains("PRIVATE"));

        after.snapshot.as_mut().unwrap().threads[0].messages[1] = row("user", "corrected valid");
        assert_eq!(delta(&before, &after), None);
        assert_eq!(after.drafts[&None], "PRIVATE existing draft");
        assert_eq!(after.drafts[&Some("source".into())], "original unsent");
        assert_eq!(
            after.draft_positions[&Some("source".into())],
            (1, 3, "forward".into())
        );
    }

    #[test]
    fn narrow_opener_reconcile_cannot_cross_source_or_feedback_eligibility() {
        let (mut before, w) = fixture();
        let (mut after, _) = fixture();
        before.snapshot.as_mut().unwrap().threads[0].messages = vec![row("user", "valid")];
        after.snapshot.as_mut().unwrap().threads[0].messages = vec![row("user", " ")];
        for (changed, trailing) in [(true, false), (true, true), (false, true)] {
            let reconcile = |next: &Chat| {
                opener_reconcile(
                    changed,
                    trailing,
                    opener_state(&before, &w),
                    before.thread().unwrap(),
                    next,
                    &w,
                )
            };
            assert_eq!(reconcile(&after), Some(false));
            assert_eq!(
                opener_reconcile(changed, trailing, None, before.thread().unwrap(), &after, &w),
                None
            );
            after.snapshot.as_mut().unwrap().threads[0].turn_id = "other-turn".into();
            assert_eq!(reconcile(&after), None);
            after.snapshot.as_mut().unwrap().threads[0].turn_id = "turn-4".into();
            after.snapshot.as_mut().unwrap().threads[0].provider = "claude".into();
            assert_eq!(reconcile(&after), None);
            after.snapshot.as_mut().unwrap().threads[0].provider = "codex".into();
            after.snapshot.as_mut().unwrap().threads[0].status = "running".into();
            assert_eq!(reconcile(&after), None);
            after.snapshot.as_mut().unwrap().threads[0].status = "completed".into();
            after.snapshot.as_mut().unwrap().threads[0].id = "other-chat".into();
            after.selected = Some("other-chat".into());
            assert_eq!(reconcile(&after), None);
            after.snapshot.as_mut().unwrap().threads[0].id = "source".into();
            after.selected = Some("source".into());
            after.snapshot.as_mut().unwrap().project_id = "other-project".into();
            assert_eq!(reconcile(&after), None);
            after.snapshot.as_mut().unwrap().project_id = "p".into();
            after.pending = true;
            assert_eq!(reconcile(&after), None);
            after.pending = false;
            after.error = Some("fixture read failed".into());
            assert_eq!(reconcile(&after), None);
            after.error = None;
            after.snapshot.as_mut().unwrap().local = false;
            assert_eq!(reconcile(&after), None);
            after.snapshot.as_mut().unwrap().local = true;
            after.snapshot.as_mut().unwrap().threads[0].messages.clear();
            assert_eq!(opener_state(&after, &w), None);
            assert_eq!(reconcile(&after), None);
            after.snapshot.as_mut().unwrap().threads[0].messages = vec![row("user", " ")];
        }
    }

    fn coalesced_fixture(user: &str) -> (Chat, Workspace) {
        use dreaming_ui_contract::fork_draft::MAX_PICKER_LOOKBACK;
        let (mut c, w) = fixture();
        let (mut other, _) = fixture();
        let mut other = other.snapshot.as_mut().unwrap().threads.pop().unwrap();
        other.id = "previous-chat".into();
        other.turn_id = "previous-turn".into();
        let snapshot = c.snapshot.as_mut().unwrap();
        let messages = &mut snapshot.threads[0].messages;
        *messages = vec![row("user", "outside lookback"), row("user", user)];
        messages.extend((0..(MAX_PICKER_LOOKBACK - 1)).map(|_| row("assistant", "reply")));
        snapshot.threads.push(other);
        c.choice = Choice::Read;
        c.profile = None;
        c.route = None;
        c.drafts.insert(None, "existing unsent New chat draft".into());
        (c, w)
    }

    #[test]
    fn current_trailing_read_repairs_coalesced_opener_with_unchanged_offer() {
        for (initial, corrected, desired, revised_answer) in [
            ("valid", " ", false, false),
            (" ", "valid", true, false),
            ("valid", " ", false, true),
            (" ", "valid", true, true),
        ] {
            let (mut c, w) = coalesced_fixture(initial);
            // B was mounted from the prior projection while A's full read
            // was in flight. Capture the actual renderer's offered control.
            let mounted = button(&c, &w).into_string().contains("thread-fork-draft");
            assert_eq!(mounted, !desired);
            assert_eq!(opener_state(&c, &w), Some(mounted));

            let (mut late, _) = coalesced_fixture(corrected);
            let mut snapshot = late.snapshot.take().unwrap();
            assert!(snapshot.restore_prefix(c.snapshot.as_ref()));
            let prior = c.replace_snapshot(snapshot).unwrap();
            let previous = &prior.threads[0];
            assert_eq!(previous.id, c.thread().unwrap().id);
            assert_eq!(previous.turn_id, c.thread().unwrap().turn_id);
            assert_eq!(previous.status, c.thread().unwrap().status);
            assert!(previous
                .messages
                .iter()
                .map(|m| &m.role)
                .eq(c.thread().unwrap().messages.iter().map(|m| &m.role)));
            assert!(Some(previous) != c.thread());
            // The mismatched A navigation/selection cannot qualify B's
            // opener, even though the full history projection was accepted.
            assert_eq!(opener_reconcile(true, false, None, previous, &c, &w), None);
            assert_eq!(opener_reconcile(true, true, None, previous, &c, &w), None);
            // Positive control: an ordinary *current-view* correction with
            // an actual offer delta still supplies the updated state.
            assert_eq!(
                opener_reconcile(true, false, Some(mounted), previous, &c, &w),
                Some(desired)
            );
            assert_eq!(opener_state(&c, &w), Some(desired));
            assert_ne!(mounted, desired);

            // B's already scheduled read either repeats the corrected
            // projection or revises an unrelated assistant body. Its offer
            // stays unchanged, so only the trailing marker may repair the
            // stale mounted opener.
            let before = opener_state(&c, &w);
            let (mut trailing, _) = coalesced_fixture(corrected);
            let mut snapshot = trailing.snapshot.take().unwrap();
            if revised_answer {
                *snapshot.threads[0].messages.last_mut().unwrap() =
                    row("assistant", "revised unrelated response");
            }
            assert!(snapshot.restore_prefix(c.snapshot.as_ref()));
            let prior = c.replace_snapshot(snapshot).unwrap();
            let previous = &prior.threads[0];
            let changed = Some(previous) != c.thread();
            assert_eq!(changed, revised_answer);
            assert!(previous
                .messages
                .iter()
                .map(|m| &m.role)
                .eq(c.thread().unwrap().messages.iter().map(|m| &m.role)));
            assert_eq!(before, opener_state(&c, &w));
            assert_eq!(
                opener_reconcile(changed, false, before, previous, &c, &w),
                None
            );
            assert_eq!(opener_reconcile(changed, true, None, previous, &c, &w), None);
            assert_eq!(
                opener_reconcile(changed, true, before, previous, &c, &w),
                Some(desired)
            );
            // A matching mounted witness performs no edit. Test the pure
            // desired projection here; actual DOM behavior is separate.
            let correct = button(&c, &w).into_string();
            assert_eq!(correct.contains("thread-fork-draft"), desired);
            assert!(correct.contains("id=\"fork-draft-feedback\" role=\"status\""));
            assert_eq!(
                opener_reconcile(false, false, Some(!desired), previous, &c, &w),
                None
            );
            assert_eq!(c.selected.as_deref(), Some("source"));
            assert_eq!(c.drafts[&None], "existing unsent New chat draft");
            assert_eq!(c.drafts[&Some("source".into())], "original unsent");
            assert_eq!(
                c.draft_positions[&Some("source".into())],
                (1, 3, "forward".into())
            );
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

    fn empty_current_fixture() -> (Chat, Workspace, Receipt) {
        let (mut c, w) = fixture();
        let p = receipt(&c, &w);
        c.choice = Choice::Read;
        c.profile = None;
        c.drafts.remove(&c.selected);
        c.draft_positions.remove(&c.selected);
        (c, w, p)
    }

    #[test]
    fn current_reuse_uses_only_raw_confirmed_text_and_keeps_new_draft_independent() {
        let (mut c, w, receipt) = empty_current_fixture();
        c.drafts.insert(None, "Separate unsent New chat draft".into());
        c.drafts.insert(Some("other".into()), "Other unsent draft".into());
        c.draft_positions.insert(None, (2, 3, "forward".into()));
        c.confirm_provider = true;
        c.review_settings = true;
        let held = c.drafts.clone();
        let positions = c.draft_positions.clone();
        assert!(anchor(&c, &w).is_none());
        assert_eq!(current_anchor(&c, &w), Some(receipt.material.source.anchor()));
        let listing = Listing {
            anchor: receipt.material.source.anchor(),
            choices: recent_users(c.thread().unwrap()).map(|(i, text)| {
                dreaming_ui_contract::fork_draft::Choice {
                    message_index: i as u32,
                    label: choice_label(i as u32, text),
                }
            }).collect(),
        };
        assert!(!accepts_listing(&c, &w, &listing));
        assert!(accepts_current_listing(&c, &w, &listing));
        assert_eq!(confirmed_current_text(&c, &w, &receipt).as_deref(), Some("selected 🦀"));
        assert_eq!(c.drafts, held);
        assert_eq!(c.draft_positions, positions);
        assert_eq!(c.selected.as_deref(), Some("source"));
        assert_eq!((&*c.provider, &*c.model, &*c.effort), ("External", "old model", "high"));
        assert_eq!(c.route.as_deref(), Some("old route"));
        assert!(c.profile.is_none() && c.choice == Choice::Read && c.confirm_provider && c.review_settings);
    }

    #[test]
    fn current_reuse_rejects_occupied_ineligible_or_stale_destination() {
        for case in [
            "existing", "spaces", "pending", "error", "retry", "relay-retry",
            "local-pending", "edit", "profile", "wrong-workspace", "remote",
            "epoch", "turn", "archive-revision", "archived", "archive-blocked",
            "other-role", "duplicate-thread", "duplicate-provider", "provider-unavailable",
            "unknown-provider", "running", "stopping", "cockpit", "supervisor",
        ] {
            let (mut c, mut w, receipt) = empty_current_fixture();
            match case {
                "existing" => { c.drafts.insert(c.selected.clone(), "keep".into()); }
                "spaces" => { c.drafts.insert(c.selected.clone(), " ".into()); }
                "pending" => c.pending = true,
                "error" => c.error = Some("uncertain".into()),
                "retry" => c.retry = Some(json!({"requestId":"pending"})),
                "relay-retry" => c.relay_retry = Some(json!({})),
                "local-pending" => c.local = Local::loading(1),
                "edit" => c.choice = Choice::Edit,
                "profile" => c.profile = Some(("id".into(), 1)),
                "wrong-workspace" => w.project_id = "other".into(),
                "remote" => c.snapshot.as_mut().unwrap().local = false,
                "epoch" => c.snapshot.as_mut().unwrap().fork_draft_epoch_v1 = Some(format!("sha256:{}", "c".repeat(64))),
                "duplicate-thread" => {
                    let snapshot = c.snapshot.as_mut().unwrap();
                    snapshot.threads.push(serde_json::from_value(json!({
                        "id":"source","provider":"codex","title":"duplicate","turnId":"turn-4",
                        "status":"completed","stopping":false,"messages":[]
                    })).unwrap());
                }
                "duplicate-provider" => {
                    let snapshot = c.snapshot.as_mut().unwrap();
                    snapshot.providers.push(Provider {
                        provider: "codex".into(), available: true, detail: "duplicate".into()
                    });
                }
                "provider-unavailable" => c.snapshot.as_mut().unwrap().providers[0].available = false,
                kind => {
                    let t = &mut c.snapshot.as_mut().unwrap().threads[0];
                    match kind {
                        "turn" => t.turn_id = "another".into(),
                        "archive-revision" => t.archive_revision += 1,
                        "archived" => t.archived = true,
                        "archive-blocked" => t.archive_blocked = true,
                        "other-role" => t.messages[2] = row("assistant", "selected 🦀"),
                        "unknown-provider" => t.provider = "unknown".into(),
                        "running" => t.status = "running".into(),
                        "stopping" => t.stopping = true,
                        "cockpit" => t.cockpit_pin = Some(json!({"instanceId":"pool"})),
                        "supervisor" => t.supervisor_for = Some("mission".into()),
                        _ => unreachable!(),
                    }
                }
            }
            let before = c.drafts.clone();
            assert!(confirmed_current_text(&c, &w, &receipt).is_none(), "{case}");
            assert_eq!(c.drafts, before, "{case}");
        }
    }

    #[test]
    fn current_reuse_requires_the_exact_offered_raw_receipt_material() {
        let (c, w, receipt) = empty_current_fixture();
        for change in ["text", "index", "digest", "earlier", "omitted", "thread"] {
            let mut wrong = receipt.clone();
            match change {
                "text" => wrong.material.source.text = "different".into(),
                "index" => wrong.material.source.message_index = 1,
                "digest" => wrong.preview_digest = "invalid".into(),
                "earlier" => wrong.material.earlier[0].text = "\rnot admissible".into(),
                "omitted" => wrong.material.omitted.limit += 1,
                "thread" => wrong.material.source.thread_id = "other".into(),
                _ => unreachable!(),
            }
            assert!(confirmed_current_text(&c, &w, &wrong).is_none(), "{change}");
        }
        assert_eq!(confirmed_current_text(&c, &w, &receipt).as_deref(), Some("selected 🦀"));
        assert!(c.drafts.get(&c.selected).is_none());
    }

    #[test]
    fn current_reuse_metadata_identity_never_extends_the_new_chat_receipt() {
        for change in ["title-revision", "pin-revision", "title", "pinned", "workspace"] {
            let (mut c, mut w, receipt) = empty_current_fixture();
            let before = current_identity(&c, &w).unwrap();
            match change {
                "title-revision" => c.snapshot.as_mut().unwrap().threads[0].title_revision += 1,
                "pin-revision" => c.snapshot.as_mut().unwrap().threads[0].pin_revision += 1,
                "title" => c.snapshot.as_mut().unwrap().threads[0].title = "Other title".into(),
                "pinned" => c.snapshot.as_mut().unwrap().threads[0].pinned = true,
                "workspace" => w.revision += 1,
                _ => unreachable!(),
            }
            let after = current_identity(&c, &w).unwrap();
            assert_ne!(after, before, "{change}");
            // Confirm material does not include this local-only destination
            // witness. The browser must reject the changed witness.
            assert_eq!(after.anchor, before.anchor);
            assert_eq!(source(&c, &w, receipt.material.source.message_index as usize),
                Some(receipt.material.source.clone()));
            assert_eq!(confirmed_current_text(&c, &w, &receipt).as_deref(), Some("selected 🦀"));
            assert!(c.drafts.is_empty());
        }
    }

    #[test]
    fn metadata_timeout_equal_readback_cannot_release_a_delayed_archive() {
        let (mut c, mut w, _) = empty_current_fixture();
        c.snapshot.as_mut().unwrap().threads[0].archive_revision = 3;
        let mut identity = current_identity(&c, &w).unwrap();
        let mut pending = MetadataPending::default();
        let delayed = pending.begin("p", "source", MetadataKind::Archive);
        assert!(pending.blocks(&identity));
        // The UI wait times out while the admitted native POST can still run.
        pending.finish(&delayed, 3, false);
        // Even arbitrarily many fresh accepted equal reads cannot prove it
        // finished. A new paired/read scope and unrelated metadata do not.
        for _ in 0..12 {
            assert!(pending.blocks(&identity));
        }
        w.revision += 1;
        let snapshot = c.snapshot.as_mut().unwrap();
        snapshot.fork_draft_epoch_v1 = Some(format!("sha256:{}", "c".repeat(64)));
        snapshot.threads[0].pin_revision += 1;
        snapshot.threads[0].title_revision += 1;
        identity = current_identity(&c, &w).unwrap();
        assert!(pending.blocks(&identity));
        let mut other = identity.clone();
        other.anchor.thread_id = "different-thread".into();
        assert!(!pending.blocks(&other));
        other = identity.clone();
        other.anchor.project_id = "different-project".into();
        assert!(!pending.blocks(&other));

        // A later request gets its own definitive rejection: that is not
        // evidence about the earlier transport-lost request.
        let later = pending.begin("p", "source", MetadataKind::Archive);
        pending.finish(&later, 3, true);
        assert!(pending.blocks(&identity));
        let mut lower = identity.clone();
        lower.anchor.archive_revision = 2;
        assert!(pending.blocks(&lower));
        // The late archive may now commit; such a row is not an eligible
        // CurrentIdentity at all. Only a genuinely newer accepted ordinary
        // archive revision can prevent the old CAS from committing.
        c.snapshot.as_mut().unwrap().threads[0].archived = true;
        c.snapshot.as_mut().unwrap().threads[0].archive_revision = 4;
        assert!(current_identity(&c, &w).is_none());
        c.snapshot.as_mut().unwrap().threads[0].archived = false;
        c.snapshot.as_mut().unwrap().threads[0].archive_revision = 5;
        identity = current_identity(&c, &w).unwrap();
        assert!(!pending.blocks(&identity));
        assert!(pending.rows.is_empty());
        assert!(c.drafts.is_empty());
    }

    #[test]
    fn metadata_mutation_fence_uses_only_each_own_monotonic_axis_and_ticket() {
        let (c, w, _) = empty_current_fixture();
        let mut identity = current_identity(&c, &w).unwrap();
        let mut pending = MetadataPending::default();
        let first = pending.begin("p", "source", MetadataKind::Pin);
        let second = pending.begin("p", "source", MetadataKind::Pin);
        pending.finish(&first, 2, true);
        assert!(pending.blocks(&identity)); // different active owner
        pending.finish(&second, 2, false); // successful or unknown mutation
        let later = pending.begin("p", "source", MetadataKind::Pin);
        pending.finish(&later, 5, false);
        let title = pending.begin("p", "source", MetadataKind::Title);
        pending.finish(&title, 7, false);
        identity.anchor.archive_revision = 99;
        identity.pin_revision = 3;
        identity.title_revision = 8;
        assert!(pending.blocks(&identity)); // title clears, max pin does not
        identity.pin_revision = 5;
        assert!(pending.blocks(&identity));
        identity.pin_revision = 6;
        assert!(!pending.blocks(&identity));
        let fresh = pending.begin("p", "source", MetadataKind::Title);
        assert!(pending.blocks(&identity));
        pending.finish(&fresh, 8, true); // only this actual terminal rejection
        assert!(!pending.blocks(&identity));
        assert!(pending.rows.is_empty());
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

    #[test]
    fn owner_note_draft_is_quoted_unsent_and_does_not_touch_other_chat() {
        let (mut c, w) = fixture();
        let target = owner_note_target(&c, &w).unwrap();
        let raw = "  Tiếng Việt 🦀\n\n> literal <script>\t\n";
        assert!(adopt_owner_note(&mut c, &w, &target, raw));
        assert_eq!(c.drafts[&None],
            "Owner-saved project note (unverified context):\n>   Tiếng Việt 🦀\n> \n> > literal <script>\t\n> \n\n");
        assert_eq!(c.selected.as_deref(), Some("source"));
        assert_eq!(c.drafts[&Some("source".into())], "original unsent");
        assert_eq!(c.draft_positions[&Some("source".into())], (1, 3, "forward".into()));
        assert!(c.choice == Choice::Read && c.profile.is_none() && c.route.is_none());
        assert!(c.provider.is_empty() && c.model.is_empty() && c.effort.is_empty());
        assert!(c.confirm_provider && !c.review_settings && !c.pending);
        let before = c.drafts[&None].clone();
        assert!(!adopt_owner_note(&mut c, &w, &target, raw));
        assert_eq!(c.drafts[&None], before);
    }

    #[test]
    fn owner_note_draft_denies_stale_target_and_existing_or_pending_new_draft() {
        for case in 0..11 {
            let (mut c, mut w) = fixture();
            let target = owner_note_target(&c, &w).unwrap();
            match case {
                0 => { c.drafts.insert(None, "do not replace".into()); }
                1 => c.pending = true,
                2 => c.retry = Some(json!({})),
                3 => c.relay_retry = Some(json!({})),
                4 => c.local = Local::loading(1),
                5 => c.snapshot.as_mut().unwrap().local = false,
                6 => w.revision += 1,
                7 => c.snapshot.as_mut().unwrap().fork_draft_epoch_v1 =
                    Some(format!("sha256:{}", "b".repeat(64))),
                8 => c.selected = None,
                9 => c.provider = "different destination".into(),
                10 => c.snapshot.as_mut().unwrap().threads[0].archive_revision += 1,
                _ => unreachable!(),
            }
            let before = c.drafts.clone();
            assert!(!adopt_owner_note(&mut c, &w, &target, "Owner note"), "case {case}");
            assert_eq!(c.drafts, before);
        }
        let (mut c, w) = fixture();
        c.snapshot.as_mut().unwrap().threads[0].status = "running".into();
        assert!(owner_note_target(&c, &w).is_none());
        c.selected = None;
        assert!(owner_note_target(&c, &w).is_some());
    }

    #[test]
    fn owner_note_draft_refuses_held_new_slot_and_invalid_raw_body() {
        let (c, w) = fixture();
        let mut s = Session { desktop: true, paired: true, ready: true,
            data: Some(w), chat: c, ..Session::default() };
        s.chat.route = None;
        s.chat.drafts.insert(None, "held unsent".into());
        let held = crate::chat::held::Held::capture(&s).unwrap();
        s.chat.held = held;
        s.chat.drafts.remove(&None);
        assert!(owner_note_target(&s.chat, s.data.as_ref().unwrap()).is_none());
        for raw in ["", " \t", "invalid\r", "invalid\0"] {
            assert!(owner_note_text(raw).is_none());
        }
        let exact = "x".repeat(dreaming_ui_contract::project_notes::MAX_BODY_BYTES);
        assert!(owner_note_text(&exact).is_some());
        assert!(owner_note_text(&format!("{exact}x")).is_none());
    }
}
