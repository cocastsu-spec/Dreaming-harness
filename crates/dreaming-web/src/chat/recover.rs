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
    fn destination(&self, w: &Workspace) -> Result<Destination<'_>, &'static str> {
        if self.held_new() || self.drafts.get(&None).is_some_and(|s| !s.is_empty()) {
            return Err("New chat already has a draft. Review or clear it before copying.");
        }
        if self.pending || self.retry.is_some() || self.relay_retry.is_some() {
            return Err("Check delivery of the earlier request before copying.");
        }
        let s = self.snapshot.as_ref().ok_or(UNAVAILABLE)?;
        let t = self.thread().ok_or(UNAVAILABLE)?;
        let mut providers = s.providers.iter().filter(|p| p.provider == t.provider);
        if !self.open
            || self.error.is_some()
            || s.project_id != w.project_id
            || w.project_id.is_empty()
            || t.stopping
            || t.approval.is_some()
            || !(matches!(t.status.as_str(), "interrupted" | "failed")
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
                || !route_valid(self, w)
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
            .is_some_and(|d| !d.is_empty())
            && self.destination(w).is_ok()
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn copy_to_new(&mut self, w: &Workspace, source: Option<&str>) -> bool {
        if source.is_none() || self.selected.as_deref() != source {
            return false;
        }
        let Some(draft) = self
            .drafts
            .get(&self.selected)
            .filter(|d| !d.is_empty())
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
        self.model = model;
        self.effort = effort;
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

pub(super) fn view(chat: &Chat, w: &Workspace) -> Html {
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
                    }
                    Err(why)=>{ (why) }
                }
            }
            button #copy-draft type="button" data-action="chat.recover" data-id=(chat.selected.as_deref().unwrap_or_default())
                aria-describedby="draft-recipient" disabled[!chat.can_recover(w)] { "Copy to new chat" }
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
}
