//! One Rust view and command adapter shared by the browser and desktop WebView.
use dreaming_ui_contract::{Command, MissionRow, ProfileRow, Workspace};
use serde_json::{json, Value};

#[cfg(target_arch = "wasm32")]
mod browser;
pub mod chat;
mod choices;
pub mod editor;
mod editor_view;
mod observation;
mod preflight;
mod relay;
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
    pub chat: chat::Chat,
    /// Presentation and transport selection only. Never grants workspace access.
    desktop: bool,
    pub data: Option<Workspace>,
    pub selected: Option<String>,
    pub profile: Option<String>,
    /// None is an explicit primary-chat selection. Never silently substitute a
    /// different Mission when a bound readback no longer matches.
    pub supervisor_mission: Option<String>,
    pub panel: Panel,
    pub notice: Option<String>,
    pub paired: bool,
    pub ready: bool,
    pub menu: bool,
    pub(crate) waiting_only: bool,
    // A presentation hint only: never store unsaved private text in the picker.
    pub(crate) offer_starters: bool,
    /// The mobile overlay never changes the desktop sidebar preference.
    pub nav: bool,
    pub collapsed: bool,
    pub inspect: bool,
    pub drafting: bool,
    // A denied or indeterminate revision cannot grant another Start. Keep Stop
    // and drafts available while the owner obtains a current readback.
    pub start_stale: bool,
    /// A revision hint never grants authority. Only a matching server
    /// readback may clear it, including when a request races another tab.
    pub pending_revision: Option<u64>,
}

// Request IDs differ on repeated clicks. Deduplicate only the exact Mission
// fence during its own request, never the whole workspace or a future Stop.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(PartialEq, Eq)]
struct StopTarget {
    project: String,
    mission: String,
    generation: u64,
    revision: u64,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
struct PendingStops(std::collections::BTreeMap<u32, StopTarget>);

#[cfg(any(target_arch = "wasm32", test))]
impl PendingStops {
    fn reserve(&mut self, s: &Session, sequence: u32) -> bool {
        let (Some(workspace), Some(mission)) = (&s.data, s.mission()) else {
            return false;
        };
        let target = StopTarget {
            project: workspace.project_id.clone(),
            mission: mission.id.clone(),
            generation: mission.generation,
            revision: mission.revision,
        };
        if self.0.values().any(|pending| pending == &target) {
            return false;
        }
        self.0.insert(sequence, target);
        true
    }

    fn release(&mut self, sequence: u32) {
        self.0.remove(&sequence);
    }
}

// Only known execution modes with owner-approved server eligibility can start.
fn eligible(profile: &ProfileRow) -> bool {
    profile.role.eq_ignore_ascii_case("lead")
        && profile.eligibility.as_ref().is_some_and(|e| {
            e.can_start
                && matches!(
                    (e.reason.as_str(), e.runtime.as_str()),
                    ("planning_only", "planning") | ("native_ready", "codex")
                )
        })
}
impl Session {
    pub fn deny_access(&mut self, action: &str, status: u16) {
        if self.desktop || status == 401 || matches!(action, "refresh" | "pair") {
            *self = Self {
                desktop: self.desktop,
                ready: true,
                ..Default::default()
            };
        }
        if status == 403 && !self.desktop {
            self.notice =
                Some("Access denied. Check the pairing code or workspace permissions.".into());
        }
    }

    pub fn advisor_panel(&self) -> Option<&Value> {
        let w = self.data.as_ref()?;
        match &self.supervisor_mission {
            None => w.supervisor.as_ref().filter(|p| p["missionId"].is_null()),
            Some(id) => {
                let m = self.mission().filter(|m| &m.id == id)?;
                let panel = m.supervisor.as_ref()?;
                let thread = panel["threadId"].as_str()?;
                if panel["missionId"].as_str() != Some(id)
                    || panel["localOnly"] != true
                    || thread.trim().is_empty()
                    || w.supervisor
                        .as_ref()
                        .is_some_and(|p| p["threadId"] == thread)
                    || w.missions.iter().any(|other| {
                        other.id != *id
                            && other
                                .supervisor
                                .as_ref()
                                .is_some_and(|p| p["threadId"] == thread)
                    })
                {
                    return None;
                }
                Some(panel)
            }
        }
    }

