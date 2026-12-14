//! Owner opt-in to local Mission lifecycle snapshots only.
//! The service chooses the source. No client-generated targets or telemetry.
use super::*;
use maud::{html, Html};

pub(super) const ACTION: &str = "supervisor.observeMission";

fn available(p: &Value) -> bool {
    p["canObserveMission"] == true && p["profileAvailable"] == true
}

fn can_grant(p: &Value) -> bool {
    available(p) && p["enabled"] == true && p["pendingCancellation"].as_u64() == Some(0)
}

// The button carries an explicit intent. Never infer a new grant from an
// outdated Revoke click if a readback changed the panel in the meantime.
pub(super) fn consent(s: &Session, p: &Value, intent: &str) -> Result<bool, &'static str> {
    if s.supervisor_mission.is_none() || p["localOnly"] != true || p["attached"] != true {
        return Err("Choose a Mission with a local Supervisor.");
    }
    match (intent, p["observingMission"].as_bool()) {
        ("revoke", Some(true)) => Ok(false),
        ("allow", Some(false)) if can_grant(p) && !s.start_stale => Ok(true),
        _ => Err("Refresh the workspace before changing status access."),
    }
}

fn observed(at: u64) -> String {
    #[cfg(target_arch = "wasm32")]
    if at <= 8_640_000_000_000_000 {
        let stamp = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(at as f64));
        return String::from(stamp.to_iso_string())
            .replace('T', " ")
            .replace('Z', " UTC");
    }
    format!("{at} UTC (ms)")
}

fn row(p: &Value, sample: &Value) -> Option<Html> {
    let target = &sample["target"];
    let status = sample["status"].as_str()?;
    if sample["kind"] != "missionStatus"
        || target["agentId"] != "slp.local"
        || target["threadId"] != p["threadId"]
        || target["missionId"] != p["missionId"]
        || !matches!(
            status,
            "draft" | "planning" | "running" | "integrating" | "completed" | "stopping" | "stopped"
        )
    {
        return None;
    }
    let mission = target["missionId"].as_str()?;
    let thread = target["threadId"].as_str()?;
    let revision = sample["cursor"].as_u64()?;
    let at = sample["atMs"].as_u64().filter(|ms| *ms > 0)?;
    let source = sample["sourceId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())?;
    Some(html! {
        details.observation data-revision=(revision) {
            summary { (status) " · Revision " (revision) br; small { (observed(at)) } }
            p { "Source · slp.local" }
            code { (source) }
            p { "Mission " code { (mission) } }
            p { "Chat " code { (thread) } }
            small { "Observed · " (at) " UTC (ms)" }
        }
    })
}

pub(super) fn section(s: &Session, p: &Value) -> Html {
    let Some(granted) = p["observingMission"].as_bool() else {
        return html! {};
    };
    if s.supervisor_mission.is_none()
        || p["localOnly"] != true
        || p["attached"] != true
        || !s.allowed(ACTION)
    {
        return html! {};
    }
    html! {
        section.mission-watch #mission-watch aria-label="Mission status access" {
            h3 { "Mission status" }
            @if granted && s.start_stale {
                p.warning role="status" { "Refresh to confirm status access." }
                // A stale request can only narrow access, never switch to Allow.
                button data-action=(ACTION) data-id="revoke" { "Revoke status access" }
            } @else if granted {
                @if !available(p) {
                    p.warning { "Status access unavailable." }
                } @else if p["enabled"] != true {
                    p.meta { "Paused. Turning on records the current status, not missed steps." }
                } @else {
                    p.meta { "Recording local status changes only." }
                }
                p.meta { "Revoking clears recorded status samples." }
                button data-action=(ACTION) data-id="revoke" { "Revoke status access" }
                @if available(p) {
                    @let samples = p["observations"].as_array().into_iter().flatten().filter_map(|e| row(p,e)).collect::<Vec<_>>();
                    @if samples.is_empty() { p.meta { "No status samples recorded." } }
                    @for sample in samples { (sample) }
                }
            } @else if available(p) {
                p.meta { "Allow this Supervisor to record the current status and changes for this Mission only. No files or transcripts." }
                button #allow-status data-action=(ACTION) data-id="allow" disabled[!can_grant(p) || s.start_stale] { "Allow status updates" }
                @if p["enabled"] != true { p.meta { "Turn on the Supervisor first." } }
            } @else {
                p.meta { "Status access unavailable." }
            }
        }
    }
}
