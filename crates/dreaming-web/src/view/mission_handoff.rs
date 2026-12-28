//! Detached, read-only Mission handoff formatter. Call only on explicit local
//! generation, with scalars and a selected row from the SAME accepted readback.
//! Never retain the result across a redraw or scope change. No lookup or send.
//! The returned bytes are plaintext, not trusted HTML or sanitized user prose.
use dreaming_ui_contract::{MissionRow, ReviewRow};
use std::collections::BTreeSet;
use std::fmt::{self, Write};

const CAP: usize = 16 * 1024;
// Bound the existing exact membership helper's BTreeSet build. Exceeding a
// bound means unknown coverage, never an empty list asserted to be complete.
const MAX_INDEX_TASKS: usize = 1024;
const MAX_INDEX_ID_BYTES: usize = 64 * 1024;

struct Line<'a> {
    out: &'a mut String,
    limit: usize,
}

impl Write for Line<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > self.limit - self.out.len() {
            return Err(fmt::Error);
        }
        self.out.push_str(text);
        Ok(())
    }
}

impl Line<'_> {
    fn quoted(&mut self, value: &str) -> fmt::Result {
        // Even unescaped, an oversized field cannot fit. Don't scan or clone it.
        if value.len() > (self.limit - self.out.len()).saturating_sub(2) {
            return Err(fmt::Error);
        }
        self.write_char('"')?;
        for c in value.chars() {
            match c {
                '"' => self.write_str("\\\"")?,
                '\\' => self.write_str("\\\\")?,
                '\n' => self.write_str("\\n")?,
                '\r' => self.write_str("\\r")?,
                '\t' => self.write_str("\\t")?,
                '<' | '>' | '&' | '\u{061c}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' => {
                    write!(self, "\\u{{{:x}}}", u32::from(c))?;
                }
                _ if c.is_control() => write!(self, "\\u{{{:x}}}", u32::from(c))?,
                _ => self.write_char(c)?,
            }
        }
        self.write_char('"')
    }

    fn field(&mut self, name: &str, value: &str) -> fmt::Result {
        self.write_str(name)?;
        self.quoted(value)
    }

    fn optional(&mut self, name: &str, value: Option<&str>) -> fmt::Result {
        if let Some(value) = value {
            self.field(name, value)?;
        }
        Ok(())
    }
}

