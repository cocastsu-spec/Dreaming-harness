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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Activity {
    chats: Option<Chats>,
    missions: Option<ActiveMissions>,
}

impl Activity {
    pub(crate) fn from_readbacks(s: &Session, w: &Workspace) -> Option<Self> {
        if !s.ready || !s.paired || s.data.as_ref()?.project_id != w.project_id {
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
            for m in &w.missions {
                match m.status.as_str() {
                    "planning" => result.planning += 1,
                    "running" => result.running += 1,
                    "integrating" => result.integrating += 1,
                    "stopping" => result.stopping += 1,
                    _ => {}
                }
            }
            result
        });
        Some(Self { chats, missions })
    }

    // A public, lossy presentation key: counts only, never actor, path or
    // conversation identifiers. A recreated panel derives its own key.
    pub(crate) fn display_key(self) -> String {
        let c = self
            .chats
            .map(|x| [x.running, x.waiting, x.stopping, x.with_output]);
        let m = self
            .missions
            .map(|x| [x.planning, x.running, x.integrating, x.stopping]);
        format!("{c:?}/{m:?}")
    }

    pub(crate) fn body(self) -> Html {
        html! {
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
                stopping: 1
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
                missions: None
            }
        );
        s.paired = false;
        assert_eq!(section(&s, &w).into_string(), "");
    }
}
