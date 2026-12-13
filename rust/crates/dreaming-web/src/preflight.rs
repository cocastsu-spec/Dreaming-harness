//! Display an owner-requested diagnostic, never a launch permission.
use super::*;
use maud::{html, Html};

fn native_lead(p: &ProfileRow) -> bool {
    p.version > 0
        && p.role.eq_ignore_ascii_case("lead")
        && p.eligibility
            .as_ref()
            .is_some_and(|e| matches!(e.runtime.as_str(), "codex" | "claude"))
}

impl Session {
    pub(super) fn checkable_lead(&self) -> Option<&ProfileRow> {
        if !self.paired || !self.allowed("profile.preflight") || self.mission().is_some() {
            return None;
        }
        self.current_profile().filter(|p| native_lead(p))
    }
}

pub(super) fn controls(s: &Session) -> Html {
    html! {
        @if let Some(p)=s.checkable_lead() {
            div.preflight #lead-check {
                div.title {
                    button #check-lead type="button" data-action="profile.preflight" disabled[s.start_stale] { "Check Lead setup" }
                    small { "Diagnostic only · No launch" }
                }
                @if let Some(w)=s.data.as_ref() {
                    (receipt(p,w.revision))
                }
            }
        }
    }
}

fn scope(code: &str) -> Option<&'static str> {
    Some(match code {
        "profile_unavailable" => "Profile unavailable",
        "stale_profile" => "Profile version changed",
        "not_lead" => "Not a Lead profile",
        "unsupported_runtime" => "Runtime unsupported",
        "operator_unbound" => "No trusted operator binding",
        "checkout_unbound" => "No exclusive checkout",
        "checkout_mismatch" => "Checkout or environment does not match",
        "unsupported_context" => "Context delivery unsupported",
        "runtime_mismatch" => "Runtime or provider mismatch",
        "model_unavailable" => "Model or reasoning unavailable",
        "grants_unenforced" => "Permissions cannot be enforced",
        "grants_reduced" => "Permissions would be reduced",
        "missing_skill" => "Required skill missing",
        "stale_skill" => "Skill revision does not match",
        "invalid_profile" => "Invalid profile",
        "stale_manifest" => "Manifest does not match",
        "ready" => "Scope verified for this check",
        _ => return None,
    })
}
fn transport(code: &str) -> Option<&'static str> {
    Some(match code {
        "unsupported_runtime" => "Unsupported runtime",
        "invalid_selection" => "Invalid provider selection",
        "not_detected" => "CLI not detected",
        "not_approved" => "No approved connection",
        "binding_mismatch" => "Provider binding mismatch",
        "executable_unavailable" => "Executable unavailable",
        "disconnected" => "Connection lost",
        "uncertain" => "Connection status uncertain",
        "ready" => "Transport available at check time",
        _ => return None,
    })
}

