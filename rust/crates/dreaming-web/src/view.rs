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
pub(crate) fn notice(s: &Session) -> Html {
    html! {
        @if let Some(n) = &s.notice { p.warning role="alert" { (n) } }
        @if let Some(n) = s.data.as_ref().and_then(|w| w.notice.as_ref()) {
            p.notice role="status" { (n) }
        }
    }
}

fn connect(s: &Session) -> Html {
    html! {
        main.center {
            div.connection {
                div.logo { img.mark alt="" src="/brand.png"; " Dreaming" }
                @if !s.ready {
                    p role="status" { "Checking workspace…" }
                } @else if !s.paired {
                    h1 { "Connect this browser" }
                    p { "Enter the one-time code printed by your Dreaming server. Keep this window on the same device as your server." }
                    form data-action="pair" {
                        label for="token" { "Pairing code" }
                        input #token type="password" required autofocus autocomplete="off" spellcheck="false" ;
                        button.primary type="submit" { "Connect" }
                    }
                }
                (notice(s))
                button.link data-action="refresh" { "Try again" }
            }
        }
    }
}

fn profile_select(s: &Session, w: &Workspace) -> Html {
    html! {
        select #lead aria-label="Lead profile" {
            @if !w.profiles.iter().any(|p|p.role.eq_ignore_ascii_case("lead")) {
                option disabled selected { "No Lead profile" }
            }
            @for p in w.profiles.iter().filter(|p|p.role.eq_ignore_ascii_case("lead")) {
                option value=(p.id) selected[s.profile.as_deref()==Some(&p.id)] { (p.name) " · " (p.model) }
            }
        }
    }
}
pub(crate) fn start_info(s: &Session) -> Html {
    html! {
        @if let Some(row) = s.current_profile() {
            @if let Some(e) = &row.eligibility {
                p.meta { "Requested · v" (row.version) " · " (e.runtime) " · " (row.permission_mode)
                    " · Permissions: " (e.requested_grants) " · Skills: " (e.requested_skills) }
            }
        }
        @match s.start_profile() {
            Ok(_) => { small { "Local planning only. No provider, tool grants or prompt delivery." } }
            Err(reason) => { small.warning { (reason) } }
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
                    article {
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
            div.title { h2 { "Mission" } (status(&m.status)) }
            p.objective { (m.objective) }
            div.meta { "Generation " (m.generation) " · Revision " (m.revision) }
            details.identities { summary { "Mission identifiers" }
                p { "Mission " code { (m.id) } }
                p { "Lead " code { (m.lead) } }
            }
            (lead_pin(m))
            (reviews("Staging reviews",&m.reviews))
            @if m.tasks.is_empty() {
                div.empty {
                    @if m.status=="stopped" { p { "Stopped before any tasks were created." } }
                    @else { p { "No tasks yet" } small { "Tasks appear after a verified plan is received." } }
                }
            }
            ol.tasks {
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
        } @else {
            div.empty { img.mark alt="" src="/brand.png"; h1 { "New mission" }
                p { "What would you like the team to accomplish?" } }
        }
    }
}
fn profiles(s: &Session, w: &Workspace) -> Html {
    html! {
        div.title {
            h2 { "Agent profiles" }
            @if s.allowed("profile.create") {button data-action="profile.create" { "+ New profile" }}
        }
        @if w.profiles.is_empty() { p { "No configured profiles." } }
        @for p in &w.profiles {
            article {
                div.title { strong { (p.name) } small { "v" (p.version) } }
                p { (p.role) " · " (p.provider) " · " (p.model) }
                code { (p.permission_mode) }
                @if let Some(e) = &p.eligibility {
                    small { "Requested · " (e.runtime) " · Permissions: " (e.requested_grants) " · Skills: " (e.requested_skills) }
                }
                @if p.role.eq_ignore_ascii_case("lead") {
                    small { @if eligible(p) { "Local planning only" } @else { "Start unavailable" } }
                }
                @if s.allowed("profile.preflight") {
                    (preflight::receipt(p,w.revision))
                }
                div.profile-actions {
                    @for (name,label) in [("profile.edit","Edit"),("profile.duplicate","Duplicate"),("profile.archive","Archive")] {
                        @if s.allowed(name) && (name!="profile.edit" || s.allowed("profile.detail")) {
                            button data-action=(name) data-id=(p.id) { (label) }
                        }
                    }
                }
            }
        }
        p.meta { "Current runs keep their launch configuration. Your selection applies to a new mission only." }
    }
}
fn supervisor(s: &Session) -> Html {
    html! {
        h2 { "Supervisor" }
        @let in_mission = s.supervisor_mission.is_some();
        @let bound = s.mission().filter(|m|s.supervisor_mission.as_ref()==Some(&m.id));
        div.scope-tabs role="group" aria-label="Supervisor scope" {
            button #scope-primary data-action="scope-primary" aria-pressed=(!in_mission) { "Primary chat" }
            button #scope-mission data-action="scope-mission" aria-pressed=(bound.is_some()) disabled[s.mission().is_none()] { "Current mission" }
        }
        @if let Some(m)=bound {
            p.scope-title { (m.objective) }
            details.identities { summary { "Mission identifier" } code { (m.id) } }
        }
        @if let Some(p) = s.advisor_panel() {
            @if p["localOnly"]==true { p.meta { "Local attachment only. No live observation of agents. No messages or model execution." } }
            @if p["attached"] == false {
                p.meta { "Source chat · " (label(&p["threadId"])) }
                p { @if in_mission { "No Supervisor attached to this mission." } @else { "No Supervisor attached to the primary chat." } }
                @if s.allowed("supervisor.attach") {
                    form data-action="supervisor.attach" {
                        label for="adviser" { "Supervisor profile" }
                        select #adviser required {
                            @for row in s.supervisor_profiles() {
                                option value=(row.id) { (row.name) " · v" (row.version) }
                            }
                        }
                        button.primary disabled[s.supervisor_profiles().next().is_none()] { "Attach Supervisor" }
                    }
                }
            } @else {
            @let active = p["enabled"].as_bool() == Some(true);
            @let action = if active { "supervisor.disable" } else { "supervisor.enable" };
            article {
                div.title { strong { (label(&p["conversationId"])) } button data-action=(action) disabled[!s.allowed(action)||(!active && (p["profileAvailable"]!=true || p["pendingCancellation"].as_u64()!=Some(0)))] { @if active { "Turn off" } @else { "Turn on" } } }
                p.meta { "Source chat · " (label(&p["threadId"])) }
                p { (label(&p["profile"]["profileId"])) @if let Some(v)=p["profile"]["profileVersion"].as_u64(){ " · v" (v) } " · " @if active { "Enabled" } @else { "Disabled" } }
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
        } @else {
            p.warning { "This Supervisor scope is unavailable. Refresh or select a chat." }
        }
    }
}
fn router(w: &Workspace) -> Html {
    html! {
        h2 { "Cockpit" }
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
                    p { "Effective · " (label(&run["effective"])) }
                    @if let Some(e)=run["reasoning"].as_str() { p { "Reasoning · " (e) } }
                    @if let Some(at)=run["observedAt"].as_u64() { small { "Pinned · " (at) " UTC (s)" } }
                }
            }
            @if let Some(at)=r["refreshAt"].as_u64(){small { "Next refresh · " (at) " UTC (s)" }}
            @for key in ["catalog","quota","usage"] {
                @let section=&r[key];
                article {
                    div.title { strong { (key) } @if section["stale"] == true { (status("Stale")) } }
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
                        @if let Some(at)=data["updatedAt"].as_u64(){small { "Updated · " (at) " UTC (s)" }}
                        @for (key,name) in [("fiveHour","5 hours"),("weekly","Week")] {
                            div.title { (name)
                                @if let Some(basis)=data[key]["remainingBasisPoints"].as_u64().filter(|n|*n<=10000) {
                                    (format!("{}.{:02}%",basis/100,basis%100))
                                    progress value=(basis) max="10000" {}
                                } @else { "Unknown" }
                            }
                            @if let (Some(n),Some(d))=(data[key]["remainingPercent"].as_u64(),data[key]["capacityPercent"].as_u64()) {
                                small { (n) " of " (d) " percentage points" }
                            }
                        }
                        small { "Pool reset time unavailable." }
                    } @else {
                        p.meta { (label(&data["scope"])) " · " (label(&data["range"])) }
                        @if let Some(at)=data["updatedAtMs"].as_u64(){small { "Updated · " (at) " UTC (ms)" }}
                        @for (field,caption) in [("requestCount","requests"),("totalTokens","tokens"),("inputTokens","input tokens"),("outputTokens","output tokens")] {
                            @if let Some(n)=data[field].as_u64(){p { (n) " " (caption) }}
                        }
                        @if let Some(usd)=data["estimatedCostUsd"].as_f64() { p { (format!("Estimated cost: ${usd:.2}")) } }
                    }
                    @if let Some(at)=section["observedAt"].as_u64() { small { "Observed · " (at) " UTC (s)" } }
                }
            }
        } @else { p { "No Cockpit router configured. Model availability and quota are unknown." } }
    }
}
fn panel(s: &Session, w: &Workspace) -> Html {
    html! {
        div.tabs {
            @for (id,name,choice) in [("tasks","Tasks",Panel::Tasks),("profiles","Profiles",Panel::Profiles),("supervisor","Supervisor",Panel::Supervisor),("router","Cockpit",Panel::Router)] {
                button data-action=(id) aria-pressed=(s.panel==choice) { (name) }
            }
        }
        div.detail {
            @match s.panel {
                Panel::Tasks => { (track(s)) }
                Panel::Profiles => { (profiles(s,w)) }
                Panel::Supervisor => { (supervisor(s)) }
                Panel::Router => { (router(w)) }
            }
        }
    }
}
pub(crate) fn inspector(s: &Session, w: &Workspace) -> Html {
    html! {
        @if s.inspect {
            aside #inspector aria-label="Details" {
                div.title { strong { "Details" } button data-action="inspect" aria-label="Close details" { "×" } }
                (panel(s,w))
            }
        }
    }
}