    /// Do not carry text across permissions, source chats or supervisor generations.
    pub fn private_binding(&self) -> Option<(String, String, u64)> {
        let p = self.advisor_panel()?;
        if self.supervisor_mission.is_some() || p["localOnly"] == true {
            return None;
        }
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

    /// The channel is bound to a single paired workspace. Only accept the
    /// canonical decimal pair sent by the service; never parse it as JS f64.
    pub fn hint(&mut self, project: &str, id: &str, data: &str) -> bool {
        let Some(w) = &self.data else {
            return false;
        };
        if !self.paired || w.project_id != project || id != data || data.len() > 20 {
            return false;
        }
        let Ok(revision) = data.parse::<u64>() else {
            return false;
        };
        if revision.to_string() != data || revision <= self.pending_revision.unwrap_or(w.revision) {
            return false;
        }
        self.pending_revision = Some(revision);
        self.start_stale = true;
        true
    }

    // Only compare complete, successfully fetched workspace projections. A
    // matching revision alone says nothing about capabilities or runtime data.
    #[cfg(any(target_arch = "wasm32", test))]
    fn unchanged_refresh(&self, snapshot: &Workspace) -> bool {
        self.ready
            && self.paired
            && self.notice.is_none()
            && !self.start_stale
            && self.pending_revision.is_none()
            && self.data.as_ref() == Some(snapshot)
    }

    pub fn receive(&mut self, snapshot: Workspace) -> bool {
        if self.data.as_ref().is_some_and(|old| {
            old.project_id != snapshot.project_id || old.revision > snapshot.revision
        }) {
            self.start_stale = true;
            self.notice =
                Some("Readback no longer matches this workspace. Reload to reconnect.".into());
            return false;
        }
        if self
            .data
            .as_ref()
            .is_some_and(|old| old.revision != snapshot.revision)
        {
            self.chat.held = Default::default();
            self.chat.invalidate_local();
        }
        // Start an empty desktop in the direct coding composer. A refresh
        // must not steal the focus from a deliberate New mission draft.
        if self.desktop && self.data.is_none() && snapshot.missions.is_empty() {
            self.chat.open = true;
        }
        self.selected = self
            .selected
            .take()
            .filter(|id| snapshot.missions.iter().any(|row| row.id == *id))
            .or_else(|| snapshot.missions.first().map(|row| row.id.clone()));
        self.profile = self
            .profile
            .take()
            .filter(|id| {
                snapshot
                    .profiles
                    .iter()
                    .any(|row| row.id == *id && row.role.eq_ignore_ascii_case("lead"))
            })
            .or_else(|| {
                snapshot
                    .profiles
                    .iter()
                    .find(|p| eligible(p))
                    .or_else(|| {
                        snapshot
                            .profiles
                            .iter()
                            .find(|p| p.role.eq_ignore_ascii_case("lead"))
                    })
                    .map(|p| p.id.clone())
            });
        self.pending_revision = self.pending_revision.filter(|&rev| rev > snapshot.revision);
        self.start_stale = self.pending_revision.is_some();
        self.paired = true;
        self.ready = true;
        self.notice = None;
        self.data = Some(snapshot);
        true
    }

    pub fn mission(&self) -> Option<&MissionRow> {
        if self.chat.open {
            return None;
        }
        let id = self.selected.as_ref()?;
        self.data.as_ref()?.missions.iter().find(|m| &m.id == id)
    }

    pub fn current_profile(&self) -> Option<&ProfileRow> {
        let id = self.profile.as_ref()?;
        self.data
            .as_ref()?
            .profiles
            .iter()
            .find(|profile| &profile.id == id && profile.role.eq_ignore_ascii_case("lead"))
    }

    pub fn start_profile(&self) -> Result<&ProfileRow, &'static str> {
        if self.start_stale {
            return Err("Refresh the workspace before starting a mission.");
        }
        if !self.allowed("start") {
            return Err("Starting a mission is unavailable on this server.");
        }
        let p = self
            .current_profile()
            .ok_or("Create or restore a Lead in Profiles to start a mission.")?;
        if eligible(p) {
            return Ok(p);
        }
        Err(match p.eligibility.as_ref().map(|e| e.reason.as_str()) {
            Some("native_unbound") => {
                "No native runtime is connected. Choose a local planning Lead."
            }
            Some("unsupported_planning") => {
                "This configuration cannot run in local planning. Choose a compatible Lead."
            }
            Some("not_lead") => "This profile is not a Lead.",
            _ => "Start eligibility unavailable. Refresh the workspace or choose a different Lead.",
        })
    }