pub(super) fn receipt(p: &ProfileRow, revision: u64) -> Html {
    let Some(r) = p.preflight.as_ref().filter(|r| {
        native_lead(p)
            && r.profile_id == p.id
            && r.profile_version == p.version
            && r.checked_revision > 0
            && r.checked_revision <= revision
    }) else {
        return html! {};
    };
    let scope_reason = scope(&r.scope);
    let connection = transport(&r.transport);
    let verdict = match r.decision.as_str() {
        "blocked" => "Blocked",
        "ready_for_recheck"
            if r.scope == "ready"
                && r.transport == "ready"
                && r.manifest_digest.is_some()
                && r.effective_grants.is_some()
                && r.loaded_skills.is_some() =>
        {
            "Ready for recheck"
        }
        _ => "Unverified",
    };
    html! {
        details.check-log {
            summary {
                strong { (verdict) " · v" (r.profile_version) }
                " · " (scope_reason.unwrap_or("Unknown scope"))
                " · " (connection.unwrap_or("Unknown transport"))
            }
            p { "Last check · workspace revision " (r.checked_revision) }
            p { "Profile: " code { (r.profile_id) } " · " (p.provider) " · " (p.model) }
            p { "Scope: " code { @if scope_reason.is_some(){(r.scope)} @else{"unknown"} } }
            p { "Transport: " code { @if connection.is_some(){(r.transport)} @else{"unknown"} } }
            p { "Effective grants: " @if let Some(n)=r.effective_grants{(n)} @else{"Unknown"}
                " · Skills resolved: " @if let Some(n)=r.loaded_skills{(n)} @else{"Unknown"} }
            @if let Some(hash)=&r.manifest_digest {p { "Manifest: " code {(hash)} }}
            p { "Historical check only. No mission, permission grant or model delivery." }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_ui_contract::{Eligibility, PreflightRow};

    fn state() -> Session {
        let mut s = Session::default();
        assert!(s.receive(Workspace {
            project_id: "example".into(),
            revision: 21,
            capabilities: vec!["profile.preflight".into(), "start".into()],
            profiles: vec![ProfileRow {
                role: "lead".into(),
                id: "pilot%3Aβ".into(),
                version: 2,
                eligibility: Some(Eligibility {
                    runtime: "codex".into(),
                    reason: "native_unbound".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }));
        s
    }

    #[test]
    fn check_pins_current_lead_without_mission_grant_or_draft() {
        let mut s = state();
        let mut w = s.data.clone().unwrap();
        for runtime in ["codex", "claude"] {
            w.profiles[0].eligibility.as_mut().unwrap().runtime = runtime.into();
            assert!(s.receive(w.clone()));
            let c = s
                .command("r".into(), "profile.preflight", "private input")
                .unwrap();
            assert_eq!(
                c.payload,
                json!({"profileId":"pilot%3Aβ","profileVersion":2})
            );
            assert_eq!(
                (c.expected_revision, c.generation, c.mission_id),
                (Some(21), None, None)
            );
            assert!(s.command("s".into(), "start", "Launch").is_err());
            assert!(s.render().contains("Check Lead setup"));
            assert!(s
                .profile_command("z".into(), "profile.preflight", "pilot%3Aβ", json!({}))
                .is_err());
        }
        assert!(s.hint("example", "22", "22"));
        assert!(s.command("c".into(), "profile.preflight", "").is_err());
        assert!(s
            .render()
            .contains(r#"data-action="profile.preflight" disabled"#));
        w.revision = 22;
        for mutation in [
            "planning",
            "unsupported",
            "engineer",
            "no_access",
            "missing_eligibility",
            "mission",
        ] {
            let mut next = w.clone();
            match mutation {
                "no_access" => next.capabilities.clear(),
                "engineer" => next.profiles[0].role = "engineer".into(),
                "missing_eligibility" => next.profiles[0].eligibility = None,
                "mission" => next.missions.push(MissionRow {
                    id: "other".into(),
                    ..Default::default()
                }),
                name => next.profiles[0].eligibility.as_mut().unwrap().runtime = name.into(),
            }
            assert!(s.receive(next));
            assert!(s.command("c".into(), "profile.preflight", "").is_err());
            assert!(!s.render().contains("Check Lead setup"));
        }
    }

    #[test]
    fn diagnostic_is_exact_historical_and_cannot_unlock_start() {
        let mut s = state();
        let mut w = s.data.clone().unwrap();
        let mut row = PreflightRow {
            profile_id: "pilot%3Aβ".into(),
            profile_version: 2,
            checked_revision: 21,
            decision: "blocked".into(),
            scope: "operator_unbound".into(),
            transport: "not_approved".into(),
            ..Default::default()
        };
        w.profiles[0].preflight = Some(row.clone());
        assert!(s.receive(w.clone()));
        assert!(s.render().contains("Effective grants: Unknown"));
        assert!(s.render().contains("Blocked"));
        row.decision = "ready_for_recheck".into();
        w.profiles[0].preflight = Some(row.clone());
        assert!(s.receive(w.clone()));
        assert!(!s.render().contains("Ready for recheck"));
        row.scope = "ready".into();
        row.transport = "ready".into();
        row.effective_grants = Some(0);
        row.loaded_skills = Some(1);
        row.manifest_digest = Some(format!("sha256:{}", "a".repeat(64)));
        w.profiles[0].preflight = Some(row.clone());
        assert!(s.receive(w.clone()));
        assert!(s.render().contains("Ready for recheck"));
        assert!(s.render().contains("Effective grants: 0"));
        assert!(s.command("s".into(), "start", "Draft").is_err());
        for mismatch in ["id", "version", "future"] {
            let mut other = row.clone();
            match mismatch {
                "id" => other.profile_id = "other".into(),
                "version" => other.profile_version = 1,
                _ => other.checked_revision = 22,
            }
            w.profiles[0].preflight = Some(other);
            assert!(s.receive(w.clone()));
            assert!(!s.render().contains("Ready for recheck"));
        }
        s.deny_access("refresh", 403);
        assert!(!s.render().contains("Check Lead setup"));
    }
}