// A rejected record leaves no prefix, including partial scalar/escape/ID.
fn record(out: &mut String, limit: usize, build: impl FnOnce(&mut Line<'_>) -> fmt::Result) -> bool {
    let before = out.len();
    let mut line = Line { out, limit };
    if build(&mut line).and_then(|()| line.write_char('\n')).is_err() {
        line.out.truncate(before);
        return false;
    }
    true
}

#[derive(Default)]
struct Coverage {
    facts: usize,
    expected_facts: usize,
    tasks: usize,
    task_reviews: usize,
    task_reviews_in_shown_parents: usize,
    staging: usize,
    prerequisites: usize,
    prerequisites_unexamined: bool,
}

impl Coverage {
    // Fixed-width printed columns reserve the actual footer length before
    // appending anything. Shown counts are bounded by CAP; a Rust Vec length
    // on the supported wasm32/64-bit targets fits in 20 decimal places.
    fn footer(&self, m: &MissionRow) -> String {
        let mut out = String::from("Coverage of this readback (unknown = not tallied):\n");
        let row = |out: &mut String, name: &str, shown: usize, omitted: Option<usize>| {
            let omitted = omitted.map_or_else(|| "unknown".to_string(), |n| n.to_string());
            writeln!(out, "  {name:<14} shown {shown:>5}  omitted {omitted:>20}").unwrap();
        };
        let all_parents = self.tasks == m.tasks.len();
        row(&mut out, "Mission facts", self.facts, Some(self.expected_facts - self.facts));
        row(&mut out, "Tasks", self.tasks, Some(m.tasks.len() - self.tasks));
        row(&mut out, "Task reviews", self.task_reviews, all_parents.then_some(
            self.task_reviews_in_shown_parents - self.task_reviews));
        row(&mut out, "Staging reviews", self.staging, Some(m.reviews.len() - self.staging));
        row(&mut out, "Prerequisites", self.prerequisites,
            (all_parents && !self.prerequisites_unexamined).then_some(0));
        out
    }
}

enum Membership<'a> {
    Known(BTreeSet<&'a str>, usize),
    NotIndexed,
}

impl<'a> Membership<'a> {
    fn for_mission(m: &'a MissionRow) -> Self {
        if m.tasks.len() > MAX_INDEX_TASKS {
            return Self::NotIndexed;
        }
        let mut remaining = MAX_INDEX_ID_BYTES;
        let mut longest = 0;
        for task in &m.tasks {
            let Some(after) = remaining.checked_sub(task.id.len()) else {
                return Self::NotIndexed;
            };
            remaining = after;
            longest = longest.max(task.id.len());
        }
        // No foreign/supplied union of IDs; this is exactly view's own helper.
        Self::Known(super::task_prerequisites::visible(m), longest)
    }
}

fn review_record(out: &mut String, limit: usize, parent: Option<&str>, r: &ReviewRow) -> bool {
    record(out, limit, |line| {
        if let Some(id) = parent {
            line.field("Task review: task=", id)?;
        } else {
            line.write_str("Staging review:")?;
        }
        write!(line, " round={}", r.round)?;
        line.field(" attempt=", &r.attempt_id)?;
        line.field(" reviewer=", &r.reviewer)?;
        line.field(" decision=", &r.decision)?;
        line.field(" commit=", &r.commit)?;
        line.field(" artifact=", &r.digest)?;
        line.optional(" finding=", r.finding.as_deref())?;
        line.optional(" reason=", r.reason.as_deref())?;
        if matches!(r.reason.as_deref(), Some("quota" | "ended_without_verdict")) {
            line.write_str(" [Interrupted; no verdict]")?;
        }
        if super::lead_accepted(r) {
            line.write_str(" [Lead accepted]")?;
        } else if r.decision == "pass" {
            line.write_str(" [Reviewer passed; no Lead acceptance confirmed]")?;
        }
        for digest in &r.receipt_digests {
            line.field(" receipt=", digest)?;
        }
        Ok(())
    })
}

// Only these finite phase tokens are produced by the native Mission workflow
// and its execution-row projection. The phase is already visible in the
// Mission record; never include raw/future strings, approval details, errors,
// receipts, profiles or provider state. This is a historical report, not a
// permission, an active process observation or a recommendation to act.
fn reported_execution_phase(m: &MissionRow) -> Option<&'static str> {
    let reported = m.execution.as_ref()?.phase.as_str();
    [
        "lead.plan",
        "lead.decide",
        "engineer.start",
        "engineer.revise",
        "review.start",
        "integration.stage",
        "integration.revise",
        "integration.review",
        "awaiting_approval",
        "approved",
        "declined",
        "blocked.review_limit",
        "blocked",
        "recovery",
        "stopping",
        "stopped",
        "completed",
    ]
    .into_iter()
    .find(|phase| *phase == reported)
}

