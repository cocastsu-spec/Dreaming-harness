//! A failed turn can have side effects even if its delivery is uncertain.
//! Offer an explicit draft, never resend, clone a session or inherit edits.
use super::*;

impl Chat {
    fn source_request(&self) -> Option<(&Thread, &str)> {
        let thread = self.thread()?;
        if !self.open
            || thread.archived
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
            && self.error.is_none()
            && self.relay_retry.is_none()
            && !self.held_new()
            && self.retry.is_none()
            && self.drafts.get(&None).is_none_or(String::is_empty)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn draft_last_request(&mut self, w: &Workspace, id: Option<&str>) -> bool {
        if !self.draft_free()
            || self.selected.as_deref() != id
            || w.project_id.is_empty()
            || self
                .snapshot
                .as_ref()
                .is_none_or(|s| s.project_id != w.project_id)
        {
            return false;
        }
        let Some((thread, text)) = self.source_request() else {
            return false;
        };
        let request = text.to_owned();
        let provider = thread.provider.clone();
        // Only a same-project, same-direct-provider list can prefill an
        // explicit model. Neither the failed turn nor the CLI's reported
        // effective model is evidence of current availability. The owner
        // must still confirm; Cockpit always needs a fresh selection.
        let review =
            thread.cockpit_pin.is_none() && (thread.model.is_some() || thread.effort.is_some());
        let listed = self.listed_request(w, thread).then(|| {
            (
                thread.model.clone().unwrap_or_default(),
                thread.effort.clone().unwrap_or_default(),
            )
        });
        self.route = thread
            .cockpit_pin
            .as_ref()
            .and_then(|pin| pin["instanceId"].as_str())
            .map(str::to_owned);
        self.provider = provider;
        self.review_settings = review;
        if let Some((model, effort)) = listed {
            self.model = model;
            self.effort = effort;
        } else {
            self.model.clear();
            self.effort.clear();
            self.local = Local::default();
        }
        self.choice = Choice::Read;
        self.profile = None;
        self.draft_positions.remove(&None);
        self.drafts.insert(None, request);
        true
    }

    fn can_confirm_settings(&self, w: &Workspace) -> bool {
        self.open
            && self.selected.is_none()
            && self.review_settings
            && self.error.is_none()
            && self.retry.is_none()
            && self.relay_retry.is_none()
            && matches!(self.provider.as_str(), "codex" | "claude")
            && self.snapshot.as_ref().is_some_and(|s| {
                s.providers
                    .iter()
                    .filter(|p| p.provider == self.provider)
                    .count()
                    == 1
            })
            && self.destination_ready(w)
            && route_valid(self, w)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn confirm_settings(&mut self, w: &Workspace) -> bool {
        if !self.can_confirm_settings(w) {
            return false;
        }
        self.review_settings = false;
        true
    }
}

pub(super) fn settings(chat: &Chat, w: &Workspace) -> Html {
    html! {
        @if chat.review_settings && chat.selected.is_none() {
            div.title.run-controls {
                small #request-settings role="status" {
                    "The earlier request used custom settings. Review the model and effort. Blank fields use provider defaults."
                }
                button type="button" data-action="chat.confirm-settings" aria-describedby="request-settings"
                    disabled[!chat.can_confirm_settings(w)] { "Confirm settings" }
            }
        }
    }
}

pub(super) fn terminal(chat: &Chat) -> Html {
    html! {
        @if let Some((thread,_)) = chat.source_request() {
            section.request-recovery aria-label="Recover last request" {
                @if chat.held_new() || chat.drafts.get(&None).is_some_and(|s|!s.is_empty()) {
                    small { "New chat already has a draft. Save or clear it before copying this request." }
                } @else if !chat.draft_free() {
                    small { "Waiting for delivery confirmation. Check chat history before retrying." }
                } @else {
                    small #reuse-note role="status" {
                        @if thread.mode == "workspace-write" { "Check changed files first. " }
                        @else if thread.mode == "read-only" && thread.provider == "codex"
                            && thread.cockpit_pin.is_none() {
                            "If you individually approved any actions, they may have taken effect. Check prior results and changed files before sending again. "
                        }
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

    fn workspace() -> Workspace {
        Workspace {
            project_id: "p".into(),
            ..Default::default()
        }
    }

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

    const READ_ONLY_ADVISORY: &str = "If you individually approved any actions, they may have taken effect. Check prior results and changed files before sending again.";

    #[test]
    fn direct_read_only_terminal_recovery_warns_about_possible_prior_effects() {
        for status in ["failed", "interrupted"] {
            let mut c = terminal_turn();
            let t = &mut c.snapshot.as_mut().unwrap().threads[0];
            t.mode = "read-only".into();
            t.profile = None;
            t.status = status.into();
            let html = terminal(&c).into_string();
            assert!(html.contains(READ_ONLY_ADVISORY), "{status}");
            assert!(html.contains("Copy only your last message. No history, edit access or automatic send."));
            assert!(html.contains("data-action=\"chat.reuse\""));
            assert!(!html.contains("disabled"));
            assert!(!html.contains("Check changed files first."));
        }
    }

    #[test]
    fn terminal_effects_advisory_stays_with_eligible_direct_read_only_recovery() {
        for case in [
            "workspace-write", "claude", "cockpit", "supervisor", "archived", "running",
            "approval", "completed", "unknown", "stopping", "closed", "selected draft",
            "new draft", "pending", "error", "retry", "relay retry", "no user message",
        ] {
            let mut c = terminal_turn();
            let t = &mut c.snapshot.as_mut().unwrap().threads[0];
            t.mode = "read-only".into();
            t.profile = None;
            match case {
                "workspace-write" => t.mode = "workspace-write".into(),
                "claude" => t.provider = "claude".into(),
                "cockpit" => t.cockpit_pin = Some(json!({"instanceId":"pool"})),
                "supervisor" => t.supervisor_for = Some("mission".into()),
                "archived" => t.archived = true,
                "running" | "approval" | "completed" | "unknown" => t.status = case.into(),
                "stopping" => t.stopping = true,
                "closed" => c.open = false,
                "selected draft" => { c.drafts.insert(c.selected.clone(), "unsent".into()); }
                "new draft" => { c.drafts.insert(None, "unsent".into()); }
                "pending" => c.pending = true,
                "error" => c.error = Some("uncertain".into()),
                "retry" => c.retry = Some(json!({"requestId":"in-doubt"})),
                "relay retry" => c.relay_retry = Some(json!({})),
                "no user message" => t.messages.clear(),
                _ => unreachable!(),
            }
            let html = terminal(&c).into_string();
            assert!(!html.contains(READ_ONLY_ADVISORY), "{case}");
            match case {
                "workspace-write" => assert!(html.contains("Check changed files first.")),
                "claude" | "cockpit" => assert!(html.contains("Copy only your last message.")),
                "new draft" => {
                    assert!(html.contains("New chat already has a draft."));
                    assert!(html.contains("disabled"));
                }
                "pending" | "error" | "retry" | "relay retry" => {
                    assert!(html.contains("Waiting for delivery confirmation."));
                    assert!(html.contains("disabled"));
                }
                _ => assert!(!html.contains("data-action=\"chat.reuse\""), "{case}"),
            }
        }
    }

    #[test]
    fn custom_direct_request_cannot_be_sent_with_unconfirmed_defaults() {
        let mut c = terminal_turn();
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.model = Some("requested".into());
        t.effort = Some("high".into());
        assert!(!c.draft_last_request(&Workspace::default(), Some("failed")));
        assert!(!c.draft_last_request(&workspace(), Some("stale")));
        assert!(c.drafts.is_empty() && !c.review_settings);
        assert_eq!(
            (&*c.provider, &*c.model, &*c.effort),
            ("claude", "old model", "high")
        );
        assert!(c.draft_last_request(&workspace(), Some("failed")));
        c.selected = None;
        let w = Workspace {
            project_id: "p".into(),
            ..Default::default()
        };
        assert!(
            c.command(&w, "chat.send", "copied", "unexpected").is_none(),
            "missing explicit model silently became a sendable CLI default"
        );
        assert!(c.retry.is_none());
        assert!(!c.confirm_settings(&Workspace::default()));
        assert!(c.confirm_settings(&w));
        assert!(c.retry.is_none());
        let body = c.command(&w, "chat.send", "copied", "fresh").unwrap();
        assert_eq!(
            body,
            json!({"projectId":"p","provider":"codex","requestId":"fresh","prompt":"copied"})
        );
    }

    #[test]
    fn only_same_project_available_direct_pair_can_be_prefilled() {
        for case in 0..6 {
            let mut c = terminal_turn();
            let mut w = workspace();
            c.provider = "codex".into();
            c.route = None;
            c.profile = None;
            c.selected = None;
            let listed = json!({"projectId":"p","revision":0,"localCodex":{"source":"codex-app-server","status":"available","observedAtMs":1,"models":[{"id":"requested","displayName":"Listed","reasoning":["low","high"],"defaultReasoning":"low"}]}});
            assert!(c.accept_local(1, "p", 0, &listed));
            c.selected = Some("failed".into());
            let s = c.snapshot.as_mut().unwrap();
            let t = &mut s.threads[0];
            t.model = Some("requested".into());
            t.effort = Some("high".into());
            match case {
                1 => w.revision = 1,
                2 => t.effort = Some("xhigh".into()),
                3 => c.provider = "claude".into(),
                4 => s.providers[0].available = false,
                5 => t.model = Some("not-listed".into()),
                _ => {}
            }
            assert!(c.draft_last_request(&w, Some("failed")));
            c.selected = None;
            let expected = if case == 0 {
                ("requested", "high")
            } else {
                ("", "")
            };
            assert_eq!((c.model.as_str(), c.effort.as_str()), expected);
            assert!(!c.can_send(&w));
            assert_eq!(c.confirm_settings(&w), case != 4);
            assert_eq!(c.can_send(&w), case != 4);
            assert!(c.retry.is_none() && c.profile.is_none());
        }
    }

    #[test]
    fn fresh_draft_keeps_only_last_user_text_and_recipient() {
        let mut c = terminal_turn();
        assert!(terminal(&c)
            .into_string()
            .contains("Check changed files first"));
        assert!(!c.draft_last_request(&workspace(), Some("stale")));
        assert!(c.draft_last_request(&workspace(), Some("failed")));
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
        assert!(!c.draft_last_request(&workspace(), Some("failed")));
        assert_eq!(c.drafts[&None], "new text");
        c.drafts.clear();
        c.drafts
            .insert(c.selected.clone(), "typed meanwhile".into());
        assert!(!c.draft_last_request(&workspace(), Some("failed")));
        c.drafts.clear();
        c.retry = Some(json!({"requestId":"in-doubt"}));
        assert!(!c.draft_last_request(&workspace(), Some("failed")));
        c.retry = None;
        for state in ["approval", "running", "completed", "unknown"] {
            c.snapshot.as_mut().unwrap().threads[0].status = state.into();
            assert!(!c.draft_last_request(&workspace(), Some("failed")));
        }
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.status = "interrupted".into();
        t.cockpit_pin = Some(json!({"instanceId":"original pool"}));
        assert!(c.draft_last_request(&workspace(), Some("failed")));
        c.selected = None;
        assert_eq!(c.route.as_deref(), Some("original pool"));
        assert!(c.model.is_empty() && c.effort.is_empty());
        assert!(c
            .command(&Workspace::default(), "chat.send", "test", "x")
            .is_none());
    }
}
