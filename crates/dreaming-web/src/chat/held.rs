//! No persistent drafts and no draft IPC. Only ordinary unsent text may survive
//! an explicit, same-document provider change. Its previous destination serves
//! only to check context, never to select a provider or construct a request.
use super::*;

#[derive(Default)]
pub(crate) struct Held {
    project: String,
    revision: u64,
    drafts: BTreeMap<Option<String>, Entry>,
}

struct Entry {
    text: String,
    // Pin the direct thread generation when the draft has an existing target.
    #[cfg(any(test, target_arch = "wasm32"))]
    turn: Option<(String, String)>,
    #[cfg(any(test, target_arch = "wasm32"))]
    review_settings: bool,
}

impl Held {
    #[cfg(any(test, target_arch = "wasm32"))]
    fn matches(snapshot: &Snapshot, id: &str) -> Option<(String, String)> {
        let mut rows = snapshot.threads.iter().filter(|t| t.id == id);
        let t = rows.next()?;
        (rows.next().is_none()
            && t.supervisor_for.is_none()
            && t.cockpit_pin.is_none()
            && !t.turn_id.is_empty()
            && !t.active()
            && !t.stopping)
            .then(|| (t.turn_id.clone(), t.provider.clone()))
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn capture(s: &Session) -> Option<Self> {
        let w = s.data.as_ref()?;
        let c = &s.chat;
        let snapshot = c.snapshot.as_ref()?;
        if !s.desktop
            || !s.ready
            || !s.paired
            || s.start_stale
            || s.pending_revision.is_some()
            || !snapshot.local
            || snapshot.project_id != w.project_id
            || c.pending
            || c.retry.is_some()
            || c.relay_retry.is_some()
            || c.error.is_some()
            || c.local.pending.is_some()
            || c.route.is_some()
            || !c.held.drafts.is_empty()
            || snapshot
                .threads
                .iter()
                .any(|t| t.active() || t.stopping || t.approval.is_some())
        {
            return None;
        }
        let mut drafts = BTreeMap::new();
        let mut bytes = 0;
        for (target, text) in c.drafts.iter().filter(|(_, text)| !text.is_empty()) {
            if drafts.len() >= 64 || text.len() > 262144 || text.len() > 1_048_576 - bytes {
                return None;
            }
            bytes += text.len();
            let turn = match target {
                Some(id) => Some(Self::matches(snapshot, id)?),
                None => None,
            };
            drafts.insert(
                target.clone(),
                Entry {
                    text: text.clone(),
                    turn,
                    review_settings: target.is_none() && c.review_settings,
                },
            );
        }
        Some(Self {
            project: w.project_id.clone(),
            revision: w.revision,
            drafts,
        })
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn empty(&self) -> bool {
        self.drafts.is_empty()
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn same_workspace(&self, w: &Workspace) -> bool {
        self.project == w.project_id && self.revision == w.revision
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn retain(&mut self, next: &Snapshot) {
        if !next.local || next.project_id != self.project {
            self.drafts.clear();
        } else {
            self.drafts.retain(|target, entry| match target {
                Some(id) => {
                    Self::matches(next, id).is_some_and(|p| Some(&p) == entry.turn.as_ref())
                }
                None => entry.turn.is_none(),
            });
        }
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn restore(mut self, s: &mut Session, w: Workspace, mut next: Snapshot) -> bool {
        // Fresh reads only. No old grant, profile, request id, model, selected
        // provider or command is copied. A rejected refresh loses this shelf.
        if !s.desktop
            || s.paired
            || s.data.is_some()
            || !self.same_workspace(&w)
            || next.project_id != self.project
            || next.workspace_write_available
            || next.workspace_status_scope.is_some()
            || !next.restore_prefix(None)
        {
            return false;
        }
        next.local = true;
        self.retain(&next);
        if self.empty() || !s.receive(w) {
            return false;
        }
        s.chat.open = true;
        s.chat.selected = self.drafts.keys().next().cloned().flatten();
        s.chat.replace_snapshot(next);
        s.chat.held = self;
        true
    }
}

impl Chat {
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn check_held(&mut self, next: &Snapshot) {
        if self.snapshot.as_ref().is_some_and(|old| {
            (old.workspace_write_available && !next.workspace_write_available)
                || (old.workspace_status_scope.is_some()
                    && old.workspace_status_scope != next.workspace_status_scope)
        }) {
            self.held.drafts.clear();
        }
        self.held.retain(next);
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn recover_held(&mut self, w: &Workspace, insert: bool) -> bool {
        if self.pending
            || self.error.is_some()
            || !self.held.same_workspace(w)
            || self
                .drafts
                .get(&self.selected)
                .is_some_and(|d| insert && !d.is_empty())
        {
            return false;
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            return false;
        };
        self.held.retain(snapshot);
        let Some(entry) = self.held.drafts.remove(&self.selected) else {
            return false;
        };
        if insert {
            if self.selected.is_none() {
                self.review_settings = entry.review_settings;
            }
            self.drafts.insert(self.selected.clone(), entry.text);
            self.draft_positions.remove(&self.selected);
        }
        true
    }

    pub(super) fn held_new(&self) -> bool {
        self.held.drafts.contains_key(&None)
    }

    /// A failed/interrupted turn cannot be continued. Keep a real, empty
    /// unsent-only editor as the target of an explicit restore in that case.
    pub(super) fn unsent_text(&self, w: &Workspace) -> Option<&str> {
        self.thread()?;
        if let Some(text) = self.drafts.get(&self.selected).filter(|t| !t.is_empty()) {
            return Some(text);
        }
        (self
            .snapshot
            .as_ref()
            .is_some_and(|v| v.local && v.project_id == w.project_id)
            && self.held.project == w.project_id
            && self.held.revision == w.revision
            && self.held.drafts.contains_key(&self.selected))
        .then_some("")
    }

    pub(super) fn held_view(&self, w: &Workspace) -> Html {
        let h = &self.held;
        if !self
            .snapshot
            .as_ref()
            .is_some_and(|v| v.local && v.project_id == w.project_id)
            || h.project != w.project_id
            || h.revision != w.revision
            || h.drafts.is_empty()
        {
            return html! {};
        }
        html! {
            @if let Some(entry) = h.drafts.get(&self.selected) {
                details.identities #held-draft {
                    summary { "Unsent draft · Review before using" }
                    small { "Kept in this window after the provider change. Check provider and access before sending." }
                    textarea readonly rows="3" aria-label="Held draft text" { "\n" (entry.text) }
                    button #insert-held type="button" data-action="chat.insert-held"
                        disabled[self.pending || self.error.is_some() || self.drafts.get(&self.selected).is_some_and(|d| !d.is_empty())] {
                        "Insert into empty composer"
                    }
                    button type="button" data-action="chat.drop-held" disabled[self.pending] { "Discard held draft" }
                }
            } @else {
                small { (h.drafts.len()) " unsent draft(s) kept in their original chats." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w() -> Workspace {
        Workspace {
            project_id: "one".into(),
            revision: 46,
            ..Default::default()
        }
    }

    fn view() -> Snapshot {
        let mut v: Snapshot = serde_json::from_value(json!({
            "projectId":"one", "providers":[{"provider":"claude","detail":"fresh","available":true}],
            "threads":[{"id":"a","turnId":"a7","provider":"codex","title":"direct","mode":"read-only",
                "status":"completed","stopping":false,"messages":[]}]
        })).unwrap();
        v.local = true;
        v
    }

    fn blank() -> Session {
        Session {
            desktop: true,
            ..Default::default()
        }
    }

    fn original() -> Session {
        let mut s = blank();
        assert!(s.receive(w()));
        s.chat.replace_snapshot(view());
        s.chat.provider = "codex".into();
        s.chat.model = "do-not-carry".into();
        s.chat.profile = Some(("do-not-carry".into(), 66));
        s.chat.effort = "high".into();
        s.chat.drafts.insert(None, "\nnew — β".into());
        s.chat
            .drafts
            .insert(Some("a".into()), "unsent direct".into());
        s
    }

    #[test]
    fn held_drafts_require_review_no_overwrite_or_provider_binding() {
        let mut s = original();
        s.chat.review_settings = true;
        let mut restored = blank();
        assert!(Held::capture(&s)
            .unwrap()
            .restore(&mut restored, w(), view()));
        let c = &mut restored.chat;
        assert!(c.drafts.is_empty() && c.retry.is_none() && c.profile.is_none());
        assert_eq!(c.provider, "claude");
        assert!(c.effort.is_empty() && c.model.is_empty() && c.route.is_none());
        assert!(c.held_view(&w()).into_string().contains("Unsent draft"));
        assert!(!c.edits_available());
        c.drafts.insert(None, "newer".into());
        assert!(!c.recover_held(&w(), true));
        assert_eq!(c.drafts[&None], "newer");
        c.drafts.remove(&None);
        assert!(c.recover_held(&w(), true));
        assert!(c.review_settings && !c.can_send(&w()));
        assert_eq!(c.drafts[&None], "\nnew — β");
        assert!(!c.recover_held(&w(), true));
        c.selected = Some("a".into());
        assert!(c.recover_held(&w(), false));
        assert!(c.held.empty());
        assert!(!c.drafts.contains_key(&Some("a".into())));
    }

    #[test]
    fn hold_rejects_uncertain_sends_background_work_and_wrong_scope() {
        let reject: &[fn(&mut Session)] = &[
            |s| s.chat.retry = Some(json!({})),
            |s| s.chat.pending = true,
            |s| s.chat.error = Some("retry".into()),
            |s| s.desktop = false,
            |s| s.paired = false,
            |s| s.chat.route = Some("proxy".into()),
            |s| s.pending_revision = Some(47),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].status = "running".into(),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].supervisor_for = Some("x".into()),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].cockpit_pin = Some(json!({})),
            |s| {
                s.chat.drafts.insert(None, "x".repeat(262_145));
            },
        ];
        for change in reject {
            let mut s = original();
            change(&mut s);
            assert!(Held::capture(&s).is_none());
        }
        let invalid: &[fn(&mut Snapshot)] = &[
            |v| v.project_id = "other".into(),
            |v| v.workspace_write_available = true,
            |v| v.workspace_status_scope = Some("prior".into()),
            |v| v.threads.clear(),
            |v| v.threads[0].turn_id = "a8".into(),
            |v| v.threads[0].provider = "other".into(),
        ];
        for change in invalid {
            let mut s = original();
            s.chat.drafts.remove(&None);
            let mut v = view();
            change(&mut v);
            let mut target = blank();
            assert!(!Held::capture(&s).unwrap().restore(&mut target, w(), v));
            assert!(target.chat.held.empty() && target.chat.drafts.is_empty());
        }
    }

    #[test]
    fn retire_the_shelf_on_revision_authorization_or_turn_changes() {
        let mutations: &[fn(&mut Session)] = &[
            |s| s.deny_access("refresh", 401),
            |s| {
                let mut updated = w();
                updated.revision += 1;
                assert!(s.receive(updated));
            },
            |s| {
                let mut updated = view();
                updated.threads[0].turn_id = "a10".into();
                s.chat.replace_snapshot(updated);
            },
            |s| {
                let mut granted = view();
                granted.workspace_write_available = true;
                s.chat.replace_snapshot(granted);
                s.chat.replace_snapshot(view());
            },
        ];
        for change in mutations {
            let mut s = original();
            s.chat.drafts.remove(&None);
            let mut target = blank();
            assert!(Held::capture(&s).unwrap().restore(&mut target, w(), view()));
            change(&mut target);
            assert!(target.chat.held.empty());
            assert!(!target.chat.recover_held(&w(), true));
        }
    }
    #[test]
    fn failed_or_interrupted_draft_has_a_local_unsent_target_not_a_send_form() {
        for status in ["failed", "interrupted"] {
            let mut s = original();
            s.chat.drafts.remove(&None);
            s.chat.snapshot.as_mut().unwrap().threads[0].status = status.into();
            let mut next = view();
            next.threads[0].status = status.into();
            let mut fresh = blank();
            assert!(Held::capture(&s).unwrap().restore(&mut fresh, w(), next));
            let before = controls(&fresh.chat, &w()).into_string();
            assert!(before.contains("id=\"insert-held\"") && before.contains("id=\"message\""));
            assert!(before.contains("Unsent message") && !before.contains("chat.send"));
            assert_eq!(fresh.chat.unsent_text(&w()), Some(""));
            assert!(fresh.chat.recover_held(&w(), true));
            assert_eq!(fresh.chat.unsent_text(&w()), Some("unsent direct"));
            let after = controls(&fresh.chat, &w()).into_string();
            assert!(after.contains("Copy to new chat") && !after.contains("chat.send"));
            assert_eq!(fresh.chat.selected.as_deref(), Some("a"));
            assert!(!fresh.chat.drafts.contains_key(&None));
        }
    }
    #[test]
    fn held_new_chat_remains_occupied_during_terminal_recovery() {
        let mut s = original();
        let mut snap = view();
        snap.threads[0].provider = "claude".into();
        snap.threads[0].status = "failed".into();
        s.chat.replace_snapshot(snap);
        let mut after = blank();
        let mut replacement = view();
        replacement.threads[0].provider = "claude".into();
        replacement.threads[0].status = "failed".into();
        assert!(Held::capture(&s)
            .unwrap()
            .restore(&mut after, w(), replacement));
        let c = &mut after.chat;
        c.selected = Some("a".into());
        assert!(c.recover_held(&w(), true));
        assert!(!c.copy_to_new(&w(), Some("a")));
        assert!(c.held_new());
        c.selected = None;
        assert!(c.recover_held(&w(), false));
        c.selected = Some("a".into());
        assert!(c.copy_to_new(&w(), Some("a")));
        assert_eq!(c.drafts[&None], "unsent direct");
    }
}
