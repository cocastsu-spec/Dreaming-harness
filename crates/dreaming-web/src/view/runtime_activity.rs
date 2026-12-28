//! Project-scoped presentation of authenticated runtime readbacks. No new
//! controls, network traffic, provider claims or native process telemetry.
use super::*;
use crate::chat::Thread;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Chats {
    running: usize,
    waiting: usize,
    stopping: usize,
    with_output: usize,
}

fn output_after_request(t: &Thread) -> bool {
    let mut visible = false;
    // Never describe history from a previous request as a new turn receipt.
    // If the last user request is missing, the suffix proves nothing.
    for m in t.messages.iter().rev() {
        match m.role.as_str() {
            "user" => return visible,
            "assistant" | "tool" if !m.text.trim().is_empty() => visible = true,
            _ => {}
        }
    }
    false
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ActiveMissions {
    planning: usize,
    running: usize,
    integrating: usize,
    stopping: usize,
    // An execution phase can change while the durable Mission lifecycle
    // stays Running/Integrating. These counts overlap the lifecycle totals.
    reported_approval: usize,
    reported_blocked: usize,
    reported_recovery: usize,
}

impl ActiveMissions {
    fn reported_phases(self) -> [usize; 3] {
        [self.reported_approval, self.reported_blocked, self.reported_recovery]
    }

    fn has_reported_attention(self) -> bool {
        self.reported_phases().iter().any(|count| *count != 0)
    }
}

// These are fixed presentation states of the accepted native Chat readback,
// not an installed-tool inventory, identity, provider login or launch permit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ConfiguredSlot {
    #[default]
    Unknown,
    ReportedConfigured,
    ReportedUnavailable,
}

impl ConfiguredSlot {
    fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Configuration status unknown",
            Self::ReportedConfigured => "Configured executable reported",
            Self::ReportedUnavailable => "Unavailable in last readback",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct NativeRuntimes {
    codex: ConfiguredSlot,
    claude: ConfiguredSlot,
    codex_edit_option: bool,
}

impl NativeRuntimes {
    fn from_readback(s: &Session, accepted: &Workspace) -> Option<Self> {
        // Paired browser views do not acquire a desktop configuration panel.
        if !s.desktop { return None; }
        let unknown = Self::default();
        let Some(chat) = s.chat.snapshot.as_ref().filter(|chat| {
            s.paired && s.ready && !accepted.project_id.is_empty()
                && !s.start_stale && s.pending_revision.is_none() && s.notice.is_none()
                && s.chat.feedback_error().is_none()
                && chat.local && chat.project_id == accepted.project_id
        }) else { return Some(unknown); };

        // The native host reports exactly these two known slots. Never
        // infer absence from a missing row or use arbitrary names/detail.
        if chat.providers.len() > 2 || chat.providers.iter().any(|p| {
            !matches!(p.provider.as_str(), "codex" | "claude")
        }) {
            return Some(unknown);
        }
        let slot = |id: &str| {
            let mut rows = chat.providers.iter().filter(|row| row.provider == id);
            let Some(row) = rows.next() else { return ConfiguredSlot::Unknown; };
            if rows.next().is_some() { return ConfiguredSlot::Unknown; }
            if row.available { ConfiguredSlot::ReportedConfigured }
            else { ConfiguredSlot::ReportedUnavailable }
        };
        let codex = slot("codex");
        let claude = slot("claude");
        Some(Self {
            codex, claude,
            codex_edit_option: codex == ConfiguredSlot::ReportedConfigured && chat.workspace_write_available,
        })
    }

