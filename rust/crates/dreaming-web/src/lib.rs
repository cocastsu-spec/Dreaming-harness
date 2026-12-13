//! One Rust view and command adapter shared by the browser and desktop WebView.
use dreaming_ui_contract::{Command, MissionRow, ProfileRow, Workspace};
use serde_json::{json, Value};

#[cfg(target_arch = "wasm32")]
mod browser;
mod view;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    #[default]
    Tasks,
    Profiles,
    Supervisor,
    Router,
}

#[derive(Default)]
pub struct Session {
    pub data: Option<Workspace>,
    pub selected: Option<String>,
    pub profile: Option<String>,
    pub panel: Panel,
    pub notice: Option<String>,
    pub paired: bool,
    pub ready: bool,
    pub menu: bool,
    pub nav: bool,
    pub inspect: bool,
    pub drafting: bool,
}

impl Session {
    pub fn deny_access(&mut self, action: &str, status: u16) {
        if status == 401 || matches!(action, "refresh" | "pair") {
            *self = Self {
                ready: true,
                ..Default::default()
            };
        }
        if status == 403 {
            self.notice =
                Some("Access denied. Check the pairing code or workspace permissions.".into());
        }
    }

    /// Do not carry text across permissions, source chats or supervisor generations.
    pub fn private_binding(&self) -> Option<(String, String, u64)> {
        let p = self.data.as_ref()?.supervisor.as_ref()?;
        if p["enabled"] != true
            || p["pendingCancellation"].as_u64()? != 0
            || !self.allowed("supervisor.ask")
        {
            return None;
        }
        Some((
            p["threadId"].as_str()?.to_owned(),
            p["conversationId"].as_str()?.to_owned(),
            p["generation"].as_u64()?,
        ))
    }

    pub fn receive(&mut self, snapshot: Workspace) -> bool {
        if self.data.as_ref().is_some_and(|old| {
            old.project_id != snapshot.project_id || old.revision > snapshot.revision
        }) {
            self.notice =
                Some("Readback no longer matches this workspace. Reload to reconnect.".into());
            return false;
        }
        self.selected = self
            .selected
            .take()
            .filter(|id| snapshot.missions.iter().any(|row| row.id == *id))
            .or_else(|| snapshot.missions.first().map(|row| row.id.clone()));
        self.profile = self
            .profile
            .take()
            .filter(|id| snapshot.profiles.iter().any(|row| row.id == *id))
            .or_else(|| {
                snapshot
                    .profiles
                    .iter()
                    .find(|p| p.role.eq_ignore_ascii_case("lead"))
                    .map(|p| p.id.clone())
            });
        self.paired = true;
        self.ready = true;
        self.notice = None;
        self.data = Some(snapshot);
        true
    }

    pub fn mission(&self) -> Option<&MissionRow> {
        let id = self.selected.as_ref()?;
        self.data.as_ref()?.missions.iter().find(|m| &m.id == id)
    }

    pub fn current_profile(&self) -> Option<&ProfileRow> {
        let id = self.profile.as_ref()?;
        self.data
            .as_ref()?
            .profiles
            .iter()
            .find(|profile| &profile.id == id)
    }

    pub fn allowed(&self, action: &str) -> bool {
        self.data
            .as_ref()
            .is_some_and(|w| w.capabilities.iter().any(|a| a == action))
    }

