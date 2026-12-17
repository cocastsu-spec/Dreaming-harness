//! A view of the project's last sent conversation, never a second history.
//! The private host emits only an existing turn identifier, not a session key.
use super::*;

impl Session {
    fn recent_direct(&self) -> Option<&Thread> {
        let chat = &self.chat;
        let w = self.data.as_ref()?;
        let snapshot = chat.snapshot.as_ref()?;
        if !self.desktop
            || !self.paired
            || !snapshot.local
            || snapshot.project_id != w.project_id
            || !chat.open
            || chat.selected.is_some()
            || chat.error.is_some()
            || chat.retry.is_some()
            || chat.pending
            || chat.local.pending.is_some()
        {
            return None;
        }
        let turn = snapshot.recent_direct_turn.as_deref()?;
        let t = snapshot.threads.first()?;
        if turn.is_empty()
            || t.turn_id != turn
            || t.id.is_empty()
            || t.status != "completed"
            || t.archived
            || t.stopping
            || t.approval.is_some()
            || t.supervisor_for.is_some()
            || t.cockpit_pin.is_some()
            || !matches!(t.mode.as_str(), "read-only" | "workspace-write")
            || !matches!(t.provider.as_str(), "codex" | "claude")
            || !snapshot
                .providers
                .iter()
                .any(|p| p.provider == t.provider && p.available)
        {
            return None;
        }
        Some(t)
    }

    // Never retarget a click after a new turn replaced the button's source.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn reopen_id(&self, turn: Option<&str>) -> Option<String> {
        self.recent_direct()
            .filter(|t| Some(t.turn_id.as_str()) == turn)
            .map(|t| t.id.clone())
    }
}

pub(crate) fn recent(s: &Session) -> Html {
    html! {
        @if let Some(t)=s.recent_direct() {
            button.reopen type="button" data-action="chat.reopen" data-id=(t.turn_id)
                title="Open saved history only. No message is sent and no access changes." {
                (icon("M3 11a9 9 0 1 1 2 7 M3 5v6h6 M12 7v5l3 2"))
                span { "Reopen last chat" }
                bdi { (t.title) }
                small { (name(&t.provider)) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop() -> Session {
        let mut snapshot: Snapshot = serde_json::from_value(json!({
            "projectId":"p","recentDirectTurn":"turn-1",
            "providers":[{"provider":"codex","available":true,"detail":"Configured"}],
            "threads":[{"id":"a","turnId":"turn-1","provider":"codex","title":"<img> sửa mã β",
                "mode":"workspace-write","status":"completed","stopping":false,"messages":[]}]
        }))
        .unwrap();
        snapshot.local = true;
        Session {
            desktop: true,
            paired: true,
            data: Some(Workspace {
                project_id: "p".into(),
                ..Default::default()
            }),
            chat: Chat {
                open: true,
                snapshot: Some(snapshot),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn same_turn_and_scope_only_without_send_or_access() {
        let mut s = desktop();
        s.chat.drafts.insert(None, "my unsent draft".into());
        let html = recent(&s).into_string();
        assert!(html.contains("Reopen last chat") && html.contains("&lt;img&gt;"));
        assert!(s.reopen_id(Some("newer")).is_none());
        s.chat.selected = s.reopen_id(Some("turn-1"));
        s.chat.reset_access();
        assert_eq!(s.chat.selected.as_deref(), Some("a"));
        assert_eq!(s.chat.drafts[&None], "my unsent draft");
        assert!(!s.chat.can_send(s.data.as_ref().unwrap()));
        assert_eq!(recent(&s).into_string(), "");
    }

    #[test]
    fn no_stale_or_nonlocal_shortcut_after_readback() {
        let denied = |s: &Session| {
            assert!(s.reopen_id(Some("turn-1")).is_none());
            assert_eq!(recent(s).into_string(), "");
        };
        let mut s = desktop();
        s.desktop = false;
        denied(&s);
        s.desktop = true;
        s.chat.pending = true;
        denied(&s);
        s.chat.pending = false;
        s.chat.error = Some("lost reply".into());
        denied(&s);
        s.chat.error = None;
        s.chat.snapshot.as_mut().unwrap().project_id = "different".into();
        denied(&s);
        let mut s = desktop();
        s.chat.snapshot.as_mut().unwrap().providers[0].available = false;
        denied(&s);
        let mut s = desktop();
        s.chat.snapshot.as_mut().unwrap().threads[0].supervisor_for = Some("m".into());
        denied(&s);
        let mut s = desktop();
        s.chat.snapshot.as_mut().unwrap().threads[0].status = "archived".into();
        denied(&s);
        s.chat.snapshot.as_mut().unwrap().threads.clear();
        denied(&s);
        let mut s = desktop();
        s.deny_access("chat.refresh", 403);
        denied(&s);
    }
}