    fn body(self) -> Html {
        html! {
            h4 #runtime-native-label { "Local native runtimes" }
            dl aria-labelledby="runtime-native-label" {
                dt { "Codex" } dd #runtime-native-codex { (self.codex.label()) }
                dt { "Claude Code" } dd #runtime-native-claude { (self.claude.label()) }
            }
            @if self.codex == ConfiguredSlot::ReportedConfigured {
                p.meta { "Codex: read-only chat by default."
                    @if self.codex_edit_option {
                        " Workspace-edit option reported available; launch is checked separately."
                    } @else {
                        " Workspace-edit option not reported available."
                    }
                }
            }
            @if self.claude == ConfiguredSlot::ReportedConfigured {
                p.meta { "Claude Code: restricted chat, tools disabled." }
            }
            p.meta { "Last accepted project readback, not an installed-tool inventory or a live provider check. Configuration does not confirm login, model availability or inference. Profile and Mission readiness are separate." }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Activity {
    chats: Option<Chats>,
    missions: Option<ActiveMissions>,
    native: Option<NativeRuntimes>,
}

impl Activity {
    pub(crate) fn from_readbacks(s: &Session, w: &Workspace) -> Option<Self> {
        let accepted = s.data.as_ref()?;
        if !s.ready || !s.paired || accepted.project_id != w.project_id {
            return None;
        }
        let chats = s
            .chat
            .snapshot
            .as_ref()
            .filter(|chat| chat.project_id == w.project_id && s.chat.feedback_error().is_none())
            .map(|chat| {
                let mut result = Chats::default();
                for t in &chat.threads {
                    if t.supervisor_for.is_some()
                        || t.cockpit_pin.is_some()
                        || !matches!(t.provider.as_str(), "codex" | "claude")
                        || !t.active()
                    {
                        continue;
                    }
                    if t.stopping {
                        result.stopping += 1;
                    } else if t.status == "approval" || t.approval.is_some() {
                        result.waiting += 1;
                    } else {
                        result.running += 1;
                    }
                    result.with_output += usize::from(output_after_request(t));
                }
                result
            });
        let missions = (!s.start_stale && s.pending_revision.is_none()).then(|| {
            let mut result = ActiveMissions::default();
            // The Session owns the accepted workspace. Never use a different
            // supplied same-project projection as new phase evidence.
            for m in &accepted.missions {
                match m.status.as_str() {
                    "planning" => result.planning += 1,
                    "running" => result.running += 1,
                    "integrating" => result.integrating += 1,
                    "stopping" => result.stopping += 1,
                    _ => continue,
                }
                // Only the exact phases reported by workflow/worker. Do not
                // infer a usable approval, actual worker, or live execution.
                match m.execution.as_ref().map(|run| run.phase.as_str()) {
                    Some("awaiting_approval") => result.reported_approval += 1,
                    Some("blocked" | "blocked.review_limit") => result.reported_blocked += 1,
                    Some("recovery") => result.reported_recovery += 1,
                    _ => {}
                }
            }
            result
        });
        Some(Self { chats, missions, native: NativeRuntimes::from_readback(s, accepted) })
    }

    // A public, lossy presentation key: counts and fixed local slot states
    // only, never actor, path or conversation identifiers. A recreated panel
    // derives its own key.
    pub(crate) fn display_key(self) -> String {
        let c = self
            .chats
            .map(|x| [x.running, x.waiting, x.stopping, x.with_output]);
        let m = self
            .missions
            .map(|x| [x.planning, x.running, x.integrating, x.stopping]);
        let base = format!("{c:?}/{m:?}");
        // Preserve the existing zero-attention key. A change only in the
        // reported phases must still refresh the already-mounted summary.
        let base = if let Some(m) = self.missions.filter(|m| m.has_reported_attention()) {
            format!("{base}/{:?}", m.reported_phases())
        } else {
            base
        };
        // The existing mounted inert summary must also repaint when only
        // these fixed native slot states change. No raw provider fields.
        if let Some(native) = self.native {
            format!("{base}/native:{native:?}")
        } else { base }
    }

    pub(crate) fn body(self) -> Html {
        html! {
            @if let Some(native) = self.native { (native.body()) }
            h4 #runtime-direct-label { "Direct chats" }
            @if let Some(c) = self.chats {
                @if c.running + c.waiting + c.stopping == 0 {
                    p.meta { "No active direct chats reported." }
                } @else {
                    dl aria-labelledby="runtime-direct-label" {
                        dt { "Running" } dd #runtime-direct-running { (c.running) }
                        dt { "Waiting for approval" } dd #runtime-direct-waiting { (c.waiting) }
                        dt { "Stop requested" } dd #runtime-direct-stopping { (c.stopping) }
                        dt { "With output after latest request" } dd #runtime-direct-output { (c.with_output) }
                    }
                }
            } @else {
                p.meta #runtime-direct-unavailable { "Direct chat status unavailable. Use Refresh workspace for another read." }
            }
            h4 #runtime-missions-label { "Missions" }
            @if let Some(m) = self.missions {
                @if m.planning + m.running + m.integrating + m.stopping == 0 {
                    p.meta { "No active missions reported." }
                } @else {
                    dl aria-labelledby="runtime-missions-label" {
                        dt { "Planning" } dd #runtime-mission-planning { (m.planning) }
                        dt { "Running" } dd #runtime-mission-running { (m.running) }
                        dt { "Integrating" } dd #runtime-mission-integrating { (m.integrating) }
                        dt { "Stopping" } dd #runtime-mission-stopping { (m.stopping) }
                    }
                    @if m.planning > 0 { p.meta { "Planning alone does not confirm execution." } }
                    @if m.has_reported_attention() {
                        h4 #runtime-mission-phases-label { "Reported execution phases" }
                        dl aria-labelledby="runtime-mission-phases-label" {
                            dt { "Awaiting approval" } dd #runtime-mission-phase-approval { (m.reported_approval) }
                            dt { "Blocked" } dd #runtime-mission-phase-blocked { (m.reported_blocked) }
                            dt { "Recovery" } dd #runtime-mission-phase-recovery { (m.reported_recovery) }
                        }
                        p.meta { "Included in the lifecycle totals above. A reported phase is not proof of an available approval, active worker or live execution." }
                    }
                }
            } @else {
                p.meta #runtime-missions-unavailable { "Mission status needs a fresh workspace read." }
            }
        }
    }
}

pub(super) fn section(s: &Session, w: &Workspace) -> Html {
    let Some(summary) = Activity::from_readbacks(s, w) else {
        return html! {};
    };
    html! {
        section #runtime-activity aria-labelledby="runtime-activity-title" {
            h3 #runtime-activity-title { "Runtime activity" }
            p.meta { "Last confirmed status in this project. These are conversations and missions, not worker counts." }
            div #runtime-activity-summary data-state=(summary.display_key()) { (summary.body()) }
            // No terminal readback is available. This notice is static and
            // separate from the refreshed chat/mission counts.
            @if s.desktop {
                h4 #runtime-terminal-label { "Local terminal sessions" }
                p.meta #runtime-terminal-unavailable { "Terminal session information is unavailable in this view. No session count or status is reported." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn row(id: &str, provider: &str, state: &str, messages: Value) -> Value {
        json!({"id":id,"provider":provider,"title":"EXCLUDE PRIVATE TITLE",
            "turnId":"fixture-turn","status":state,"messages":messages,"stopping":false})
    }

    fn session(rows: Vec<Value>) -> Session {
        let mut chat = crate::chat::Chat::default();
        chat.snapshot = Some(
            serde_json::from_value(json!({
                "projectId": "owner-checkout", "providers": [], "threads": rows
            }))
            .unwrap(),
        );
        Session {
            paired: true,
            ready: true,
            data: Some(Workspace {
                project_id: "owner-checkout".into(),
                missions: [
                    "planning",
                    "running",
                    "integrating",
                    "stopping",
                    "completed",
                ]
                .into_iter()
                .map(|state| MissionRow {
                    status: state.into(),
                    ..Default::default()
                })
                .collect(),
                ..Default::default()
            }),
            chat,
            ..Default::default()
        }
    }

    fn local_runtime_session(providers: Value, edit_option: bool) -> Session {
        let mut s = session(Vec::new());
        s.desktop = true;
        s.chat.snapshot = Some(serde_json::from_value(json!({
            "projectId":"owner-checkout", "workspaceWriteAvailable":edit_option,
            "providers":providers, "threads":[]
        })).unwrap());
        s.chat.snapshot.as_mut().unwrap().local = true;
        s
    }

    fn slot(id: &str, available: bool) -> Value {
        json!({"provider":id,"available":available,"detail":"PRIVATE_PROVIDER_DETAIL"})
    }

    #[test]
    fn native_runtime_slots_report_configuration_without_login_or_grant_and_repaint() {
        let mut s = local_runtime_session(json!([slot("codex", true), slot("claude", false)]), true);
        let before = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert_eq!(before.native, Some(NativeRuntimes {
            codex: ConfiguredSlot::ReportedConfigured, claude: ConfiguredSlot::ReportedUnavailable,
            codex_edit_option: true,
        }));
        let html = before.body().into_string();
        assert!(html.contains("<dd id=\"runtime-native-codex\">Configured executable reported</dd>"));
        assert!(html.contains("<dd id=\"runtime-native-claude\">Unavailable in last readback</dd>"));
        assert!(html.contains("Read-only") || html.contains("read-only chat by default"));
        assert!(html.contains("Workspace-edit option reported available; launch is checked separately."));
        assert!(html.contains("Configuration does not confirm login, model availability or inference."));
        assert!(!html.contains("restricted chat, tools disabled") && !html.contains("PRIVATE_PROVIDER_DETAIL"));
        assert!(!html.contains("data-action=") && !before.display_key().contains("PRIVATE_PROVIDER_DETAIL"));

        // The readback can change a provider slot without changing the
        // conversation/mission totals or replacing the Details panel.
        let chat = s.chat.snapshot.as_mut().unwrap();
        chat.providers[0].available = false;
        chat.providers[1].available = true;
        let changed = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert_eq!((changed.chats, changed.missions), (before.chats, before.missions));
        assert_ne!(changed.display_key(), before.display_key());
        let html = changed.body().into_string();
        assert!(html.contains("<dd id=\"runtime-native-codex\">Unavailable in last readback</dd>"));
        assert!(html.contains("<dd id=\"runtime-native-claude\">Configured executable reported</dd>"));
        assert!(html.contains("Claude Code: restricted chat, tools disabled."));
        assert!(!html.contains("Workspace-edit option") && !html.contains("PRIVATE_PROVIDER_DETAIL"));

        let chat = s.chat.snapshot.as_mut().unwrap();
        chat.providers[0].available = true;
        chat.workspace_write_available = false;
        let no_edits = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert!(!no_edits.native.unwrap().codex_edit_option);
        assert!(no_edits.body().into_string().contains("Workspace-edit option not reported available."));
        s.chat.snapshot.as_mut().unwrap().workspace_write_available = true;
        let edits = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert_ne!(edits.display_key(), no_edits.display_key());
        s.chat.snapshot.as_mut().unwrap().providers[0].detail = "DIFFERENT_PRIVATE_DETAIL".into();
        let same = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert_eq!(same.display_key(), edits.display_key());
        assert!(!same.body().into_string().contains("DIFFERENT_PRIVATE_DETAIL"));
    }

    #[test]
    fn native_runtime_slots_fail_closed_on_missing_duplicate_unknown_or_overbound_rows() {
        for (rows, expected) in [
            (json!([]), NativeRuntimes::default()),
            (json!([slot("codex", true)]), NativeRuntimes {
                codex: ConfiguredSlot::ReportedConfigured, claude: ConfiguredSlot::Unknown, codex_edit_option: true }),
            (json!([slot("codex", false), slot("codex", true)]), NativeRuntimes::default()),
            (json!([slot("codex", true), slot("PRIVATE_UNKNOWN_PROVIDER", true)]), NativeRuntimes::default()),
            (json!([slot("codex", true), slot("claude", true), slot("claude", false)]), NativeRuntimes::default()),
        ] {
            let s = local_runtime_session(rows, true);
            let summary = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
            assert_eq!(summary.native, Some(expected));
            let html = summary.body().into_string();
            assert!(!html.contains("PRIVATE_PROVIDER_DETAIL") && !html.contains("PRIVATE_UNKNOWN_PROVIDER"));
            assert!(!summary.display_key().contains("PRIVATE_"));
            if expected == NativeRuntimes::default() {
                assert_eq!(html.matches("Configuration status unknown").count(), 2);
                assert!(!html.contains("Configured executable reported") && !html.contains("Workspace-edit option"));
            }
        }
    }

    #[test]
    fn native_runtime_slots_use_only_matching_accepted_desktop_readback_and_retire_stale() {
        let fixture = || local_runtime_session(json!([slot("codex", true), slot("claude", true)]), true);
        let changes: [fn(&mut Session); 7] = [
            |s| s.start_stale = true,
            |s| s.pending_revision = Some(9),
            |s| s.notice = Some("PRIVATE_NOTICE".into()),
            |s| s.chat.error = Some("PRIVATE_ERROR".into()),
            |s| s.chat.snapshot = None,
            |s| s.chat.snapshot.as_mut().unwrap().local = false,
            |s| s.chat.snapshot.as_mut().unwrap().project_id = "foreign".into(),
        ];
        for change in changes {
            let mut s = fixture();
            let positive = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
            change(&mut s);
            let retired = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
            assert_eq!(retired.native, Some(NativeRuntimes::default()));
            assert_ne!(retired.display_key(), positive.display_key());
            let html = retired.body().into_string();
            assert_eq!(html.matches("Configuration status unknown").count(), 2);
            assert!(!html.contains("Configured executable reported") && !html.contains("Workspace-edit option"));
            assert!(!html.contains("PRIVATE_NOTICE") && !html.contains("PRIVATE_ERROR"));
        }
        let mut s = fixture();
        let mut supplied = s.data.clone().unwrap();
        supplied.project_id = "other".into();
        assert!(Activity::from_readbacks(&s, &supplied).is_none());
        s.ready = false;
        assert!(Activity::from_readbacks(&s, s.data.as_ref().unwrap()).is_none());
        s.ready = true;
        s.paired = false;
        assert!(Activity::from_readbacks(&s, s.data.as_ref().unwrap()).is_none());
        s.paired = true;
        s.desktop = false;
        let remote = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert!(remote.native.is_none() && !remote.body().into_string().contains("runtime-native-label"));
        assert!(!remote.display_key().contains("/native:"));
        s.chat.snapshot.as_mut().unwrap().providers[0].available = false;
        let remote_changed = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert_eq!(remote, remote_changed);
        assert_eq!(remote.display_key(), remote_changed.display_key());
        assert_eq!(remote.body().into_string(), remote_changed.body().into_string());
    }

    #[test]
    fn counts_separate_active_direct_missions_and_actual_output_only() {
        let mut stopping = row("stop", "codex", "running", json!([]));
        stopping["stopping"] = json!(true);
        let mut routed = row("routed", "codex", "running", json!([]));
        routed["cockpitPin"] = json!({"opaque":"NO-LEAK"});
        let mut supervisor = row("supervisor", "codex", "approval", json!([]));
        supervisor["supervisorFor"] = json!("another-scope");
        let s = session(vec![
            row(
                "valid-output",
                "codex",
                "running",
                json!([
                {"role":"user","text":"private user"},
                {"role":"assistant","text":"private response"}]),
            ),
            row(
                "old-output",
                "claude",
                "running",
                json!([
                {"role":"assistant","text":"previous"},
                {"role":"user","text":"new"}]),
            ),
            row(
                "missing-request",
                "codex",
                "running",
                json!([
                {"role":"tool","text":"unbound"}]),
            ),
            row("waiting", "codex", "approval", json!([])),
            stopping,
            routed,
            supervisor,
            row("settled", "codex", "completed", json!([])),
            row("unknown", "unknown", "running", json!([])),
        ]);
        let w = s.data.as_ref().unwrap();
        let v = Activity::from_readbacks(&s, w).unwrap();
        assert_eq!(
            v.chats,
            Some(Chats {
                running: 3,
                waiting: 1,
                stopping: 1,
                with_output: 1
            })
        );
        assert_eq!(
            v.missions,
            Some(ActiveMissions {
                planning: 1,
                running: 1,
                integrating: 1,
                stopping: 1,
                ..Default::default()
            })
        );
        let visible = section(&s, w).into_string();
        for private in [
            "private user",
            "private response",
            "EXCLUDE PRIVATE TITLE",
            "owner-checkout",
            "another-scope",
            "NO-LEAK",
        ] {
            assert!(!visible.contains(private));
        }
    }

    #[test]
    fn desktop_runtime_distinguishes_unavailable_terminal_information_from_empty_counts() {
        let mut s = session(Vec::new());
        s.desktop = true;
        s.data.as_mut().unwrap().missions.clear();
        let w = s.data.clone().unwrap();
        let empty = section(&s, &w).into_string();
        assert!(empty.contains("No active direct chats reported."));
        assert!(empty.contains("No active missions reported."));
        assert_eq!(empty.matches("Local terminal sessions").count(), 1);
        assert!(empty.contains("Terminal session information is unavailable in this view."));
        assert!(empty.contains("No session count or status is reported."));
        assert!(!empty.contains("data-action="));
        // The normal readback refresh updates summary.body only.
        let summary = Activity::from_readbacks(&s, &w).unwrap();
        assert!(!summary
            .body()
            .into_string()
            .contains("runtime-terminal-unavailable"));

        s.chat.error = Some("unconfirmed".into());
        s.pending_revision = Some(2);
        let error = section(&s, &w).into_string();
        assert!(error.contains("runtime-direct-unavailable"));
        assert!(error.contains("runtime-missions-unavailable"));
        assert!(error.contains("runtime-terminal-unavailable"));
    }

    #[test]
    fn local_terminal_notice_requires_the_authenticated_matching_desktop_view() {
        let mut s = session(Vec::new());
        let w = s.data.clone().unwrap();
        let browser = section(&s, &w).into_string();
        assert!(browser.contains("Runtime activity"));
        assert!(!browser.contains("runtime-terminal-label"));
        assert!(!browser.contains("runtime-terminal-unavailable"));

        s.desktop = true;
        s.ready = false;
        assert_eq!(section(&s, &w).into_string(), "");
        s.ready = true;
        s.paired = false;
        assert_eq!(section(&s, &w).into_string(), "");
        s.paired = true;
        let mut other = w;
        other.project_id = "other-checkout".into();
        assert_eq!(section(&s, &other).into_string(), "");
    }

    fn run(phase: &str) -> dreaming_ui_contract::ExecutionRow {
        dreaming_ui_contract::ExecutionRow {
            phase: phase.into(),
            // The summary can report a phase, never its approval identity,
            // text, receipt, error or whether a new approval may be made.
            approval: Some(dreaming_ui_contract::MissionApproval {
                id: "PRIVATE_APPROVAL_ID".into(),
                summary: "PRIVATE_APPROVAL_SUMMARY".into(),
            }),
            error: Some("PRIVATE_EXECUTION_ERROR".into()),
            receipt: Some("PRIVATE_EXECUTION_RECEIPT".into()),
            task_review_setup_target: Some(dreaming_ui_contract::TaskReviewSetupTarget {
                base_commit: "PRIVATE_SETUP_BASE".into(),
                candidate_commit: "PRIVATE_SETUP_CANDIDATE".into(),
                candidate_digest: "PRIVATE_SETUP_DIGEST".into(),
            }),
            mission_budget_readback: None,
            mission_local_step_custody: None,
        }
    }

    #[test]
    fn mission_attention_changes_summary_key_without_changing_lifecycle_counts() {
        let mut s = session(Vec::new());
        let before = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        let missions = &mut s.data.as_mut().unwrap().missions;
        missions[0].execution = Some(run("awaiting_approval"));
        missions[1].execution = Some(run("blocked.review_limit"));
        missions[2].execution = Some(run("blocked"));
        missions[3].execution = Some(run("recovery"));
        let w = s.data.as_ref().unwrap();
        let reported = Activity::from_readbacks(&s, w).unwrap();
        assert_eq!(reported.missions, Some(ActiveMissions {
            planning: 1, running: 1, integrating: 1, stopping: 1,
            reported_approval: 1, reported_blocked: 2, reported_recovery: 1
        }));
        assert_ne!(before.display_key(), reported.display_key());
        let html = section(&s, w).into_string();
        for mark in [
            r#"<dd id="runtime-mission-phase-approval">1</dd>"#,
            r#"<dd id="runtime-mission-phase-blocked">2</dd>"#,
            r#"<dd id="runtime-mission-phase-recovery">1</dd>"#,
            "Included in the lifecycle totals above.",
            "not proof of an available approval, active worker or live execution",
        ] {
            assert!(html.contains(mark), "{mark}");
        }
        for private in ["PRIVATE_APPROVAL_ID", "PRIVATE_APPROVAL_SUMMARY",
            "PRIVATE_EXECUTION_ERROR", "PRIVATE_EXECUTION_RECEIPT", "PRIVATE_SETUP_BASE",
            "PRIVATE_SETUP_CANDIDATE", "PRIVATE_SETUP_DIGEST", "blocked.review_limit"] {
            assert!(!html.contains(private));
            assert!(!reported.display_key().contains(private));
        }
        // Same lifecycle; only the exact reported phase changes. Existing
        // browser runtime_activity::sync compares this presentation key.
        s.data.as_mut().unwrap().missions[1].execution = Some(run("awaiting_approval"));
        let changed = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert_ne!(reported.display_key(), changed.display_key());
        for m in &mut s.data.as_mut().unwrap().missions {
            m.execution = None;
        }
        let cleared = Activity::from_readbacks(&s, s.data.as_ref().unwrap()).unwrap();
        assert_eq!(before, cleared);
        assert_eq!(before.display_key(), cleared.display_key());
        assert!(!cleared.body().into_string().contains("runtime-mission-phases-label"));
    }

    #[test]
    fn mission_attention_uses_only_accepted_active_exact_phases_and_hides_stale() {
        let mut s = session(Vec::new());
        let missions = &mut s.data.as_mut().unwrap().missions;
        missions[0].execution = Some(run("awaiting_approval"));
        // Unknown phase strings, even similar ones, are not classified.
        missions[1].execution = Some(run("blocked.future_PRIVATE_PHASE"));
        missions[2].execution = Some(run("recovery"));
        missions[3].execution = Some(run("stopped"));
        // An inconsistent terminal projection cannot turn closed work active.
        missions[4].execution = Some(run("blocked"));
        let accepted = s.data.as_ref().unwrap().clone();
        let summary = Activity::from_readbacks(&s, &accepted).unwrap();
        let m = summary.missions.unwrap();
        assert_eq!(m.reported_phases(), [1, 0, 1]);
        let html = summary.body().into_string();
        assert!(!html.contains("PRIVATE_PHASE"));
        let mut supplied = accepted.clone();
        supplied.missions[0].execution = Some(run("blocked"));
        // Even a supplied same-project view cannot substitute its phase
        // for the actual accepted Session readback.
        assert_eq!(Activity::from_readbacks(&s, &supplied).unwrap(), summary);
        supplied.project_id = "other".into();
        assert!(Activity::from_readbacks(&s, &supplied).is_none());
        s.pending_revision = Some(99);
        let stale = section(&s, &accepted).into_string();
        assert!(stale.contains("runtime-missions-unavailable"));
        assert!(!stale.contains("runtime-mission-phases-label"));
        s.pending_revision = None;
        s.start_stale = true;
        assert!(!section(&s, &accepted).into_string().contains("runtime-mission-phases-label"));
        s.paired = false;
        assert!(section(&s, &accepted).into_string().is_empty());
    }

    #[test]
    fn missing_mismatched_error_and_revoked_data_fail_closed() {
        let mut s = session(vec![row("direct", "codex", "running", json!([]))]);
        let w = s.data.clone().unwrap();
        s.chat.snapshot.as_mut().unwrap().project_id = "other-checkout".into();
        let v = Activity::from_readbacks(&s, &w).unwrap();
        assert_eq!(v.chats, None);
        assert!(v.missions.is_some());
        s.chat.snapshot.as_mut().unwrap().project_id = w.project_id.clone();
        s.chat.error = Some("unconfirmed".into());
        s.pending_revision = Some(2);
        assert_eq!(
            Activity::from_readbacks(&s, &w).unwrap(),
            Activity {
                chats: None,
                missions: None,
                native: None,
            }
        );
        s.paired = false;
        assert_eq!(section(&s, &w).into_string(), "");
    }
}
