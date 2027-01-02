mod mission_handoff;
pub(crate) mod mission_page;
mod palette_names;
mod palette_provenance;
pub(crate) mod task_prerequisites;
#[cfg(test)]
mod task_identity_tests;
#[cfg(test)]
mod task_review_summary_tests;
use super::*;
use maud::{html, Html};

/// Decorative line glyph; the enclosing control supplies its accessible label.
pub(crate) fn icon(d: &str) -> Html {
    html! {
        svg.icon aria-hidden="true" focusable="false" width="16" height="16"
            viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"
            stroke-linecap="round" stroke-linejoin="round" {
            path d=(d) {}
        }
    }
}

fn label(value: &Value) -> &str {
    value.as_str().unwrap_or("Unknown")
}
fn status(s: &str) -> Html {
    html! { span.status data-state=(s) { (s) } }
}
// A disabled Start can still be attempted by keyboard. Announce the exact
// field error once at the Lead selector, never in both live regions. A server
// refusal or an unconfirmed command is a separate, persistent notice.
pub(crate) fn inline_start_alert(s: &Session) -> bool {
    s.notice.is_some()
        && s.data.is_some()
        && s.mission().is_none()
        && s.start_profile()
            .is_err_and(|why| s.notice.as_deref() == Some(why))
}

pub(crate) fn notice(s: &Session) -> Html {
    html! {
        @if let Some(n) = s.notice.as_ref().filter(|_| !inline_start_alert(s)) {
            p.warning role="alert" { (n) }
        }
        @if let Some(n) = s.data.as_ref().and_then(|w| w.notice.as_ref()) {
            details.runtime-note {
                summary {
                    @if s.mission().and_then(|m|m.lead_profile.as_ref()).is_some_and(|pin| pin.runtime=="planning") {
                        "Local planning only · "
                    }
                    "Provider availability"
                }
                p.notice { (n) }
            }
        }
    }
}

fn connect(s: &Session) -> Html {
    html! {
        main.center {
            div.connection {
                div.logo { img.mark alt="" src="/brand.png"; "Dreaming" }
                @if !s.ready {
                    p role="status" { "Checking workspace…" }
                } @else if s.desktop {
                    div {
                        h1 { "Workspace unavailable" }
                        p role="alert" { "Dreaming couldn’t open your local workspace. If this continues, close and reopen the app." }
                    }
                    button.primary type="button" data-action="refresh" { "Try again" }
                    div #busy role="status" {}
                } @else {
                    @if !s.paired {
                        div {
                            h1 { "Connect this browser" }
                            p #pair-help { "Enter the one-time code from the Dreaming server running on this device." }
                        }
                        form data-action="pair" {
                            label for="token" { "Pairing code" }
                            input #token type="password" required autofocus autocomplete="off"
                                spellcheck="false" aria-describedby="pair-help";
                            button.primary type="submit" { "Connect" (icon("M4 12h16m-6-6 6 6-6 6")) }
                        }
                    }
                    (notice(s))
                    button.link data-action="refresh" { "Try again" }
                }
            }
        }
    }
}

fn profile_select(s: &Session, w: &Workspace) -> Html {
    html! {
        select #lead aria-label="Lead profile" aria-describedby="start-info" {
            @if !w.profiles.iter().any(|p|p.role.eq_ignore_ascii_case("lead")) {
                option disabled selected { "No Lead profile" }
            }
            @for p in w.profiles.iter().filter(|p|p.role.eq_ignore_ascii_case("lead")) {
                option value=(p.id) selected[s.profile.as_deref()==Some(&p.id)] {
                    (p.name)
                    @if !p.model.is_empty() && !(p.model=="unavailable" && eligible(p)) { " · " (p.model) }
                }
            }
        }
    }
}
pub(crate) fn start_info(s: &Session) -> Html {
    html! {
        @if let Some(row) = s.current_profile() {
            @if let Some(e) = &row.eligibility {
                details.requested {
                    summary { "Profile settings" }
                    p { "Requested · v" (row.version) " · " (e.runtime) " · " (row.permission_mode.replace('_'," ")) }
                    p { "Permissions: " (e.requested_grants) " · Skills: " (e.requested_skills) }
                    button type="button" data-action="profiles" { "Manage profiles" }
                }
            }
        }
        @match s.start_profile() {
            Ok(p) if p.eligibility.as_ref().is_some_and(|e| e.runtime=="codex") => {
                small { "Codex team · The Lead, Engineer and Reviewer will run in mission worktrees." }
            }
            Ok(_) => { small { "Local planning only. No provider, tool grants or prompt delivery." } }
            Err(reason) => {
                small.warning role=[(s.notice.as_deref()==Some(reason)).then_some("alert")] {
                    @if let Some(e)=s.current_profile().and_then(|p|p.eligibility.as_ref()).filter(|e| !e.can_start && !e.reason.contains('_') && e.reason.contains(' ')) {
                        (e.reason)
                    } @else { (reason) }
                }
            }
        }
        (preflight::controls(s))
    }
}
fn lead_pin(m: &MissionRow) -> Html {
    html! {
        @if let Some(pin) = &m.lead_profile {
            details.identities.lead-pin {
                summary { "Lead profile · " (pin.profile_id) " · v" (pin.profile_version) }
                @if !pin.current { p { "No longer selectable. This mission keeps its original version." } }
                p { "Requested · " (pin.runtime) " · " (pin.provider) " · " (pin.model) " · " (pin.permission_mode) }
                @if pin.runtime=="planning" {
                    p { "Effective · Local planning only. No provider, tool grants or prompt delivery." }
                } @else {
                    p {
                        "Requested reasoning · "
                        @match pin.requested_reasoning.as_ref() {
                            Some(dreaming_ui_contract::RequestedReasoning::Unset) => { "Not set" }
                            Some(dreaming_ui_contract::RequestedReasoning::Selected(effort)) if !effort.trim().is_empty() => {
                                bdi { (effort) }
                            }
                            _ => { "Not recorded" }
                        }
                    }
                    p { "Effective permissions and model delivery are unconfirmed." }
                }
                p { "Manifest " code { (pin.manifest_digest) } }
            }
        } @else { p.meta { "No verified Lead pin available." } }
    }
}

const LEAD_ACCEPTED: &str = "Lead accepted";
const REVIEWER_PASS_ONLY: &str = "Reviewer passed · no Lead acceptance confirmed";

fn lead_accepted(row: &dreaming_ui_contract::ReviewRow) -> bool {
    row.accepted && row.decision == "pass" && row.reason.is_none() && row.finding.is_none()
}

fn review_digest(value: &str) -> bool {
    let hex = value.strip_prefix("sha256:").unwrap_or(value);
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// The raw ID has the existing domain text bound. Quoting and escaping each
// scalar is reversible even for Vietnamese combining forms, literal escape
// spellings, controls and bidi; do not normalize or use as a DOM identity.
fn quoted_criterion_id(id: &str) -> String {
    let mut out = String::from("\"");
    out.extend(id.chars().flat_map(char::escape_default));
    out.push('"');
    out
}

fn review_criterion_pairs(
    row: &dreaming_ui_contract::ReviewRow,
    allowed: bool,
) -> Option<&[dreaming_ui_contract::CriterionReceiptRow]> {
    let pairs = row.criterion_receipts.as_deref()?;
    if !allowed || row.decision != "pass" || row.reason.is_some() || row.finding.is_some()
        || !matches!(row.commit.len(), 40 | 64)
        || !row.commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !review_digest(&row.digest)
        || !(1..=12).contains(&pairs.len()) || pairs.len() != row.receipt_digests.len()
    {
        return None;
    }
    let mut ids = std::collections::BTreeSet::new();
    // These are already explicit stored pairs, not an inferred zip.
    // The legacy receipt vector must agree exactly, including duplicates.
    pairs.iter().zip(&row.receipt_digests).all(|(pair, legacy)| {
        !pair.criterion_id.trim().is_empty() && pair.criterion_id.len() <= 4096
            && !pair.criterion_id.contains('\0') && ids.insert(pair.criterion_id.as_str())
            && review_digest(&pair.receipt_digest) && pair.receipt_digest == *legacy
    }).then_some(pairs)
}

fn review_criteria_within_workspace(w: &Workspace) -> bool {
    let mut budget = dreaming_ui_contract::ReviewCriterionBudget::default();
    for row in w.missions.iter().flat_map(|mission| {
        mission.reviews.iter().chain(mission.tasks.iter().flat_map(|task| task.reviews.iter()))
    }) {
        if let Some(pairs) = &row.criterion_receipts {
            if !budget.reserve(pairs.iter().map(|p| (p.criterion_id.as_str(), p.receipt_digest.as_str())))
                && budget.exceeded()
            {
                return false;
            }
        }
    }
    true
}

fn reviews(label: &str, rows: &[dreaming_ui_contract::ReviewRow], criteria_allowed: bool) -> Html {
    html! {
        @if !rows.is_empty() {
            details.review-log {
                summary { (label) " · " (rows.len()) }
                @for row in rows {
                    article.review {
                        div.title { strong { "Round " (row.round) " · " (row.reviewer) }
                           (status(&row.decision))
                        }
                        p.meta { "Attempt " code { (row.attempt_id) } }
                        p { "Commit " code { (row.commit) } }
                        p.meta { "Artifact " code { (row.digest) } }
                        @if let Some(reason)=&row.reason {
                            p.warning {
                                @match reason.as_str(){
                                    "quota"=>{"Quota interrupted the review. No verdict."}
                                    "ended_without_verdict"=>{"The review ended without a verdict."}
                                    _=>{(reason)}
                                }
                            }
                        }
                        @if let Some(finding)=&row.finding {
                            p.finding { (finding) }
                        }
                        @if !row.receipt_digests.is_empty(){
                            details {
                                summary { "Receipts · " (row.receipt_digests.len()) }
                                @if let Some(pairs) = review_criterion_pairs(row, criteria_allowed) {
                                    p.meta { "Recorded criterion receipts for this review; not proof of acceptance." }
                                    @for pair in pairs {
                                        p { "Criterion " code dir="ltr" { (quoted_criterion_id(&pair.criterion_id)) }
                                            " · Receipt " code dir="ltr" { (pair.receipt_digest) } }
                                    }
                                } @else {
                                    @if row.decision == "pass" { p.meta { "Criterion association unavailable in this readback." } }
                                    @for receipt in &row.receipt_digests { p { code { (receipt) } } }
                                }
                            }
                        }
                        @if lead_accepted(row) {strong { (LEAD_ACCEPTED) }}
                        @else if row.decision=="pass"{small { (REVIEWER_PASS_ONLY) }}
                    }
                }
            }
        }
    }
}
/// Static selected Mission policy only. Shared owner/readback fence also
/// excludes stale, duplicate or unselected Mission rows. No new request.
fn mission_budget_readback(s: &Session) -> Html {
    use dreaming_ui_contract::MissionBudgetReadback;
    let Some(row) = s.data.as_ref().and_then(|w| handoff_row(s, w)) else {
        return html! {};
    };
    let Some(run) = &row.mission.execution else { return html! {}; };
    html! {
        section.requested aria-label="Saved Mission budget" {
            h3 { "Saved Mission budget" }
            @match &run.mission_budget_readback {
                Some(MissionBudgetReadback::Configured { limits }) if limits.valid() => {
                    p { "Elapsed allowance (queue and owner wait included): " strong { (limits.max_elapsed_ms) " ms" } }
                    p { "Role-turn allowance: " strong { (limits.max_turns) } }
                    p { "Maximum task dependency depth: " strong { (limits.max_depth) } }
                    p { "Parallel Mission opt-in: " strong { (if limits.parallel_missions { "On" } else { "Off" }) } }
                    @if let Some(cost) = &limits.cost {
                        p { "Scheduler cost allowance: " strong { (cost.max_units) " units" } }
                        p.meta { "Lead " (cost.lead) " · Engineer " (cost.engineer) " · Reviewer " (cost.reviewer) " units per role turn" }
                    } @else {
                        p.meta { "No optional scheduler cost-unit limit." }
                    }
                    p.meta { "Saved owner policy from the last workspace readback. Not remaining allowance, billing, token usage, or a guarantee of parallel execution." }
                }
                Some(MissionBudgetReadback::NoOptionalBudget {}) => {
                    p { "No optional Mission budget (legacy exclusive scheduling)." }
                }
                None => { p.meta { "Saved budget policy not reported by this host." } }
                _ => { p.meta { "Saved budget policy unavailable." } }
            }
        }
    }
}

/// Read-only exact selected Mission scheduler custody from the accepted
/// workspace. No claim that the provider is live or a queued job is ready.
fn mission_local_step_custody(s: &Session) -> Html {
    use dreaming_ui_contract::MissionLocalStepCustody as Custody;
    let Some(row) = s.data.as_ref().and_then(|w| handoff_row(s, w)) else {
        return html! {};
    };
    let Some(run) = &row.mission.execution else { return html! {}; };
    let label = match run.mission_local_step_custody {
        Some(Custody::SlotHeld) => "Local scheduler slot held.",
        Some(Custody::CancellationRequestedSlotHeld) => "Cancellation requested; local slot still held.",
        Some(Custody::UnconfirmedHandoff) => "Unconfirmed handoff; local recovery required.",
        Some(Custody::NoLocalSlotHeld) => "No local scheduler slot held.",
        Some(Custody::Unavailable) => "Local slot status unavailable.",
        None => "Local slot status not reported by this host.",
    };
    html! {
        section.requested aria-label="Local Mission step custody" {
            h3 { "Local Mission step custody" }
            p { strong { (label) } }
            p.meta { "Last workspace readback. A held slot may include checkout, startup, waiting or cleanup; it does not prove a live provider or role. No held slot does not establish queue position or readiness. Refresh the workspace for a new readback." }
        }
    }
}

fn track(s: &Session) -> Html {
    html! {
        @if let Some(m) = s.mission() {
            @let visible_prerequisites = task_prerequisites::visible(m);
            @let navigation = task_prerequisites::navigation_mission(s).filter(|m|
                (0..m.tasks.len()).any(|index| !task_prerequisites::destinations(m, index).is_empty()));
            @let criteria_allowed = s.paired && s.ready
                && s.data.as_ref().is_some_and(review_criteria_within_workspace);
            section.mission-thread aria-label="Mission record" {
                p.objective dir="auto" { (m.objective) }
                div.title.run-heading {
                    h2 { (icon("M3 5h18v14H3z M7 10l2 2-2 2 M12 14h4")) "Mission" }
                    (status(&m.status))
                }
                @if let Some(run)=&m.execution {
                    div.run-progress {
                        strong { "Reported workflow phase: " (run.phase.replace('.', " · ").replace('_'," ")) }
                        p.meta { "Last workspace readback; not proof of a live worker." }
                        (mission_local_step_custody(s))
                        (mission_budget_readback(s))
                        @if let Some(gate)=run.approval.as_ref().filter(|_|run.phase=="awaiting_approval" && s.allowed("mission.approval")) {
                            section.approval aria-label="Mission approval" {
                                pre { (gate.summary) }
                                // Never render the proof bytes into an unowned or stale
                                // scaffold. The browser binds this actual mounted node.
                                @if s.data.as_ref().and_then(|w| task_review_setup_report(s, w)).is_some() {
                                    section #mission-review-setup-target aria-label="Task review setup target" hidden {}
                                }
                                @if s.start_stale {
                                    button data-action="refresh" { "Refresh approval" }
                                } @else {
                                    div {
                                        button data-action="mission.approval" data-id="decline" { "Decline" }
                                        button.primary data-action="mission.approval" data-id="allow" { "Approve once" }
                                    }
                                }
                            }
                        }
                        @if let Some(reason)=&run.error { p.warning role="alert" { (reason) } }
                        @if let Some(receipt)=&run.receipt {
                            details.identities {
                                summary { "Latest accepted workflow step receipt" }
                                code { (receipt) }
                                p.meta { "May precede the current phase or error. Not proof of a completed role turn or mission success." }
                            }
                        }
                    }
                }
                (reviews("Staging reviews",&m.reviews,criteria_allowed))
                @if m.tasks.is_empty() {
                    div.plan-note {
                        (icon("M4 5h2v2H4z M10 6h10 M4 11h2v2H4z M10 12h10 M4 17h2v2H4z M10 18h10"))
                        @if m.status=="stopped" {
                            p { "Stopped before any tasks were created." }
                        } @else {
                            div { p { "No tasks yet" }
                                @if m.lead_profile.as_ref().is_some_and(|pin|pin.runtime=="planning") {
                                    small { "Local planning saves the objective. Choose a configured Codex team on a new mission for automatic execution." }
                                } @else if m.execution.is_none() { small { "No dispatch confirmed. Refresh to check the Lead." } }
                            }
                        }
                    }
                } @else {
                    ol.tasks id=[navigation.map(|_| "mission-prerequisite-tasks")] aria-label="Tasks" {
                        @for (index, task) in m.tasks.iter().enumerate() {
                            li data-prerequisite-row=[navigation.map(|_| index)] tabindex=[navigation.map(|_| "-1")] {
                                div.title { strong { (task.title) } (status(&task.status)) }
                                div.meta { (task.id) " · " (task.owner.as_deref().unwrap_or("Unassigned")) }
                                (task_prerequisites::row(task, &visible_prerequisites))
                                @if let Some(current) = navigation {
                                    (task_prerequisites::navigation_controls(current, index))
                                }
                                @if let Some(path) = &task.worktree { code { (path) } }
                                @if let Some(sha) = &task.candidate { p { "Candidate " code { (sha) } } }
                                @if let Some(n) = task.review_rounds { small { "Review " (n) " / 6" } }
                                (reviews("Task reviews",&task.reviews,criteria_allowed))
                            }
                        }
                    }
                }
                details.identities { summary { "Mission identifiers" }
                    p { "Generation " (m.generation) " · Revision " (m.revision) }
                    p { "Mission " code { (m.id) } }
                    p { "Lead " code { (m.lead) } }
                }
                (lead_pin(m))
            }
        } @else {
            section.mission-thread {
                h2 { "Tasks" }
                p.meta { "Start a mission to see its tasks and reviews here." }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn selected_mission_custody_reports_only_current_exact_accepted_scope() {
    use dreaming_ui_contract::{ExecutionRow, MissionLocalStepCustody as Custody};
    let row = |id: &str, custody| MissionRow {
        id:id.into(), objective:"Same title".into(), status:"planning".into(), generation:1, revision:1,
        execution:Some(ExecutionRow { phase:"lead.plan".into(),
            mission_local_step_custody:custody, ..Default::default() }),
        ..Default::default()
    };
    let mut s=Session {
        paired:true, ready:true, selected:Some("a".into()),
        data:Some(Workspace { project_id:"current-project".into(), revision:12,
            missions:vec![
                row("a",Some(Custody::SlotHeld)),
                row("b",Some(Custody::NoLocalSlotHeld)),
                row("stopping",Some(Custody::CancellationRequestedSlotHeld)),
                row("unknown",Some(Custody::UnconfirmedHandoff)),
                row("legacy",None), row("malformed",Some(Custody::Unavailable)),
            ], ..Default::default()
        }), ..Default::default()
    };
    let card=|s:&Session| mission_local_step_custody(s).into_string();
    let labels=[
        ("a","Local scheduler slot held."),
        ("b","No local scheduler slot held."),
        ("stopping","Cancellation requested; local slot still held."),
        ("unknown","Unconfirmed handoff; local recovery required."),
        ("legacy","Local slot status not reported by this host."),
        ("malformed","Local slot status unavailable."),
    ];
    for (id,label) in labels {
        s.selected=Some(id.into());
        let rendered=card(&s);
        assert!(rendered.contains(&format!("<strong>{label}</strong>")));
        for (other,foreign) in labels {
            if other!=id { assert!(!rendered.contains(&format!("<strong>{foreign}</strong>"))); }
        }
        assert!(rendered.contains("Last workspace readback") && rendered.contains("does not prove a live provider or role"));
        assert!(rendered.contains("does not establish queue position or readiness"));
        assert!(!rendered.contains("data-action=") && track(&s).into_string().contains(&rendered));
    }
    s.selected=Some("a".into());
    let before=handoff_row(&s,s.data.as_ref().unwrap()).unwrap().snapshot().unwrap();
    s.data.as_mut().unwrap().missions[0].execution.as_mut().unwrap().mission_local_step_custody=Some(Custody::NoLocalSlotHeld);
    assert_eq!(before,handoff_row(&s,s.data.as_ref().unwrap()).unwrap().snapshot().unwrap());
    s.chat.open=true; assert!(card(&s).is_empty()); s.chat.open=false;
    s.drafting=true; assert!(card(&s).is_empty()); s.drafting=false;
    s.start_stale=true; assert!(card(&s).is_empty()); s.start_stale=false;
    s.pending_revision=Some(13); assert!(card(&s).is_empty()); s.pending_revision=None;
    s.notice=Some("readback failure".into()); assert!(card(&s).is_empty()); s.notice=None;
    s.paired=false; assert!(card(&s).is_empty()); s.paired=true;
    s.ready=false; assert!(card(&s).is_empty()); s.ready=true;
    s.selected=Some("other-project-mission".into()); assert!(card(&s).is_empty());
    s.selected=Some("a".into());
    let w=s.data.as_mut().unwrap();
    w.missions.push(w.missions[0].clone());
    assert!(card(&s).is_empty());
}

#[cfg(test)]
mod mission_budget_readback_tests {
    use super::*;
    use dreaming_ui_contract::{ExecutionRow, MissionBudgetCost, MissionBudgetPolicy, MissionBudgetReadback, MissionRow};

    #[test]
    fn selected_mission_budget_uses_saved_owner_policy_never_draft_or_other_mission() {
        let limits = |turns| MissionBudgetPolicy {
            version:1, max_elapsed_ms:60001, max_turns:turns, max_depth:3,
            parallel_missions:true, cost:Some(MissionBudgetCost {
                max_units:u64::MAX, lead:2, engineer:5, reviewer:4,
            }),
        };
        let row = |id:&str, readback| MissionRow {
            id:id.into(), generation:1, revision:1,
            execution:Some(ExecutionRow { phase:"blocked".into(), mission_budget_readback:readback,
                ..Default::default() }), ..Default::default()
        };
        let mut s=Session { paired:true,ready:true,selected:Some("a".into()),
            data:Some(Workspace { project_id:"current-project".into(),revision:12,
                missions:vec![row("a",Some(MissionBudgetReadback::Configured { limits:limits(12) })),
                    row("b",Some(MissionBudgetReadback::Configured { limits:limits(87) })),
                    row("old",None),row("off",Some(MissionBudgetReadback::NoOptionalBudget {})),
                    row("bad",Some(MissionBudgetReadback::Unavailable {}))],
                ..Default::default() }), ..Default::default() };
        let card=|s:&Session| mission_budget_readback(s).into_string();
        let a=card(&s);
        assert!(a.contains("60001 ms") && a.contains("<strong>12</strong>") && !a.contains("<strong>87</strong>"));
        assert!(a.contains("18446744073709551615 units") && a.contains("Parallel Mission opt-in") && a.contains("<strong>On</strong>"));
        assert!(a.contains("Not remaining allowance, billing, token usage") && !a.contains("data-action="));
        let rendered=track(&s).into_string();
        assert!(rendered.contains(&a));
        s.selected=Some("b".into());
        assert!(card(&s).contains("<strong>87</strong>") && !card(&s).contains("<strong>12</strong>"));
        for (id,label) in [("old","not reported by this host"),("off","No optional Mission budget"),("bad","policy unavailable")] {
            s.selected=Some(id.into());let markup=card(&s);
            assert!(markup.contains(label) && !markup.contains("60001"));
        }
        s.selected=Some("a".into());
        s.chat.open=true;assert!(card(&s).is_empty());s.chat.open=false;
        s.drafting=true;assert!(card(&s).is_empty());s.drafting=false;
        s.start_stale=true;assert!(card(&s).is_empty());s.start_stale=false;
        s.pending_revision=Some(13);assert!(card(&s).is_empty());s.pending_revision=None;
        s.paired=false;assert!(card(&s).is_empty());s.paired=true;
        s.ready=false;assert!(card(&s).is_empty());s.ready=true;
        let w=s.data.as_mut().unwrap();
        w.missions.push(w.missions[0].clone());assert!(card(&s).is_empty());
    }
}

// Local controls are siblings of the real Start form. Selecting or pressing
// Enter on a native budget control cannot submit that form.
pub(crate) fn mission_budget_panel(s: &Session) -> Html {
    html! {
        @if s.budget_visible() {
            details.requested #mission-budget open[s.mission_budget.dirty()] {
                summary #mission-budget-summary { (s.budget_summary()) }
                fieldset aria-describedby="mission-budget-status" {
                    legend { "Optional Mission limits" }
                    p {
                        label for="mission-budget-time" { "Elapsed allowance including queue and owner wait" }
                        select #mission-budget-time {
                            @for choice in BudgetTime::ALL.iter().copied() {
                                option value=(choice.value()) selected[s.mission_budget.limits.time == choice] { (choice.label()) }
                            }
                        }
                    }
                    p {
                        label for="mission-budget-turns" { "Role-turn allowance" }
                        select #mission-budget-turns {
                            @for choice in BudgetTurns::ALL.iter().copied() {
                                option value=(choice.value()) selected[s.mission_budget.limits.turns == choice] { (choice.label()) }
                            }
                        }
                    }
                    p {
                        label for="mission-budget-depth" { "Maximum task dependency depth" }
                        select #mission-budget-depth {
                            @for choice in BudgetDepth::ALL.iter().copied() {
                                option value=(choice.value()) selected[s.mission_budget.limits.depth == choice] { (choice.label()) }
                            }
                        }
                    }
                    p.meta { "The scheduler checks complete role batches. Time expiry requests cooperative cancellation, not a hard kill. These limits are not tokens or billing and do not increase parallelism." }
                    p #mission-budget-status role="status" { (s.budget_message()) }
                    button #mission-budget-apply type="button" data-action="mission-budget.apply" disabled[!s.budget_can_apply()] { "Apply limits to selected Lead" }
                    button #mission-budget-off type="button" data-action="mission-budget.off" disabled[!s.mission_budget.dirty()] { "Off (no optional budget)" }
                }
            }
        }
    }
}

fn dock(s: &Session, w: &Workspace, mission: Option<&MissionRow>) -> Html {
    html! {
        div.dock {
            div #updates role="status" aria-live="polite" {}
            @if let Some(row)=mission {
                div.title.run-controls {
                    small { "Mission revision " (row.revision) }
                    @if s.allowed("stop") && !matches!(row.status.as_str(),"completed"|"stopped"|"stopping") {
                        button.stop data-action="stop" { (icon("M6 6h12v12H6z")) "Stop mission" }
                    } @else if matches!(row.status.as_str(),"completed"|"stopped") {
                        button.next-mission data-action="new" { (icon(NEW_ICON)) "New mission" }
                    }
                }
            } @else {
                form.composer data-action="start" {
                    textarea #objective rows="3" required aria-label="Mission objective" placeholder="Describe a change for your Lead to plan…" {}
                    div.title {
                        label.lead-choice for="lead" {
                            (icon("M5 21v-2a5 5 0 0 1 5-5h4a5 5 0 0 1 5 5v2 M16 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0"))
                            (profile_select(s,w))
                        }
                        kbd aria-hidden="true" { "Ctrl + Enter" }
                        button.primary disabled[!s.start_submit_ready()]
                            aria-describedby=(if s.budget_visible() { "start-info mission-budget-status" } else { "start-info" })
                            title="Start mission (Ctrl or ⌘ + Enter)" aria-label="Start mission" aria-keyshortcuts="Control+Enter Meta+Enter" {
                            span { "Start mission" }
                            (icon("M12 20V4 M5 11l7-7 7 7"))
                        }
                    }
                }
                div #mission-budget-slot hidden[!s.budget_visible()] { (mission_budget_panel(s)) }
                // A rejected Start is already an alert inside this descriptive region.
                div #start-info { (start_info(s)) }
            }
            p #busy role="status" aria-live="polite" {}
        }
    }
}

// The held row and both revisions are checked again at Show. This selects
// no Mission on the user's behalf; the display title is never an identity.
pub(super) struct HandoffRow<'a> {
    workspace: &'a Workspace,
    mission: &'a MissionRow,
}

