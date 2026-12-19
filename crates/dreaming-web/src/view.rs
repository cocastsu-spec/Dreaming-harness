mod palette_names;
mod palette_provenance;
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
                } @else { p { "Effective permissions and model delivery are unconfirmed." } }
                p { "Manifest " code { (pin.manifest_digest) } }
            }
        } @else { p.meta { "No verified Lead pin available." } }
    }
}

fn reviews(label: &str, rows: &[dreaming_ui_contract::ReviewRow]) -> Html {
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
                                @for receipt in &row.receipt_digests { p { code { (receipt) } } }
                            }
                        }
                        @if row.accepted && row.decision=="pass" && row.reason.is_none() && row.finding.is_none() {strong { "Lead accepted" }}
                        @else if row.decision=="pass"{small { "Reviewer passed · no Lead acceptance confirmed" }}
                    }
                }
            }
        }
    }
}
fn track(s: &Session) -> Html {
    html! {
        @if let Some(m) = s.mission() {
            section.mission-thread aria-label="Mission record" {
                p.objective dir="auto" { (m.objective) }
                div.title.run-heading {
                    h2 { (icon("M3 5h18v14H3z M7 10l2 2-2 2 M12 14h4")) "Mission" }
                    (status(&m.status))
                }
                @if let Some(run)=&m.execution {
                    div.run-progress {
                        strong { (run.phase.replace('.', " · ").replace('_'," ")) }
                        @if let Some(gate)=run.approval.as_ref().filter(|_|run.phase=="awaiting_approval" && s.allowed("mission.approval")) {
                            section.approval aria-label="Mission approval" {
                                pre { (gate.summary) }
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
                            details.identities { summary { "Execution receipt" } code { (receipt) } }
                        }
                    }
                }
                (reviews("Staging reviews",&m.reviews))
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
                    ol.tasks aria-label="Tasks" {
                        @for task in &m.tasks {
                            li {
                                div.title { strong { (task.title) } (status(&task.status)) }
                                div.meta { (task.id) " · " (task.owner.as_deref().unwrap_or("Unassigned")) }
                                @if let Some(path) = &task.worktree { code { (path) } }
                                @if let Some(sha) = &task.candidate { p { "Candidate " code { (sha) } } }
                                @if let Some(n) = task.review_rounds { small { "Review " (n) " / 6" } }
                                (reviews("Task reviews",&task.reviews))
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
                        button.primary disabled[s.start_profile().is_err()] aria-describedby="start-info"
                            title="Start mission (Ctrl or ⌘ + Enter)" aria-label="Start mission" aria-keyshortcuts="Control+Enter Meta+Enter" {
                            span { "Start mission" }
                            (icon("M12 20V4 M5 11l7-7 7 7"))
                        }
                    }
                }
                // A rejected Start is already an alert inside this descriptive region.
                div #start-info { (start_info(s)) }
            }
            p #busy role="status" aria-live="polite" {}
        }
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
            }
        }
        @if m.is_some() { (dock(s,w,m)) }
    }
}

fn profiles(s: &Session, w: &Workspace) -> Html {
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
                        @else { small.status data-state="blocked" { "Start unavailable" } }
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
                            @for task in &m.tasks {
                                article {
                                    strong { (task.owner.as_deref().unwrap_or("Unassigned")) }
                                    p { (task.title) } (status(&task.status))
                                    @if let Some(path)=&task.worktree { code { (path) } }
                                    @for review in &task.reviews { small { (review.reviewer) " · round " (review.round) " · " (review.decision) } }
                                }
                            }
                            @if m.tasks.is_empty() { p.meta { "No tasks assigned." } }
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
            aside #inspector aria-labelledby="details-title" inert[s.nav] {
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

pub(crate) fn mission_rail_row(s: &Session, i: usize, row: &MissionRow) -> Html {
    html! {
        button.row id=(format!("mission-row-{i}")) data-action="mission" data-id=(row.id)
            aria-current=(!s.chat.open && s.selected.as_ref()==Some(&row.id))
            aria-description=(row.status) title=(row.objective) {
            i data-state=(row.status) aria-hidden="true" {}
            span dir="auto" { (row.objective) }
        }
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
            div.search-help {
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