    pub fn supervisor_profiles(&self) -> impl Iterator<Item = &ProfileRow> {
        let eligible = self
            .advisor_panel()
            .and_then(|p| p["availableProfileIds"].as_array());
        self.data
            .iter()
            .flat_map(|w| &w.profiles)
            .filter(move |row| {
                row.role == "supervisor"
                    && eligible.is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(&row.id)))
            })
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
            "profile.preflight" => {
                let p = self
                    .checkable_lead()
                    .ok_or("Select a saved Codex or Claude Lead.")?;
                if self.start_stale {
                    return Err("Refresh the workspace before checking this Lead.");
                }
                command.payload = json!({"profileId":p.id,"profileVersion":p.version});
            }
            "start" => {
                let p = self.start_profile()?;
                if text.trim().is_empty() {
                    return Err("Describe your objective.");
                }
                command.payload =
                    json!({"objective":text,"profileId":p.id,"profileVersion":p.version});
            }
            "stop" | "mission.approval" => {
                let m = self.mission().ok_or("Choose a mission.")?;
                if action == "mission.approval" {
                    let gate = m
                        .execution
                        .as_ref()
                        .filter(|r| r.phase == "awaiting_approval" && !self.start_stale)
                        .and_then(|r| r.approval.as_ref())
                        .ok_or("Refresh to check the current approval.")?;
                    let allow = match text {
                        "allow" => true,
                        "decline" => false,
                        _ => return Err("Choose Approve or Decline."),
                    };
                    command.payload = json!({"id":gate.id,"allow":allow});
                }
                command.mission_id = Some(m.id.clone());
                command.generation = Some(m.generation);
                command.expected_revision = Some(m.revision);
            }
            "supervisor.attach" => {
                let pane = self.advisor_panel().ok_or("No chat selected.")?;
                command.mission_id = self.supervisor_mission.clone();
                if pane["attached"] != false {
                    return Err("Another Supervisor is already attached.");
                }
                let thread = pane["threadId"].as_str().ok_or("No authorized chat.")?;
                let profile = self
                    .supervisor_profiles()
                    .find(|row| row.id == text)
                    .ok_or("Choose a Supervisor profile first.")?;
                command.generation = Some(0);
                command.payload = json!({"threadId":thread,"profileId":profile.id});
            }
            "supervisor.ask" | "supervisor.enable" | "supervisor.disable" | observation::ACTION => {
                let pane = self.advisor_panel().ok_or("No supervisor is attached.")?;
                if pane["attached"] == false {
                    return Err("No supervisor is attached.");
                }
                command.mission_id = self.supervisor_mission.clone();
                let thread = pane["threadId"].as_str().ok_or("No thread grant.")?;
                command.generation =
                    Some(pane["generation"].as_u64().ok_or("Missing generation.")?);
                command.payload = json!({"threadId":thread});
                if action == "supervisor.enable" && pane["profileAvailable"] != true {
                    return Err("The attached Supervisor profile is no longer current.");
                }
                if action == "supervisor.enable" && pane["pendingCancellation"].as_u64() != Some(0)
                {
                    return Err("Waiting for the previous generation to stop.");
                }
                if action == observation::ACTION {
                    command.payload["observe"] = json!(observation::consent(self, pane, text)?);
                }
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

    #[test]
    fn mission_approval_targets_only_the_current_authoritative_request() {
        let mut s = state();
        let w = s.data.as_mut().unwrap();
        w.capabilities.push("mission.approval".into());
        let m = &mut w.missions[0];
        s.selected = Some(m.id.clone());
        m.execution = Some(dreaming_ui_contract::ExecutionRow {
            phase: "awaiting_approval".into(),
            approval: Some(dreaming_ui_contract::MissionApproval {
                id: "gate%3A1".into(),
                summary: "review\n<script>".into(),
            }),
            ..Default::default()
        });
        let (id, rev, generation) = (m.id.clone(), m.revision, m.generation);
        let c = s
            .command("uuid".into(), "mission.approval", "decline")
            .unwrap();
        assert_eq!(
            (c.mission_id, c.expected_revision, c.generation),
            (Some(id), Some(rev), Some(generation))
        );
        assert_eq!(c.payload, json!({"id":"gate%3A1","allow":false}));
        assert!(s.render().contains("review\n&lt;script&gt;"));
        s.start_stale = true;
        assert!(s
            .command("uuid".into(), "mission.approval", "allow")
            .is_err());
        assert!(!s.render().contains("gate%3A1"));
    }

    fn planning() -> dreaming_ui_contract::Eligibility {
        dreaming_ui_contract::Eligibility {
            can_start: true,
            reason: "planning_only".into(),
            runtime: "planning".into(),
            ..Default::default()
        }
    }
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
                eligibility: Some(planning()),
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
    fn stop_reservation_tracks_each_exact_mission_fence_not_the_workspace_revision() {
        let mut s = state();
        let mut pending = PendingStops::default();
        assert!(pending.reserve(&s, 11));
        s.data.as_mut().unwrap().revision += 1;
        s.start_stale = true;
        assert!(!pending.reserve(&s, 12));
        let mut changed = s.data.clone().unwrap();
        changed.missions[0].generation += 1;
        s.data = Some(changed);
        assert!(pending.reserve(&s, 12));
        s.data.as_mut().unwrap().missions[0].generation -= 1;
        s.data.as_mut().unwrap().missions[0].revision += 1;
        assert!(pending.reserve(&s, 13));
        s.data.as_mut().unwrap().missions[0].revision -= 1;
        s.data.as_mut().unwrap().project_id.push_str("-other");
        assert!(pending.reserve(&s, 14));
        assert!(!pending.reserve(&state(), 15));
        pending.release(11);
        assert!(pending.reserve(&state(), 15));
        assert!(!pending.reserve(&s, 16));
    }

    #[test]
    fn concurrent_stops_release_only_their_own_target_and_allow_retries() {
        let mut s = state();
        let mut pending = PendingStops::default();
        let other = MissionRow {
            id: "other".into(),
            ..s.mission().unwrap().clone()
        };
        s.data.as_mut().unwrap().missions.push(other);
        assert!(pending.reserve(&s, 1));
        s.selected = Some("other".into());
        assert!(pending.reserve(&s, 2));
        assert!(!pending.reserve(&state(), 3));
        pending.release(2);
        assert!(pending.reserve(&s, 3));
        pending.release(1);
        assert!(!pending.reserve(&s, 4));
        assert!(pending.reserve(&state(), 4));
        assert!(!pending.reserve(&Session::default(), 5));
    }

    #[test]
    fn status_consent_uses_its_own_scope_and_never_fabricates_sources() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        let id = s.selected.clone().unwrap();
        let w = s.data.as_mut().unwrap();
        w.capabilities.push(observation::ACTION.into());
        let mut panel = json!({"missionId":id, "threadId":"opaque", "localOnly":true, "attached":true,
            "enabled":true,"pendingCancellation":0,"generation":13,"profileAvailable":true,
            "canObserveMission":true,"observingMission":false});
        w.missions[0].supervisor = Some(panel.clone());
        let request = |s: &Session, text: &str| s.command("r".into(), observation::ACTION, text);
        assert!(request(&s, "allow").is_err());
        s.supervisor_mission = Some(id.clone());
        let cmd = request(&s, "allow").unwrap();
        assert_eq!(
            (cmd.mission_id, cmd.generation, cmd.expected_revision),
            (Some(id.clone()), Some(13), Some(12))
        );
        assert_eq!(cmd.payload, json!({"threadId":"opaque","observe":true}));
        assert!(request(&s, "revoke").is_err());
        s.start_stale = true;
        assert!(request(&s, "allow").is_err());
        s.start_stale = false;
        panel["observingMission"] = json!(true);
        panel["enabled"] = json!(false);
        let event = json!({"target":{"threadId":"opaque","missionId":id,"agentId":"slp.local"},
            "cursor":7,"atMs":1760000000000u64,"sourceId":"safe & visible","kind":"missionStatus","status":"planning"});
        let mut unrelated = event.clone();
        unrelated["target"]["missionId"] = json!("someone-else");
        unrelated["sourceId"] = json!("do not show");
        panel["observations"] = json!([event, unrelated]);
        s.data.as_mut().unwrap().missions[0].supervisor = Some(panel.clone());
        assert!(request(&s, "allow").is_err());
        assert_eq!(
            request(&s, "revoke").unwrap().payload,
            json!({"threadId":"opaque","observe":false})
        );
        let html = s.render();
        assert!(html.contains("Paused") && html.contains("safe &amp; visible"));
        assert!(!html.contains("do not show"));
        panel["observingMission"] = json!(false);
        s.data.as_mut().unwrap().missions[0].supervisor = Some(panel);
        assert!(!s.render().contains("safe &amp; visible"));
        assert!(request(&s, "allow").is_err());
    }

