//! A visible choice, not authority. The native host checks the project
//! grant and pinned profile again for every launch and continuation.
use super::*;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    #[default]
    Read,
    Confirm,
    Edit,
}

#[derive(PartialEq, Eq)]
pub(super) enum Block {
    Archived,
    Unknown,
}

impl Chat {
    // Only the desktop's archive witness for this turn can enable recovery.
    // A newer saved revision does not invalidate the older pinned conversation.
    pub(super) fn profile_block(&self, w: &Workspace) -> Option<Block> {
        let t = self.thread()?;
        let s = self.snapshot.as_ref()?;
        if !s.local || t.status != "completed" || t.profile.is_none() {
            return None;
        }
        let Some((id, version)) = self.profile_pin() else {
            return Some(Block::Unknown);
        };
        if s.project_id != w.project_id
            || w.project_id.is_empty()
            || t.provider != "codex"
            || t.mode != "workspace-write"
            || t.cockpit_pin.is_some()
            || t.turn_id.is_empty()
            || id.trim().is_empty()
            || version == 0
            || t.stopping
            || t.approval.is_some()
        {
            return Some(Block::Unknown);
        }
        let mut matches = w.profiles.iter().filter(|row| row.id == id);
        match (
            matches.next(),
            s.archived_profile_turns.contains(&t.turn_id),
        ) {
            (Some(row), false) if row.version >= version && matches.next().is_none() => None,
            (None, true) if s.threads.iter().filter(|x| x.turn_id == t.turn_id).count() == 1 => {
                Some(Block::Archived)
            }
            _ => Some(Block::Unknown),
        }
    }
    pub(crate) fn edits_available(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.local && s.workspace_write_available)
            && self
                .provider()
                .is_some_and(|p| p.provider == "codex" && p.available)
            && self
                .thread()
                .map_or_else(|| self.route.is_none(), |t| t.cockpit_pin.is_none())
    }

    fn profile_pin(&self) -> Option<(&str, u64)> {
        if let Some(t) = self.thread() {
            let p = t.profile.as_ref()?;
            return Some((p["id"].as_str()?, p["version"].as_u64()?));
        }
        self.profile
            .as_ref()
            .map(|(id, version)| (id.as_str(), *version))
    }

    pub(crate) fn pinned<'a>(&self, w: &'a Workspace) -> Option<&'a ProfileRow> {
        let (id, version) = self.profile_pin()?;
        w.profiles
            .iter()
            .find(|p| p.chat_writable && p.id == id && p.version == version)
    }

    pub(crate) fn access_valid(&self, w: &Workspace) -> bool {
        if self
            .snapshot
            .as_ref()
            .is_none_or(|s| s.project_id != w.project_id)
        {
            return false;
        }
        let t = self.thread();
        let assigned = t.map_or_else(|| self.profile.is_some(), |t| t.profile.is_some());
        match self.choice {
            Choice::Read => !assigned && t.is_none_or(|t| t.mode == "read-only"),
            Choice::Confirm => false,
            Choice::Edit => {
                self.edits_available()
                    && (!assigned
                        || if t.is_some() {
                            self.profile_pin().is_some() && self.profile_block(w).is_none()
                        } else {
                            self.pinned(w).is_some()
                        })
                    && t.is_none_or(|t| t.mode == "workspace-write")
            }
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn reset_access(&mut self) {
        self.choice = if self.thread().is_some_and(|t| t.mode == "workspace-write") {
            Choice::Confirm
        } else {
            Choice::Read
        };
        self.profile = None;
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn choose_mode(&mut self, mode: &str) {
        if self.pending {
            return;
        }
        match mode {
            "workspace-write"
                if self.edits_available()
                    && self.thread().is_none_or(|t| t.mode == "workspace-write") =>
            {
                self.choice = Choice::Edit
            }
            "read-only" if self.selected.is_none() => self.reset_access(),
            _ => {}
        }
    }

    fn can_choose_profile(&self, w: &Workspace) -> bool {
        !self.pending
            && self.selected.is_none()
            && self.choice == Choice::Edit
            && self.edits_available()
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.project_id == w.project_id)
    }

    // This action can only query the selected, current version. Never
    // substitute a newer profile for an older conversation or draft.
    pub(crate) fn checkable_profile<'a>(&self, w: &'a Workspace) -> Option<&'a ProfileRow> {
        if !self.open
            || self.error.is_some()
            || !self.can_choose_profile(w)
            || !w.capabilities.iter().any(|v| v == "profile.detail")
        {
            return None;
        }
        let row = self.pinned(w)?;
        (w.profiles.iter().filter(|p| p.id == row.id).count() == 1).then_some(row)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn choose_profile(&mut self, w: &Workspace, id: &str) {
        if !self.can_choose_profile(w) {
            return;
        }
        if id.is_empty() {
            self.profile = None;
        } else if let Some(p) = w.profiles.iter().find(|p| p.id == id && p.chat_writable) {
            // The pin *replaces* manual overrides on the wire, not in the
            // draft. Keep its model, effort and catalog provenance together.
            if self.local.pending.is_some() {
                self.local = Local::error("Local lookup canceled. Refresh models or enter an ID.");
            }
            if self.provider.is_empty() {
                self.provider = "codex".into();
            }
            self.profile = Some((p.id.clone(), p.version));
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(super) fn expire_profile_draft(&mut self, next: &Snapshot) {
        if self.profile.is_none() {
            return;
        }
        if !next.local
            || !next.workspace_write_available
            || !next
                .providers
                .iter()
                .any(|p| p.provider == "codex" && p.available)
            || self
                .snapshot
                .as_ref()
                .is_none_or(|s| s.project_id != next.project_id)
        {
            self.choice = Choice::Confirm;
            self.model.clear();
            self.effort.clear();
            self.local = Local::error("Access changed. Refresh models or choose Enter ID.");
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn set_access(&self, w: &Workspace, body: &mut Value) -> Option<()> {
        if !self.access_valid(w) {
            return None;
        }
        if self.choice == Choice::Edit {
            body["mode"] = json!("workspace-write");
            if let Some((id, version)) = self.profile_pin() {
                body["profile"] = json!({"id":id,"version":version});
            }
        }
        Some(())
    }
}

pub(super) fn access(chat: &Chat, w: &Workspace) -> Html {
    let t = chat.thread();
    let provider = chat.provider();
    let writing = t.map_or(chat.choice != Choice::Read, |t| t.mode == "workspace-write");
    let local = chat.snapshot.as_ref().is_some_and(|s| s.local);
    let enabled = chat.edits_available();
    let checkable = chat.checkable_profile(w);
    if !writing
        && (!local
            || t.is_some()
            || chat.route.is_some()
            || provider.is_none_or(|p| p.provider != "codex" || !p.available))
    {
        return html! {};
    }
    html! {
        section.chat-access aria-label="Project access" {
            @if local {
                @if enabled || writing {
                    select #chat-mode aria-label="Project access" disabled[chat.pending || (!enabled && t.is_some())] {
                        @if chat.choice==Choice::Confirm || (t.is_some() && chat.choice!=Choice::Edit) {
                            option value="" selected disabled { "Confirm access" }
                        }
                        @if t.is_none() {
                            option value="read-only" selected[chat.choice==Choice::Read] { "Read only" }
                        }
                        option value="workspace-write" disabled[!enabled] selected[chat.choice==Choice::Edit] { "Edit project" }
                    }
                }
                @if writing && t.is_none() && (chat.profile.is_some() || w.profiles.iter().any(|p|p.chat_writable)) {
                    select #chat-profile aria-label="Coding profile" disabled[!chat.can_choose_profile(w)] {
                        option value="" selected[chat.profile.is_none()] { "No profile" }
                        @if chat.profile.is_some() && chat.pinned(w).is_none() {
                            option disabled selected { "Profile changed" }
                        }
                        @for p in w.profiles.iter().filter(|p|p.chat_writable) {
                            option value=(p.id) selected[chat.pinned(w)==Some(p)] { (p.name) " · v" (p.version) " · " (p.model) }
                        }
                    }
                } @else if chat.choice == Choice::Edit && enabled && t.is_none() {
                    small { "No compatible profile. You can still edit without one." }
                    button type="button" data-action="profiles" disabled[chat.pending] { "Open Profiles" }
                }
                @if !enabled {
                    small { "Select a project folder, then choose Project → Allow project edits…" }
                }
                @if let Some(row)=checkable {
                    button #chat-profile-check type="button" data-action="profile.check-desktop" data-id=(row.id)
                        aria-controls="chat-profile-result" title="Check saved settings and installed skills without starting a CLI or sending a message." {
                        "Check profile"
                    }
                    small #chat-profile-result role="status" {}
                    button #chat-profile-details type="button" data-action="profiles" {"Open Profiles"}
                }
                button #chat-access type="button" data-action="chat.refresh" disabled[chat.pending] { "Check access" }
            } @else {
                small { "Editing is available only in the desktop app. Open this project there to continue." }
            }
            @if writing && local {
                small.access-note {
                    @if enabled {
                        "Codex can run commands and edit this project without further prompts. It can read files accessible to your account. Tool network access is off."
                        @if checkable.is_some() {
                            " Profile instructions and skills are request context, not system policy."
                        }
                    } @else {
                        "No current edit grant. This conversation won't switch modes automatically."
                    }
                }
                @if chat.profile_pin().is_some() && chat.pinned(w).is_none() {
                    small.warning {
                        @if t.is_some() { "This chat keeps its pinned profile. Start a new chat to choose current settings." }
                        @else { "Profile changed. Choose a current version before sending." }
                    }
                }
            }
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
impl Session {
    pub(crate) fn composer_profile_query(&self, id: &str) -> Option<Value> {
        if !self.desktop || !self.paired || self.start_stale || self.pending_revision.is_some() {
            return None;
        }
        let row = self.chat.checkable_profile(self.data.as_ref()?)?;
        (row.id == id)
            .then(|| self.profile_query(id).ok())
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected() -> Session {
        let mut s: Snapshot = serde_json::from_value(json!({
            "projectId":"p","workspaceWriteAvailable":true,
            "providers":[{"provider":"codex","available":true,"detail":"configured"}],"threads":[]
        }))
        .unwrap();
        s.local = true;
        Session {
            paired: true,
            desktop: true,
            data: Some(Workspace {
                project_id: "p".into(),
                revision: 5,
                capabilities: vec!["profile.detail".into()],
                profiles: vec![ProfileRow {
                    id: "eng".into(),
                    name: "Pinned engineer".into(),
                    version: 2,
                    chat_writable: true,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            chat: Chat {
                snapshot: Some(s),
                open: true,
                choice: Choice::Edit,
                profile: Some(("eng".into(), 2)),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn optional_profile_check_only_on_active_new_desktop_draft() {
        let mut s = selected();
        let pane = |s: &Session| access(&s.chat, s.data.as_ref().unwrap()).into_string();
        assert!(pane(&s).contains("Check profile"));
        assert!(pane(&s).contains("request context") && !pane(&s).contains("Profile v2 matches"));
        assert_eq!(pane(&s).matches("profile.check-desktop").count(), 1);
        for alter in [
            (|s: &mut Session| s.chat.choice = Choice::Read) as fn(&mut Session),
            |s| s.chat.choice = Choice::Confirm,
            |s| s.chat.selected = Some("other".to_owned()),
            |s| s.chat.profile = None,
            |s| s.chat.route = Some("router".into()),
            |s| s.chat.pending = true,
            |s| s.chat.error = Some("uncertain".into()),
            |s| s.chat.snapshot.as_mut().unwrap().local = false,
            |s| s.chat.snapshot.as_mut().unwrap().workspace_write_available = false,
            |s| s.data.as_mut().unwrap().capabilities.clear(),
            |s| s.data.as_mut().unwrap().project_id = "changed".into(),
            |s| s.data.as_mut().unwrap().profiles[0].version = 3,
            |s| s.data.as_mut().unwrap().profiles[0].chat_writable = false,
        ] {
            alter(&mut s);
            assert!(!pane(&s).contains("Check profile"));
            s = selected();
        }
    }

    #[test]
    fn stale_or_unpaired_drafts_cannot_request_history_or_start_work() {
        let mut s = selected();
        assert_eq!(
            s.composer_profile_query("eng"),
            Some(json!({"projectId":"p","expectedRevision":5,"id":"eng","profileVersion":2}))
        );
        assert!(s.composer_profile_query("another").is_none());
        for alter in [
            (|s: &mut Session| s.desktop = false) as fn(&mut Session),
            |s| s.chat.open = false,
            |s| s.paired = false,
            |s| s.start_stale = true,
            |s| s.pending_revision = Some(6),
            |s| {
                let w = s.data.as_mut().unwrap();
                w.profiles.push(w.profiles[0].clone())
            },
            |s| s.chat.profile = Some(("eng".into(), 1)),
        ] {
            alter(&mut s);
            assert!(s.composer_profile_query("eng").is_none());
            s = selected();
        }
    }
}
