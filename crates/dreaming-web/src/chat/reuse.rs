//! A failed turn can have side effects even if its delivery is uncertain.
//! Offer an explicit draft, never resend, clone a session or inherit edits.
use super::*;

pub(super) fn owner_request_index<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    // Invalid optional metadata withholds recovery, not the transcript.
    let raw = <Option<Value> as serde::Deserialize>::deserialize(d)?;
    Ok(raw.as_ref().and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (*n as usize) < dreaming_ui_contract::fork_draft::MAX_PROVENANCE_ROWS))
}

fn action_id(w: &Workspace, thread: &Thread, index: u32) -> String {
    // Canonical tuple, not a delimiter-based label. Legacy turn IDs can
    // repeat in another accepted thread or project; a detached old button
    // never acquires the destination that the current renderer now shows.
    serde_json::to_string(&(&w.project_id, &thread.id, &thread.turn_id, index))
        .expect("strings and bounded index serialize")
}

impl Chat {
    fn source_request(&self, w: &Workspace) -> Option<(&Thread, &str, u32)> {
        let snapshot = self.snapshot.as_ref()?;
        let thread = self.thread()?;
        if !self.open
            || w.project_id.is_empty()
            || snapshot.project_id != w.project_id
            || thread.id.is_empty()
            || thread.turn_id.is_empty()
            || snapshot.threads.iter().filter(|t| t.id == thread.id).count() != 1
            || snapshot.threads.iter().filter(|t| t.turn_id == thread.turn_id).count() != 1
            || thread.archived
            || thread.approval.is_some()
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
        // The index refers to the full transcript after validated prefix
        // restoration. A stale/mismatched role or older owner row is no proof.
        let index = thread.owner_request_draft_v1?;
        if thread.messages.len() > dreaming_ui_contract::fork_draft::MAX_PROVENANCE_ROWS
            || thread.messages.iter().any(|m| !matches!(m.role.as_str(),
                "user" | "assistant" | "tool" | "context" | "system"))
            || thread.messages.iter().rposition(|m| m.role == "user") != Some(index as usize)
        {
            return None;
        }
        let text = &thread.messages.get(index as usize)?.text;
        if text.trim().is_empty() || text.len() > 64 * 1024 || text.contains('\0') {
            return None;
        }
        Some((thread, text, index))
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
            || w.project_id.is_empty()
            || self
                .snapshot
                .as_ref()
                .is_none_or(|s| s.project_id != w.project_id)
        {
            return false;
        }
        let Some((thread, text, index)) = self.source_request(w) else {
            return false;
        };
        if Some(action_id(w,thread,index).as_str()) != id {
            return false;
        }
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

pub(super) fn terminal(chat: &Chat, w: &Workspace) -> Html {
    html! {
        @if let Some((thread,_,index)) = chat.source_request(w) {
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
                    button data-action="chat.reuse" data-id=(action_id(w,thread,index)) disabled[!chat.draft_free()] {
                        "Draft with " @if thread.cockpit_pin.is_some() { "Cockpit" } @else { (name(&thread.provider)) }
                    }
                }
            }
        } @else {
            div.title.run-controls {
                small {
                    "This session cannot continue."
                    @if chat.thread().is_some_and(|t| matches!(t.status.as_str(),"failed"|"interrupted")) {
                        " The last owner request was not verified for automatic draft recovery. History is still available."
                    }
                }
                button data-action="chat.new" { "New chat" }
            }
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
                    "turnId":"turn-2","status":"failed","stopping":false,"mode":"workspace-write","ownerRequestDraftV1":1,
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
            let html = terminal(&c,&workspace()).into_string();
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
            let html = terminal(&c,&workspace()).into_string();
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
        assert!(!c.draft_last_request(&Workspace::default(), Some(r#"["p","failed","turn-2",1]"#)));
        assert!(!c.draft_last_request(&workspace(), Some("stale")));
        assert!(c.drafts.is_empty() && !c.review_settings);
        assert_eq!(
            (&*c.provider, &*c.model, &*c.effort),
            ("claude", "old model", "high")
        );
        assert!(c.draft_last_request(&workspace(), Some(r#"["p","failed","turn-2",1]"#)));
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
            assert!(c.draft_last_request(&w, Some(r#"["p","failed","turn-2",1]"#)));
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
        assert!(terminal(&c,&workspace())
            .into_string()
            .contains("Check changed files first"));
        assert!(!c.draft_last_request(&workspace(), Some("stale")));
        assert!(c.draft_last_request(&workspace(), Some(r#"["p","failed","turn-2",1]"#)));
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
        assert!(!c.draft_last_request(&workspace(), Some(r#"["p","failed","turn-2",1]"#)));
        assert_eq!(c.drafts[&None], "new text");
        c.drafts.clear();
        c.drafts
            .insert(c.selected.clone(), "typed meanwhile".into());
        assert!(!c.draft_last_request(&workspace(), Some(r#"["p","failed","turn-2",1]"#)));
        c.drafts.clear();
        c.retry = Some(json!({"requestId":"in-doubt"}));
        assert!(!c.draft_last_request(&workspace(), Some(r#"["p","failed","turn-2",1]"#)));
        c.retry = None;
        for state in ["approval", "running", "completed", "unknown"] {
            c.snapshot.as_mut().unwrap().threads[0].status = state.into();
            assert!(!c.draft_last_request(&workspace(), Some(r#"["p","failed","turn-2",1]"#)));
        }
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.status = "interrupted".into();
        t.cockpit_pin = Some(json!({"instanceId":"original pool"}));
        assert!(c.draft_last_request(&workspace(), Some(r#"["p","failed","turn-2",1]"#)));
        c.selected = None;
        assert_eq!(c.route.as_deref(), Some("original pool"));
        assert!(c.model.is_empty() && c.effort.is_empty());
        assert!(c
            .command(&Workspace::default(), "chat.send", "test", "x")
            .is_none());
    }
    #[test]
    fn absent_malformed_or_out_of_range_owner_request_marker_keeps_history() {
        for mark in [Value::Null, json!(false), json!(true), json!("1"), json!(-1),json!(1.25),
            json!({"index":1}),json!([1]),json!(4096),json!(u64::MAX)]
        {
            let row: Thread = serde_json::from_value(json!({
                "id":"fixture","turnId":"fixture-turn","title":"Old row","provider":"codex",
                "status":"failed","stopping":false,"ownerRequestDraftV1":mark,
                "messages":[{"role":"user","text":"kept"}]
            })).unwrap();
            assert_eq!(row.owner_request_draft_v1,None);
            assert_eq!(row.messages[0].text.as_str(),"kept");
        }
        let row: Thread = serde_json::from_value(json!({
            "id":"fixture","turnId":"fixture-turn","title":"Old row","provider":"codex",
            "status":"failed","stopping":false,"messages":[{"role":"user","text":"kept"}]
        })).unwrap();
        assert_eq!(row.owner_request_draft_v1,None);
    }

    #[test]
    fn owner_recovery_rechecks_exact_turn_row_and_project_before_copying() {
        for case in ["legacy","older row","role mismatch","peer turn","unknown role",
            "duplicate thread","duplicate turn","foreign project","unconfirmed"]
        {
            let mut c = terminal_turn();
            let mut w = workspace();
            match case {
                "legacy" => c.snapshot.as_mut().unwrap().threads[0].owner_request_draft_v1=None,
                "older row" => c.snapshot.as_mut().unwrap().threads[0].owner_request_draft_v1=Some(0),
                "role mismatch" => c.snapshot.as_mut().unwrap().threads[0].owner_request_draft_v1=Some(2),
                "peer turn" | "unknown role" => {
                    let role=if case=="peer turn" {"peer"} else {"future"};
                    c.snapshot.as_mut().unwrap().threads[0].messages.push(
                        serde_json::from_value(json!({"role":role,"text":"not owner"})).unwrap());
                }
                "duplicate thread" | "duplicate turn" => {
                    let row: Thread = serde_json::from_value(json!({
                        "id": if case=="duplicate thread" {"failed"} else {"other"},
                        "turnId": if case=="duplicate turn" {"turn-2"} else {"other-turn"},
                        "provider":"claude","title":"Other","status":"failed","stopping":false,"messages":[]
                    })).unwrap();
                    c.snapshot.as_mut().unwrap().threads.push(row);
                }
                "foreign project" => w.project_id = "foreign".into(),
                "unconfirmed" => c.retry = Some(json!({"requestId":"held"})),
                _ => unreachable!(),
            }
            let html=terminal(&c,&w).into_string();
            assert!(html.contains("New chat") || html.contains("already has a draft"),"{case}");
            if case != "unconfirmed" {
                assert!(!html.contains("data-action=\"chat.reuse\""),"{case}");
                assert!(html.contains("History is still available."),"{case}");
            }
            assert!(!c.draft_last_request(&w,Some(r#"["p","failed","turn-2",1]"#)),"{case}");
            assert!(c.drafts.is_empty(),"{case}");
        }
        let mut c = terminal_turn();
        let t=&mut c.snapshot.as_mut().unwrap().threads[0];
        t.turn_id="later-turn".into();
        assert!(!c.draft_last_request(&workspace(),Some(r#"["p","failed","turn-2",1]"#)));
        assert!(!c.draft_last_request(&workspace(),Some(r#"["p","failed","later-turn",0]"#)));
        assert!(c.draft_last_request(&workspace(),Some(r#"["p","failed","later-turn",1]"#)));
        assert_eq!(c.drafts[&None],"\n  fix <code> β\n");
        assert!(c.retry.is_none() && c.profile.is_none() && c.choice==Choice::Read);
    }

    #[test]
    fn stale_owner_recovery_button_never_retargets_another_thread_or_project() {
        let w=workspace();
        let origin=terminal_turn();
        let old=action_id(&w,origin.thread().unwrap(),1);
        assert_eq!(old,r#"["p","failed","turn-2",1]"#);

        // Distinct current chat with the same legacy turn ID and same index.
        let mut other=terminal_turn();
        let target=&mut other.snapshot.as_mut().unwrap().threads[0];
        target.id="second:chat".into();
        target.messages[1].text="other owner's request".to_owned().into();
        other.selected=Some("second:chat".into());
        assert!(!other.draft_last_request(&w,Some(&old)));
        assert!(other.drafts.is_empty());
        let current=action_id(&w,other.thread().unwrap(),1);
        assert_ne!(current,old);
        assert!(other.draft_last_request(&w,Some(&current)));
        assert_eq!(other.drafts[&None],"other owner's request");

        // A different accepted project reuses both local identifiers.
        let mut w2=workspace();
        w2.project_id="project:β".into();
        let mut other=terminal_turn();
        other.snapshot.as_mut().unwrap().project_id=w2.project_id.clone();
        other.snapshot.as_mut().unwrap().threads[0].messages[1].text="distinct project".to_owned().into();
        assert!(!other.draft_last_request(&w2,Some(&old)));
        assert!(other.drafts.is_empty());
        let current=action_id(&w2,other.thread().unwrap(),1);
        assert_ne!(current,old);
        assert!(other.draft_last_request(&w2,Some(&current)));
        assert_eq!(other.drafts[&None],"distinct project");
    }

    #[test]
    fn compact_owner_marker_recovery_uses_restored_rows_and_never_old_proof() {
        let w = workspace();
        let mut c = terminal_turn();
        let t = c.thread().unwrap();
        let wire = json!({
            "projectId":w.project_id,
            "workspaceWriteAvailable":true,
            "providers":[{"provider":"codex","available":true,"detail":"Available"}],
            "threads":[{
                "id":t.id,"title":t.title,"provider":t.provider,"turnId":t.turn_id,
                "status":t.status,"stopping":t.stopping,"mode":t.mode,"profile":t.profile,
                "messages":t.messages.iter().map(|m|
                    json!({"role":m.role,"text":m.text.as_str()})).collect::<Vec<_>>()
            }]
        });
        let row_count = t.messages.len();
        let frame = |reused, marker: Option<Value>| -> Snapshot {
            let mut raw = wire.clone();
            raw["messagePrefix"] = json!({
                "id":format!("sha256:{}", "a".repeat(64)),
                "counts":[row_count],"reused":reused
            });
            if reused {
                raw["threads"][0]["messages"] = json!([]);
            }
            if let Some(marker) = marker {
                raw["threads"][0]["ownerRequestDraftV1"] = marker;
            }
            serde_json::from_value(raw).unwrap()
        };
        let accept = |c: &mut Chat, mut next: Snapshot| {
            assert!(next.restore_prefix(c.snapshot.as_ref()));
            next.local = true; // model the already authenticated desktop read
            c.replace_snapshot(next).unwrap()
        };
        let mut full = frame(false, Some(json!(1)));
        assert!(full.restore_prefix(None));
        full.local = true;
        let _ = c.replace_snapshot(full);
        let history = c.thread().unwrap().messages.clone();
        let token = action_id(&w, c.thread().unwrap(), 1);
        assert!(terminal(&c,&w).into_string().contains("data-action=\"chat.reuse\""));

        // Readbacks and rejected recovery must not consume any unsent text.
        let other = Some("unrelated draft".into());
        c.drafts.insert(other.clone(), " untouched Việt 🦀 ".into());
        c.draft_positions.insert(other, (2,6,"backward".into()));
        let drafts = c.drafts.clone();
        let positions = c.draft_positions.clone();
        let profile = c.profile.clone();
        let route = c.route.clone();
        let choice = c.choice;
        let unchanged = |c: &Chat| {
            assert_eq!(c.selected.as_deref(), Some("failed"));
            let t = c.thread().unwrap();
            assert_eq!((t.id.as_str(), t.turn_id.as_str(), t.status.as_str()),
                ("failed","turn-2","failed"));
            assert!(t.messages == history);
            assert!(t.messages.iter().zip(&history).all(|(a,b)| Rc::ptr_eq(&a.text,&b.text)));
            assert_eq!(c.drafts,drafts);
            assert_eq!(c.draft_positions,positions);
            assert_eq!(c.profile,profile);
            assert_eq!(c.route,route);
            assert!(c.choice == choice && !c.pending && c.retry.is_none() && c.relay_retry.is_none());
        };
        for (label, marker, expected, offered) in [
            ("positive",Some(json!(1)),Some(1),true),
            ("missing",None,None,false),
            ("older user",Some(json!(0)),Some(0),false),
            ("assistant index",Some(json!(2)),Some(2),false),
            ("malformed",Some(json!("1")),None,false),
            ("fresh positive",Some(json!(1)),Some(1),true),
        ] {
            let next = frame(true, marker);
            assert!(next.threads[0].messages.is_empty(), "{label}: compact wire");
            let _ = accept(&mut c, next);
            assert_eq!(c.thread().unwrap().owner_request_draft_v1, expected, "{label}");
            let markup = terminal(&c,&w).into_string();
            assert_eq!(markup.contains("data-action=\"chat.reuse\""), offered, "{label}");
            if !offered {
                assert!(markup.contains("History is still available."), "{label}");
                assert!(!c.draft_last_request(&w,Some(&token)), "{label}");
            }
            unchanged(&c);
        }
        // Only an explicit action on the currently accepted positive marker
        // copies the exact raw final owner row from the restored transcript.
        assert!(c.draft_last_request(&w,Some(&token)));
        let mut expected_drafts = drafts;
        expected_drafts.insert(None, history[1].text.as_str().to_owned());
        assert_eq!(c.drafts,expected_drafts);
        assert_eq!(c.draft_positions,positions);
        assert!(c.choice == Choice::Read && c.profile.is_none() && c.route.is_none());
        assert!(c.model.is_empty() && c.effort.is_empty());
        assert!(!c.pending && c.retry.is_none() && c.relay_retry.is_none());
        assert!(c.thread().unwrap().messages == history);

        // Incoming proof withdrawal cannot erase or rewrite that now-local
        // draft, or make the old control able to copy a second time.
        let _ = accept(&mut c, frame(true,None));
        assert!(!terminal(&c,&w).into_string().contains("data-action=\"chat.reuse\""));
        assert!(!c.draft_last_request(&w,Some(&token)));
        assert_eq!(c.drafts,expected_drafts);
        assert_eq!(c.draft_positions,positions);
        assert!(c.thread().unwrap().messages == history);
        assert!(!c.pending && c.retry.is_none() && c.relay_retry.is_none());
    }

}
