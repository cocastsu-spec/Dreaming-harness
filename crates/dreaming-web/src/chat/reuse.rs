//! A failed turn can have side effects even if its delivery is uncertain.
//! Offer an explicit draft, never resend, clone a session or inherit edits.
use super::*;

impl Chat {
    fn source_request(&self) -> Option<(&Thread, &str)> {
        let thread = self.thread()?;
        if !self.open
            || !matches!(thread.status.as_str(), "failed" | "interrupted")
            || thread.stopping
            || !matches!(thread.provider.as_str(), "codex" | "claude")
            || self
                .drafts
                .get(&self.selected)
                .is_some_and(|s| !s.is_empty())
        {
            return None;
        }
        if let Some(pin) = &thread.cockpit_pin {
            if thread.provider != "codex" || pin["instanceId"].as_str().is_none_or(str::is_empty) {
                return None;
            }
        }
        let text = &thread
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "user")?
            .text;
        if text.trim().is_empty() || text.len() > 64 * 1024 || text.contains('\0') {
            return None;
        }
        Some((thread, text))
    }

    fn draft_free(&self) -> bool {
        !self.pending
            && !self.held_new()
            && self.retry.is_none()
            && self.drafts.get(&None).is_none_or(String::is_empty)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn draft_last_request(&mut self, id: Option<&str>) -> bool {
        if !self.draft_free() || self.selected.as_deref() != id {
            return false;
        }
        let Some((thread, text)) = self.source_request() else {
            return false;
        };
        let request = text.to_owned();
        let provider = thread.provider.clone();
        // Keep the recipient, not a stale model or implied edit authority.
        // A routed draft needs another explicit model choice before any send.
        self.route = thread
            .cockpit_pin
            .as_ref()
            .and_then(|pin| pin["instanceId"].as_str())
            .map(str::to_owned);
        self.provider = provider;
        self.model.clear();
        self.effort.clear();
        self.local = Local::default();
        self.choice = Choice::Read;
        self.profile = None;
        self.draft_positions.remove(&None);
        self.drafts.insert(None, request);
        true
    }
}

pub(super) fn terminal(chat: &Chat) -> Html {
    html! {
        @if let Some((thread,_)) = chat.source_request() {
            section.request-recovery aria-label="Recover last request" {
                @if chat.held_new() || chat.drafts.get(&None).is_some_and(|s|!s.is_empty()) {
                    small { "New chat already has a draft. Save or clear it before copying this request." }
                } @else if chat.retry.is_some() || chat.pending {
                    small { "Waiting for delivery confirmation. Check chat history before retrying." }
                } @else {
                    small {
                        @if thread.mode == "workspace-write" { "Check changed files first. " }
                        "Copy only your last message. No history, edit access or automatic send."
                    }
                }
                div.title.run-controls {
                    button data-action="chat.new" { "New chat" }
                    button data-action="chat.reuse" data-id=(thread.id) disabled[!chat.draft_free()] {
                        "Draft with " @if thread.cockpit_pin.is_some() { "Cockpit" } @else { (name(&thread.provider)) }
                    }
                }
            }
        } @else {
            div.title.run-controls { small { "This session cannot continue." } button data-action="chat.new" { "New chat" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal_turn() -> Chat {
        Chat {
            open: true,
            selected: Some("failed".into()),
            provider: "claude".into(),
            model: "old model".into(),
            effort: "high".into(),
            route: Some("wrong route".into()),
            choice: Choice::Edit,
            profile: Some(("engineer".into(), 1)),
            local: Local::loading(1),
            snapshot: Some(serde_json::from_value(json!({
                "projectId":"p", "providers":[{"provider":"codex","available":true,"detail":"Available"}],
                "threads":[{"id":"failed","title":"original question","provider":"codex",
                    "turnId":"turn-2","status":"failed","stopping":false,"mode":"workspace-write",
                    "profile":{"id":"engineer","version":1},
                    "messages":[{"role":"user","text":"original question"},
                                {"role":"user","text":"\n  fix <code> β\n"},
                                {"role":"assistant","text":"not a prompt"},
                                {"role":"system","text":"not a request"}]}]
            })).unwrap()),
            ..Default::default()
        }
    }

    #[test]
    fn fresh_draft_keeps_only_last_user_text_and_recipient() {
        let mut c = terminal_turn();
        assert!(terminal(&c)
            .into_string()
            .contains("Check changed files first"));
        assert!(!c.draft_last_request(Some("stale")));
        assert!(c.draft_last_request(Some("failed")));
        assert!(c.retry.is_none() && !c.pending && c.local.pending.is_none());
        c.selected = None;
        let w = Workspace {
            project_id: "p".into(),
            ..Default::default()
        };
        assert_eq!(c.drafts[&None], "\n  fix <code> β\n");
        assert!(c.profile.is_none() && c.choice == Choice::Read);
        let body = c
            .command(&w, "chat.send", "\n  fix <code> β\n", "fresh")
            .unwrap();
        assert_eq!(
            body,
            json!({"projectId":"p","provider":"codex","prompt":"\n  fix <code> β\n","requestId":"fresh"})
        );
    }

    #[test]
    fn no_overwrite_resume_or_surprise_route_on_recovery() {
        let mut c = terminal_turn();
        c.drafts.insert(None, "new text".into());
        assert!(!c.draft_last_request(Some("failed")));
        assert_eq!(c.drafts[&None], "new text");
        c.drafts.clear();
        c.drafts
            .insert(c.selected.clone(), "typed meanwhile".into());
        assert!(!c.draft_last_request(Some("failed")));
        c.drafts.clear();
        c.retry = Some(json!({"requestId":"in-doubt"}));
        assert!(!c.draft_last_request(Some("failed")));
        c.retry = None;
        for state in ["approval", "running", "completed", "unknown"] {
            c.snapshot.as_mut().unwrap().threads[0].status = state.into();
            assert!(!c.draft_last_request(Some("failed")));
        }
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.status = "interrupted".into();
        t.cockpit_pin = Some(json!({"instanceId":"original pool"}));
        assert!(c.draft_last_request(Some("failed")));
        c.selected = None;
        assert_eq!(c.route.as_deref(), Some("original pool"));
        assert!(c.model.is_empty() && c.effort.is_empty());
        assert!(c
            .command(&Workspace::default(), "chat.send", "test", "x")
            .is_none());
    }
}