    pub fn command(
        &self,
        request_id: String,
        action: &str,
        text: &str,
    ) -> Result<Command, &'static str> {
        let workspace = self.data.as_ref().ok_or("Pair with the workspace first.")?;
        if !self.allowed(action) {
            return Err("This action is not available in this workspace.");
        }
        let mut command = Command {
            request_id,
            action: action.into(),
            project_id: workspace.project_id.clone(),
            mission_id: None,
            generation: None,
            expected_revision: Some(workspace.revision),
            payload: json!({}),
        };
        match action {
            "start" => {
                let p = self
                    .current_profile()
                    .filter(|p| p.role.eq_ignore_ascii_case("lead"))
                    .ok_or("Choose a Lead profile first.")?;
                if text.trim().is_empty() {
                    return Err("Describe your objective.");
                }
                command.payload =
                    json!({"objective":text,"profileId":p.id,"profileVersion":p.version});
            }
            "stop" => {
                let m = self.mission().ok_or("Choose a mission.")?;
                command.mission_id = Some(m.id.clone());
                command.generation = Some(m.generation);
                command.expected_revision = Some(m.revision);
            }
            "supervisor.ask" | "supervisor.enable" | "supervisor.disable" => {
                let pane = workspace
                    .supervisor
                    .as_ref()
                    .ok_or("No supervisor is attached.")?;
                let thread = pane["threadId"].as_str().ok_or("No thread grant.")?;
                command.generation =
                    Some(pane["generation"].as_u64().ok_or("Missing generation.")?);
                command.payload = json!({"threadId":thread});
                if action == "supervisor.ask" {
                    self.private_binding()
                        .ok_or("This Supervisor is unavailable or still cancelling.")?;
                    if text.trim().is_empty() {
                        return Err("Enter a question.");
                    }
                    command.payload["text"] = Value::String(text.into());
                }
            }
            _ => return Err("Unsupported command."),
        }
        Ok(command)
    }

    pub fn render(&self) -> String {
        view::page(self).into_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_ui_contract::TaskRow;

    fn state() -> Session {
        let mut s = Session::default();
        let mut w = Workspace {
            project_id: "p%3A1".into(),
            project_path: r"C:\Dự án\hello & world".into(),
            revision: 12,
            capabilities: vec!["start".into(), "stop".into()],
            profiles: vec![ProfileRow {
                id: "lead@1".into(),
                role: "Lead".into(),
                version: 9,
                ..Default::default()
            }],
            ..Default::default()
        };
        w.missions.push(MissionRow {
            id: "a/β%3A".into(),
            revision: 8,
            generation: 4,
            objective: "<script>bad()</script>".into(),
            tasks: vec![TaskRow {
                title: "safe & sound".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        assert!(s.receive(w));
        s
    }

    #[test]
    fn start_pins_server_profile_and_workspace_revision() {
        let s = state();
        let c = s.command("r".into(), "start", "Build an app").unwrap();
        assert_eq!(
            c.payload,
            json!({"objective":"Build an app","profileId":"lead@1","profileVersion":9})
        );
        assert_eq!(c.expected_revision, Some(12));
        assert!(c.generation.is_none());
        assert!(s.command("r".into(), "start", " \n ").is_err());
    }

    #[test]
    fn stop_uses_exact_target_revision_not_project_revision() {
        let mut s = state();
        let c = s.command("r".into(), "stop", "").unwrap();
        assert_eq!(c.mission_id.as_deref(), Some("a/β%3A"));
        assert_eq!((c.generation, c.expected_revision), (Some(4), Some(8)));
        s.data.as_mut().unwrap().capabilities.clear();
        assert!(s.command("r".into(), "stop", "").is_err());
    }

    #[test]
    fn refuses_stale_or_different_project() {
        let mut s = state();
        let mut old = s.data.clone().unwrap();
        old.revision -= 1;
        assert!(!s.receive(old));
        let mut wrong = s.data.clone().unwrap();
        wrong.project_id = "other".into();
        assert!(!s.receive(wrong));
        assert_eq!(s.data.unwrap().revision, 12);
    }

    #[test]
    fn markup_escapes_real_user_content_and_empty_state_does_not_fabricate_activity() {
        let html = state().render();
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("safe &amp; sound"));
        let mut s = Session::default();
        s.receive(Workspace::default());
        assert!(!s.render().contains("Running"));
        assert!(s.render().contains("New mission"));
    }

    #[test]
    fn pooled_quota_uses_capacity_and_never_marks_unknown_as_zero() {
        let mut s = state();
        s.panel = Panel::Router;
        s.inspect = true;
        s.data.as_mut().unwrap().router = Some(
            json!({"quota":{"data":{"scope":"api_key_account_pool","fiveHour":{"remainingPercent":150,"capacityPercent":300,"remainingBasisPoints":5000},"weekly":{"capacityPercent":0,"remainingBasisPoints":null}},"stale":true}}),
        );
        let page = s.render();
        assert!(page.contains("50.00%"));
        assert!(page.contains("Unknown"));
        assert!(page.contains("Stale"));
        assert!(!page.contains("150.00%"));
    }
    #[test]
    fn readback_denial_clears_cached_authority_and_private_views() {
        for (action, status) in [("refresh", 403), ("pair", 403), ("stop", 401)] {
            let mut s = state();
            s.inspect = true;
            s.menu = true;
            s.drafting = true;
            s.deny_access(action, status);
            assert!(s.data.is_none() && !s.paired && !s.inspect && !s.menu && !s.drafting);
            assert!(!s.allowed("start"));
            assert!(s.render().contains("Connect this browser"));
            assert!(!s.render().contains("safe &amp; sound"));
        }
        let mut s = state();
        s.deny_access("stop", 403);
        assert!(s.paired && s.data.is_some());
        assert!(s.notice.unwrap().contains("Access denied"));
    }

    #[test]
    fn supervisor_drafts_require_the_exact_chat_conversation_and_generation() {
        let mut s = state();
        s.data
            .as_mut()
            .unwrap()
            .capabilities
            .push("supervisor.ask".into());
        let p = json!({"threadId":"a","conversationId":"b","generation":4,"enabled":true,"pendingCancellation":0});
        s.data.as_mut().unwrap().supervisor = Some(p.clone());
        let before = s.private_binding();
        assert!(before.is_some());
        for (key, new) in [
            ("threadId", json!("X")),
            ("conversationId", json!("Y")),
            ("generation", json!(6)),
            ("pendingCancellation", json!(1)),
            ("enabled", json!(false)),
        ] {
            let mut changed = p.clone();
            changed[key] = new;
            s.data.as_mut().unwrap().supervisor = Some(changed);
            assert_ne!(before, s.private_binding());
        }
        assert!(s.command("r".into(), "supervisor.ask", "Private").is_err());
    }
}