impl HandoffRow<'_> {
    pub(super) fn matches(&self, project: &str, workspace_revision: u64, mission: &str,
                          generation: u64, revision: u64) -> bool {
        self.workspace.project_id == project && self.workspace.revision == workspace_revision
            && self.mission.id == mission && self.mission.generation == generation
            && self.mission.revision == revision
    }

    pub(super) fn snapshot(&self) -> Option<String> {
        mission_handoff::snapshot(&self.workspace.project_id, self.workspace.revision,
                                  false, None, self.mission)
    }
}

pub(super) fn handoff_row<'a>(s: &'a Session, workspace: &'a Workspace) -> Option<HandoffRow<'a>> {
    // Session.notice denotes a local/readback failure. Workspace.notice is
    // routine provider/planning information on successful projections; this
    // read-only packet neither needs provider readiness nor includes the note.
    if !s.paired || !s.ready || s.drafting || s.chat.open || s.start_stale
        || s.pending_revision.is_some() || s.notice.is_some()
        || !std::ptr::eq(s.data.as_ref()?, workspace) || workspace.project_id.is_empty()
    {
        return None;
    }
    let id = s.selected.as_deref().filter(|id| !id.is_empty())?;
    let mut rows = workspace.missions.iter().filter(|m| m.id == id);
    let mission = rows.next()?;
    rows.next().is_none().then_some(HandoffRow { workspace, mission })
}

// A display-only fence for the optional typed subject of the SAME approval.
// None (including a legacy readback) is no proof. Do not parse the summary,
// current branch, task history or receipt to infer a target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TaskReviewSetupReport {
    project: String,
    workspace_revision: u64,
    mission: String,
    generation: u64,
    mission_revision: u64,
    gate: String,
    target: dreaming_ui_contract::TaskReviewSetupTarget,
}

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn task_review_setup_report(s: &Session, w: &Workspace) -> Option<TaskReviewSetupReport> {
    let row = handoff_row(s, w)?;
    let m = row.mission;
    if w.revision == 0 || m.generation == 0 || m.revision == 0
        || m.status != "running" || !s.allowed("mission.approval")
    {
        return None;
    }
    let run = m.execution.as_ref().filter(|r| r.phase == "awaiting_approval" && r.error.is_none())?;
    let gate = run.approval.as_ref()?;
    let target = run.task_review_setup_target.as_ref()?;
    let commit_len = target.base_commit.len();
    let digest = target.candidate_digest.strip_prefix("sha256:").unwrap_or(&target.candidate_digest);
    if !gate.id.strip_prefix("sha256:").is_some_and(|h| lower_hex(h, 64))
        || w.missions.iter().filter(|m| {
            m.execution.as_ref().and_then(|r| r.approval.as_ref()).is_some_and(|a| a.id == gate.id)
        }).take(2).count() != 1
        || !matches!(commit_len, 40 | 64)
        || !lower_hex(&target.base_commit, commit_len)
        || !lower_hex(&target.candidate_commit, commit_len)
        || !lower_hex(digest, 64)
    {
        return None;
    }
    Some(TaskReviewSetupReport {
        project: w.project_id.clone(),
        workspace_revision: w.revision,
        mission: m.id.clone(),
        generation: m.generation,
        mission_revision: m.revision,
        gate: gate.id.clone(),
        target: target.clone(),
    })
}

pub(super) fn task_review_setup_body(report: &TaskReviewSetupReport) -> Html {
    let t = &report.target;
    html! {
        p { strong { "Task review setup target" } }
        p { "Mission base commit: " code { (t.base_commit) } }
        p { "Intended candidate commit: " code { (t.candidate_commit) } }
        p { "Candidate digest: " code { (t.candidate_digest) } }
        p.meta { "Recorded setup target; checkout not verified here." }
    }
}

#[cfg(test)]
mod criterion_receipt_view_tests {
    use super::*;
    use dreaming_ui_contract::{CriterionReceiptRow, MissionRow, ReviewRow};

