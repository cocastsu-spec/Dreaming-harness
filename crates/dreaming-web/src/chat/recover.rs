//! Copy an *unsent* follow-up into a fresh, read-only draft, never to the
//! provider New chat last happened to use. No old session, grant or retry.
use super::*;

struct Destination<'a> {
    thread: &'a Thread,
    route: Option<&'a str>,
}

const UNAVAILABLE: &str =
    "Original destination unavailable. Refresh or choose where to paste this draft in New chat.";

fn valid(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && !value.chars().any(char::is_control)
        && approval::visible(value) == value
}

impl Chat {
    // A completed thread cannot change its pin. Offer a *new* destination
    // only on the same currently admitted router, never a direct fallback.
    // This is a UI veto, not permission to send or a new grant.
    pub(super) fn withdrawn_pin(&self, w: &Workspace) -> bool {
        let (Some(s), Some(t), Some(r)) = (&self.snapshot, self.thread(), &w.router) else {
            return false;
        };
        let (Some(pin), Some(model)) = (&t.cockpit_pin, &t.model) else {
            return false;
        };
        self.open
            && !s.local
            && !w.project_id.is_empty()
            && s.project_id == w.project_id
            && t.status == "completed"
            && t.mode == "read-only"
            && t.provider == "codex"
            && !t.stopping
            && t.approval.is_none()
            && t.profile.is_none()
            && !t.id.is_empty()
            && !t.turn_id.is_empty()
            && s.threads
                .iter()
                .filter(|row| row.turn_id == t.turn_id)
                .count()
                == 1
            && s.threads.iter().filter(|row| row.id == t.id).count() == 1
            && pin["execution"] == "native_codex"
            && pin["instanceId"].as_str().is_some_and(valid)
            && pin["instanceId"] == r["instanceId"]
            && pin["requested"] == *model
            && pin["effective"] == *model
            && pin.get("reasoning") == Some(&json!(t.effort))
            && pin["observedAt"].as_u64().is_some_and(|n| n > 0)
            && r["schemaVersion"] == 1
            && r["source"] == "cockpit-tools"
            && matches!(r["status"].as_str(), Some("available" | "partial"))
            && r["catalog"]["error"].is_null()
            && r["quota"]["error"].is_null()
            && route_models(w).any(|row| row["id"].as_str().is_some_and(valid))
            && !route_valid(self, w)
    }