pub fn page(s: &Session) -> Html {
    let Some(w) = &s.data else {
        return connect(s);
    };
    let m = s.mission();
    let name = w
        .project_path
        .rsplit(['/', '\\'])
        .find(|p| !p.is_empty())
        .unwrap_or(&w.project_id);
    html! {
        div.shell #workspace data-nav=(s.nav) data-inspect=(s.inspect) {
            nav #project-nav aria-label="Project and missions" {
                div.logo {
                    img.mark alt="" src="/brand.png";
                    "Dreaming"
                    button.mobile #close-nav data-action="dismiss" aria-label="Close project list" {
                        (icon("M6 6l12 12M18 6 6 18"))
                    }
                }
                button.new data-action="new" aria-keyshortcuts="Alt+N" {
                    (icon("M14 4H5a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2v-9M17 4l3 3M9 15l1-4 9-9 3 3-9 9-4 1Z"))
                    "New mission" kbd aria-hidden="true" { "Alt N" }
                }
                button.find data-action="palette" aria-haspopup="dialog" aria-keyshortcuts="Control+K Meta+K" {
                    (icon(SEARCH_ICON))
                    "Search" kbd aria-hidden="true" { "Ctrl K" }
                }
                h3 { "Project" }
                details.project open {
                    summary title=(w.project_path) {
                        (icon("M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2ZM3 10h18"))
                        span.path { (name) }
                        span.count { (w.missions.len()) }
                        (icon("m6 9 6 6 6-6"))
                    }
                    div.rail #mission-list {
                        @if w.missions.is_empty() {
                            p.meta { "Your missions will appear here." }
                        }
                        @for (i, row) in w.missions.iter().enumerate() {
                            button.row id=(format!("mission-row-{i}")) data-action="mission" data-id=(row.id)
                                aria-current=(s.selected.as_ref()==Some(&row.id))
                                aria-description=(row.status) title=(row.objective) {
                                i data-state=(row.status) aria-hidden="true" {}
                                span dir="auto" { (row.objective) }
                            }
                        }
                    }
                }
                div.rail-tools {
                    button data-action="profiles" {
                        (icon("M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM4 21v-1a5 5 0 0 1 5-5h6a5 5 0 0 1 5 5v1"))
                        "Profiles"
                    }
                    button data-action="router" {
                        (icon("M3 17a10 10 0 1 1 18 0M12 14l5-5M3 17h18M10 17a2 2 0 1 1 4 0"))
                        "Cockpit"
                    }
                }
            }
            main {
                header {
                    button.mobile data-action="nav" aria-label="Toggle project list" { "☰" }
                    span.path title=(w.project_path) { (name) }
                    button data-action="refresh" aria-label="Refresh workspace" title="Refresh workspace" {
                        (icon("M3 10a9 9 0 0 1 15-4l3 3m0-6v6h-6M21 14a9 9 0 0 1-15 4l-3-3m0 6v-6h6"))
                    }
                    button data-action="supervisor" { "Supervisor" }
                    button #toggle-inspector data-action="inspect" aria-label="Toggle details" aria-expanded=(s.inspect) { "◫" }
                }
                div.feed #feed tabindex="-1" aria-label="Mission" {
                    div.column {
                        div #notices { (notice(s)) }
                        (track(s))
                    }
                }
                div.dock {
                    div #updates role="status" aria-live="polite" {}
                    @if let Some(row)=m {
                        div.title {
                            small { "Version " (row.revision) }
                            @if s.allowed("stop") && !matches!(row.status.as_str(),"completed"|"stopped"|"stopping") {
                                button.stop data-action="stop" { "■ Stop mission" }
                            }
                        }
                    } @else {
                        form.composer data-action="start" {
                            textarea #objective rows="3" required aria-label="Mission objective" placeholder="Describe the objective for your Lead…" {}
                            div.title {
                                (profile_select(s,w))
                                button.primary disabled[s.start_profile().is_err()] aria-describedby="start-info" { "Start mission ↑" }
                            }
                        }
                        div #start-info role="status" { (start_info(s)) }
                    }
                    p #busy role="status" aria-live="polite" {}
                }
            }
            (inspector(s,w))
            @if s.menu { (palette(w)) }
        }
    }
}