    fn passed(ids: &[&str]) -> ReviewRow {
        let hash = format!("sha256:{}", "a".repeat(64));
        ReviewRow {
            commit: "b".repeat(40), digest: format!("sha256:{}", "c".repeat(64)), decision: "pass".into(),
            receipt_digests: ids.iter().map(|_| hash.clone()).collect(),
            criterion_receipts: Some(ids.iter().map(|id| CriterionReceiptRow {
                criterion_id: (*id).into(), receipt_digest: hash.clone(),
            }).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn criterion_receipt_labels_are_exact_reversible_and_legacy_fallback_is_honest() {
        let nfc = "cà";
        let nfd = "ca\u{300}";
        let literal = r"ca\u{300}";
        let hidden = "x\u{202e}y";
        let row = passed(&[nfd, nfc, literal, hidden]);
        let pairs = review_criterion_pairs(&row, true).unwrap();
        assert_eq!(pairs.iter().map(|p|p.criterion_id.as_str()).collect::<Vec<_>>(), [nfd,nfc,literal,hidden]);
        assert_ne!(quoted_criterion_id(nfc), quoted_criterion_id(nfd));
        assert_ne!(quoted_criterion_id(nfd), quoted_criterion_id(literal));
        assert!(quoted_criterion_id(hidden).contains(r"\u{202e}"));
        let markup = reviews("Task reviews", &[row.clone()], true).into_string();
        assert!(markup.contains("Recorded criterion receipts") && markup.contains("Receipt "));
        assert!(!markup.contains(hidden) && !markup.contains("Lead accepted"));
        let fallback = reviews("Task reviews", &[row.clone()], false).into_string();
        assert!(fallback.contains("Criterion association unavailable") && !fallback.contains("Recorded criterion receipts"));
        assert_eq!(fallback.matches(row.receipt_digests[0].as_str()).count(), 4);
        let mut broken = row.clone();
        broken.criterion_receipts.as_mut().unwrap()[1].criterion_id = nfd.into();
        assert!(review_criterion_pairs(&broken, true).is_none());
        let mut broken = row.clone();
        broken.criterion_receipts.as_mut().unwrap()[0].receipt_digest = format!("sha256:{}", "d".repeat(64));
        assert!(review_criterion_pairs(&broken, true).is_none());
        let mut interrupted = row.clone();
        interrupted.reason = Some("quota".into());
        interrupted.decision = "interrupted".into();
        assert!(review_criterion_pairs(&interrupted, true).is_none());
        let mut malformed_id = row.clone();
        malformed_id.criterion_receipts.as_mut().unwrap()[0].criterion_id = "  ".into();
        assert!(review_criterion_pairs(&malformed_id, true).is_none());
        let mut missing = row.clone();
        missing.criterion_receipts = None;
        assert!(review_criterion_pairs(&missing, true).is_none());
        missing.criterion_receipts = Some(Vec::new());
        assert!(review_criterion_pairs(&missing, true).is_none());
        let mut reordered = passed(&[nfc,nfd]);
        let distinct_receipt = format!("sha256:{}", "d".repeat(64));
        reordered.receipt_digests[1] = distinct_receipt.clone();
        reordered.criterion_receipts.as_mut().unwrap()[1].receipt_digest = distinct_receipt;
        assert!(review_criterion_pairs(&reordered, true).is_some());
        reordered.receipt_digests.swap(0,1);
        assert!(review_criterion_pairs(&reordered, true).is_none());
        let long = "界".repeat(1365) + "x";
        let long = passed(&[&long]);
        assert!(review_criterion_pairs(&long, true).is_some());
    }

    #[test]
    fn task_review_renders_each_distinct_receipt_beside_its_criterion() {
        // Typed renderer input, not a browser or a fabricated HTTP response.
        // Same A/B fixture digests as the owner's persisted review test.
        let a = "sha256:028a1f3b47ad12101e67d72cdeb45e9f31d0b319707d2017144e251451f79704";
        let b = "sha256:c4ec0c556cec8c5fdd31f2f98b31543f6d72ffd2159af5df96476e55d34fe3ae";
        assert_ne!(a, b);
        let row = ReviewRow {
            receipt_digests: vec![b.into(), a.into()],
            criterion_receipts: Some(vec![
                CriterionReceiptRow { criterion_id: "B".into(), receipt_digest: b.into() },
                CriterionReceiptRow { criterion_id: "A".into(), receipt_digest: a.into() },
            ]),
            ..passed(&[])
        };
        let markup = reviews("Task reviews", &[row], true).into_string();
        // Assert complete paragraphs: two IDs and two digests somewhere in
        // the disclosure would still pass if the receipts were transposed.
        let expected = |id: &str, digest: &str| {
            let label = format!("\"{id}\"");
            html! {
                p { "Criterion " code dir="ltr" { (label) } " · Receipt " code dir="ltr" { (digest) } }
            }.into_string()
        };
        let (bb, aa) = (expected("B", b), expected("A", a));
        assert_eq!(markup.matches("<p>Criterion ").count(), 2);
        assert!(markup.contains(&format!("{bb}{aa}")));
        assert!(!markup.contains(&expected("B", a)) && !markup.contains(&expected("A", b)));
        assert!(markup.contains("<summary>Receipts · 2</summary>"));
        assert!(markup.contains(REVIEWER_PASS_ONLY) && !markup.contains(LEAD_ACCEPTED));
    }

    #[test]
    fn criterion_receipt_workspace_cap_omits_all_new_mapping_rendering() {
        let id = "x".repeat(4096);
        let row = passed(&[&id]);
        let mut w = Workspace::default();
        w.missions = (0..3).map(|_| MissionRow {
            reviews: vec![row.clone()], ..Default::default()
        }).collect();
        assert!(review_criteria_within_workspace(&w));
        w.missions.push(MissionRow {reviews: vec![row.clone()],..Default::default()});
        let allowed = review_criteria_within_workspace(&w);
        assert!(!allowed);
        for m in &w.missions {
            let html = reviews("Staging reviews", &m.reviews, allowed).into_string();
            assert!(!html.contains("Recorded criterion receipts") && html.contains("Criterion association unavailable"));
            assert!(html.contains(row.receipt_digests[0].as_str()));
        }
    }
}

#[cfg(test)]
mod task_review_setup_mount_tests {
    use super::*;
    use dreaming_ui_contract::{ExecutionRow, MissionApproval, TaskReviewSetupTarget};

    fn mission(id: &str, hexadecimal: &str) -> MissionRow {
        MissionRow {
            id: id.into(), objective: "Review this task".into(), status: "running".into(),
            generation: 2, revision: 9,
            execution: Some(ExecutionRow {
                phase: "awaiting_approval".into(),
                approval: Some(MissionApproval {
                    id: format!("sha256:{}", (if hexadecimal == "b" { "e" } else { "f" }).repeat(64)),
                    summary: "Existing gate summary <escaped>".into(),
                }),
                task_review_setup_target: Some(TaskReviewSetupTarget {
                    base_commit: "a".repeat(40),
                    candidate_commit: hexadecimal.repeat(40),
                    candidate_digest: format!("sha256:{}", hexadecimal.repeat(64)),
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn fixture() -> Session {
        let mut s = Session {
            paired: true, ready: true, selected: Some("private-mission-a".into()),
            data: Some(Workspace {
                project_id: "private-project".into(), revision: 12,
                missions: vec![mission("private-mission-a", "b"), mission("private-mission-b", "c")],
                capabilities: vec!["mission.approval".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        s.chat.open = false;
        s
    }

    fn report(s: &Session) -> Option<TaskReviewSetupReport> {
        task_review_setup_report(s, s.data.as_ref()?)
    }

    fn row(s: &mut Session) -> &mut MissionRow {
        &mut s.data.as_mut().unwrap().missions[0]
    }

    fn target(s: &mut Session) -> &mut TaskReviewSetupTarget {
        row(s).execution.as_mut().unwrap().task_review_setup_target.as_mut().unwrap()
    }

    #[test]
    fn mission_track_labels_reported_workflow_phase_and_retained_step_receipt() {
        let mut s = fixture();
        let digest = format!("sha256:{}", "a".repeat(64));
        let other_digest = format!("sha256:{}", "c".repeat(64));
        s.data.as_mut().unwrap().missions[1].execution.as_mut().unwrap().receipt = Some(other_digest.clone());
        let receipt = format!(concat!(
            "<details class=\"identities\"><summary>Latest accepted workflow step receipt</summary>",
            "<code>{}</code><p class=\"meta\">May precede the current phase or error. ",
            "Not proof of a completed role turn or mission success.</p></details>"), digest);
        for (phase, displayed, error) in [
            ("lead.decide", "lead · decide", None),
            ("blocked.review_limit", "blocked · review limit", None),
            ("blocked", "blocked", Some("Blocked <error>")),
            ("recovery", "recovery", Some("Uncertain outcome")),
        ] {
            let run = row(&mut s).execution.as_mut().unwrap();
            run.phase = phase.into();
            run.error = error.map(str::to_owned);
            run.receipt = Some(digest.clone());
            run.approval = None;
            run.task_review_setup_target = None;
            let markup = track(&s).into_string();
            assert!(markup.contains("<span class=\"status\" data-state=\"running\">running</span>"));
            assert!(markup.contains(&format!("<strong>Reported workflow phase: {displayed}</strong>")));
            assert!(markup.contains("<p class=\"meta\">Last workspace readback; not proof of a live worker.</p>"));
            assert!(markup.contains(&receipt));
            assert_eq!(markup.matches(&digest).count(), 1);
            assert!(!markup.contains(&other_digest) && !markup.contains("Execution receipt"));
            assert!(!markup.contains("mission-review-setup-target") && !markup.contains("data-action=\"mission.approval\""));
            match error {
                Some(reason) => {
                    let alert = html! { p.warning role="alert" { (reason) } }.into_string();
                    assert!(markup.contains(&alert));
                    assert!(markup.find(&alert).unwrap() < markup.find(&receipt).unwrap());
                }
                None => assert!(!markup.contains("role=\"alert\"")),
            }
        }
    }

    #[test]
    fn mission_track_receipt_caveat_is_optional_and_preserves_gate_and_command() {
        let mut s = fixture();
        let gate = report(&s).unwrap();
        let scaffold = r#"<section id="mission-review-setup-target" aria-label="Task review setup target" hidden></section>"#;
        let command = serde_json::to_vec(&s.command("request".into(), "mission.approval", "allow").unwrap()).unwrap();
        let without = track(&s).into_string();
        assert!(without.contains("Reported workflow phase: awaiting approval"));
        assert!(without.contains("Last workspace readback; not proof of a live worker."));
        assert!(without.contains(scaffold) && without.contains("<pre>Existing gate summary &lt;escaped&gt;</pre>"));
        assert!(without.contains("Approve once") && without.contains("Decline"));
        assert!(!without.contains("Latest accepted workflow step receipt") && !without.contains("Not proof of a completed role turn"));
        let digest = format!("sha256:{}", "d".repeat(64));
        row(&mut s).execution.as_mut().unwrap().receipt = Some(digest.clone());
        let with = track(&s).into_string();
        let receipt = html! {
            details.identities {
                summary { "Latest accepted workflow step receipt" }
                code { (digest) }
                p.meta { "May precede the current phase or error. Not proof of a completed role turn or mission success." }
            }
        }.into_string();
        assert!(with.contains(&receipt));
        assert_eq!(with.replace(&receipt, ""), without);
        assert_eq!(report(&s).unwrap(), gate);
        assert_eq!(command, serde_json::to_vec(&s.command("request".into(), "mission.approval", "allow").unwrap()).unwrap());

        row(&mut s).execution = None;
        s.data.as_mut().unwrap().missions[1].execution.as_mut().unwrap().receipt = Some(digest.clone());
        let absent = track(&s).into_string();
        assert!(absent.contains("Review this task"));
        for text in ["Reported workflow phase:", "Last workspace readback;", "Latest accepted workflow step receipt",
                     "May precede the current phase or error", digest.as_str(), scaffold] {
            assert!(!absent.contains(text), "{text}");
        }
    }

    #[test]
    fn task_review_setup_displays_typed_subject_and_preserves_original_gate() {
        let mut s = fixture();
        let report = report(&s).unwrap();
        let body = task_review_setup_body(&report).into_string();
        for text in ["Task review setup target", "Mission base commit:", "Intended candidate commit:",
                     "Candidate digest:", "Recorded setup target; checkout not verified here."] {
            assert!(body.contains(text), "{text}");
        }
        for value in [&report.target.base_commit, &report.target.candidate_commit, &report.target.candidate_digest] {
            assert!(body.contains(&format!("<code>{value}</code>")));
        }
        for absent in ["private-project", "private-mission", "Existing gate summary", "data-action=",
                       "data-id=", "<button", "<input", "<a "] {
            assert!(!body.contains(absent), "{absent}");
        }
        assert!(!body.contains(&report.gate));
        let current = track(&s).into_string();
        let empty = r#"<section id="mission-review-setup-target" aria-label="Task review setup target" hidden></section>"#;
        assert!(current.contains(empty));
        assert!(!current.contains(&report.target.candidate_commit));
        let command = serde_json::to_vec(&s.command("request".into(), "mission.approval", "allow").unwrap()).unwrap();
        let old = s.command("request".into(), "mission.approval", "decline").unwrap();
        assert_eq!(old.payload, json!({"id":report.gate, "allow":false}));
        assert_eq!((old.mission_id.as_deref(),old.generation,old.expected_revision),
                   (Some("private-mission-a"),Some(2),Some(9)));
        row(&mut s).execution.as_mut().unwrap().task_review_setup_target = None;
        assert!(task_review_setup_report(&s, s.data.as_ref().unwrap()).is_none());
        let legacy = track(&s).into_string();
        assert_eq!(current.replace(empty, ""), legacy);
        assert!(legacy.contains("Existing gate summary &lt;escaped&gt;"));
        assert!(legacy.contains("Approve once") && legacy.contains("Decline"));
        assert_eq!(command, serde_json::to_vec(&s.command("request".into(), "mission.approval", "allow").unwrap()).unwrap());
    }

    #[test]
    fn task_review_setup_omits_unqualified_state_and_shapes_without_inference() {
        let changes: [fn(&mut Session); 20] = [
            |s| s.paired = false, |s| s.ready = false, |s| s.drafting = true,
            |s| s.chat.open = true, |s| s.start_stale = true, |s| s.pending_revision = Some(13),
            |s| s.notice = Some("Access denied".into()), |s| s.selected = None,
            |s| s.selected = Some("missing".into()), |s| s.data.as_mut().unwrap().revision = 0,
            |s| s.data.as_mut().unwrap().project_id.clear(),
            |s| s.data.as_mut().unwrap().capabilities.clear(),
            |s| { let w = s.data.as_mut().unwrap(); w.missions.push(w.missions[0].clone()); },
            |s| row(s).status = "integrating".into(), |s| row(s).generation = 0,
            |s| row(s).revision = 0,
            |s| row(s).execution.as_mut().unwrap().phase = "blocked".into(),
            |s| row(s).execution.as_mut().unwrap().error = Some("uncertain".into()),
            |s| row(s).execution.as_mut().unwrap().approval = None,
            |s| {
                let w = s.data.as_mut().unwrap();
                let id = w.missions[0].execution.as_ref().unwrap().approval.as_ref().unwrap().id.clone();
                w.missions[1].execution.as_mut().unwrap().approval.as_mut().unwrap().id = id;
            },
        ];
        for change in changes {
            let mut s = fixture();
            assert!(report(&s).is_some());
            change(&mut s);
            assert!(report(&s).is_none());
            assert!(!track(&s).into_string().contains("mission-review-setup-target"));
        }
        let malformed: [fn(&mut Session); 6] = [
            |s| target(s).base_commit = "a".repeat(39),
            |s| target(s).candidate_commit = "c".repeat(64),
            |s| target(s).candidate_commit = "C".repeat(40),
            |s| target(s).candidate_digest = "sha256:unknown".into(),
            |s| target(s).candidate_digest = format!("sha256:{}", "z".repeat(64)),
            |s| row(s).execution.as_mut().unwrap().approval.as_mut().unwrap().id = "legacy".into(),
        ];
        for change in malformed {
            let mut s = fixture();
            change(&mut s);
            assert!(report(&s).is_none());
            let markup = track(&s).into_string();
            assert!(!markup.contains("mission-review-setup-target"));
            assert!(markup.contains("Existing gate summary &lt;escaped&gt;") && markup.contains("Approve once"));
        }
        let mut valid = fixture();
        target(&mut valid).base_commit = "a".repeat(64);
        target(&mut valid).candidate_commit = "b".repeat(64);
        target(&mut valid).candidate_digest = "c".repeat(64);
        assert!(report(&valid).is_some());
        valid.data.as_mut().unwrap().notice = Some("Routine provider availability".into());
        assert!(report(&valid).is_some()); // successful workspace notice is not a failed read
    }

    #[test]
    fn task_review_setup_retires_on_hint_denial_and_every_accepted_scope_change() {
        let mut s = fixture();
        let original = report(&s).unwrap();
        let old = s.data.as_ref().unwrap().clone();
        assert!(task_review_setup_report(&s, &old).is_none()); // bytes alone do not own the display
        assert!(s.hint("private-project", "13", "13"));
        assert!(report(&s).is_none());
        assert!(s.receive(old.clone()));
        assert!(report(&s).is_none()); // old GET cannot satisfy the hint
        let mut next = old;
        next.revision = 13;
        next.missions[0].revision = 10;
        next.missions[0].execution.as_mut().unwrap().approval.as_mut().unwrap().id = format!("sha256:{}", "d".repeat(64));
        // The artifact digest binds the changed commit. Keep the fixture's
        // new candidate coherent; do not mistake a digest substring for a
        // stale commit rendered on its own.
        let next_target = next.missions[0].execution.as_mut().unwrap()
            .task_review_setup_target.as_mut().unwrap();
        next_target.candidate_commit = "d".repeat(40);
        next_target.candidate_digest = format!("sha256:{}", "d".repeat(64));
        assert!(s.receive(next));
        let accepted = report(&s).unwrap();
        assert_ne!(original, accepted);
        assert_eq!(accepted.target.base_commit, original.target.base_commit);
        assert_eq!(accepted.target.candidate_commit, "d".repeat(40));
        assert_eq!(accepted.target.candidate_digest, format!("sha256:{}", "d".repeat(64)));
        let markup = task_review_setup_body(&accepted).into_string();
        assert!(markup.contains(&"d".repeat(40)));
        assert!(!markup.contains(&"b".repeat(40)));
        for current in [&accepted.target.base_commit, &accepted.target.candidate_commit,
                        &accepted.target.candidate_digest] {
            assert!(markup.contains(&format!("<code>{current}</code>")));
        }
        for retired in [&original.target.candidate_commit, &original.target.candidate_digest] {
            assert!(!markup.contains(&format!("<code>{retired}</code>")));
        }
        s.selected = Some("private-mission-b".into());
        let second = report(&s).unwrap();
        assert_ne!(accepted, second);
        assert!(task_review_setup_body(&second).into_string().contains(&"c".repeat(40)));
        let mut foreign = s.data.as_ref().unwrap().clone();
        foreign.project_id = "other".into();
        assert!(!s.receive(foreign));
        assert!(report(&s).is_none());

        let mut retained = fixture();
        retained.deny_access("mission.approval", 403);
        assert!(retained.paired && report(&retained).is_none());
        let mut denied = fixture();
        denied.deny_access("refresh", 401);
        assert!(!denied.paired && report(&denied).is_none());
    }

    #[test]
    fn task_review_setup_source_mounts_only_on_real_render_edges_and_wipes_before_cue() {
        // Source wiring only: real browser node identity and lifecycle still
        // require the separate release/WASM/Chromium product acceptance.
        let source = include_str!("browser.rs");
        let between = |from: &str, to: &str| source.split_once(from).unwrap().1.split_once(to).unwrap().0;
        let sync = between("fn mission_approval_sync()", "fn mission_approval_click(");
        assert!(sync.find("task_review_setup_sync();").unwrap() < sync.find("MissionApprovalNavNodes::current()").unwrap());
        let navigation = between("fn record_navigation()", "fn document()");
        assert!(navigation.find("task_review_setup_retire();").unwrap() < navigation.find("NAVIGATION.set(").unwrap());
        let draw = between("fn draw()", "fn draw_retaining_conversation()");
        assert!(draw.find("task_review_setup_retire();").unwrap() < draw.find("root.set_inner_html").unwrap());
        assert!(draw.find("root.set_inner_html").unwrap() < draw.find("task_review_setup_mount();").unwrap());
        let action = between("fn perform_action(", "fn on(");
        assert!(action.contains("if !switch_only || switch::update().is_none() {\n        draw();\n    } else {\n        task_review_setup_mount();"));
        let retirement = between("fn task_review_setup_wipe(", "fn task_review_setup_retire()");
        assert!(retirement.contains("set_text_content(None)") && retirement.contains("set_attribute(\"hidden\", \"\")"));
        let own = between("fn task_review_setup_sync()", "fn mission_approval_sync()");
        for fence in ["Some(&mount.root)", "mount.pairing == PAIRING.get()", "mount.navigation == NAVIGATION.get()",
                      "Some(&mount.report)", "BUSY.get()", "task_review_setup_wipe"] {
            assert!(own.contains(fence), "{fence}");
        }
        assert!(!own.contains("request(") && !own.contains("focus("));
    }

    #[test]
    fn task_review_setup_source_native_preflight_wipes_accepted_mount_and_never_reacquires_on_cancel() {
        // Source wiring only. A temporary native cover is not proof of
        // permission or of a real Windows picker/rebind acceptance.
        let browser = include_str!("browser.rs");
        let rebind = include_str!("browser/rebind.rs");
        let prepare = rebind.split_once("fn prepare()").unwrap().1.split_once("fn release()").unwrap().0;
        let accepted_provider = prepare.split_once("Some(held) => {").unwrap().1;
        assert_eq!(prepare.matches("task_review_setup_retire();").count(), 1);
        // Loaded-message search is another owned top-layer lifetime: it
        // must be retired in the accepted preparation before inert, without
        // removing either of the existing retirement fences.
        assert_eq!(prepare.matches("palette::loaded_rebind();").count(), 1);
        assert!(accepted_provider.contains("PREPARING.set(Some(PAIRING.get()));\n            palette::loaded_rebind();\n            mission_handoff::retire();\n            task_review_setup_retire();\n            let _ = root.set_attribute(\"inert\", \"\");"));
        let project = rebind.split_once("fn before_switch()").unwrap().1.split_once("fn cancel_switch()").unwrap().0;
        assert_eq!(project.matches("palette::loaded_rebind();").count(), 1);
        assert!(project.contains("palette::loaded_rebind();\n    if root.set_attribute(\"inert\", \"\").is_ok() {"));
        let accepted_project = project.split_once("if root.set_attribute(\"inert\", \"\").is_ok() {").unwrap().1;
        assert_eq!(project.matches("task_review_setup_retire();").count(), 1);
        assert!(accepted_project.contains("SWITCHING.set(true);\n        mission_handoff::retire();\n        task_review_setup_retire();"));
        assert_eq!(rebind.matches("task_review_setup_retire();").count(), 2);

        let mount = browser.split_once("fn task_review_setup_mount()").unwrap().1.split_once("fn task_review_setup_sync()").unwrap().0;
        assert!(mount.find("task_review_setup_retire();").unwrap() < mount.find("if rebind::preparing() { return; }").unwrap());
        assert!(mount.find("if rebind::preparing() { return; }").unwrap() < mount.find("task_review_setup_node()").unwrap());
        let sync = browser.split_once("fn task_review_setup_sync()").unwrap().1.split_once("fn mission_approval_sync()").unwrap().0;
        let guard = "if rebind::preparing() {\n        task_review_setup_retire();\n        return;\n    }";
        assert!(sync.find(guard).unwrap() < sync.find("task_review_setup_node()").unwrap());
        assert!(sync.find(guard).unwrap() < sync.find("set_inner_html(").unwrap());
        let provider_cancel = rebind.split_once("fn release()").unwrap().1.split_once("fn committed()").unwrap().0;
        let project_cancel = rebind.split_once("fn cancel_switch()").unwrap().1;
        for cancel in [provider_cancel, project_cancel] {
            assert!(!cancel.contains("task_review_setup_mount(") && !cancel.contains("task_review_setup_sync("));
            assert!(!cancel.contains("submit(") && !cancel.contains("readback("));
        }
    }
}

// Only an explicit Show may invoke the formatter. Model this synchronously
// so the no-format Hide behavior is testable without a browser double.
pub(super) enum HandoffToggle { Hide, Show(Option<String>) }
pub(super) fn handoff_toggle(expanded: bool, generate: impl FnOnce() -> Option<String>) -> HandoffToggle {
    if expanded { HandoffToggle::Hide } else { HandoffToggle::Show(generate()) }
}

fn handoff_scaffold(row: HandoffRow<'_>) -> Html {
    // Only the identity fence, never the packet, goes into this render.
    html! {
        section #mission-handoff aria-label="Mission handoff snapshot"
            data-project=(row.workspace.project_id) data-workspace-revision=(row.workspace.revision)
            data-mission=(row.mission.id) data-generation=(row.mission.generation)
            data-mission-revision=(row.mission.revision) {
            button #mission-handoff-toggle type="button" aria-expanded="false"
                aria-controls="mission-handoff-packet mission-handoff-status" { "Show handoff snapshot" }
            pre #mission-handoff-packet hidden tabindex="0" aria-label="Mission handoff snapshot" {}
            p #mission-handoff-status role="status" hidden {}
        }
    }
}

#[cfg(test)]
mod handoff_mount_tests {
    use super::*;

    fn fixture() -> Session {
        let m = |id: &str| MissionRow {
            id: id.into(), objective: "Same objective".into(), generation: 2, revision: 9,
            ..Default::default()
        };
        let mut s = Session::default();
        s.receive(Workspace {
            project_id: "p".into(), revision: 12, missions: vec![m("a"), m("b")],
            ..Default::default()
        });
        s.selected = Some("b".into());
        s.chat.open = false;
        s
    }
    fn scaffold(s: &Session) -> Option<String> {
        handoff_row(s, s.data.as_ref()?).map(|row| handoff_scaffold(row).into_string())
    }

    #[test]
    fn only_one_selected_row_of_the_held_workspace_can_supply_a_packet() {
        let mut s = fixture();
        let w = s.data.as_ref().unwrap();
        assert!(handoff_row(&s, &w.clone()).is_none()); // equal bytes, not the held readback
        let row = handoff_row(&s, w).unwrap();
        assert!(row.matches("p", 12, "b", 2, 9));
        for stamp in [("q",12,"b",2,9), ("p",13,"b",2,9), ("p",12,"a",2,9),
                      ("p",12,"b",3,9), ("p",12,"b",2,10)] {
            assert!(!row.matches(stamp.0, stamp.1, stamp.2, stamp.3, stamp.4));
        }
        for selection in [None, Some("missing".into())] {
            s.selected = selection;
            assert!(scaffold(&s).is_none());
        }
        s.selected = Some("b".into());
        let w = s.data.as_mut().unwrap();
        w.missions.push(w.missions[1].clone());
        assert!(scaffold(&s).is_none());
    }

    #[test]
    fn stale_hint_draft_chat_auth_and_both_notices_suppress_scaffold() {
        // Preserve this test's original identity; successful Workspace
        // notes were incorrectly grouped with failures in the first draft.
        let changes: [fn(&mut Session); 7] = [
            |s| s.paired = false, |s| s.ready = false, |s| s.drafting = true,
            |s| s.chat.open = true, |s| s.start_stale = true, |s| s.pending_revision = Some(13),
            |s| s.notice = Some("uncertain".into()),
        ];
        for change in changes {
            let mut s = fixture();
            assert!(scaffold(&s).is_some());
            change(&mut s);
            assert!(scaffold(&s).is_none());
        }
    }

    #[test]
    fn routine_workspace_notes_allow_same_packet_but_session_failure_blocks() {
        let notes = [
            // These are synthetic successful readbacks, not provider probes.
            "Codex CLI configured. Native missions use explicit tracked file grants. Local planning never launches a provider.",
            "Local planning only. Codex: UNAVAILABLE (CLI not detected). Claude: UNAVAILABLE (no approved connection). Plans never launch automatically.",
        ];
        let mut s = fixture();
        let original = scaffold(&s).unwrap();
        let packet = handoff_row(&s, s.data.as_ref().unwrap()).unwrap().snapshot().unwrap();
        for note in notes {
            let mut reply = s.data.as_ref().unwrap().clone();
            reply.notice = Some(note.into());
            assert!(s.receive(reply));
            assert!(s.notice.is_none());
            assert_eq!(scaffold(&s).unwrap(), original);
            let whole = conversation(&s, s.data.as_ref().unwrap()).into_string();
            assert!(whole.contains(note) && whole.contains(&original[..]));
            assert_eq!(handoff_row(&s, s.data.as_ref().unwrap()).unwrap().snapshot().unwrap(), packet);
            assert!(!packet.contains(note));
            // Session failure always takes precedence over the routine note.
            s.notice = Some("No confirmation from the server".into());
            assert!(scaffold(&s).is_none());
            assert!(handoff_row(&s, s.data.as_ref().unwrap()).is_none());
        }
    }

    #[test]
    fn equal_readback_while_covered_keeps_logical_ready_and_requires_an_explicit_show() {
        let mut s = fixture();
        let baseline = scaffold(&s).unwrap();
        // Presentation flags model the dock/drawer, menu and navigation
        // independently of authenticated readback. This is not DOM evidence.
        for cover in ["details", "menu", "nav"] {
            s.inspect = cover == "details";
            s.menu = cover == "menu";
            s.nav = cover == "nav";
            let reply = s.data.as_ref().unwrap().clone();
            assert!(s.unchanged_refresh(&reply));
            assert!(s.receive(reply));
            // Re-enable can validate the same closed, empty scope even while
            // the physical button must not accept a covered click.
            assert_eq!(scaffold(&s).unwrap(), baseline);
            s.inspect = false;
            s.menu = false;
            s.nav = false;
            let row = handoff_row(&s, s.data.as_ref().unwrap()).unwrap();
            let calls = std::cell::Cell::new(0);
            let generate = || { calls.set(calls.get() + 1); row.snapshot() };
            assert_eq!(scaffold(&s).unwrap(), baseline);
            assert_eq!(calls.get(), 0);
            let HandoffToggle::Show(Some(_)) = handoff_toggle(false, generate) else { panic!() };
            assert_eq!(calls.get(), 1);
        }

        // Source contract only: the accepted keep_view hook is guarded by the
        // other test. Assert the two distinct predicates and re-enable path,
        // not synthetic visibility, focus, pointer or keyboard behavior.
        let dom = include_str!("browser/mission_handoff.rs");
        let logical = dom.split_once("fn ready(&self)").unwrap().1
            .split_once("fn interactive(&self)").unwrap().0;
        for marker in ["!BUSY.get()", "!rebind::preparing()", "self.matching(s).is_some()"] {
            assert!(logical.contains(marker));
        }
        for forbidden in ["visible(", "s.nav", "s.menu", "snapshot("] {
            assert!(!logical.contains(forbidden));
        }
        let physical = dom.split_once("fn interactive(&self)").unwrap().1
            .split_once("fn close(").unwrap().0;
        assert!(physical.contains("self.visible()") && physical.contains("!s.nav && !s.menu"));
        assert!(!physical.contains("snapshot("));
        let enable = dom.split_once("pub(super) fn enable_closed()").unwrap().1
            .split_once("pub(super) fn click(").unwrap().0;
        assert!(enable.contains("mount.closed_empty() && mount.ready()"));
        for forbidden in ["visible(", "interactive(", "snapshot(", "set_text_content", "focus"] {
            assert!(!enable.contains(forbidden));
        }
        let click = dom.split_once("pub(super) fn click(").unwrap().1;
        let mut rest = click;
        for marker in ["if !event.is_trusted()", "if !mount.ready()", "if !mount.interactive()",
                       "mount.close(false)", "return true;", "view::handoff_toggle"] {
            rest = rest.split_once(marker).unwrap_or_else(|| panic!("missing {marker}")).1;
        }
    }

    #[test]
    fn toggle_formats_only_explicit_show_and_none_stays_distinct_from_hide() {
        let s = fixture();
        let row = handoff_row(&s, s.data.as_ref().unwrap()).unwrap();
        let calls = std::cell::Cell::new(0);
        let format = || { calls.set(calls.get() + 1); row.snapshot() };
        let HandoffToggle::Show(Some(first)) = handoff_toggle(false, format) else { panic!() };
        assert_eq!(calls.get(), 1);
        assert_eq!(Some(first), row.snapshot());
        assert!(matches!(handoff_toggle(true, format), HandoffToggle::Hide));
        assert_eq!(calls.get(), 1);
        assert!(matches!(handoff_toggle(false, || None), HandoffToggle::Show(None)));
    }

    #[test]
    fn unchanged_readback_and_auto_selected_successor_render_closed_without_packet() {
        let mut s = fixture();
        let original = scaffold(&s).unwrap();
        let whole = conversation(&s, s.data.as_ref().unwrap()).into_string();
        assert_eq!(whole.matches(&original[..]).count(), 1);
        assert!(!whole.contains("Mission handoff v1 |"));
        assert!(!original.contains("data-action"));
        assert!(original.contains(r#"aria-expanded="false""#));
        assert!(original.contains("<pre") && original.contains("></pre>"));
        assert!(original.contains(r#"data-mission="b""#));
        let _existing_packet = handoff_row(&s, s.data.as_ref().unwrap()).unwrap().snapshot().unwrap();
        let equal = s.data.as_ref().unwrap().clone();
        assert!(s.receive(equal.clone()));
        assert_eq!(scaffold(&s).unwrap(), original);
        let mut replacement = equal;
        replacement.revision += 1;
        replacement.missions.retain(|row| row.id == "a");
        assert!(s.receive(replacement));
        let next = scaffold(&s).unwrap();
        assert!(next.contains(r#"data-mission="a""#) && !next.contains(r#"data-mission="b""#));
        assert!(next.contains(r#"aria-expanded="false""#) && !next.contains("Mission handoff v1 |"));
        let mut old = s.data.as_ref().unwrap().clone();
        old.revision -= 1;
        assert!(!s.receive(old));
        assert!(scaffold(&s).is_none());
    }

    // Source-contract guard, not a simulated event, a focus test or E2E.
    // This specifically protects the no-remount branch and admission order.
    #[test]
    fn source_contract_retires_only_after_admission_and_reenables_only_on_accepted_readback() {
        fn ordered(mut source: &str, markers: &[&str]) {
            for marker in markers {
                source = source.split_once(*marker).unwrap_or_else(|| panic!("missing {marker}")).1;
            }
        }
        let browser = include_str!("browser.rs");
        let slice = |start, end| browser.split_once(start).unwrap().1.split_once(end).unwrap().0;
        ordered(slice("fn record_navigation()", "fn document()"), &[
            "mission_handoff::retire();", "NAVIGATION.set(",
        ]);
        ordered(slice("fn update_start_info()", "fn composer_warning()"), &[
            "s.start_stale || s.pending_revision.is_some()", "mission_handoff::retire();",
        ]);
        let submit = slice("fn submit(action:", "fn update_inspector()");
        ordered(submit, &[
            "if rebind::preparing()", "p.reserve(s, sequence)", "return;",
            "BUSY.set(true)", "mission_handoff::retire();", "spawn_local(async move",
            "if SEQUENCE.get() != sequence", "return;", "let keep_view = refreshed",
            "let mut handoff_fresh = false;", "if s.receive(snapshot)",
            "handoff_fresh = !uncertain;", "if keep_view {", "if handoff_fresh {",
            "mission_handoff::enable_closed();", "} else {", "mission_handoff::retire();",
        ]);
        let rebind = include_str!("browser/rebind.rs");
        ordered(rebind, &[
            "None => \"blocked\"", "Some(held) =>", "PREPARING.set(Some(PAIRING.get()))",
            "mission_handoff::retire();", "fn release()", "if PREPARING.take().is_none()", "return;",
            "remove_attribute(\"inert\")", "mission_handoff::enable_closed();",
            "fn before_switch()", "if root.set_attribute(\"inert\", \"\").is_ok()",
            "SWITCHING.set(true);", "mission_handoff::retire();", "fn cancel_switch()",
            "if SWITCHING.take()", "remove_attribute(\"inert\")", "mission_handoff::enable_closed();",
        ]);
        let dom = include_str!("browser/mission_handoff.rs");
        let enable = dom.split_once("pub(super) fn enable_closed()").unwrap().1
            .split_once("pub(super) fn click(").unwrap().0;
        ordered(enable, &["mount.closed_empty()", "mount.ready()", "remove_attribute(\"disabled\")"]);
        assert!(!enable.contains("snapshot(") && !enable.contains("set_text_content"));
    }

}

pub(crate) fn conversation(s: &Session, w: &Workspace) -> Html {
    if s.chat.open {
        return chat::conversation(s, w);
    }
    let m = s.mission();
    html! {
        div.feed #feed tabindex="-1" role="region" aria-label="Mission" data-draft=(m.is_none()) {
            div.column {
                @if m.is_none() {
                    @let name = w.project_path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(&w.project_id);
                    h1.draft-head { "What should we build?" }
                    p.draft-project { (icon(FOLDER_ICON)) bdi title=(name) { (name) } }
                    (dock(s,w,None))
                }
                div #notices { (notice(s)) }
                @if m.is_some() { (track(s)) }
                @if let Some(row) = handoff_row(s, w) { (handoff_scaffold(row)) }
            }
        }
        @if m.is_some() { (dock(s,w,m)) }
    }
}

// These are read-only explanations already returned by the server. The
// inspector is an accepted owner snapshot, not a live runtime/model check.
// Never echo an arbitrary reason string (including paths or transport errors)
// or carry a stale/foreign snapshot into a new panel.
fn profile_blockers_visible(s: &Session, w: &Workspace) -> bool {
    s.ready && s.paired && s.inspect && s.panel == Panel::Profiles
        && !s.start_stale && s.pending_revision.is_none()
        && s.data.as_ref().is_some_and(|current| std::ptr::eq(current, w))
        && s.allowed("profile.detail")
}

fn profile_start_blocker(p: &ProfileRow) -> Option<&'static str> {
    let e = p.eligibility.as_ref()?;
    if e.can_start || !p.role.eq_ignore_ascii_case("lead") || e.runtime.is_empty() {
        return None;
    }
    match e.reason.as_str() {
        "native_unbound" if e.runtime != "planning" => {
            return Some("No native runtime is connected. Choose a local planning Lead.");
        }
        "unsupported_planning" if e.runtime == "planning" => {
            return Some("This configuration cannot run in local planning. Choose a compatible Lead.");
        }
        _ => {}
    }
    if e.runtime == "planning" {
        return None;
    }
    // Exact static messages from native mission policy/eligibility only.
    // A new or unsupported backend reason leaves the generic status intact.
    const KNOWN: &[&str] = &[
        "SLP requires a native mission profile with explicit tracked file permissions.",
        "Choose a native model ID with exact whitespace and at most 256 UTF-8 bytes.",
        "Choose a supported native reasoning effort, or leave it unset.",
        "Claude cannot bind its SLP session before delivery. Choose Codex.",
        "Choose an approved native CLI instance for this runtime.",
        "Create one mission Engineer and one mission Reviewer profile.",
        "Choose a single mission profile per worker role.",
        "Give every role matching tracked file reads and the Engineer a matching write grant.",
        "Configure the approved native CLI executable before starting this mission.",
        "Pinned skill unavailable. For a matching file you trust, use Project → Install Markdown skill… in the desktop app.",
        "Invalid skill pin.",
        "Pinned skill unreadable.",
        "Skill contents do not match the pinned SHA-256 or size limit.",
        "Pinned skill is blank or contains invalid text.",
    ];
    KNOWN.iter().copied().find(|reason| *reason == e.reason.as_str())
}

fn profiles(s: &Session, w: &Workspace) -> Html {
    let show_blockers = profile_blockers_visible(s, w);
    html! {
        section.profiles aria-labelledby="profiles-title" {
            div.title {
                h2 #profiles-title { "Agent profiles" }
                @if s.allowed("profile.create") {
                    button.create-profile data-action="profile.create" aria-haspopup="dialog" { "+ New profile" }
                }
            }
            @if w.profiles.is_empty() {
                p.meta {
                    "No agent profiles yet."
                    @if s.allowed("profile.create") { " Use New profile to choose a role and provider." }
                }
            }
            @for (i,p) in w.profiles.iter().enumerate() {
                @let title = format!("profile-name-{i}");
                article.profile-row aria-labelledby=(title) {
                    div.title {
                        strong id=(title) { (p.name) }
                        small.profile-version { "v" (p.version) }
                    }
                    div.profile-identity {
                        span { (p.role) }
                        span { (p.provider) " · Model: " (p.model) }
                    }
                    small {
                        "Requested · " (p.permission_mode.replace('_'," "))
                        @if let Some(e) = &p.eligibility {
                            " · " (e.runtime)
                            br;
                            "Permissions: " (e.requested_grants) " · Skills: " (e.requested_skills)
                        }
                    }
                    @if p.role.eq_ignore_ascii_case("lead") {
                        @if eligible(p) && p.eligibility.as_ref().is_some_and(|e| e.runtime=="codex") { small.status data-state="accepted" { "Ready for native execution" } }
                        @else if eligible(p) { small.status { "Local planning only" } }
                        @else {
                            small.status data-state="blocked" { "Start unavailable" }
                            @if show_blockers {
                                @if let Some(reason) = profile_start_blocker(p) {
                                    p.meta.profile-start-blocker { "Last accepted start blocker: " (reason) }
                                }
                            }
                        }
                    }
                    @if s.allowed("profile.preflight") {
                        (preflight::receipt(p,w.revision))
                    }
                    @if s.allowed("profile.detail") {
                        div.desktop-check {
                            button type="button" data-id=(p.id) data-action="profile.check-desktop"
                                aria-describedby=(title)
                                title="Check this saved version against desktop chat settings and installed skills. No CLI or chat starts." {
                                "Check desktop chat"
                            }
                            small role="status" {}
                        }
                    }
                    div.profile-actions {
                        @for (name,caption) in [("profile.edit","Edit"),("profile.duplicate","Duplicate"),("profile.archive","Archive")] {
                            @if s.allowed(name) && (name!="profile.edit" || s.allowed("profile.detail")) {
                                button data-action=(name) data-id=(p.id) aria-describedby=(title) aria-haspopup="dialog" { (caption) }
                            }
                        }
                    }
                }
            }
            p.meta { "Changes apply to new missions. Existing runs keep their pinned settings." }
        }
    }
}
fn supervisor(s: &Session) -> Html {
    if !s.desktop && (s.chat.open || s.mission().is_some_and(|m| m.execution.is_some())) {
        return relay::panel(s);
    }
    html! {
        section.advisor aria-label="Supervisor settings" {
            h2 { "Supervisor" }
            @let in_mission = s.supervisor_mission.is_some();
            @let bound = s.mission().filter(|m|s.supervisor_mission.as_ref()==Some(&m.id));
            div.scope-tabs role="group" aria-label="Supervisor scope" {
                button #scope-primary data-action="scope-primary" aria-pressed=(!in_mission) { "Primary chat" }
                button #scope-mission data-action="scope-mission" aria-pressed=(bound.is_some()) disabled[s.mission().is_none()] { "Current mission" }
            }
            @if let Some(m)=bound {
                div.scope-context {
                    p.scope-title dir="auto" { (m.objective) }
                    details.identities { summary { "Mission identifier" } code { (m.id) } }
                }
            }
            @if let Some(p) = s.advisor_panel() {
                @if p["localOnly"]==true {
                    p.meta.local-limit { "Local attachment only. No live observation of agents. No messages or model execution." }
                }
                @if p["attached"] == false {
                    p { @if in_mission { "No Supervisor attached to this mission." } @else { "No Supervisor attached to the primary chat." } }
                    @if s.allowed("supervisor.attach") {
                        form data-action="supervisor.attach" {
                            label for="adviser" { "Supervisor profile" }
                            @let empty = s.supervisor_profiles().next().is_none();
                            select #adviser required disabled[empty] {
                                @if empty { option { "No eligible profiles" } }
                                @for row in s.supervisor_profiles() {
                                    option value=(row.id) { (row.name) " · v" (row.version) }
                                }
                            }
                            button.primary disabled[empty] { "Attach Supervisor" }
                        }
                    }
                    details.identities { summary { "Source chat" } code { (label(&p["threadId"])) } }
                } @else {
                    (attached_supervisor(s,p,in_mission))
                }
            } @else {
                p.warning { "This Supervisor scope is unavailable. Refresh or select a chat." }
            }
        }
    }
}

fn attached_supervisor(s: &Session, p: &Value, in_mission: bool) -> Html {
    html! {
        @let active = p["enabled"].as_bool() == Some(true);
        @let action = if active { "supervisor.disable" } else { "supervisor.enable" };
        @let can_resume = p["profileAvailable"]==true && p["pendingCancellation"].as_u64()==Some(0);
        article.supervisor-pin {
            div.title {
                div {
                    p { (label(&p["profile"]["profileId"])) @if let Some(v)=p["profile"]["profileVersion"].as_u64(){ " · v" (v) } }
                    small.advisor-state data-enabled=(active) { @if active { "Enabled" } @else { "Disabled" } }
                }
                button data-action=(action) disabled[!s.allowed(action)||(!active && !can_resume)] {
                    @if active { "Turn off" } @else { "Turn on" }
                }
            }
            details.identities {
                summary { "Conversation identifiers" }
                div.title { strong { (label(&p["conversationId"])) } }
                p { "Source chat · " (label(&p["threadId"])) }
            }
            @if p["profileAvailable"]==false { p.warning { "The pinned profile is no longer available." } }
            @if !in_mission && p["localOnly"]!=true && !s.allowed("supervisor.ask") { small { "Private chat is not available on this runtime." } }
            @if p["pendingCancellation"].as_u64().unwrap_or(0)>0 { p.notice { "Waiting for cancellation" } }
            @if p["localOnly"]!=true {
                @for grant in p["grants"].as_array().into_iter().flatten() {
                    p { (label(&grant["target"]["agentId"])) " · "
                        @if grant["observe"] == true { "Observe " }
                        @if grant["send"] == true { "Send" }
                    }
                }
            }
        }
        (observation::section(s,p))
        @if p["localOnly"]!=true {
            details {
                summary { "Activity" }
                @for event in p["observations"].as_array().into_iter().flatten() {
                    p { (label(&event["target"]["agentId"])) " · " (label(&event["kind"])) }
                    small { (label(&event["sourceId"])) " · " (event["atMs"]) }
                }
            }
            @for entry in p["history"].as_array().into_iter().flatten() {
                article { small { (label(&entry["author"])) " · " (label(&entry["state"])) }
                    p { (label(&entry["text"])) } }
            }
        }
        @if s.private_binding().is_some() {
            form data-action="supervisor.ask" {
                label for="question" { "Private question" }
                textarea #question required rows="3" placeholder="Ask the Supervisor…" {}
                button.primary { "Send" }
            }
        }
    }
}

// The grant and catalog use seconds; the usage ledger is in milliseconds.
// Never infer units from a value or turn 0 into a real observation.
pub(super) fn cockpit_seconds(raw: &Value) -> String {
    let Some(at) = raw.as_u64().filter(|n| (1..=253_402_300_799).contains(n)) else {
        return "Unknown".into();
    };
    #[cfg(target_arch = "wasm32")]
    return cockpit_utc(at * 1000);
    #[cfg(not(target_arch = "wasm32"))]
    format!("{at} UTC (s)")
}

fn cockpit_millis(raw: &Value) -> String {
    let Some(at) = raw
        .as_u64()
        .filter(|n| (1..=253_402_300_799_999).contains(n))
    else {
        return "Unknown".into();
    };
    #[cfg(target_arch = "wasm32")]
    return cockpit_utc(at);
    #[cfg(not(target_arch = "wasm32"))]
    format!("{at} UTC (ms)")
}

// Both browser preview and desktop use the shared WebAssembly view.
#[cfg(target_arch = "wasm32")]
fn cockpit_utc(ms: u64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
    String::from(date.to_iso_string())
        .replace('T', " ")
        .replace(".000Z", "Z")
        .replace('Z', " UTC")
}

#[cfg(test)]
#[test]
fn invalid_router_times_are_not_the_epoch_or_a_live_observation() {
    for invalid in [
        Value::Null,
        json!(-1),
        json!("42"),
        json!(u64::MAX),
        json!(0),
        json!(1.2),
    ] {
        assert_eq!(cockpit_seconds(&invalid), "Unknown");
        assert_eq!(cockpit_millis(&invalid), "Unknown");
    }
    assert_eq!(cockpit_seconds(&json!(253_402_300_800u64)), "Unknown");
    assert_eq!(cockpit_millis(&json!(253_402_300_800_000u64)), "Unknown");
}

// The pin's wire field `effective` is the ID from the advertised catalog,
// not a receipt from the provider that served the turn.
pub(super) fn cockpit_catalog_identity(pin: &Value) -> Html {
    html! {
        p { "Catalog alias: " code { (label(&pin["effective"])) } }
        p { "Actual model and provider used: Unknown." }
    }
}

pub(crate) fn router(s: &Session, w: &Workspace) -> Html {
    html! {
        div.title {
            h2.cockpit-title { "Cockpit" }
            @if !s.desktop {
                button data-action="cockpit.refresh" { "Refresh Cockpit" }
            }
        }
        p #router-result role="status" {}
        @if let Some(reason)=w.router.as_ref().and_then(|r|r["launchError"].as_str()) {
            p.warning { "Routed chat unavailable · " (reason.replace('_'," ")) }
        }
        @if w.router.as_ref().is_some_and(|r|r["status"]=="unverified") {
            p.warning role="status" { "Cockpit status needs a new check. Refresh the workspace before sending." }
        }
        @if crate::chat::offers_route(w) && !s.desktop {
            button data-action="cockpit.chat" { "New Codex chat via Cockpit" }
        }
        @if let Some(r)=w.router.as_ref().filter(|r|r["status"]!="unconfigured") {
            @if let Some(reported)=r["status"].as_str() {
                (status(&reported.replace('_'," ")))
            }
            @if let Some(instance)=r["instanceId"].as_str(){p { (instance) }}
            @if r["pin"].is_object() {
                @let run=&r["pin"];
                article {
                    strong { "Active run · " (label(&run["execution"])) }
                    p { "Requested · " (label(&run["requested"])) }
                    (cockpit_catalog_identity(run))
                    @if let Some(e)=run["reasoning"].as_str() { p { "Reasoning · " (e) } }
                    small { "Pinned · " (cockpit_seconds(&run["observedAt"])) }
                }
            }
            small { "Next refresh · " (cockpit_seconds(&r["refreshAt"])) }
            @for (key,heading) in [("catalog","Models"),("quota","Remaining quota"),("usage","Usage")] {
                @let section=&r[key];
                article.router-section {
                    div.title { strong { (heading) } @if section["stale"] == true { (status("Stale")) } }
                    @if !section["error"].is_null() { p.warning { (label(&section["error"])) } }
                    @let data=&section["data"];
                    @if data.is_null() { p.meta { "Unknown" } }
                    @else if key=="catalog" {
                        @if data.as_array().is_some_and(Vec::is_empty) { p.meta { "No models advertised." } }
                        @for model in data.as_array().into_iter().flatten() {
                            details {
                                summary { (model["displayName"].as_str().unwrap_or_else(||label(&model["id"]))) }
                                code { (label(&model["id"])) }
                                p { "Upstream · " (label(&model["ownedBy"])) }
                                @for (field,caption) in [("capabilities","Capabilities"),("reasoningEfforts","Reasoning")] {
                                    @if let Some(values)=model[field].as_array().filter(|a|!a.is_empty()) {
                                        p { (caption) ": " (values.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")) }
                                    }
                                }
                                @if let Some(n)=model["contextLength"].as_u64() { small { "Context · " (n) } }
                            }
                        }
                        small { "Advertised models do not establish native compatibility." }
                    }
                    @else if key=="quota" {
                        p.meta { (label(&data["scope"])) }
                        @for (field,caption) in [("accountCount","Accounts"),("availableAccountCount","Available"),("missingAccountCount","Missing accounts")] {
                            @if let Some(n)=data[field].as_u64(){small { (caption) ": " (n) }}
                        }
                        small { "Updated · " (cockpit_seconds(&data["updatedAt"])) }
                        @for (key,name) in [("fiveHour","5 hours"),("weekly","Week")] {
                            div.quota-window { span { (name) }
                                @if let Some(basis)=data[key]["remainingBasisPoints"].as_u64().filter(|n|*n<=10000) {
                                    @let percent = format!("{}.{:02}%",basis/100,basis%100);
                                    strong { (percent) }
                                    progress value=(basis) max="10000" aria-label=(format!("{name} remaining")) aria-valuetext=(percent) {}
                                } @else { "Unknown" }
                            }
                            @if let (Some(n),Some(d))=(data[key]["remainingPercent"].as_u64(),data[key]["capacityPercent"].as_u64()) {
                                small { (n) " of " (d) " percentage points" }
                            }
                        }
                        small { "Pool reset time unavailable." }
                    } @else {
                        p.meta { (label(&data["scope"])) " · " (label(&data["range"])) }
                        small { "Updated · " (cockpit_millis(&data["updatedAtMs"])) }
                        @for (field,caption) in [("requestCount","requests"),("totalTokens","tokens"),("inputTokens","input tokens"),("outputTokens","output tokens")] {
                            @if let Some(n)=data[field].as_u64(){p { (n) " " (caption) }}
                        }
                        @if let Some(usd)=data["estimatedCostUsd"].as_f64() { p { (format!("Estimated cost: ${usd:.2}")) } }
                    }
                    small { "Observed · " (cockpit_seconds(&section["observedAt"])) }
                }
            }
        } @else {
            div.router-empty {
                (icon("M6 3v5m6-5v5M3 8h12v2a6 6 0 0 1-6 6v2a3 3 0 0 0 3 3h5a3 3 0 0 0 3-3v-4"))
                strong { "No Cockpit router configured" }
                p.meta { "Model availability, quota and usage are unknown. Connect a router on the server to see them here." }
            }
        }
    }
}
fn panel(s: &Session, w: &Workspace) -> Html {
    html! {
        div.tabs role="group" aria-label="Detail views" {
            @for (id,name,choice) in [("tasks","Tasks",Panel::Tasks),("profiles","Profiles",Panel::Profiles),("supervisor","Supervisor",Panel::Supervisor),("router","Cockpit",Panel::Router)] {
                button id=(format!("detail-tab-{id}")) data-action=(id) aria-pressed=(s.panel==choice) aria-controls="detail-content" { (name) }
            }
        }
        // The tab strip survives fast switches, while live relay updates replace
        // the content. Keep this empty guard outside both replaceable regions.
        div #detail-unsaved hidden {
            p.warning #detail-unsaved-message role="status" {}
            button.primary #detail-keep type="button" data-action="details.keep" aria-describedby="detail-unsaved-message" { "Keep editing" }
            button #detail-discard type="button" data-action="details.discard" aria-describedby="detail-unsaved-message" { "Discard and switch" }
        }
        (panel_content(s, w))
    }
}

pub(crate) fn task_status_filter_count(m: &MissionRow, choice: &TaskStatusChoice) -> String {
    format!("Showing {} of {} tasks", choice.count(m), m.tasks.len())
}

pub(crate) fn task_status_filter_results(m: &MissionRow, choice: &TaskStatusChoice) -> Html {
    // Keep the prerequisite projection bound to the entire selected Mission;
    // filtered out predecessors still exist and are not thereby unready.
    let visible_prerequisites = task_prerequisites::visible(m);
    html! {
        @for task in m.tasks.iter().filter(|task| choice.matches(&task.status)) {
            article {
                strong { (task.owner.as_deref().unwrap_or("Unassigned")) }
                p { (task.title) } (status(&task.status))
                p.meta { "Task ID: " code { bdi { (task.id) } } }
                (task_prerequisites::row(task, &visible_prerequisites))
                @if let Some(path)=&task.worktree { code { (path) } }
                @for review in &task.reviews {
                    small {
                        (review.reviewer) " · round " (review.round) " · " (review.decision)
                        @if lead_accepted(review) { " · " (LEAD_ACCEPTED) }
                        @else if review.decision=="pass" { " · " (REVIEWER_PASS_ONLY) }
                    }
                }
            }
        }
        @if m.tasks.is_empty() { p.meta { "No tasks assigned." } }
        @else if choice.count(m) == 0 { p.meta { "No tasks match this status." } }
    }
}

pub(crate) fn panel_content(s: &Session, w: &Workspace) -> Html {
    let active = match s.panel {
        Panel::Tasks => "detail-tab-tasks",
        Panel::Profiles => "detail-tab-profiles",
        Panel::Supervisor => "detail-tab-supervisor",
        Panel::Router => "detail-tab-router",
    };
    html! {
        div.detail #detail-content role="region" aria-labelledby=(active) {
            @match s.panel {
                Panel::Tasks => {
                    @if let Some(m)=s.mission() {
                        section.mission-thread {
                            h2 { "Team and worktrees" }
                            article { strong { "Lead" } code { (m.lead) } (lead_pin(m)) }
                            @if let Some(epoch)=s.task_filter_token() {
                                @let choice = s.task_status_choice();
                                label for="mission-task-status-filter" { "Task status" }
                                select #mission-task-status-filter
                                    data-filter-epoch=(epoch)
                                    aria-controls="mission-task-filter-results"
                                    aria-describedby="mission-task-filter-count" {
                                    @for option in TaskStatusChoice::options(m, &choice) {
                                        option value=(option.value()) selected[option == choice] { (option.label()) }
                                    }
                                }
                                p.meta #mission-task-filter-count role="status" {
                                    (task_status_filter_count(m, &choice))
                                }
                                div #mission-task-filter-results { (task_status_filter_results(m, &choice)) }
                            } @else {
                                (task_status_filter_results(m, &TaskStatusChoice::All))
                            }
                        }
                    } @else { (track(s)) }
                    (runtime_activity::section(s,w))
                }
                Panel::Profiles => { (profiles(s,w)) }
                Panel::Supervisor => { (supervisor(s)) }
                Panel::Router => { (router(s,w)) }
            }
        }
    }
}
pub(crate) fn inspector(s: &Session, w: &Workspace) -> Html {
    html! {
        @if s.inspect {
            aside #inspector role="none" inert[s.nav] {
                div #inspector-surface role="complementary" aria-labelledby="details-title" {
                    div.title {
                        strong #details-title { "Details" }
                        button data-action="inspect" aria-label="Close details" title="Close details (Esc)" {
                            (icon("M6 6 18 18M6 18 18 6"))
                        }
                    }
                    (panel(s,w))
                }
            }
        }
    }
}

// A navigation cue, never approval authority. Gate identities, contents and
// commands are intentionally absent from this projection and its markup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MissionApprovalNavRow {
    pub index: usize,
    pub mission: String,
    pub generation: u64,
    pub revision: u64,
    pub objective: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MissionApprovalNavReport {
    pub project: String,
    pub revision: u64,
    pub rows: Vec<MissionApprovalNavRow>,
}

pub(crate) fn mission_approval_nav_available(s: &Session) -> bool {
    s.ready && s.paired && s.allowed("mission.approval")
}

pub(crate) fn mission_approval_nav_report(
    s: &Session,
    w: &Workspace,
) -> Option<MissionApprovalNavReport> {
    if !mission_approval_nav_available(s)
        || !s.data.as_ref().is_some_and(|current| std::ptr::eq(current, w))
        || s.start_stale
        || s.pending_revision.is_some()
        || s.notice.is_some()
        || w.project_id.trim().is_empty()
    {
        return None;
    }
    let mut counts = std::collections::BTreeMap::new();
    for mission in &w.missions {
        *counts.entry(mission.id.as_str()).or_insert(0usize) += 1;
    }
    let rows = w.missions.iter().enumerate().filter_map(|(index, mission)| {
        if mission.id.trim().is_empty()
            || counts.get(mission.id.as_str()) != Some(&1)
            || mission.generation == 0 || mission.revision == 0
            || !matches!(mission.status.as_str(), "running" | "integrating")
        {
            return None;
        }
        let run = mission.execution.as_ref()?;
        if run.phase != "awaiting_approval" || run.error.is_some()
            || run.approval.as_ref().is_none_or(|gate| gate.id.trim().is_empty())
        {
            return None;
        }
        Some(MissionApprovalNavRow {
            index, mission: mission.id.clone(), generation: mission.generation,
            revision: mission.revision, objective: mission.objective.clone(),
        })
    }).collect();
    Some(MissionApprovalNavReport { project: w.project_id.clone(), revision: w.revision, rows })
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn mission_approval_nav_ready(s: &Session) -> bool {
    !s.inspect && !s.menu && !s.chat.pending
        && s.chat.local.pending.is_none() && s.chat.error.is_none()
        && s.chat.retry.is_none() && s.chat.relay_retry.is_none()
        && !s.chat.stop_uncertain() && s.chat.pending_feedback().is_none()
        && s.chat.held.empty()
        && s.data.as_ref().is_some_and(|w| {
            s.chat.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.project_id == w.project_id && snapshot.local == s.desktop
            })
        })
}

pub(crate) fn mission_approval_nav_label(report: Option<&MissionApprovalNavReport>) -> String {
    report.map_or_else(
        || "Mission approvals · unavailable".into(),
        |report| format!("Mission approvals · {}", report.rows.len()),
    )
}

pub(crate) fn mission_approval_nav_rows(report: Option<&MissionApprovalNavReport>) -> Html {
    html! {
        @if let Some(report) = report {
            @for row in &report.rows {
                // The ordinal is presentation-only. No raw project, Mission
                // or gate ID, provider data, summary, action or form payload.
                button.row type="button" disabled data-mission-approval-open=(row.index) {
                    span dir="auto" { "Open Mission " (row.index + 1) " · " (row.objective) }
                }
            }
        }
    }
}

fn mission_approval_nav(s: &Session, w: &Workspace) -> Html {
    let report = mission_approval_nav_report(s, w);
    html! {
        details #mission-approval-queue open hidden[!mission_approval_nav_available(s)] {
            summary #mission-approval-queue-summary {
                span #mission-approval-queue-label { (mission_approval_nav_label(report.as_ref())) }
            }
            p.meta #mission-approval-queue-note role="status" {
                @if report.is_none() {
                    "Refresh workspace to check Mission approvals."
                } @else if report.as_ref().is_some_and(|report| report.rows.is_empty()) {
                    "No Mission approvals awaiting a decision."
                } @else {
                    "Open a Mission to inspect its current approval."
                }
            }
            div #mission-approval-queue-rows { (mission_approval_nav_rows(report.as_ref())) }
        }
    }
}

#[cfg(test)]
mod mission_approval_nav_tests {
    use super::*;

    fn gate(id: &str, objective: &str) -> MissionRow {
        MissionRow {
            id: id.into(), objective: objective.into(), status: "running".into(),
            generation: 1, revision: 2,
            execution: Some(dreaming_ui_contract::ExecutionRow {
                phase: "awaiting_approval".into(),
                approval: Some(dreaming_ui_contract::MissionApproval {
                    id: format!("private-gate-{id}"), summary: "private-gate-body".into(),
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn session(missions: Vec<MissionRow>) -> Session {
        let mut s = Session {
            paired: true, ready: true,
            data: Some(Workspace {
                project_id: "private-project".into(), revision: 7, missions,
                capabilities: vec!["mission.approval".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut snapshot = chat::Snapshot::default();
        snapshot.project_id = "private-project".into();
        s.chat.snapshot = Some(snapshot);
        s
    }

    fn report(s: &Session) -> Option<MissionApprovalNavReport> {
        mission_approval_nav_report(s, s.data.as_ref()?)
    }

    #[test]
    fn mission_approval_nav_projects_only_exact_unique_current_gates() {
        let mut integrating = gate("fixture-opaque-second", "Second");
        integrating.status = "integrating".into();
        let mut blocked = gate("blocked", "Not a gate");
        blocked.execution.as_mut().unwrap().phase = "blocked".into();
        let mut stopped = gate("stopped", "Not a gate");
        stopped.status = "stopped".into();
        let mut error = gate("error", "Not a gate");
        error.execution.as_mut().unwrap().error = Some("error".into());
        let mut zero = gate("zero", "Not a gate");
        zero.generation = 0;
        let mut zero_revision = gate("zero-revision", "Not a gate");
        zero_revision.revision = 0;
        let mut blank = gate("blank", "Not a gate");
        blank.execution.as_mut().unwrap().approval.as_mut().unwrap().id.clear();
        let mut missing = gate("missing", "Not a gate");
        missing.execution.as_mut().unwrap().approval = None;
        let s = session(vec![gate("fixture-opaque-first", "First & <quoted>"), blocked, integrating,
            gate("duplicate", "Duplicate one"), gate("duplicate", "Duplicate two"),
            stopped, error, zero, zero_revision, blank, missing, gate("", "Missing identity")]);
        let current = report(&s).unwrap();
        assert_eq!(current.rows.iter().map(|row| (row.index, row.mission.as_str(), row.generation, row.revision)).collect::<Vec<_>>(),
            [(0, "fixture-opaque-first", 1, 2), (2, "fixture-opaque-second", 1, 2)]);
        let markup = mission_approval_nav(&s, s.data.as_ref().unwrap()).into_string();
        assert!(markup.contains("Mission approvals · 2"));
        assert!(markup.contains("First &amp; &lt;quoted&gt;"));
        assert!(markup.contains("Open Mission 3 · Second"));
        assert_eq!(markup.matches("data-mission-approval-open=").count(), 2);
        for absent in ["private-project", "fixture-opaque-first", "fixture-opaque-second", "private-gate", "Duplicate one",
            "Not a gate", "data-action=", "data-id=", "Approve once", "Decline"] {
            assert!(!markup.contains(absent), "{absent}");
        }
    }

    #[test]
    fn mission_approval_nav_retires_detached_denied_and_stale_reports() {
        let mut s = session(vec![gate("a", "Gate")]);
        assert!(report(&s).is_some());
        let detached = s.data.as_ref().unwrap().clone();
        assert!(mission_approval_nav_report(&s, &detached).is_none());
        s.start_stale = true;
        assert!(report(&s).is_none());
        assert!(!mission_approval_nav(&s,s.data.as_ref().unwrap()).into_string().contains("data-mission-approval-open"));
        s.start_stale = false;
        s.pending_revision = Some(8);
        assert!(report(&s).is_none());
        s.pending_revision = None;
        s.notice = Some("Access denied".into());
        assert!(report(&s).is_none());
        s.notice = None;
        s.data.as_mut().unwrap().notice = Some("Static provider availability".into());
        assert!(report(&s).is_some());
        s.data.as_mut().unwrap().capabilities.clear();
        assert!(report(&s).is_none() && !mission_approval_nav_available(&s));
        s.data.as_mut().unwrap().capabilities.push("mission.approval".into());
        s.paired = false;
        assert!(report(&s).is_none());
        s.paired = true;
        s.ready = false;
        assert!(report(&s).is_none());
    }

    #[test]
    fn mission_approval_nav_ready_checks_pending_state_without_changing_drafts() {
        let mut s = session(vec![gate("a", "Gate")]);
        s.chat.drafts.insert(None, "Unsent Việt".into());
        s.chat.draft_positions.insert(None, (1, 4, "forward".into()));
        let draft = s.chat.drafts.clone();
        let position = s.chat.draft_positions.clone();
        assert!(mission_approval_nav_ready(&s));
        s.nav = true; // ordinary mobile list is an eligible navigation surface
        s.drafting = true;
        assert!(mission_approval_nav_ready(&s));
        s.inspect = true;
        assert!(!mission_approval_nav_ready(&s));
        s.inspect = false;
        s.menu = true;
        assert!(!mission_approval_nav_ready(&s));
        s.menu = false;
        s.chat.pending = true;
        assert!(!mission_approval_nav_ready(&s));
        s.chat.pending = false;
        s.chat.error = Some("Unconfirmed".into());
        assert!(!mission_approval_nav_ready(&s));
        s.chat.error = None;
        s.chat.retry = Some(serde_json::json!({}));
        assert!(!mission_approval_nav_ready(&s));
        s.chat.retry = None;
        s.chat.relay_retry = Some(serde_json::json!({}));
        assert!(!mission_approval_nav_ready(&s));
        s.chat.relay_retry = None;
        s.chat.snapshot.as_mut().unwrap().project_id = "other".into();
        assert!(!mission_approval_nav_ready(&s));
        s.chat.snapshot.as_mut().unwrap().project_id = "private-project".into();
        s.chat.snapshot.as_mut().unwrap().local = true;
        assert!(!mission_approval_nav_ready(&s));
        s.chat.snapshot.as_mut().unwrap().local = false;
        assert!(mission_approval_nav_ready(&s));
        assert_eq!(s.chat.drafts, draft);
        assert_eq!(s.chat.draft_positions, position);
    }

    #[test]
    fn mission_approval_nav_click_binding_has_only_existing_navigation() {
        // Native source guard; this is not a browser execution receipt.
        let browser = include_str!("browser.rs");
        let click = browser.split_once("fn mission_approval_click(").unwrap().1
            .split_once("\nfn draw()").unwrap().0;
        assert!(click.contains("event.is_trusted()"));
        assert!(click.contains("rebind::preparing()"));
        assert!(click.contains("insert::pending()"));
        assert!(click.contains("mission_approval_nav_report("));
        assert!(click.contains("action(\"mission\", Some(id))"));
        for forbidden in ["submit(", "request(", "fetch(", "mission.approval", "command(", "set_timeout"] {
            assert!(!click.contains(forbidden), "{forbidden}");
        }
        let hint = browser.split_once("fn update_start_info()").unwrap().1
            .split_once("fn composer_warning()").unwrap().0;
        assert!(hint.contains("mission_approval_sync();"));
    }
}

pub(crate) fn mission_rail_row(s: &Session, i: usize, row: &MissionRow) -> Html {
    html! {
        button.row id=(format!("mission-row-{i}")) data-action="mission" data-id=(row.id)
            aria-current=(!s.chat.open && s.selected.as_ref()==Some(&row.id))
            aria-description=(row.status) title=(row.objective) {
            i data-state=(row.status) aria-hidden="true" {}
            span dir="auto" { (row.objective) }
            @if !row.status.trim().is_empty() {
                small data-state=(row.status) aria-hidden="true" {}
            }
        }
    }
}

#[cfg(test)]
#[test]
fn mission_rail_reports_nonblank_status_without_changing_objective_text() {
    let mut s = Session::default();
    s.selected = Some("m-7".into());
    s.chat.open = false;
    for (reported, escaped, shows_status) in [
        (" New & reported ", " New &amp; reported ", true),
        ("", "", false),
        ("  ", "  ", false),
    ] {
        let row = MissionRow {
            id: "m-7".into(),
            objective: "Compare A & B".into(),
            status: reported.into(),
            ..Default::default()
        };
        let rendered = mission_rail_row(&s, 3, &row).into_string();
        let (button, children) = rendered.split_once('>').unwrap();
        for attribute in [
            r#"class="row""#,
            r#"id="mission-row-3""#,
            r#"data-action="mission""#,
            r#"data-id="m-7""#,
            r#"aria-current="true""#,
            r#"title="Compare A &amp; B""#,
        ] {
            assert!(button.contains(attribute), "missing {attribute}");
        }
        assert!(button.contains(&format!(r#"aria-description="{escaped}""#)));
        let dot = format!(r#"<i data-state="{escaped}" aria-hidden="true"></i>"#);
        let objective = r#"<span dir="auto">Compare A &amp; B</span>"#;
        let marker = if shows_status {
            format!(r#"<small data-state="{escaped}" aria-hidden="true"></small>"#)
        } else {
            String::new()
        };
        assert_eq!(children, format!("{dot}{objective}{marker}</button>"));
    }
}

pub fn page(s: &Session) -> Html {
    let Some(w) = &s.data else {
        return connect(s);
    };
    let name = w
        .project_path
        .rsplit(['/', '\\'])
        .find(|p| !p.is_empty())
        .unwrap_or(&w.project_id);
    html! {
        div.shell #workspace data-nav=(s.nav) data-inspect=(s.inspect) data-collapsed=(s.collapsed) {
            nav #project-nav aria-label="Project, chats and missions" {
                div.logo {
                    img.mark alt="" src="/brand.png";
                    "Dreaming"
                    button.mobile #close-nav data-action="dismiss" aria-label="Close project list" {
                        (icon("M6 6l12 12M18 6 6 18"))
                    }
                }
                div.nav-commands {
                    div.nav-create #nav-create role="group" aria-labelledby="nav-create-label" {
                        p.nav-section-label #nav-create-label { "Create" }
                        button.new.new-chat data-action="chat.new" aria-keyshortcuts="Alt+C" {
                            (icon(NEW_CHAT_ICON))
                            "New chat" kbd aria-hidden="true" { "Alt C" }
                        }
                        button.new.new-mission data-action="new" aria-keyshortcuts="Alt+N" {
                            (icon(NEW_ICON))
                            "New mission" kbd aria-hidden="true" { "Alt N" }
                        }
                    }
                    div.nav-find #nav-find role="group" aria-labelledby="nav-find-label" {
                        p.nav-section-label #nav-find-label { "Navigate" }
                        button.find #quick-switch-rail data-action="palette" aria-label="Quick switch: search chats and missions" aria-haspopup="dialog" aria-keyshortcuts="Control+K Meta+K" {
                            (icon(SEARCH_ICON))
                            "Quick switch" kbd aria-hidden="true" { "Ctrl K" }
                        }
                        button.project-actions #project-actions data-action="workspace.open" aria-haspopup="dialog" {
                            (icon("M3 4h7v7H3z M14 4h7v7h-7z M3 15h7v6H3z M14 15h7v6h-7z"))
                            "Project actions" (icon("m9 6 6-6 6"))
                        }
                    }
                }
                details.project #nav-history open {
                    summary title=(w.project_path) {
                        (icon(FOLDER_ICON))
                        span.path { (name) }
                        span.count #project-mission-count { (w.missions.len()) }
                        (icon("m6 9 6 6 6-6"))
                    }
                    div.rail #mission-list {
                        h3.rail-heading #nav-chats-heading { "Chats" }
                        div #chat-list role="group" aria-labelledby="nav-chats-heading" { (chat::rail(&s.chat)) }
                        h3.rail-heading #nav-missions-heading { "Missions" }
                        (mission_page::opener(s))
                        (mission_approval_nav(s, w))
                        @if w.missions.is_empty() {
                            p.meta { "No missions yet" }
                        }
                        @for (i, row) in w.missions.iter().enumerate() {
                            (mission_rail_row(s, i, row))
                        }
                    }
                }
                div.rail-tools {
                    button #app-settings-open data-action="settings.open" aria-haspopup="dialog" {
                        (icon(SETTINGS_ICON)) "Settings"
                    }
                    button data-action="profiles" {
                        (icon(PROFILES_ICON))
                        "Profiles"
                    }
                    button #nav-cockpit data-action="router" {
                        (icon("M3 17a10 10 0 1 1 18 0M12 14l5-5M3 17h18M10 17a2 2 0 1 1 4 0"))
                        "Cockpit"
                    }
                }
            }
            main #mission-workspace aria-labelledby="mission-title" inert[s.nav] {
                header #workspace-header {
                    div.header-start {
                        button.desktop #toggle-rail data-action="rail" aria-label="Toggle project sidebar"
                            title="Toggle project sidebar" aria-controls="project-nav" aria-expanded=(!s.collapsed) {
                            (icon("M5 4H19Q21 4 21 6V18Q21 20 19 20H5Q3 20 3 18V6Q3 4 5 4ZM9 4V20"))
                        }
                        button.mobile #toggle-nav data-action="nav" aria-label="Toggle project list"
                            title="Toggle project list" aria-controls="project-nav" aria-expanded=(s.nav) {
                            (icon("M4 6h16M4 12h16M4 18h16"))
                        }
                        div.breadcrumb {
                            button.path #project-title data-action="workspace.open" aria-haspopup="dialog" title=(w.project_path) {
                                span.path dir="auto" { (name) }
                                (icon("m6 9 6 6 6-6"))
                            }
                            span.crumb-divider aria-hidden="true" { (icon("m9 6 6 6-6 6")) }
                            strong.path #mission-title dir="auto" {
                                @if s.chat.open { (s.chat.title()) } @else { (s.mission().map_or("New mission", |row| row.objective.as_str())) }
                            }
                        }
                    }
                    div.header-actions #header-actions role="group" aria-label="Workspace controls" {
                        @let count = waiting_count(s, w);
                        button #chat-awaiting data-action="palette.waiting" hidden[count == 0]
                            aria-haspopup="dialog" aria-keyshortcuts="Alt+A"
                            aria-label=(waiting_label(count)) title="Chats awaiting approval (Alt+A)" {
                            (icon("M12 7v5l3 2M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0"))
                            span #waiting-count { (count) }
                            span.waiting-label { "waiting" }
                        }
                        button.quick.chat-quick data-action="chat.new" aria-label="New chat" title="New chat (Alt+C)" {
                            (icon(NEW_CHAT_ICON))
                        }
                        button.quick data-action="new" aria-label="New mission" title="New mission (Alt+N)" {
                            (icon(NEW_ICON))
                        }
                        button.quick #quick-switch-header data-action="palette" aria-label="Search chats and missions" aria-haspopup="dialog" aria-keyshortcuts="Control+K Meta+K" title="Search chats and missions (Ctrl+K)" {
                            (icon(SEARCH_ICON))
                            span.quick-switch-label aria-hidden="true" { "Quick switch" }
                        }
                        button data-action="refresh" aria-label="Refresh workspace" title="Refresh workspace" {
                            (icon("M3 10a9 9 0 0 1 15-4l3 3m0-6v6h-6M21 14a9 9 0 0 1-15 4l-3-3m0 6v-6h6"))
                        }
                        button data-action="supervisor" aria-label="Supervisor" title="Supervisor" {
                            (icon("M12 3 4 6v5q0 6 8 10 8-4 8-10V6l-8-3ZM9 12l2 2 4-4"))
                            span { "Supervisor" }
                        }
                        button #toggle-inspector data-action="inspect" aria-label="Toggle details"
                            title="Toggle details" aria-expanded=(s.inspect) {
                            (icon("M5 4H19Q21 4 21 6V18Q21 20 19 20H5Q3 20 3 18V6Q3 4 5 4ZM15 4V20"))
                            span.details-label { "Details" }
                        }
                    }
                }
                div #conversation { (conversation(s,w)) }
            }
            (inspector(s,w))
            @if s.menu { (palette(s,w)) }
        }
    }
}

pub(crate) mod runtime_activity;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod settings;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod shortcuts;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod workspace;

const NEW_CHAT_ICON: &str = "M21 11a8 8 0 0 1-8 8H8l-5 3 1.3-5A8.5 8.5 0 1 1 21 11ZM8 11h8M8 8h5";
const SETTINGS_ICON: &str = "M4 5h16M4 12h16M4 19h16M8 3v4m8 3v4m-7 3v4";
const PROFILES_ICON: &str =
    "M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM4 21v-1a5 5 0 0 1 5-5h6a5 5 0 0 1 5 5v1";
const NEW_ICON: &str =
    "M14 4H5a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2v-9M17 4l3 3M9 15l1-4 9-9 3 3-9 9-4 1Z";
const FOLDER_ICON: &str =
    "M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2ZM3 10h18";
const SEARCH_ICON: &str = "M17.5 10.5a7 7 0 1 1-14 0 7 7 0 0 1 14 0Zm-2 5 5 5";

/// One authorized project only. Deliberately omit message text, private
/// Supervisor sessions, model/provider details, drafts and tool receipts.
pub(crate) fn visible_chats<'a>(
    s: &'a Session,
    w: &Workspace,
) -> impl Iterator<Item = &'a chat::Thread> {
    s.chat
        .snapshot
        .as_ref()
        .filter(|snapshot| s.paired && snapshot.project_id == w.project_id)
        .into_iter()
        .flat_map(|snapshot| &snapshot.threads)
        .filter(|t| !t.archived && t.supervisor_for.is_none())
}

// This count is only a way to navigate. Never copy an approval ID into
// the toolbar, infer a request from text, or queue a decision.
fn waiting(s: &Session, t: &chat::Thread) -> bool {
    !s.start_stale
        && s.pending_revision.is_none()
        && !s.chat.pending
        && s.chat.error.is_none()
        && t.cockpit_pin.is_none()
        && !t.stopping
        && t.status == "approval"
        && t.approval.as_ref().is_some_and(|a| !a.id.is_empty())
}

pub(crate) fn waiting_count(s: &Session, w: &Workspace) -> usize {
    visible_chats(s, w).filter(|t| waiting(s, t)).count()
}

pub(crate) fn waiting_label(count: usize) -> String {
    format!("Review pending chat approvals: {count}")
}

pub(crate) fn choices<'a>(s: &'a Session, w: &Workspace) -> impl Iterator<Item = &'a chat::Thread> {
    visible_chats(s, w).filter(|t| !s.waiting_only || waiting(s, t))
}

// Navigation only. Never turn a search string into a prompt, mission or
// approval; retain the existing entry points and their own authority checks.
pub(crate) fn starters<'a>(
    s: &'a Session,
    w: &'a Workspace,
) -> impl Iterator<Item = &'static str> + 'a {
    let eligible = s.offer_starters
        && s.paired
        && s.ready
        && !s.waiting_only
        && !s.start_stale
        && s.pending_revision.is_none()
        && !s.chat.pending
        && s.chat.error.is_none()
        && s.chat.retry.is_none()
        && s.chat.route.is_none()
        && w.missions.is_empty()
        && s.data
            .as_ref()
            .is_some_and(|owned| owned.project_id == w.project_id && owned.revision == w.revision)
        && s.chat
            .snapshot
            .as_ref()
            .is_some_and(|snap| snap.project_id == w.project_id)
        && visible_chats(s, w).next().is_none();
    ["chat.new", "profiles", "new"]
        .into_iter()
        .filter(move |name| {
            eligible
                && match *name {
                    "profiles" => s.allowed("profile.detail"),
                    "new" => s.start_profile().is_ok(),
                    _ => true,
                }
        })
}

pub(crate) fn palette_title(s: &Session, w: &Workspace) -> &'static str {
    if s.waiting_only {
        "Pending approvals"
    } else if starters(s, w).next().is_some() {
        "Actions"
    } else if visible_chats(s, w).next().is_some() {
        "Chats and missions"
    } else {
        "Missions"
    }
}

pub(crate) fn empty_palette(s: &Session, empty: bool) -> &'static str {
    if !empty {
        "No matches."
    } else if !s.waiting_only {
        "No chats or missions yet."
    } else if s.chat.error.is_some() || s.start_stale || s.pending_revision.is_some() {
        "Refresh to check pending requests."
    } else if s.chat.pending {
        "Checking requests…"
    } else {
        "No chats waiting for approval."
    }
}

pub(crate) fn palette_rows(s: &Session, w: &Workspace) -> Html {
    let mut names = palette_names::Names::collect(choices(s, w).map(|t| t.title.as_str()));
    let mixed = choices(s, w).next().is_some();
    let actions = starters(s, w)
        .filter_map(|action| palette_provenance::starter(action).map(|meta| (action, meta)));
    html! {
        @for (i, (action, meta)) in actions.enumerate() {
            @let origin = format!("action-origin-{i}");
            button id=(format!("action-result-{i}")) type="button" role="option" tabindex="-1"
                aria-selected=(i == 0) data-action="palette.start" data-id=(action) title=(meta.label)
                aria-label=(meta.label) aria-describedby=(origin) {
                (icon(meta.icon)) em.palette-builtin title=(meta.effect) { "Built-in" }
                span { (meta.label) }
                span id=(origin) hidden { "Built-in. " (meta.effect) }
                @if !meta.hint.is_empty() { kbd aria-hidden="true" { (meta.hint) } }
            }
        }
        @for (i,row) in choices(s,w).enumerate() {
            button id=(format!("chat-result-{i}")) type="button" role="option" tabindex="-1"
                aria-selected=(i == 0) data-action="palette.chat" data-id=(row.id)
                aria-description=(row.status) title=(row.title) {
                em { "Chat" }
                @if let Some(caption) = names.caption(
                    &row.title, &row.id, s.chat.open && s.chat.selected.as_deref() == Some(row.id.as_str())
                ) {
                    span.palette-chat-summary {
                        span.palette-chat-title dir="auto" { (row.title) }
                        span.palette-chat-caption dir="ltr" { (caption) }
                    }
                } @else {
                    span dir="auto" { (row.title) }
                }
                small data-state=(row.status) aria-hidden="true" {}
            }
        }
        @if !s.waiting_only {
            @for (i,row) in w.missions.iter().enumerate() {
                button id=(format!("mission-result-{i}")) type="button" role="option" tabindex="-1"
                    aria-selected=(!mixed && i == 0) data-action="mission" data-id=(row.id)
                    aria-description=(row.status) title=(row.objective) {
                    @if mixed { em { "Mission" } }
                    span dir="auto" { (row.objective) }
                    small data-state=(row.status) aria-hidden="true" {}
                }
            }
        }
    }
}

// Loaded message search is a deliberately separate, desktop-local projection.
// The browser must first attest an accepted complete current Chat GET (or
// equivalent checked native rebind); this helper never mints that witness.
pub(crate) fn loaded_search_offered(s: &Session, w: &Workspace) -> bool {
    s.desktop && s.paired && s.ready && !s.waiting_only && !s.inspect
        && s.data.as_ref().is_some_and(|current|
            current.project_id == w.project_id && current.revision == w.revision)
        && starters(s, w).next().is_none()
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn loaded_search_scope(s: &Session, w: &Workspace) -> bool {
    loaded_search_offered(s, w)
        && !s.start_stale && s.pending_revision.is_none() && s.notice.is_none()
        && !s.chat.pending && s.chat.error.is_none()
        && s.chat.retry.is_none() && s.chat.relay_retry.is_none()
        && s.chat.local.pending.is_none() && s.chat.held.empty()
        && !s.chat.stop_uncertain() && s.chat.route.is_none()
        && s.chat.snapshot.as_ref().is_some_and(|snapshot|
            snapshot.local && !w.project_id.is_empty() && snapshot.project_id == w.project_id)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn loaded_search_inputs<'a>(
    s: &'a Session,
    w: &'a Workspace,
) -> Result<Vec<crate::palette_query::content::ThreadInput<'a>>, crate::palette_query::content::Unavailable> {
    use crate::palette_query::content::{Admission, Limit, ThreadInput, Unavailable, MESSAGE_LIMIT, THREAD_LIMIT};
    if !loaded_search_scope(s, w) {
        return Err(Unavailable::InvalidScope);
    }
    let raw = &s.chat.snapshot.as_ref().ok_or(Unavailable::InvalidScope)?.threads;
    if raw.len() > THREAD_LIMIT {
        return Err(Unavailable::OverBudget(Limit::Threads));
    }
    // Count raw rows before examining eligibility; excluded rows still
    // participate in both matcher structural caps and duplicate-ID checks.
    let mut count = 0usize;
    let mut turns = std::collections::BTreeMap::new();
    for row in raw {
        count = count.checked_add(row.messages.len())
            .filter(|n| *n <= MESSAGE_LIMIT)
            .ok_or(Unavailable::OverBudget(Limit::Messages))?;
        *turns.entry(row.turn_id.as_str()).or_insert(0usize) += 1;
    }
    Ok(raw.iter().map(|row| {
        let eligible = !row.archived && !row.archive_blocked
            && row.supervisor_for.is_none() && row.cockpit_pin.is_none()
            && row.mode == "read-only" && row.profile.is_none()
            && row.status == "completed" && !row.stopping && row.approval.is_none()
            && !row.turn_id.trim().is_empty()
            && turns.get(row.turn_id.as_str()) == Some(&1)
            && matches!(row.provider.as_str(), "codex" | "claude")
            && !row.messages.iter().any(|m| m.role == "peer");
        ThreadInput {
            id: &row.id,
            admission: eligible.then_some(Admission {
                project: &w.project_id,
                turn: &row.turn_id,
                provider: &row.provider,
                archive_revision: row.archive_revision,
            }),
            messages: &row.messages,
        }
    }).collect())
}

// The title is already owner-visible; cap it without copying or rendering a
// message body, hidden ID, span, provider metadata or query as result markup.
#[cfg(any(target_arch = "wasm32", test))]
fn loaded_search_title(value: &str) -> String {
    let mut chars = value.chars();
    let mut title: String = chars.by_ref().take(80).map(|c| {
        if c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            '\u{fffd}'
        } else { c }
    }).collect();
    if chars.next().is_some() { title.push('…'); }
    if title.trim().is_empty() { "Untitled chat".into() } else { title }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn loaded_search_rows(
    s: &Session,
    hits: &crate::palette_query::content::Results,
) -> Option<Html> {
    use crate::palette_query::content::Role;
    let rows = &s.chat.snapshot.as_ref()?.threads;
    let mut labels = Vec::new();
    for (slot, hit) in hits.locators().enumerate() {
        let row = rows.iter().find(|row| row.id == hit.thread)?;
        // Only the ordinal in this visible result set. The raw chat and
        // message positions remain private even when excluded rows precede
        // a match; the typed locator keeps its exact original identity.
        labels.push((slot + 1, loaded_search_title(&row.title),
            match hit.role { Role::User => "User", Role::Assistant => "Assistant" }));
    }
    Some(html! {
        @for (slot, title, role) in labels {
            button type="button" data-loaded-message-result="" {
                em { "Chat" }
                span.palette-chat-summary {
                    span.palette-chat-title dir="auto" { (title) }
                    span.palette-chat-caption dir="ltr" { "Match " (slot) " · " (role) " entry" }
                }
            }
        }
    })
}

pub(crate) fn palette(s: &Session, w: &Workspace) -> Html {
    let mixed = choices(s, w).next().is_some();
    let actions = starters(s, w).next().is_some();
    let first = if actions {
        Some("action-result-0")
    } else if mixed {
        Some("chat-result-0")
    } else {
        (!s.waiting_only && !w.missions.is_empty()).then_some("mission-result-0")
    };
    html! {
        dialog #mission-search aria-labelledby="palette-title" aria-describedby="palette-hint" {
            div.search-bar {
                (icon(SEARCH_ICON))
                input #search role="combobox" aria-autocomplete="list" aria-controls="matches" aria-expanded="true"
                    aria-activedescendant=[first] aria-label=(if s.waiting_only {"Filter waiting chats"} else {"Filter actions, chats and missions"})
                    placeholder=(if s.waiting_only {"Find a waiting chat…"} else if actions {"Find an action…"} else {"Find a chat or mission…"}) autocomplete="off" spellcheck="false" autofocus;
                button #clear-switch type="button" data-action="palette.clear" aria-label="Clear search" hidden { "Clear" }
                button data-action="palette" aria-label="Close search" title="Close search (Esc)" { "Close" }
            }
            @if loaded_search_offered(s, w) {
                div.search-bar #loaded-message-controls {
                    button #loaded-message-mode type="button" { "Search loaded messages" }
                    button #loaded-message-run type="button" hidden { "Search" }
                    button #loaded-message-back type="button" hidden { "Back to titles" }
                }
            }
            h3.title {
                span #palette-title { (palette_title(s,w)) }
                span #palette-hint { @if s.waiting_only { "Open to review" } @else if !actions { "Title or status" } }
            }
            div #matches role="listbox" aria-label=(if s.waiting_only {"Chats awaiting approval"} else {"Matching actions, chats and missions"}) { (palette_rows(s,w)) }
            p.meta #no-matches role="status" hidden[first.is_some()] {
                (empty_palette(s,first.is_none()))
            }
            @if s.paired && !s.waiting_only {
                (palette_provenance::disclosure())
            }
            div.search-help #palette-key-help {
                kbd { "↑ ↓" } "Navigate"
                kbd { "Enter" } "Open"
                kbd { "Esc" } "Close"
            }
        }
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    fn loaded_fixture() -> Session {
        let mut s = Session { desktop: true, ..Default::default() };
        assert!(s.receive(Workspace { project_id: "p".into(), revision: 17, ..Default::default() }));
        let base = json!({"id":"private-a","provider":"codex","title":"Same <title>",
            "turnId":"private-ta","status":"completed","stopping":false,"mode":"read-only",
            "messages":[{"role":"user","text":"ordinary question"},
                {"role":"tool","text":"needle β PRIVATE hidden tool body"}]});
        let mut b = base.clone();
        b["id"] = json!("private-b");
        b["turnId"] = json!("private-tb");
        b["messages"] = json!([{"role":"assistant","text":"needle β PRIVATE visible answer body"}]);
        let mut rows = vec![base, b.clone()];
        for (n, (name, value)) in [
            ("archived", json!(true)), ("archiveBlocked", json!(true)),
            ("supervisorFor", json!("private-supervisor")), ("cockpitPin", json!({"id":"private-route"})),
            ("profile", json!({"id":"private-profile"})), ("status", json!("running")),
            ("stopping", json!(true)), ("mode", json!("workspace-write")),
            ("provider", json!("unknown")), ("approval", json!({"id":"private-approval","description":"private-command"})),
            ("messages", json!([{"role":"peer","text":"private-peer"}, {"role":"assistant","text":"needle β"}])),
        ].into_iter().enumerate() {
            let mut excluded=b.clone();
            excluded["id"] = json!(format!("private-excluded-{n}"));
            excluded["turnId"] = json!(format!("private-et-{n}"));
            excluded[name] = value;
            rows.push(excluded);
        }
        let mut snapshot: chat::Snapshot = serde_json::from_value(json!({
            "projectId":"p", "providers":[], "threads":rows,
        })).unwrap();
        snapshot.local = true;
        s.chat.snapshot = Some(snapshot);
        s.menu = true;
        s
    }

    fn content_view() -> crate::palette_query::content::View<'static> {
        crate::palette_query::content::View {
            project:"p", pairing:4, workspace_revision:17, readback_epoch:3, modal_epoch:2,
        }
    }

    #[test]
    fn loaded_search_projects_all_raw_rows_but_only_eligible_user_answers_match() {
        use crate::palette_query::content::{search, Role};
        let s = loaded_fixture();
        let w = s.data.as_ref().unwrap();
        let inputs = loaded_search_inputs(&s,w).unwrap();
        assert_eq!(inputs.len(), s.chat.threads().len());
        assert_eq!(inputs.iter().filter(|t| t.admission.is_some()).count(), 2);
        let hits = search(content_view(),"NEEDLE β",&inputs).unwrap();
        assert_eq!(hits.locators().len(),1);
        let hit=hits.locators().next().unwrap();
        assert_eq!((hit.thread.as_str(),hit.ordinal,hit.role),("private-b",0,Role::Assistant));
        let html=loaded_search_rows(&s,&hits).unwrap().into_string();
        assert!(html.contains("Same &lt;title&gt;") && html.contains("Match 1 · Assistant entry"));
        assert_eq!(html.matches("data-loaded-message-result").count(),1);
        for excluded in ["private-", "needle", "PRIVATE", "data-action", "data-id", "data-span", "<title>"] {
            assert!(!html.contains(excluded), "{excluded}: {html}");
        }
        assert!(!palette_rows(&s,w).into_string().contains("needle"));
    }

    #[test]
    fn loaded_search_labels_number_only_visible_matching_entries_not_raw_positions() {
        use crate::palette_query::content::search;
        let mut s=loaded_fixture();
        let snapshot=s.chat.snapshot.as_mut().unwrap();
        // Move two excluded rows ahead of both eligible chats. Add a tool
        // entry before the positive user/assistant witnesses.
        let first=snapshot.threads.remove(2);
        snapshot.threads.insert(0,first);
        let next=snapshot.threads.remove(3);
        snapshot.threads.insert(0,next);
        let a=snapshot.threads.iter_mut().find(|row| row.id=="private-a").unwrap();
        a.messages.push(chat::Message {
            role:"user".into(), text:std::rc::Rc::new("needle β first".into()),
        });
        let b=snapshot.threads.iter_mut().find(|row| row.id=="private-b").unwrap();
        b.messages.insert(0,chat::Message {
            role:"tool".into(), text:std::rc::Rc::new("private tool".into()),
        });
        let w=s.data.as_ref().unwrap();
        let inputs=loaded_search_inputs(&s,w).unwrap();
        let hits=search(content_view(),"needle β",&inputs).unwrap();
        let locators:Vec<_>=hits.locators().map(|hit| (hit.thread.as_str(),hit.ordinal)).collect();
        assert_eq!(locators,vec![("private-a",2),("private-b",1)]);
        let html=loaded_search_rows(&s,&hits).unwrap().into_string();
        assert!(html.contains("Match 1 · User entry") && html.contains("Match 2 · Assistant entry"));
        assert!(!html.contains("Chat 3") && !html.contains("Chat 4") && !html.contains("entry 2")
            && !html.contains("entry 3") && !html.contains("private-"));
    }

    #[test]
    fn loaded_search_full_draw_closes_content_only_and_scrubs_detached_owned_nodes() {
        let browser=include_str!("browser.rs");
        let palette=include_str!("browser/palette.rs");
        let draw=browser.split_once("fn draw()").unwrap().1
            .split_once("fn draw_retaining_conversation()").unwrap().0;
        assert!(draw.find("palette::loaded_draw();").unwrap() < draw.find("root.set_inner_html(&s.render())").unwrap());
        // For same-chat preservation the actual loaded-only native close
        // must happen even earlier, before focus/caret capture of the old
        // conversation, not only inside the replacement draw.
        let retaining=browser.split_once("fn draw_retaining_conversation()").unwrap().1
            .split_once("// Limit only the browser's wait").unwrap().0;
        assert!(retaining.find("if palette::loaded_mode_active()").unwrap()
            < retaining.find("palette::loaded_draw();").unwrap());
        assert!(retaining.find("palette::loaded_draw();").unwrap()
            < retaining.find("let previous = document()").unwrap());
        assert!(retaining.find("let previous = document()").unwrap()
            < retaining.find("chatting::remember_selection();").unwrap());
        assert!(retaining.find("chatting::remember_selection();").unwrap()
            < retaining.find("\n    draw();").unwrap());
        assert!(retaining.find("\n    draw();").unwrap()
            < retaining.find("control.focus_with_options(&options)").unwrap());
        assert!(retaining.find("control.focus_with_options(&options)").unwrap()
            < retaining.find("chatting::restore_selection();").unwrap());
        let boundary=palette.split_once("fn close_loaded_boundary()").unwrap().1
            .split_once("pub(super) fn loaded_draw()").unwrap().0;
        // No loaded book -> no generic title behavior change. Exact actual
        // loaded modal uses native toggle/return; detached mode explicitly
        // clears menu before remount and retires its original owned node.
        assert!(boundary.find("let Some(dialog) = owned else { return; };").unwrap()
            < boundary.find("toggle(false);").unwrap());
        assert!(boundary.contains("s.menu = false;") && boundary.contains("dialog.remove();"));
        let draw=palette.split_once("pub(super) fn loaded_draw()").unwrap().1
            .split_once("pub(super) fn begin_loaded_read").unwrap().0;
        assert!(draw.find("retire_loaded_read();").unwrap() < draw.find("close_loaded_boundary();").unwrap());
        let scrub=palette.split_once("fn scrub(&mut self)").unwrap().1
            .split_once("thread_local!").unwrap().0;
        assert!(scrub.find("set_attribute(\"disabled\"").unwrap() < scrub.find("node.set_node_value(Some(\"\"))").unwrap());
        assert!(scrub.find("node.set_node_value(Some(\"\"))").unwrap() < scrub.find("self.descendants.clear();").unwrap());
        assert!(scrub.find("self.button.set_text_content(None);").unwrap() < scrub.find("self.button.remove();").unwrap());
        let mode=palette.split_once("fn scrub_mode(").unwrap().1.split_once("fn clear_loaded_mode").unwrap().0;
        assert!(mode.find("row.scrub();").unwrap() < mode.find("mode.nodes.clear();").unwrap());
    }

    #[test]
    fn loaded_search_is_explicit_desktop_only_and_rejects_stale_or_unproven_projection() {
        let mut s=loaded_fixture();
        let w=s.data.clone().unwrap();
        assert!(loaded_search_scope(&s,&w));
        let html=palette(&s,&w).into_string();
        assert!(html.contains("Search loaded messages") && html.contains("Title or status"));
        assert!(html.contains("data-action=\"palette.chat\""));
        let changes: [fn(&mut Session); 12] = [
            |s| s.desktop=false,
            |s| s.paired=false,
            |s| s.ready=false,
            |s| s.waiting_only=true,
            |s| s.start_stale=true,
            |s| s.pending_revision=Some(18),
            |s| s.notice=Some("private failure".into()),
            |s| s.chat.pending=true,
            |s| s.chat.error=Some("private error".into()),
            |s| s.chat.retry=Some(json!({})),
            |s| s.chat.snapshot.as_mut().unwrap().local=false,
            |s| s.chat.snapshot.as_mut().unwrap().project_id="other".into(),
        ];
        for change in changes {
            let mut changed=loaded_fixture();
            change(&mut changed);
            assert!(loaded_search_inputs(&changed,&w).is_err());
        }
        s.desktop=false;
        assert!(!palette(&s,&w).into_string().contains("Search loaded messages"));
        s.desktop=true;
        s.waiting_only=true;
        assert!(!palette(&s,&w).into_string().contains("Search loaded messages"));
    }

    #[test]
    fn loaded_search_preserves_raw_duplicate_and_budget_fences() {
        use crate::palette_query::content::{search, Limit, Unavailable, MESSAGE_LIMIT};
        let mut s=loaded_fixture();
        let w=s.data.clone().unwrap();
        // Same turn identity on two otherwise eligible rows is not adequate.
        s.chat.snapshot.as_mut().unwrap().threads[1].turn_id="private-ta".into();
        let inputs=loaded_search_inputs(&s,&w).unwrap();
        assert_eq!(search(content_view(),"needle β",&inputs).unwrap().locators().len(),0);
        s.chat.snapshot.as_mut().unwrap().threads[1].id="private-a".into();
        let inputs=loaded_search_inputs(&s,&w).unwrap();
        assert!(matches!(search(content_view(),"needle",&inputs),Err(Unavailable::InvalidScope)));
        let excluded=&mut s.chat.snapshot.as_mut().unwrap().threads[2];
        excluded.messages=vec![chat::Message { role:"tool".into(), text: std::rc::Rc::new("private".into()) };MESSAGE_LIMIT+1];
        assert!(matches!(loaded_search_inputs(&s,&w),Err(Unavailable::OverBudget(Limit::Messages))));
    }

    #[test]
    fn loaded_search_source_boundary_retirement_precedes_actual_read_and_trusted_navigation() {
        let chatting=include_str!("browser/chatting.rs");
        let browser=include_str!("browser.rs");
        let palette=include_str!("browser/palette.rs");
        let rebind=include_str!("browser/rebind.rs");
        let begin=chatting.find("palette::begin_loaded_read(refresh)").unwrap();
        let restore=chatting.find("if !snapshot.restore_prefix(c.snapshot.as_ref())").unwrap();
        let replace=chatting.find("let old = c.replace_snapshot(snapshot)").unwrap();
        let accept=chatting.find("palette::accept_loaded_read(loaded_read)").unwrap();
        assert!(begin < restore && restore < replace && replace < accept);
        let send=browser.split_once("async fn send(").unwrap().1;
        assert!(send.find("palette::retire_loaded_read()").unwrap() < send.find("fetch_with_request").unwrap());
        let click=browser.split_once("on(\"click\"").unwrap().1;
        assert!(click.find("palette::loaded_click").unwrap() < click.find("button[data-action]").unwrap());
        let choose=palette.split_once("fn loaded_choose(").unwrap().1.split_once("pub(super) fn loaded_click").unwrap().0;
        assert!(choose.find("revalidate(").unwrap() < choose.find("open_chat(Some(target))").unwrap());
        let click=palette.split_once("pub(super) fn loaded_click(").unwrap().1;
        assert!(click.find("!event.is_trusted()").unwrap() < click.find("loaded_choose(&button)").unwrap());
        assert_eq!(rebind.matches("palette::loaded_rebind();").count(),2);
        let prepare=rebind.split_once("PREPARING.set(Some(PAIRING.get()))").unwrap().1;
        assert!(prepare.find("palette::loaded_rebind();").unwrap() < prepare.find("set_attribute(\"inert\"").unwrap());
        let change=rebind.split_once("fn before_switch()").unwrap().1;
        assert!(change.find("palette::loaded_rebind();").unwrap() < change.find("set_attribute(\"inert\"").unwrap());
    }

    #[test]
    fn first_run_is_local_navigation_not_a_requirement_to_start_a_mission() {
        let mut s = Session {
            offer_starters: true,
            ..Default::default()
        };
        assert!(s.receive(Workspace {
            project_id: "p".into(),
            revision: 4,
            capabilities: vec!["profile.detail".into()],
            ..Default::default()
        }));
        let w = s.data.clone().unwrap();
        assert_eq!(starters(&s, &w).count(), 0);
        s.chat.snapshot = Some(
            serde_json::from_value(json!({
                "projectId":"p","providers":[],"threads":[]
            }))
            .unwrap(),
        );
        assert_eq!(
            starters(&s, &w).collect::<Vec<_>>(),
            ["chat.new", "profiles"]
        );
        let ready = palette(&s, &w).into_string();
        assert!(ready.contains("Find an action") && !ready.contains("New mission"));
        assert!(!ready.contains("chat.send") && !ready.contains("chat.allow"));
        assert_eq!(ready.matches(r#"class="palette-builtin""#).count(), 2);
        assert!(ready.contains(r#"aria-label="New chat" aria-describedby="action-origin-0""#));
        assert!(ready.contains("Built-in. Opens a draft without sending a message."));
        assert!(!ready.contains("aria-description="));
        s.waiting_only = true;
        let waiting = palette(&s, &w).into_string();
        assert!(!waiting.contains("palette-provenance") && !waiting.contains("palette-builtin"));
        s.waiting_only = false;
        s.data.as_mut().unwrap().capabilities.clear();
        assert_eq!(starters(&s, &w).collect::<Vec<_>>(), ["chat.new"]);
        for alter in [
            (|s: &mut Session| s.paired = false) as fn(&mut Session),
            |s| s.offer_starters = false,
            |s| s.waiting_only = true,
            |s| s.pending_revision = Some(5),
            |s| s.start_stale = true,
            |s| s.chat.pending = true,
            |s| s.chat.snapshot.as_mut().unwrap().project_id = "elsewhere".into(),
        ] {
            alter(&mut s);
            assert_eq!(starters(&s, &w).count(), 0);
            s.paired = true;
            s.offer_starters = true;
            s.waiting_only = false;
            s.pending_revision = None;
            s.start_stale = false;
            s.chat.pending = false;
        }
    }

    #[test]
    fn waiting_is_scoped_navigation_not_a_copy_of_consent() {
        let w = Workspace {
            project_id: "a".into(),
            ..Default::default()
        };
        let mut s = Session {
            paired: true,
            waiting_only: true,
            ..Default::default()
        };
        let base = json!({"id":"thread", "provider":"codex", "title":"Review cache",
            "turnId":"hidden-turn", "status":"approval", "stopping":false, "messages":[],
            "approval":{"id":"hidden-request","description":"hidden-command"}});
        let mut rows = vec![base.clone()];
        for (key, value) in [
            ("supervisorFor", json!("restricted")),
            ("stopping", json!(true)),
            ("cockpitPin", json!({"model":"private"})),
            ("status", json!("completed")),
            ("approval", Value::Null),
            ("approval", json!({"id":"","description":"hidden-command"})),
        ] {
            let mut excluded = base.clone();
            excluded[key] = value;
            excluded["title"] = json!("Excluded");
            rows.push(excluded);
        }
        s.chat.snapshot = Some(
            serde_json::from_value(json!({"projectId":"a","providers":[],"threads":rows})).unwrap(),
        );
        assert_eq!(waiting_count(&s, &w), 1);
        let html = palette(&s, &w).into_string();
        assert!(html.contains("Review cache"));
        assert!(
            !html.contains("hidden-") && !html.contains("Excluded") && !html.contains("chat.allow")
        );
        let empty = |s: &Session| {
            assert_eq!(waiting_count(s, &w), 0);
            assert!(palette_rows(s, &w).into_string().is_empty());
        };
        s.chat.pending = true;
        empty(&s);
        s.chat.pending = false;
        s.chat.error = Some("lost".into());
        empty(&s);
        s.chat.error = None;
        s.pending_revision = Some(9);
        empty(&s);
        s.pending_revision = None;
        s.start_stale = true;
        empty(&s);
        s.start_stale = false;
        s.paired = false;
        empty(&s);
        s.paired = true;
        s.chat.snapshot.as_mut().unwrap().project_id = "other".into();
        empty(&s);
    }

    #[test]
    fn only_ordinary_titles_from_the_paired_project_are_searchable() {
        let w = Workspace {
            project_id: "paired".into(),
            ..Default::default()
        };
        let mut s = Session::default();
        s.chat.snapshot = Some(
            serde_json::from_value(json!({
                "projectId":"paired","providers":[],
                "threads":[
                    {"id":"β", "provider":"private-provider", "title":"<svg> Read this",
                     "turnId":"private-turn", "status":"completed","stopping":false,
                     "messages":[{"role":"tool","text":"private-receipt"}]},
                    {"id":"private", "provider":"codex", "title":"private-supervisor",
                     "turnId":"private-turn", "status":"running","stopping":false,
                     "supervisorFor":"private-mission","messages":[]}
                ]
            }))
            .unwrap(),
        );
        assert!(palette_rows(&s, &w).into_string().is_empty());
        s.paired = true;
        let html = palette_rows(&s, &w).into_string();
        assert!(html.contains("Read this") && html.contains("β"));
        assert!(!html.contains("private") && !html.contains("<svg>"));
        assert_eq!(html.matches("role=\"option\"").count(), 1);
        s.chat.snapshot.as_mut().unwrap().project_id = "other".into();
        assert!(palette_rows(&s, &w).into_string().is_empty());
    }
}

#[cfg(test)]
mod profile_start_blocker_tests {
    use super::*;
    use dreaming_ui_contract::Eligibility;

    const TEAM: &str = "Create one mission Engineer and one mission Reviewer profile.";
    const GRANTS: &str = "Give every role matching tracked file reads and the Engineer a matching write grant.";
    const MODEL: &str = "Choose a native model ID with exact whitespace and at most 256 UTF-8 bytes.";
    const MARKER: &str = "Last accepted start blocker: ";
    fn profile(id: &str, role: &str, runtime: &str, reason: &str, can_start: bool) -> ProfileRow {
        ProfileRow {
            id: id.into(), name: id.into(), version: 1, role: role.into(),
            provider: "fixture".into(), model: "fixture".into(), permission_mode: "supervised".into(),
            eligibility: Some(Eligibility {
                can_start, reason: reason.into(), runtime: runtime.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }
    fn session(profiles: Vec<ProfileRow>) -> Session {
        Session {
            paired: true, ready: true, inspect: true, panel: Panel::Profiles,
            data: Some(Workspace {
                project_id: "owned-fixture".into(), revision: 7,
                capabilities: vec!["profile.detail".into()], profiles, ..Default::default()
            }),
            ..Default::default()
        }
    }
    fn render(s: &Session) -> String {
        profiles(s, s.data.as_ref().unwrap()).into_string()
    }

    #[test]
    fn current_profile_rows_explain_known_last_accepted_blockers_without_changing_status() {
        let s = session(vec![
            profile("team", "lead", "codex", TEAM, false),
            profile("grants", "lead", "codex", GRANTS, false),
            profile("model", "lead", "codex", MODEL, false),
            profile("native", "lead", "codex", "native_unbound", false),
            profile("planning", "lead", "planning", "unsupported_planning", false),
            profile("ready", "lead", "codex", "native_ready", true),
            profile("engineer", "engineer", "codex", TEAM, false),
            profile("inconsistent", "lead", "planning", TEAM, false),
        ]);
        let html = render(&s);
        for hint in [TEAM, GRANTS, MODEL,
            "No native runtime is connected. Choose a local planning Lead.",
            "This configuration cannot run in local planning. Choose a compatible Lead."] {
            assert!(html.contains(&format!("{MARKER}{hint}")));
        }
        assert_eq!(html.matches(MARKER).count(), 5);
        assert_eq!(html.matches("Start unavailable").count(), 6);
        assert_eq!(html.matches("Ready for native execution").count(), 1);
        assert_eq!(html.matches("Check desktop chat").count(), 8);
    }

    #[test]
    fn profile_blocker_hides_unknown_noncurrent_stale_or_unauthorized_reason() {
        let fresh = || session(vec![
            profile("known", "lead", "codex", TEAM, false),
            profile("unknown", "lead", "codex", "private /home/fixture/unknown diagnostic", false),
            profile("incomplete", "lead", "", TEAM, false),
            profile("contradiction", "lead", "codex", TEAM, true),
        ]);
        let s = fresh();
        let html = render(&s);
        assert_eq!(html.matches(MARKER).count(), 1);
        assert!(!html.contains("private /home/fixture/unknown diagnostic"));
        assert!(!profiles(&s, &s.data.as_ref().unwrap().clone()).into_string().contains(MARKER));
        for lose in [
            (|s: &mut Session| s.start_stale = true) as fn(&mut Session),
            |s| s.pending_revision = Some(8),
            |s| s.paired = false,
            |s| s.ready = false,
            |s| s.inspect = false,
            |s| s.panel = Panel::Tasks,
            |s| s.data.as_mut().unwrap().capabilities.clear(),
        ] {
            let mut s = fresh();
            lose(&mut s);
            let html = render(&s);
            assert!(!html.contains(MARKER));
            assert!(html.contains("Start unavailable"));
        }
    }
}