    fn destination(&self, w: &Workspace) -> Result<Destination<'_>, &'static str> {
        if self.held_new() || self.drafts.get(&None).is_some_and(|s| !s.is_empty()) {
            return Err("New chat already has a draft. Review or clear it before copying.");
        }
        if self.confirm_provider {
            return Err("Choose a provider in New chat first, then return to copy this draft.");
        }
        if self.pending || self.retry.is_some() || self.relay_retry.is_some() {
            return Err("Check delivery of the earlier request before copying.");
        }
        let s = self.snapshot.as_ref().ok_or(UNAVAILABLE)?;
        let t = self.thread().ok_or(UNAVAILABLE)?;
        let mut providers = s.providers.iter().filter(|p| p.provider == t.provider);
        let withdrawn = self.withdrawn_pin(w);
        if !self.open
            || self.error.is_some()
            || s.project_id != w.project_id
            || w.project_id.is_empty()
            || t.stopping
            || t.approval.is_some()
            || !(matches!(t.status.as_str(), "interrupted" | "failed")
                || withdrawn
                || self.continuation_unavailable(w)
                || self.profile_block(w) == Some(access::Block::Archived) && t.model.is_some())
            || !matches!(t.provider.as_str(), "codex" | "claude")
            || !matches!(t.mode.as_str(), "read-only" | "workspace-write")
            || providers.next().is_none_or(|p| !p.available)
            || providers.next().is_some()
            || t.id.is_empty()
            || t.turn_id.is_empty()
            || s.threads.iter().filter(|row| row.id == t.id).count() != 1
            || t.model
                .as_ref()
                .is_some_and(|id| id.len() > 256 || id.starts_with('-') || !valid(id))
            || t.effort.as_deref().is_some_and(|e| {
                !matches!(
                    e,
                    "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                )
            })
        {
            return Err(UNAVAILABLE);
        }
        let route = if let Some(pin) = &t.cockpit_pin {
            let instance = pin["instanceId"]
                .as_str()
                .filter(|v| valid(v))
                .ok_or(UNAVAILABLE)?;
            let requested = t.model.as_deref().ok_or(UNAVAILABLE)?;
            if t.provider != "codex"
                || t.mode != "read-only"
                || t.profile.is_some()
                || pin["execution"] != "native_codex"
                || pin["requested"] != requested
                || pin["effective"] != requested
                || pin["reasoning"] != json!(t.effort)
                || !withdrawn && !route_valid(self, w)
            {
                return Err(UNAVAILABLE);
            }
            Some(instance)
        } else {
            None
        };
        Ok(Destination { thread: t, route })
    }

    pub(crate) fn can_recover(&self, w: &Workspace) -> bool {
        self.drafts
            .get(&self.selected)
            .is_some_and(|d| !d.is_empty() && (!d.trim().is_empty()
                || !self.withdrawn_pin(w) && !self.continuation_unavailable(w)))
            && self.destination(w).is_ok()
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn copy_to_new(&mut self, w: &Workspace, source: Option<&str>) -> bool {
        if source.is_none() || self.selected.as_deref() != source || self.withdrawn_pin(w) {
            return false;
        }
        self.copy_draft(w, false)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn copy_with_reselection(&mut self, w: &Workspace, turn: Option<&str>) -> bool {
        // A delayed click from the old turn must not act on a new turn of
        // the same thread, even if its model also vanished.
        if !self.withdrawn_pin(w)
            || self
                .thread()
                .is_none_or(|t| Some(t.turn_id.as_str()) != turn)
        {
            return false;
        }
        self.copy_draft(w, true)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn copy_draft(&mut self, w: &Workspace, reselect: bool) -> bool {
        let require_nonblank = reselect || self.continuation_unavailable(w);
        let Some(draft) = self
            .drafts
            .get(&self.selected)
            .filter(|d| !d.is_empty() && (!require_nonblank || !d.trim().is_empty()))
            .cloned()
        else {
            return false;
        };
        let Ok(Destination { thread, route }) = self.destination(w) else {
            return false;
        };
        let (provider, model, effort, route) = (
            thread.provider.clone(),
            thread.model.clone().unwrap_or_default(),
            thread.effort.clone().unwrap_or_default(),
            route.map(str::to_owned),
        );
        self.provider = provider;
        self.route = route;
        if reselect {
            self.model.clear();
            self.effort.clear();
        } else {
            self.model = model;
            self.effort = effort;
        }
        self.local = Local::default();
        self.profile = None;
        self.choice = Choice::Read;
        self.review_settings = false;
        self.drafts.insert(None, draft);
        self.draft_positions.remove(&None);
        if let Some(position) = self.draft_positions.get(&self.selected).cloned() {
            self.draft_positions.insert(None, position);
        }
        true
    }
}

pub(super) fn followup(chat: &Chat, w: &Workspace, t: &Thread) -> Html {
    html! {
        div #route-followup.title.run-controls {
            small #draft-recipient {
                @match chat.destination(w) {
                    Ok(_) => { "This chat’s model or effort is no longer listed. Copy only your draft, then choose a model on the same Cockpit. No history or automatic send." }
                    Err(why) => { (why) }
                }
            }
            button #copy-draft type="button" data-action="chat.reselect-route" data-id=(t.turn_id)
                aria-describedby="draft-recipient" disabled[!chat.can_recover(w)] { "Copy to new Cockpit chat" }
        }
    }
}

pub(super) fn view(chat: &Chat, w: &Workspace) -> Html {
    let can_copy = chat.can_recover(w);
    html! {
        div.title.run-controls {
            small #draft-recipient {
                @match chat.destination(w) {
                    Ok(Destination{thread,route})=>{
                        @if route.is_some() {"Cockpit · "}
                        (name(&thread.provider)) " · "
                        bdi { (thread.model.as_deref().unwrap_or("CLI default")) }
                        @if let Some(effort)=&thread.effort { " · " (effort) }
                        ". Read-only draft. No history, profile or automatic send."
                        @if can_copy && route.is_none() && thread.provider == "codex"
                            && matches!(thread.status.as_str(), "failed" | "interrupted") {
                            @if thread.mode == "workspace-write" {
                                " Check changed files first."
                            } @else if thread.mode == "read-only" {
                                " If you individually approved any actions, they may have taken effect. Check prior results and changed files before sending again."
                            }
                        }
                    }
                    Err(why)=>{ (why) }
                }
            }
            button #copy-draft type="button" data-action="chat.recover" data-id=(chat.selected.as_deref().unwrap_or_default())
                aria-describedby="draft-recipient" disabled[!can_copy] { "Copy to new chat" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Chat, Workspace) {
        let mut chat = Chat {
            open:true, selected:Some("t".into()), provider:"claude".into(), route:Some("unrelated".into()),
            model:"unrelated-model".into(), effort:"low".into(), choice:Choice::Edit, profile:Some(("wrong".into(),3)),
            snapshot:Some(serde_json::from_value(json!({
                "projectId":"p","providers":[{"provider":"codex","available":true,"detail":"local"}],
                "threads":[{"id":"t","turnId":"ended","title":"source","stopping":false,
                    "provider":"codex","model":"selected","effort":"high","status":"interrupted",
                    "messages":[],"mode":"workspace-write","profile":{"id":"engineer","version":1}}]
            })).unwrap()), ..Default::default()
        };
        chat.drafts.insert(chat.selected.clone(), "unsent".into());
        (
            chat,
            Workspace {
                project_id: "p".into(),
                ..Default::default()
            },
        )
    }

    #[test]
    fn continuation_unavailable_copies_only_current_unsent_draft_to_read_only_new_chat() {
        for mode in ["read-only", "workspace-write"] {
            let (mut c, w) = fixture();
            let t = &mut c.snapshot.as_mut().unwrap().threads[0];
            t.mode = mode.into();
            t.status = "completed".into();
            t.profile = None;
            t.continuation_unavailable_v1 = true;
            t.messages = serde_json::from_value(json!([{"role":"user","text":"old question"},
                {"role":"assistant","text":"old answer"}])).unwrap();
            c.drafts.insert(c.selected.clone(), "Unsent Việt β".into());
            c.draft_positions.insert(c.selected.clone(), (2, 7, "backward".into()));
            assert!(c.continuation_unavailable(&w));
            assert!(c.can_recover(&w));
            assert!(!c.can_send(&w));
            assert!(c.command(&w,"chat.send","Unsent Việt β","fresh").is_none());
            assert!(!c.copy_to_new(&w,Some("foreign")));
            for case in ["occupied","retry","relay-retry","pending","error","white","foreign-project"] {
                let mut current = Workspace { project_id:"p".into(), ..Default::default() };
                match case {
                    "occupied" => { c.drafts.insert(None, "Existing draft".into()); }
                    "retry" => c.retry=Some(json!({"requestId":"unknown"})),
                    "relay-retry" => c.relay_retry=Some(json!({})),
                    "pending" => c.pending=true,
                    "error" => c.error=Some("Delivery uncertain".into()),
                    "white" => { c.drafts.insert(c.selected.clone()," \t".into()); }
                    "foreign-project" => current.project_id="other".into(),
                    _ => unreachable!(),
                }
                assert!(!c.can_recover(&current), "{case}");
                assert!(!c.copy_to_new(&current,Some("t")), "{case}");
                if case=="occupied" { assert_eq!(c.drafts[&None],"Existing draft"); }
                else { assert!(!c.drafts.contains_key(&None)); }
                c.drafts.remove(&None);
                c.retry=None; c.relay_retry=None; c.pending=false; c.error=None;
                c.drafts.insert(c.selected.clone(),"Unsent Việt β".into());
            }
            assert!(c.copy_to_new(&w,Some("t")));
            assert_eq!(c.drafts[&c.selected], "Unsent Việt β");
            assert_eq!(c.drafts[&None], "Unsent Việt β");
            assert_eq!(c.draft_positions[&None], (2,7,"backward".to_owned()));
            assert_eq!(c.thread().unwrap().messages[0].text.as_str(),"old question");
            assert_eq!(c.thread().unwrap().messages[1].text.as_str(),"old answer");
            assert!(c.route.is_none() && c.profile.is_none() && c.choice==Choice::Read);
            assert!(c.retry.is_none());
            c.selected=None; // browser's explicit New chat action, no send
            let new=controls(&c,&w).into_string();
            assert!(!new.contains("old question") && !new.contains("old answer"));
            assert!(new.contains("Unsent Việt β"));
            let request=c.command(&w,"chat.send","Unsent Việt β","explicit").unwrap();
            assert_eq!(request,json!({"projectId":"p","provider":"codex","prompt":"Unsent Việt β",
                "model":"selected","effort":"high","requestId":"explicit"}));
        }
    }

    #[test]
    fn absent_row_is_not_proof_and_only_a_confirmed_archived_turn_can_recover() {
        let (mut c, mut w) = fixture();
        c.snapshot.as_mut().unwrap().threads[0].status = "completed".into();
        c.snapshot.as_mut().unwrap().local = true;
        c.snapshot.as_mut().unwrap().workspace_write_available = true;
        assert!(
            !c.can_send(&w),
            "cannot assume a missing pin is still active"
        );
        assert!(!c.can_recover(&w));
        assert!(controls(&c, &w).into_string().contains("Refresh workspace"));
        w.profiles.push(ProfileRow {
            id: "engineer".into(),
            version: 2,
            ..Default::default()
        });
        assert!(
            c.can_send(&w),
            "a superseding edit does not revoke the v1 pin"
        );
        assert!(!c.can_recover(&w));
        w.profiles.clear();
        let mut projected = json!({
            "projectId":"p","providers":[{"provider":"codex","available":true,"detail":"local"}],
            "threads":[{"id":"t","turnId":"ended","title":"source","stopping":false,
                "provider":"codex","model":"selected","effort":"high","status":"completed",
                "messages":[],"mode":"workspace-write","profile":{"id":"engineer","version":1}}],
            "archivedProfileTurns":["some-other-turn"]
        });
        c.snapshot = Some(serde_json::from_value(projected.clone()).unwrap());
        c.snapshot.as_mut().unwrap().local = true;
        assert!(!c.can_recover(&w));
        projected["archivedProfileTurns"] = json!(["ended"]);
        c.snapshot = Some(serde_json::from_value(projected).unwrap());
        assert!(!c.can_recover(&w), "not admitted in a browser");
        c.snapshot.as_mut().unwrap().local = true;
        assert!(!c.can_send(&w));
        assert!(c.can_recover(&w));
        c.snapshot.as_mut().unwrap().workspace_write_available = true;
        assert!(c.command(&w, "chat.send", "draft", "forbidden").is_none());
        w.profiles.push(ProfileRow {
            id: "engineer".into(),
            version: 2,
            ..Default::default()
        });
        assert!(
            !c.can_recover(&w) && !c.can_send(&w),
            "a stale contradictory index requires refresh"
        );
        w.profiles.clear();
        c.snapshot.as_mut().unwrap().providers[0].available = false;
        assert!(
            !c.copy_to_new(&w, Some("t")),
            "never substitute a different provider"
        );
        c.snapshot.as_mut().unwrap().providers[0].available = true;
        c.drafts.insert(None, "pre-existing".into());
        assert!(!c.copy_to_new(&w, Some("t")));
        assert_eq!(c.drafts.remove(&None).unwrap(), "pre-existing");
        let text = controls(&c, &w).into_string();
        assert!(text.contains("Profile archived") && text.contains("Copy to new chat"));
        assert!(c.copy_to_new(&w, Some("t")));
        assert_eq!(c.drafts[&None], "unsent");
        assert!(c.profile.is_none() && c.choice == Choice::Read && c.retry.is_none());
    }

    #[test]
    fn copying_a_follow_up_uses_original_choice_but_never_carries_edit_authority() {
        let (mut chat, w) = fixture();
        assert!(view(&chat, &w).into_string().contains("selected"));
        assert!(!chat.copy_to_new(&w, Some("another")));
        assert!(chat.copy_to_new(&w, Some("t")));
        assert!(chat.profile.is_none() && chat.route.is_none() && chat.retry.is_none());
        assert_eq!(chat.drafts[&Some("t".into())], "unsent");
        assert_eq!(chat.drafts[&None], "unsent");
        chat.selected = None;
        let send = chat.command(&w, "chat.send", "unsent", "explicit").unwrap();
        assert_eq!(
            send,
            json!({"projectId":"p","provider":"codex","prompt":"unsent",
            "requestId":"explicit","model":"selected","effort":"high"})
        );
    }

    #[test]
    fn no_recovery_for_ambiguous_or_unavailable_recipient_pending_request_or_other_project() {
        for issue in 0..10 {
            let (mut c, mut w) = fixture();
            let snapshot = c.snapshot.as_mut().unwrap();
            match issue {
                0 => snapshot.providers[0].available = false,
                1 => snapshot.providers.clear(),
                2 => snapshot.providers.push(Provider {
                    available: true,
                    provider: "codex".into(),
                    detail: "duplicate".into(),
                }),
                3 => snapshot.threads[0].model = Some("invisible\u{2069}id".into()),
                4 => c.retry = Some(json!({"requestId":"pending"})),
                5 => c.relay_retry = Some(json!({"requestId":"pending"})),
                6 => w.project_id = "another".into(),
                7 => c.pending = true,
                8 => snapshot.threads[0].effort = Some("unknown".into()),
                _ => snapshot.threads[0].status = "unexpected".into(),
            }
            assert!(!c.copy_to_new(&w, Some("t")), "issue {issue}");
            assert_eq!(c.provider, "claude");
            assert_eq!(c.model, "unrelated-model");
            assert!(!c.drafts.contains_key(&None));
        }
    }

    fn replaced() -> (Chat, Workspace) {
        let (mut c, mut w) = fixture();
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.mode = "read-only".into();
        t.status = "completed".into();
        t.profile = None;
        t.cockpit_pin = Some(json!({"instanceId":"verified","requested":"selected",
            "effective":"selected","execution":"native_codex","reasoning":"high","observedAt":42}));
        w.router = Some(
            json!({"execution":"native_codex","instanceId":"verified","status":"available",
            "source":"cockpit-tools","schemaVersion":1,"quota":{"stale":false,"error":null},
            "catalog":{"stale":false,"error":null,
            "data":[{"id":"other","capabilities":["completion","tools"],"reasoningEfforts":["low"]}]}}),
        );
        (c, w)
    }

    #[test]
    fn withdrawn_followup_is_never_a_resume_or_direct_fallback() {
        let (mut c, w) = replaced();
        assert!(c.can_recover(&w));
        assert!(c.command(&w, "chat.send", "unsent", "old").is_none());
        assert!(
            !c.copy_to_new(&w, Some("t")),
            "ordinary recovery is a different decision"
        );
        assert!(!c.copy_with_reselection(&w, Some("previous")));
        assert!(c.copy_with_reselection(&w, Some("ended")));
        assert_eq!(c.thread().unwrap().model.as_deref(), Some("selected"));
        assert_eq!(c.drafts[&c.selected], "unsent");
        assert_eq!(c.drafts[&None], "unsent");
        c.selected = None;
        assert!(c.model.is_empty() && c.effort.is_empty());
        assert!(c.profile.is_none() && c.choice == Choice::Read);
        assert!(c.command(&w, "chat.send", "unsent", "blocked").is_none());
        c.model = "other".into();
        let body = c.command(&w, "chat.send", "unsent", "new").unwrap();
        assert_eq!(
            body,
            json!({"projectId":"p","provider":"codex","prompt":"unsent",
            "requestId":"new","model":"other","routerInstanceId":"verified"})
        );
    }

    #[test]
    fn unresolved_new_recipient_blocks_copy_without_silently_choosing_a_provider() {
        let (mut c, w) = replaced();
        c.confirm_provider = true;
        assert!(!c.can_recover(&w));
        assert!(!c.copy_with_reselection(&w, Some("ended")));
        assert!(c.confirm_provider && !c.drafts.contains_key(&None));
        assert_eq!(c.drafts[&c.selected], "unsent");
        assert!(controls(&c, &w)
            .into_string()
            .contains("Choose a provider in New chat"));
        c.confirm_provider = false;
        assert!(c.copy_with_reselection(&w, Some("ended")));

        let (mut ordinary, w) = fixture();
        ordinary.confirm_provider = true;
        assert!(!ordinary.copy_to_new(&w, Some("t")));
        assert!(!ordinary.drafts.contains_key(&None));
    }

    #[test]
    fn withdrawn_followup_needs_a_known_eligible_route_and_an_empty_draft() {
        for issue in 0..18 {
            let (mut c, mut w) = replaced();
            let s = c.snapshot.as_mut().unwrap();
            let r = w.router.as_mut().unwrap();
            match issue {
                0 => r["instanceId"] = json!("other"),
                1 => r["status"] = json!("authorization_required"),
                2 => r["status"] = json!("unverified"),
                3 => r["quota"]["stale"] = json!(true),
                4 => r["catalog"]["data"] = json!([]),
                5 => r["source"] = json!("other"),
                6 => r["catalog"]["error"] = json!("unauthorized"),
                7 => r["launchError"] = json!("quota_exhausted"),
                8 => w.router = None,
                9 => s.local = true,
                10 => s.threads[0].cockpit_pin.as_mut().unwrap()["effective"] = json!("other"),
                11 => s.threads[0].cockpit_pin.as_mut().unwrap()["observedAt"] = json!(null),
                12 => s.threads[0].status = "running".into(),
                13 => s.threads[0].profile = Some(json!({"id":"old","version":1})),
                14 => s.project_id = "other".into(),
                15 => {
                    c.drafts.insert(None, "occupied".into());
                }
                16 => c.retry = Some(json!({"requestId":"unconfirmed"})),
                _ => c.pending = true,
            }
            assert!(!c.copy_with_reselection(&w, Some("ended")), "issue {issue}");
            assert_eq!(c.drafts[&c.selected], "unsent");
            assert_eq!(
                c.drafts.get(&None).map(String::as_str),
                (issue == 15).then_some("occupied")
            );
            assert_eq!(c.provider, "claude");
        }
    }

    #[test]
    fn cockpit_requires_same_usable_instance_and_the_same_explicit_model_and_level() {
        let (mut c, mut w) = fixture();
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.mode = "read-only".into();
        t.profile = None;
        t.cockpit_pin = Some(
            json!({"instanceId":"verified","requested":"selected","effective":"selected",
            "execution":"native_codex","reasoning":"high"}),
        );
        w.router = Some(
            json!({"execution":"native_codex", "quota":{"stale":false},"instanceId":"verified",
            "catalog":{"stale":false,"data":[{"id":"selected","capabilities":["completion","tools"],"reasoningEfforts":["high"]}]}}),
        );
        assert!(c.can_recover(&w));
        for (pointer, value) in [
            ("/quota/stale", json!(true)),
            ("/instanceId", json!("other")),
            ("/catalog/data/0/reasoningEfforts", json!(["low"])),
            ("/catalog/data/0/id", json!("other")),
        ] {
            let mut stale = w.clone();
            *stale.router.as_mut().unwrap().pointer_mut(pointer).unwrap() = value;
            assert!(!c.copy_to_new(&stale, Some("t")));
        }
        assert!(c.copy_to_new(&w, Some("t")));
        c.selected = None;
        let send = c.command(&w, "chat.send", "unsent", "explicit").unwrap();
        assert_eq!(send["routerInstanceId"], "verified");
        assert_eq!(send["model"], "selected");
        assert_eq!(send["effort"], "high");
    }
    #[test]
    fn eligible_unsent_followup_recovery_warns_about_previous_direct_codex_effects() {
        let read_only = "If you individually approved any actions, they may have taken effect. Check prior results and changed files before sending again.";
        let write = "Check changed files first.";
        for status in ["failed", "interrupted"] {
            for mode in ["read-only", "workspace-write"] {
                let (mut c, w) = fixture();
                let t = &mut c.snapshot.as_mut().unwrap().threads[0];
                t.status = status.into();
                t.mode = mode.into();
                if mode == "read-only" {
                    t.profile = None;
                }
                assert!(c.can_recover(&w));
                let html = controls(&c, &w).into_string();
                assert!(html.contains("data-action=\"chat.recover\""));
                assert!(html.contains("Read-only draft. No history, profile or automatic send."));
                assert_eq!(html.contains(read_only), mode == "read-only");
                assert_eq!(html.contains(write), mode == "workspace-write");
                assert_eq!(c.drafts[&c.selected], "unsent");
                assert!(!c.drafts.contains_key(&None) && c.retry.is_none());
            }
        }

        // Only the eligible direct terminal recovery is annotated. Even an
        // otherwise eligible different provider/route or completed archived
        // profile is not evidence of these previous direct terminal effects.
        for case in ["claude", "cockpit", "archived-profile", "pending",
                     "error", "retry", "relay-retry", "new-draft", "wrong-project",
                     "provider-unavailable", "running", "archived", "no-draft"] {
            let (mut c, mut w) = fixture();
            let s = c.snapshot.as_mut().unwrap();
            let t = &mut s.threads[0];
            match case {
                "claude" => {
                    t.provider = "claude".into();
                    t.mode = "read-only".into();
                    t.profile = None;
                    s.providers[0].provider = "claude".into();
                }
                "cockpit" => {
                    t.mode = "read-only".into();
                    t.profile = None;
                    t.cockpit_pin = Some(json!({"instanceId":"verified","requested":"selected",
                        "effective":"selected","execution":"native_codex","reasoning":"high"}));
                    w.router = Some(json!({"execution":"native_codex","quota":{"stale":false},
                        "instanceId":"verified","catalog":{"stale":false,"data":[{
                        "id":"selected","capabilities":["completion","tools"],"reasoningEfforts":["high"]}]}}));
                }
                "archived-profile" => {
                    t.status = "completed".into();
                    s.local = true;
                    s.archived_profile_turns.insert(t.turn_id.clone());
                }
                "pending" => c.pending = true,
                "error" => c.error = Some("Delivery uncertain".into()),
                "retry" => c.retry = Some(json!({"requestId":"unknown"})),
                "relay-retry" => c.relay_retry = Some(json!({})),
                "new-draft" => { c.drafts.insert(None, " ".into()); }
                "wrong-project" => w.project_id = "another".into(),
                "provider-unavailable" => s.providers[0].available = false,
                "running" => t.status = "running".into(),
                "archived" => t.archived = true,
                "no-draft" => c.drafts.clear(),
                _ => unreachable!(),
            }
            if matches!(case, "claude" | "cockpit" | "archived-profile") {
                assert!(c.can_recover(&w), "{case}");
            }
            let html = controls(&c, &w).into_string();
            assert!(!html.contains(read_only) && !html.contains(write), "{case}");
        }
    }
}