const SEARCH_ICON: &str = "M17.5 10.5a7 7 0 1 1-14 0 7 7 0 0 1 14 0Zm-2 5 5 5";

pub(crate) fn palette(w: &Workspace) -> Html {
    let first = (!w.missions.is_empty()).then_some("mission-result-0");
    html! {
        dialog #mission-search aria-labelledby="palette-title" {
            div.search-bar {
                (icon(SEARCH_ICON))
                input #search role="combobox" aria-autocomplete="list" aria-controls="matches" aria-expanded="true"
                    aria-activedescendant=[first] aria-label="Filter missions"
                    placeholder="Search by objective or status…" autocomplete="off" spellcheck="false" autofocus;
                button data-action="palette" aria-label="Close search" { "Esc" }
            }
            h3 #palette-title { "Missions" }
            div #matches role="listbox" aria-label="Matching missions" {
                @for (i,row) in w.missions.iter().enumerate() {
                    button id=(format!("mission-result-{i}")) type="button" role="option" tabindex="-1"
                        aria-selected=(i == 0) data-action="mission" data-id=(row.id)
                        aria-description=(row.status) title=(row.objective) {
                        span dir="auto" { (row.objective) }
                        small data-state=(row.status) aria-hidden="true" {}
                    }
                }
            }
            p.meta #no-matches role="status" hidden[first.is_some()] {
                @if w.missions.is_empty() { "No missions yet." } @else { "No matching missions." }
            }
            div.search-help {
                kbd { "↑ ↓" } "Navigate"
                kbd { "Enter" } "Open"
                kbd { "Esc" } "Close"
            }
        }
    }
}