/// `refresh_needed` and `pending_revision` are hints from the caller, not a
/// new readback. Absence of a hint does not mean current/live. None means the
/// mandatory identity is missing or cannot fit (including the entire footer).
pub(super) fn snapshot(
    project_id: &str,
    workspace_revision: u64,
    refresh_needed: bool,
    pending_revision: Option<u64>,
    m: &MissionRow,
) -> Option<String> {
    if project_id.is_empty() || m.id.is_empty() {
        return None;
    }
    let phase = reported_execution_phase(m);
    let mut coverage = Coverage {
        expected_facts: 2 + usize::from(phase.is_some()),
        ..Coverage::default()
    };
    let limit = CAP.checked_sub(coverage.footer(m).len())?;
    let mut out = String::new();
    if !record(&mut out, limit, |l| {
        l.write_str("Mission handoff v1 | Last-confirmed readback; not live. Review text before sharing.\n")?;
        l.field("Project=", project_id)?;
        write!(l, " workspace_revision={workspace_revision}")?;
        l.field(" mission=", &m.id)?;
        write!(l, " generation={} mission_revision={}", m.generation, m.revision)?;
        if refresh_needed || pending_revision.is_some() {
            l.write_str(" [stale readback]")?;
        } else {
            l.write_str(" [no stale hint]")?;
        }
        if let Some(r) = pending_revision {
            write!(l, " pending_revision_hint={r}")?;
        }
        Ok(())
    }) {
        return None;
    }
    // Optional Mission facts are independent of each other and of task rows.
    // An overlong objective cannot suppress an otherwise reportable task.
    for (label, value) in [("Status=", m.status.as_str()), ("Objective=", m.objective.as_str())] {
        if record(&mut out, limit, |l| l.field(label, value)) {
            coverage.facts += 1;
        }
    }
    if let Some(phase) = phase {
        if record(&mut out, limit, |l| l.field("Reported execution phase=", phase)) {
            coverage.facts += 1;
        }
    }
    let mut membership = None;
    'tasks: for t in &m.tasks {
        if !record(&mut out, limit, |l| {
            l.field("Task: id=", &t.id)?;
            l.field(" title=", &t.title)?;
            l.field(" status=", &t.status)?;
            l.optional(" owner=", t.owner.as_deref())?;
            l.optional(" candidate=", t.candidate.as_deref())?;
            if let Some(n) = t.review_rounds {
                write!(l, " reported_review_rounds={n}")?;
            }
            Ok(())
        }) {
            break; // No child review without its complete parent.
        }
        coverage.tasks += 1;
        coverage.task_reviews_in_shown_parents += t.reviews.len();

        if m.status == "running" && t.status == "pending" {
            const PREFIX: &str = "  Last-confirmed prerequisite=";
            // Do not inspect membership/raw refs once even an empty quoted
            // value + newline won't fit. Apply independently of hidden refs.
            if limit - out.len() < PREFIX.len() + 3 {
                coverage.prerequisites_unexamined = true;
                break;
            }
            match membership.get_or_insert_with(|| Membership::for_mission(m)) {
                Membership::NotIndexed => coverage.prerequisites_unexamined = true,
                Membership::Known(ids, longest) => {
                    if !ids.is_empty() {
                        // Skip unknown/self without charging their length/count
                        // against eligibility or budget. A long all-unknown list
                        // on a reached row may require one borrowed pass while
                        // space remains; there is no tail scan for exact counts.
                        for id in &t.waiting_on_prerequisites {
                            if id.len() > *longest || id == &t.id || !ids.contains(id.as_str()) {
                                continue;
                            }
                            if !record(&mut out, limit, |l| l.field(PREFIX, id)) {
                                coverage.prerequisites_unexamined = true;
                                break 'tasks;
                            }
                            coverage.prerequisites += 1;
                            if limit - out.len() < PREFIX.len() + 3 {
                                coverage.prerequisites_unexamined = true;
                                break 'tasks;
                            }
                        }
                    }
                }
            }
        }
        for r in &t.reviews {
            if !review_record(&mut out, limit, Some(&t.id), r) {
                break 'tasks;
            }
            coverage.task_reviews += 1;
        }
    }
    // Staging has its own wire order; a rejected task never becomes its parent.
    for r in &m.reviews {
        if !review_record(&mut out, limit, None, r) {
            break;
        }
        coverage.staging += 1;
    }
    out.push_str(&coverage.footer(m));
    debug_assert!(out.len() <= CAP);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_ui_contract::{ExecutionRow, MissionApproval, RunProfileView, TaskReviewSetupTarget, TaskRow};

    fn task(id: &str, status: &str) -> TaskRow {
        TaskRow {
            id: id.into(), title: "same title".into(), status: status.into(),
            ..Default::default()
        }
    }

    fn mission() -> MissionRow {
        MissionRow {
            id: "mission-A".into(), objective: "common objective".into(),
            status: "running".into(), revision: 7, generation: 2,
            tasks: vec![task("second-by-name", "reviewed"), task("first-by-name", "pending")],
            ..Default::default()
        }
    }

    fn review(attempt: &str, round: usize, decision: &str, accepted: bool) -> ReviewRow {
        ReviewRow {
            attempt_id: attempt.into(), round, reviewer: "reviewer-A".into(),
            commit: "commit-A".into(), digest: "digest-A".into(), decision: decision.into(),
            accepted, ..Default::default()
        }
    }

    fn packet(m: &MissionRow) -> String {
        snapshot("project-A", 37, false, None, m).unwrap()
    }

    fn counts<'a>(text: &'a str, kind: &str) -> (&'a str, &'a str) {
        let footer = text.split_once("Coverage of this readback (unknown = not tallied):\n")
            .unwrap().1;
        let line = footer.lines().map(str::trim_start).find_map(|line|
            line.strip_prefix(kind).and_then(|rest| rest.trim_start().strip_prefix("shown ")))
            .expect("coverage row");
        let (shown, omitted) = line.split_once("omitted").unwrap();
        (shown.trim(), omitted.trim())
    }

    #[test]
    fn same_objective_and_task_titles_keep_exact_scope_and_wire_order() {
        let a = mission();
        let mut b = a.clone();
        b.id = "mission-B".into();
        b.generation = 9;
        b.tasks[0].id = "unique-B".into();
        b.tasks[0].owner = Some("owner-B".into());
        b.tasks[0].candidate = Some("candidate-B".into());
        let pa = packet(&a);
        let pb = packet(&b);
        assert!(pa.contains("mission=\"mission-A\" generation=2"));
        assert!(pb.contains("mission=\"mission-B\" generation=9"));
        assert!(!pb.contains("mission-A") && !pb.contains("second-by-name"));
        assert!(pb.contains("owner=\"owner-B\" candidate=\"candidate-B\""));
        assert_eq!(pa.matches(" title=\"same title\"").count(), 2);
        assert!(pa.find("id=\"second-by-name\"").unwrap() < pa.find("id=\"first-by-name\"").unwrap());
        assert!(!pa.contains("unique-B"));
        assert_eq!(pa, packet(&a));
    }

    #[test]
    fn last_confirmed_provenance_never_promotes_a_hint_to_revision() {
        let m = mission();
        let stale = snapshot("project-B", 37, false, Some(900), &m).unwrap();
        assert!(stale.contains("Project=\"project-B\" workspace_revision=37"));
        assert!(stale.contains("generation=2 mission_revision=7 [stale readback] pending_revision_hint=900"));
        assert!(snapshot("p", 37, true, None, &m).unwrap().contains("[stale readback]"));
        assert!(packet(&m).contains("Last-confirmed readback; not live."));
        assert!(!packet(&m).contains("pending_revision_hint"));
        assert!(snapshot("", 37, false, None, &m).is_none());
        assert!(snapshot("p", 37, false, None, &MissionRow::default()).is_none());
    }

    #[test]
    fn reviews_keep_ties_interruption_and_strict_lead_acceptance_separate_from_staging() {
        let mut m = mission();
        let mut interrupted = review("middle", 3, "interrupted", true);
        interrupted.reason = Some("quota".into());
        let mut accepted = review("third", 2, "pass", true);
        accepted.receipt_digests = vec!["proof-2".into(), "proof-1".into()];
        let mut has_finding = review("fourth", 2, "pass", true);
        has_finding.finding = Some(String::new());
        let mut has_reason = review("fifth", 1, "pass", true);
        has_reason.reason = Some(String::new());
        m.tasks[0].reviews = vec![review("first", 3, "pass", false), interrupted, accepted,
                                  has_finding, has_reason, review("sixth", 6, "PASS", true)];
        m.reviews = vec![review("stage-only", 4, "pass", false)];
        let s = packet(&m);
        let expected = ["first", "middle", "third", "fourth", "fifth", "sixth", "stage-only"];
        let seen: Vec<_> = s.lines().filter(|l| l.starts_with("Task review:") ||
                                                l.starts_with("Staging review:")).collect();
        assert_eq!(seen.len(), expected.len());
        for (line, id) in seen.iter().zip(expected) {
            assert!(line.contains(format!("attempt=\"{id}\"").as_str()));
        }
        assert!(seen[0].contains("round=3") && seen[1].contains("round=3"));
        assert!(seen[0].contains("no Lead acceptance confirmed"));
        assert!(seen[1].contains("reason=\"quota\" [Interrupted; no verdict]"));
        assert!(seen[2].contains("round=2") && seen[2].contains("[Lead accepted]"));
        assert!(seen[2].ends_with("receipt=\"proof-2\" receipt=\"proof-1\""));
        assert!(seen[6].starts_with("Staging review:"));
        assert_eq!(s.matches("[Lead accepted]").count(), 1);
        assert_eq!(counts(&s, "Task reviews"), ("6", "0"));
        assert_eq!(counts(&s, "Staging reviews"), ("1", "0"));
        assert!(!s.contains("latest"));
    }

    #[test]
    fn prerequisites_use_full_mission_known_ids_preserve_duplicates_and_never_infer_readiness() {
        let mut m = mission();
        m.tasks[1].waiting_on_prerequisites = ["second-by-name", "foreign", "first-by-name",
                                                "second-by-name"].map(str::to_owned).to_vec();
        let s = packet(&m);
        assert_eq!(s.matches("  Last-confirmed prerequisite=\"second-by-name\"\n").count(), 2);
        assert!(!s.contains("foreign") && !s.contains("prerequisite=\"first-by-name\""));
        assert_eq!(counts(&s, "Prerequisites"), ("2", "0"));
        m.status = "completed".into();
        assert_eq!(counts(&packet(&m), "Prerequisites"), ("0", "0"));
        m.status = "running".into();
        m.tasks[1].status = "reviewed".into();
        assert_eq!(counts(&packet(&m), "Prerequisites"), ("0", "0"));
        assert!(!s.contains("ready"));
    }

    #[test]
    fn excluded_data_changes_neither_packet_nor_coverage_even_with_foreign_refs() {
        let mut a = mission();
        a.tasks[1].waiting_on_prerequisites.push("second-by-name".into());
        let mut b = a.clone();
        b.lead = "hidden-lead".into();
        b.lead_profile = Some(RunProfileView { provider: "private-provider".into(),
            manifest_digest: "secret-config".into(), ..Default::default() });
        b.supervisor = Some(serde_json::json!({"body": "private-supervisor"}));
        b.execution = Some(ExecutionRow { phase: "phase-canary".into(),
            approval: Some(MissionApproval { id: "gate".into(), summary: "private gate".into() }),
            error: Some("raw tool canary".into()), receipt: Some("opaque exec receipt".into()),
            task_review_setup_target: Some(TaskReviewSetupTarget {
                base_commit: "private setup base".into(),
                candidate_commit: "private setup candidate".into(),
                candidate_digest: "private setup digest".into(),
            }),
            mission_budget_readback: Some(dreaming_ui_contract::MissionBudgetReadback::Configured {
                limits: dreaming_ui_contract::MissionBudgetPolicy {
                    version:1,max_elapsed_ms:123456789,max_turns:42,max_depth:3,
                    parallel_missions:true,cost:None,
                },
            }),
            mission_local_step_custody: None,
        });
        b.tasks[0].worktree = Some("/private/path".into());
        b.tasks[1].waiting_on_prerequisites = vec!["UNKNOWN".repeat(CAP), "first-by-name".into(),
            "second-by-name".into(), "other Mission: canary".into()];
        assert_eq!(packet(&a), packet(&b));
        let mut long_prefix = vec!["another unknown".to_owned(); 8_192];
        long_prefix.extend(std::iter::repeat("first-by-name".to_owned()).take(512));
        long_prefix.push("second-by-name".into());
        b.tasks[1].waiting_on_prerequisites = long_prefix;
        assert_eq!(packet(&a), packet(&b));
        // Changing only excluded fields/refs also cannot change a packet
        // whose first parent cannot fit, or cause tail counting.
        a.tasks[0].title = "X".repeat(CAP);
        b.tasks[0].title.clone_from(&a.tasks[0].title);
        assert_eq!(packet(&a), packet(&b));
    }

    #[test]
    fn known_execution_phases_are_only_reported_facts() {
        let mut m = mission();
        // Independent producer spellings: orchestration's initial phase,
        // workflow dispatch/decision phases, approval transitions and
        // service execution-row terminal/recovery/blocked projection.
        for phase in [
            "lead.plan", "lead.decide", "engineer.start", "engineer.revise",
            "review.start", "integration.stage", "integration.revise",
            "integration.review", "awaiting_approval", "approved", "declined",
            "blocked.review_limit", "blocked", "recovery", "stopping",
            "stopped", "completed",
        ] {
            m.execution = Some(ExecutionRow {
                phase: phase.into(),
                ..Default::default()
            });
            let s = packet(&m);
            let line = format!("Reported execution phase=\"{phase}\"");
            assert_eq!(s.lines().filter(|row| row.starts_with("Reported execution phase="))
                .collect::<Vec<_>>(), [line.as_str()]);
            assert!(s.contains("Last-confirmed readback; not live."));
            assert_eq!(counts(&s, "Mission facts"), ("3", "0"));
            assert_eq!(counts(&s, "Tasks"), ("2", "0"));
            assert!(s.len() <= CAP);
        }
    }

    #[test]
    fn unknown_execution_phase_and_private_run_data_preserve_the_legacy_packet() {
        let mut m = mission();
        let legacy = packet(&m);
        for phase in [
            "".to_owned(), "engineer.run".into(), "engineer.continue".into(),
            "AWAITING_APPROVAL".into(), "awaiting_approval ".into(),
            "recovery\nforged phase".into(), "future-phase".repeat(CAP),
        ] {
            m.execution = Some(ExecutionRow {
                phase,
                approval: Some(MissionApproval { id: "hidden-gate-id".into(),
                    summary: "private approval text".into() }),
                error: Some("private error".into()),
                receipt: Some("private receipt".into()),
                task_review_setup_target: Some(TaskReviewSetupTarget {
                    base_commit: "private setup base".into(),
                    candidate_commit: "private setup candidate".into(),
                    candidate_digest: "private setup digest".into(),
                }),
                mission_budget_readback: None,
                mission_local_step_custody: None,
            });
            assert_eq!(legacy, packet(&m));
        }
        m.execution = Some(ExecutionRow {
            phase: "awaiting_approval".into(), ..Default::default()
        });
        let known = packet(&m);
        let execution = m.execution.as_mut().unwrap();
        execution.approval = Some(MissionApproval { id: "hidden-gate-id".into(),
            summary: "private approval text".into() });
        execution.error = Some("private error".into());
        execution.receipt = Some("private receipt".into());
        execution.task_review_setup_target = Some(TaskReviewSetupTarget {
            base_commit: "private setup base".into(),
            candidate_commit: "private setup candidate".into(),
            candidate_digest: "private setup digest".into(),
        });
        assert_eq!(known, packet(&m));
        assert!(known.contains("Reported execution phase=\"awaiting_approval\""));
    }

    #[test]
    fn known_execution_phase_is_atomic_and_counted_at_the_exact_cap() {
        let m = MissionRow {
            id: "id".into(),
            status: "s".repeat(CAP),
            objective: "o".repeat(CAP),
            execution: Some(ExecutionRow {
                phase: "awaiting_approval".into(), ..Default::default()
            }),
            ..Default::default()
        };
        let baseline = snapshot("p", 37, false, None, &m).unwrap();
        let full_line = "Reported execution phase=\"awaiting_approval\"\n";
        assert!(baseline.contains(full_line));
        assert_eq!(counts(&baseline, "Mission facts"), ("1", "2"));
        let padding = CAP - baseline.len();
        let exact = format!("p{}", "a".repeat(padding));
        let s = snapshot(&exact, 37, false, None, &m).unwrap();
        assert_eq!(s.len(), CAP);
        assert!(s.contains(full_line));
        assert_eq!(counts(&s, "Mission facts"), ("1", "2"));
        let too_small = format!("{exact}a");
        let s = snapshot(&too_small, 37, false, None, &m).unwrap();
        assert!(!s.contains("Reported execution phase"));
        assert_eq!(counts(&s, "Mission facts"), ("0", "3"));
        assert_eq!(s.len(), CAP + 1 - full_line.len());
    }

    #[test]
    fn optional_text_is_quoted_without_injected_lines_or_bidi_direction_changes() {
        let mut m = mission();
        m.objective = "人🙂\r\n\t\"\\<>&\u{9f}\u{061c}\u{200f}\u{202e}\u{2066}\u{2028}\u{2029}".into();
        let s = packet(&m);
        assert!(s.contains(r#"Objective="人🙂\r\n\t\"\\\u{3c}\u{3e}\u{26}\u{9f}\u{61c}\u{200f}\u{202e}\u{2066}\u{2028}\u{2029}""#));
        assert!(s.len() <= CAP);
        assert!(!s.contains('\u{202e}') && !s.contains('\r'));
    }

    #[test]
    fn mandatory_identity_cap_minus_one_exact_and_plus_one_after_escaping() {
        // Keep optional facts individually too big to fit. Grow an opaque,
        // escaped ID with a terminal four-byte scalar to the REAL byte cap.
        let m = MissionRow { id: "id".into(), status: "s".repeat(CAP), objective: "o".repeat(CAP),
                             ..Default::default() };
        let prefix = "p\"";
        let base = snapshot(prefix, 37, false, None, &m).unwrap();
        let pad = CAP - base.len() - '🙂'.len_utf8();
        for delta in [0, 1, 2] {
            let id = format!("{prefix}{}🙂", "a".repeat(pad + delta - 1));
            let result = snapshot(&id, 37, false, None, &m);
            if delta < 2 {
                let s = result.unwrap();
                assert_eq!(s.len(), CAP + delta - 1);
                assert!(s.contains("🙂\" workspace_revision=37"));
                assert_eq!(counts(&s, "Mission facts"), ("0", "2"));
            } else {
                assert!(result.is_none());
            }
        }
    }

    #[test]
    fn oversized_parent_or_digest_never_leaves_orphan_or_partial_record() {
        let mut m = mission();
        m.tasks[1].id = format!("UNSPLIT-ID{}", "夜".repeat(CAP));
        m.tasks[1].reviews.push(review("ORPHAN", 1, "pass", true));
        let s = packet(&m);
        assert!(!s.contains("UNSPLIT-ID") && !s.contains("ORPHAN"));
        assert_eq!(counts(&s, "Tasks"), ("1", "1"));
        assert_eq!(counts(&s, "Task reviews"), ("0", "unknown"));
        let mut m = mission();
        let mut huge = review("NO-PARTIAL-ATTEMPT", 1, "pass", false);
        huge.receipt_digests = vec!["UNSPLIT-DIGEST".repeat(CAP)];
        m.tasks[1].reviews = vec![huge];
        m.reviews = vec![review("stage-still-fits", 1, "pass", false)];
        let s = packet(&m);
        assert!(!s.contains("NO-PARTIAL-ATTEMPT") && !s.contains("UNSPLIT-DIGEST"));
        assert_eq!(counts(&s, "Task reviews"), ("0", "1"));
        assert_eq!(counts(&s, "Staging reviews"), ("1", "0"));
        assert!(s.len() <= CAP);
    }

    #[test]
    fn bounded_index_omits_unexamined_prereqs_without_counting_unknowns() {
        let mut m = mission();
        m.tasks.swap(0, 1);
        m.tasks[0].waiting_on_prerequisites = vec!["second-by-name".into()];
        // Keep the YES witness small and present. A distinct third ID alone
        // exceeds the byte ceiling; without that guard this row would emit
        // the known predecessor before the oversized third task is reached.
        m.tasks.push(task(&"x".repeat(MAX_INDEX_ID_BYTES + 1), "reviewed"));
        let a = packet(&m);
        assert!(!a.contains("prerequisite=\"second-by-name\""));
        assert_eq!(counts(&a, "Prerequisites"), ("0", "unknown"));
        m.tasks[0].waiting_on_prerequisites.insert(0, "not a task".into());
        assert_eq!(a, packet(&m));
        m.tasks.pop();
        m.tasks.resize_with(MAX_INDEX_TASKS + 1, || task("extra", "reviewed"));
        let s = packet(&m);
        assert_eq!(counts(&s, "Prerequisites"), ("0", "unknown"));
        assert!(s.len() <= CAP);
    }
}