    #[test]
    fn pending_hint_hides_status_until_an_authoritative_revision_without_rebinding() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        s.supervisor_mission = s.selected.clone();
        let mut w = s.data.clone().unwrap();
        w.capabilities.push(observation::ACTION.into());
        let target = json!({"threadId":"local-one","missionId":s.selected,"agentId":"slp.local"});
        w.missions[0].supervisor = Some(
            json!({"missionId":s.selected,"threadId":"local-one","generation":5,
            "localOnly":true,"attached":true,"enabled":true,"pendingCancellation":0,"profileAvailable":true,
            "canObserveMission":true,"observingMission":true,"observations":[{
            "target":target,"kind":"missionStatus","status":"planning","sourceId":"planning-private",
            "atMs":1234567890000u64,"cursor":7}]}),
        );
        assert!(s.receive(w.clone()));
        assert!(s.render().contains("planning-private"));
        assert!(s.render().contains("Recording local"));
        assert!(s.hint("p%3A1", "14", "14"));
        for _ in 0..2 {
            let html = s.render();
            assert!(html.contains("Refresh to confirm status access"));
            assert!(!html.contains("planning-private") && !html.contains("Recording local"));
            assert!(s.command("r".into(), observation::ACTION, "allow").is_err());
            let revoke = s
                .command("r".into(), observation::ACTION, "revoke")
                .unwrap();
            assert_eq!(
                revoke.payload,
                json!({"observe":false,"threadId":"local-one"})
            );
            assert_eq!(revoke.expected_revision, Some(w.revision));
            assert_eq!(
                s.command("r".into(), "stop", "").unwrap().expected_revision,
                Some(8)
            );
            w.revision += 1;
            assert!(s.receive(w.clone()));
        }
        assert!(s.render().contains("planning-private"));
        s.start_stale = true; // command returned 409 while the channel was offline
        assert!(!s.render().contains("planning-private"));
        w.revision += 1;
        w.missions[0].supervisor.as_mut().unwrap()["observingMission"] = json!(false);
        assert!(s.receive(w));
        assert!(!s.render().contains("planning-private"));
        assert!(s.render().contains("Allow status updates"));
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
    fn refresh_can_reuse_only_the_entire_current_authorized_view() {
        let mut s = state();
        let original = s.data.clone().unwrap();
        assert!(s.unchanged_refresh(&original));

        let mut changed = original.clone();
        changed.capabilities.clear();
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.missions[0].status = "stopped".into();
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.supervisor = Some(json!({"enabled": false}));
        assert!(!s.unchanged_refresh(&changed));
        // Router observations can expire without any SQLite revision change.
        let mut changed = original.clone();
        changed.router = Some(json!({"source":"cockpit-tools","status":"stale"}));
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.notice = Some("Runtime offline".into());
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.profiles[0].eligibility = None;
        assert!(!s.unchanged_refresh(&changed));

        s.notice = Some("Access denied.".into());
        assert!(!s.unchanged_refresh(&original));
        s.notice = None;
        s.start_stale = true;
        assert!(!s.unchanged_refresh(&original));
        s.start_stale = false;
        assert!(s.hint("p%3A1", "13", "13"));
        assert!(!s.unchanged_refresh(&original));
        s.deny_access("refresh", 403);
        assert!(!s.unchanged_refresh(&original));
    }

