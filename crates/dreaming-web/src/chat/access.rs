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

impl Chat {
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
                            self.profile_pin().is_some()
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
                button #chat-access type="button" data-action="chat.refresh" disabled[chat.pending] { "Check access" }
            } @else {
                small { "Editing is available only in the desktop app. Open this project there to continue." }
            }
            @if writing && local {
                small.access-note {
                    @if enabled {
                        "Codex can run commands and edit this project without further prompts. It can read files accessible to your account. Tool network access is off."
                    } @else {
                        "No current edit grant. This conversation won't switch modes automatically."
                    }
                }
                @if chat.profile_pin().is_some() && chat.pinned(w).is_none() {
                    small.warning {
                        @if t.is_some() { "This chat keeps its earlier profile version. Start a new chat for current settings." }
                        @else { "Profile changed. Choose a current version before sending." }
                    }
                }
            }
        }
    }
}

pub(super) fn receipt(t: &Thread) -> Html {
    html! {
        @if let Some(pin)=&t.profile {
            details.identities {
                summary { (pin["name"].as_str().unwrap_or("Coding profile")) " · v" (pin["version"].as_u64().unwrap_or_default()) }
                p { "Profile " code { (pin["id"].as_str().unwrap_or("Unknown")) } }
                p { "Context " @if pin["sent"]==true { "sent to the CLI" } @else { "not confirmed" } }
                @if let (Some(loaded), Some(omitted)) = (pin["loadedSkills"].as_u64(), pin["omittedOptional"].as_u64()) {
                    p { "Skills prepared: " (loaded) " · Optional omitted: " (omitted) }
                }
                @for (key,label) in [("requested","Requested"), ("effective","Effective")] {
                    @if let Some(grants) = pin[key].as_array() {
                        p { (label) " grants " code { (json!(grants)) } }
                    }
                }
                @if let Some(digest)=pin["manifestDigest"].as_str() {
                    p { "Manifest digest " code { (digest) } }
                }
            }
        }
    }
}