    #[test]
    fn revision_hint_is_monotonic_scoped_and_never_a_snapshot() {
        let mut s = state();
        for value in [
            "",
            "0",
            "12",
            "13 ",
            " 13",
            "+13",
            "013",
            "-1",
            "13.0",
            "hello",
            "18446744073709551616",
        ] {
            assert!(!s.hint("p%3A1", value, value));
        }
        assert!(!s.hint("p%3A1", "14", "13"));
        assert!(!s.hint("q", "13", "13"));
        assert!(s.start_profile().is_ok());
        let before = s.data.clone().unwrap();
        assert!(s.hint("p%3A1", "14", "14"));
        assert!(!s.hint("p%3A1", "14", "14"));
        assert!(!s.hint("p%3A1", "13", "13"));
        assert!(s.command("s".into(), "start", "new").is_err());
        assert_eq!(
            s.command("r".into(), "stop", "").unwrap().expected_revision,
            Some(8)
        );
        assert_eq!(s.data.as_ref().unwrap(), &before);
        let mut reply = before;
        reply.revision = 13;
        assert!(s.receive(reply.clone()));
        assert!(s.start_stale);
        assert_eq!(s.pending_revision, Some(14));
        reply.revision = 14;
        assert!(s.receive(reply));
        assert!(s.start_profile().is_ok());
        assert_eq!(s.pending_revision, None);
        let max = u64::MAX.to_string();
        assert!(s.hint("p%3A1", &max, &max));
        s.deny_access("refresh", 403);
        assert!(!s.hint("p%3A1", &max, &max));
        assert_eq!(s.pending_revision, None);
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
        assert_eq!(s.data.as_ref().unwrap().revision, 12);
        assert!(s.command("s".into(), "stop", "").is_ok());
        s.selected = None;
        assert!(s.command("r".into(), "start", "Plan").is_err());
        assert!(s.render().contains(r#"<button class="primary" disabled"#));
        assert!(s.receive(s.data.clone().unwrap()));
        assert!(s.command("r".into(), "start", "Plan").is_ok());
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
    fn desktop_recovery_never_grants_access_or_requests_a_browser_code() {
        let mut s = Session {
            desktop: true,
            ..Default::default()
        };
        assert!(!s.paired && !s.allowed("start"));
        assert!(s.render().contains("Checking workspace"));
        for (action, status) in [("refresh", 401), ("refresh", 403), ("stop", 403)] {
            assert!(s.receive(state().data.unwrap()));
            assert!(s.allowed("stop"));
            s.inspect = true;
            s.deny_access(action, status);
            assert!(s.data.is_none() && !s.paired && !s.inspect && !s.allowed("stop"));
            let page = s.render();
            assert!(page.contains("local workspace") && page.contains("data-action=\"refresh\""));
            assert!(!page.contains("pair") && !page.contains("token") && !page.contains("Dự án"));
        }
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
    #[test]
    fn supervisor_is_not_a_mission_and_uses_only_granted_chat_and_profile() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        let w = s.data.as_mut().unwrap();
        w.supervisor = Some(
            json!({"threadId":"%3Aβ","attached":false,"ceiling":[],"availableProfileIds":["advisor"]}),
        );
        w.profiles.push(ProfileRow {
            id: "advisor".into(),
            name: "Local advisory".into(),
            role: "supervisor".into(),
            ..Default::default()
        });
        w.capabilities.push("supervisor.attach".into());
        assert!(s
            .command("r".into(), "supervisor.attach", "lead@1")
            .is_err());
        let c = s
            .command("r".into(), "supervisor.attach", "advisor")
            .unwrap();
        assert_eq!(c.payload, json!({"threadId":"%3Aβ","profileId":"advisor"}));
        assert_eq!((c.generation, c.mission_id), (Some(0), None));
        assert!(s.render().contains("Attach Supervisor"));
        s.data.as_mut().unwrap().supervisor = Some(
            json!({"attached":true,"threadId":"A","generation":2,"enabled":false,"pendingCancellation":1,"profileAvailable":true}),
        );
        s.data
            .as_mut()
            .unwrap()
            .capabilities
            .push("supervisor.enable".into());
        assert!(s.command("r".into(), "supervisor.enable", "").is_err());
        assert!(!s.render().contains("Attach Supervisor"));
    }

    #[test]
    fn catalog_shows_evidence_not_an_inferred_native_launch() {
        let mut s = state();
        s.panel = Panel::Router;
        s.inspect = true;
        s.data.as_mut().unwrap().router = Some(json!({
            "instanceId":"router-01","refreshAt":90,
            "catalog":{"data":[{"id":"m<&","displayName":null,"ownedBy":"donor","capabilities":["text"],"reasoningEfforts":["high"],"contextLength":2048}]},
            "quota":{"data":{"scope":"api_key_account_pool","updatedAt":82,"missingAccountCount":2,"weekly":{"remainingPercent":152,"capacityPercent":300,"remainingBasisPoints":5066}}},
            "usage":{"data":{"range":"week","updatedAtMs":81500,"inputTokens":44,"outputTokens":23}}}));
        let html = s.render();
        for label in [
            "router-01",
            "90",
            "m&lt;&amp;",
            "donor",
            "text",
            "high",
            "2048",
            "82",
            "Missing accounts: 2",
            "152 of 300",
            "50.66%",
            "week",
            "81500",
            "44",
            "23",
        ] {
            assert!(html.contains(label), "missing {label}");
        }
        assert!(!html.contains("Launch model"));
    }
    #[test]
    fn no_router_does_not_fabricate_telemetry_or_a_run() {
        let mut s = state();
        s.panel = Panel::Router;
        s.inspect = true;
        s.data.as_mut().unwrap().router = Some(
            json!({"schemaVersion":1,"source":"cockpit-tools","status":"unconfigured","pin":null}),
        );
        let html = s.render();
        assert!(html.contains("No Cockpit router configured"));
        assert!(!html.contains("Active run"));
        assert!(!html.contains("progress"));
        assert!(!html.contains("<article>"));
        s.data.as_mut().unwrap().router = Some(
            json!({"status":"offline","instanceId":"a","pin":{"requested":"X","effective":"Y","execution":"router_api","reasoning":"high","observedAt":30}}),
        );
        let html = s.render();
        for label in [
            "offline",
            "Active run",
            "Requested · X",
            "Catalog alias: <code>Y</code>",
            "Actual model and provider used: Unknown.",
            "Pinned · 30",
        ] {
            assert!(html.contains(label));
        }
    }
    #[test]
    fn changed_lead_role_reselects_an_authorized_alternative_or_disables_start() {
        let mut s = state();
        let mut w = s.data.clone().unwrap();
        w.profiles[0].role = "engineer".into();
        w.profiles.push(ProfileRow {
            id: "fallback".into(),
            role: "lead".into(),
            version: 3,
            eligibility: Some(planning()),
            ..Default::default()
        });
        w.revision += 1;
        assert!(s.receive(w.clone()));
        assert_eq!(s.profile.as_deref(), Some("fallback"));
        let c = s.command("test".into(), "start", "Plan").unwrap();
        assert_eq!(c.payload["profileId"], "fallback");
        assert_eq!(c.payload["profileVersion"], 3);
        w.profiles[1].role = "reviewer".into();
        w.revision += 1;
        assert!(s.receive(w));
        s.selected = None;
        assert!(s.profile.is_none());
        assert!(s.render().contains("No Lead profile"));
        assert!(s.render().contains(r#"<button class="primary" disabled"#));
        assert!(s.command("test".into(), "start", "Plan").is_err());
    }
    #[test]
    fn task_and_staging_histories_keep_scope_order_and_do_not_infer_acceptance() {
        use dreaming_ui_contract::ReviewRow;
        let mut s = state();
        let m = &mut s.data.as_mut().unwrap().missions[0];
        let first = ReviewRow {
            round: 1,
            decision: "request_changes".into(),
            finding: Some("<script>private()</script>".into()),
            commit: "first-head".into(),
            attempt_id: "a%3A".into(),
            ..Default::default()
        };
        let second = ReviewRow {
            round: 2,
            decision: "interrupted".into(),
            reason: Some("quota".into()),
            receipt_digests: vec!["quota-digest".into()],
            ..Default::default()
        };
        let third = ReviewRow {
            round: 3,
            decision: "pass".into(),
            commit: "next-head".into(),
            ..Default::default()
        };
        m.tasks[0].reviews = vec![first, second, third.clone()];
        m.reviews = vec![ReviewRow {
            decision: "unresolved".into(),
            commit: "staging-head".into(),
            ..Default::default()
        }];
        let html = s.render();
        assert!(!html.contains("Lead accepted"));
        assert!(html.contains("Reviewer passed · no Lead acceptance confirmed"));
        assert!(html.contains("Quota interrupted the review. No verdict."));
        assert!(html.contains("&lt;script&gt;private()&lt;/script&gt;"));
        assert!(!html.contains("<script>"));
        let (stage, task) = html.split_once("Task reviews").unwrap();
        assert!(stage.contains("staging-head") && !stage.contains("first-head"));
        assert!(task.contains("a%3A") && !task.contains("staging-head"));
        assert!(task.find("first-head").unwrap() < task.find("quota-digest").unwrap());
        assert!(task.find("quota-digest").unwrap() < task.find("next-head").unwrap());
        s.data.as_mut().unwrap().missions[0].tasks[0].reviews[2].accepted = true;
        assert_eq!(s.render().matches("Lead accepted").count(), 1);
    }

    #[test]
    fn selection_prefers_eligible_and_keeps_explicit_unavailable_choices() {
        let mut s = state();
        let mut w = s.data.take().unwrap();
        w.missions.clear();
        w.profiles.insert(
            0,
            ProfileRow {
                role: "lead".into(),
                id: "native".into(),
                eligibility: Some(dreaming_ui_contract::Eligibility {
                    can_start: false,
                    reason: "native_unbound".into(),
                    runtime: "codex".into(),
                    requested_grants: 2,
                    requested_skills: 3,
                }),
                ..Default::default()
            },
        );
        s.profile = Some("removed".into());
        assert!(s.receive(w.clone()));
        assert_eq!(s.start_profile().unwrap().id, "lead@1");
        s.profile = Some("native".into());
        assert!(s.receive(w.clone()));
        assert_eq!(s.current_profile().unwrap().id, "native");
        assert!(s.command("r".into(), "start", "Plan").is_err());
        let rendered = s.render();
        assert!(rendered.contains("No native runtime is connected"));
        assert!(rendered.contains("Permissions: 2 · Skills: 3"));
        assert!(rendered.contains(r#"<button class="primary" disabled"#));
        for gate in [
            None,
            Some(dreaming_ui_contract::Eligibility {
                reason: "future_reason".into(),
                ..planning()
            }),
        ] {
            w.profiles[0].eligibility = gate;
            assert!(s.receive(w.clone()));
            assert!(s.start_profile().is_err());
            assert!(s.command("r".into(), "start", "Plan").is_err());
            assert!(s.render().contains("Start eligibility unavailable"));
        }
    }

    #[test]
    fn a_historical_pin_never_follows_the_latest_row_or_blocks_stop() {
        let mut s = state();
        assert!(s.command("r".into(), "stop", "").is_ok());
        assert!(s.render().contains("No verified Lead pin available"));
        s.data.as_mut().unwrap().missions[0].lead_profile =
            Some(dreaming_ui_contract::RunProfileView {
                profile_id: "lead@1".into(),
                profile_version: 2,
                runtime: "planning".into(),
                provider: "local".into(),
                model: "unavailable".into(),
                permission_mode: "supervised".into(),
                manifest_digest: "&digest".into(),
                current: false,
            });
        let html = s.render();
        assert!(html.contains("lead@1 · v2") && html.contains("No longer selectable"));
        assert!(html.contains("&amp;digest") && !html.contains("lead@1 · v9"));
        assert!(html.contains("No provider, tool grants or prompt delivery"));
        assert!(s.command("r".into(), "stop", "").is_ok());
    }

    #[test]
    fn mission_advisor_uses_its_own_binding_and_never_falls_back() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        let w = s.data.as_mut().unwrap();
        w.capabilities.extend(
            [
                "supervisor.attach",
                "supervisor.enable",
                "supervisor.disable",
                "supervisor.ask",
            ]
            .map(String::from),
        );
        w.profiles.push(ProfileRow {
            id: "local-advice".into(),
            role: "supervisor".into(),
            ..Default::default()
        });
        w.supervisor = Some(
            json!({"attached":true,"threadId":"primary","conversationId":"private-primary","enabled":true,"pendingCancellation":0,"generation":7}),
        );
        let id = w.missions[0].id.clone();
        w.missions[0].supervisor = Some(
            json!({"missionId":id,"threadId":"opaque%3Aβ","localOnly":true,"attached":false,"availableProfileIds":["local-advice"]}),
        );
        assert!(s.private_binding().is_some());
        assert!(s
            .command("p".into(), "supervisor.disable", "")
            .unwrap()
            .mission_id
            .is_none());
        s.supervisor_mission = Some(id.clone());
        let c = s
            .command("a".into(), "supervisor.attach", "local-advice")
            .unwrap();
        assert_eq!(c.mission_id.as_ref(), Some(&id));
        assert_eq!((c.expected_revision, c.generation), (Some(12), Some(0)));
        assert_eq!(
            c.payload,
            json!({"threadId":"opaque%3Aβ","profileId":"local-advice"})
        );
        assert!(!s.render().contains("private-primary"));
        let active = json!({"missionId":id,"threadId":"opaque%3Aβ","localOnly":true,"attached":true,"enabled":true,
            "conversationId":"mission-advice","generation":11,"pendingCancellation":0,"profileAvailable":true});
        s.data.as_mut().unwrap().missions[0].supervisor = Some(active.clone());
        assert!(s.private_binding().is_none());
        assert!(s
            .command("p".into(), "supervisor.ask", "Not a provider")
            .is_err());
        let c = s.command("d".into(), "supervisor.disable", "").unwrap();
        assert_eq!(c.mission_id.as_ref(), Some(&id));
        assert_eq!((c.expected_revision, c.generation), (Some(12), Some(11)));
        assert_eq!(c.payload, json!({"threadId":"opaque%3Aβ"}));
        assert_eq!(
            s.command("s".into(), "stop", "").unwrap().generation,
            Some(4)
        );
        for (key, value) in [
            ("missionId", json!("other")),
            ("threadId", json!("primary")),
            ("localOnly", json!(false)),
        ] {
            let mut wrong = active.clone();
            wrong[key] = value;
            s.data.as_mut().unwrap().missions[0].supervisor = Some(wrong);
            assert!(s.command("d".into(), "supervisor.disable", "").is_err());
            assert!(!s.render().contains("mission-advice"));
            assert!(!s.render().contains("private-primary"));
        }
        let mut next = s.data.clone().unwrap();
        next.missions[0].id = "new".into();
        next.revision += 1;
        assert!(s.receive(next));
        assert!(s.advisor_panel().is_none());
        assert!(s.command("d".into(), "supervisor.disable", "").is_err());
    }
}
