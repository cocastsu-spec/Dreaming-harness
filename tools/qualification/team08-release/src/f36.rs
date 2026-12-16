//! Offline validation of fixture/recorded evidence for Team 08 integrated gates.
//!
//! The caller checks the outer build-identity envelope. The runner supplies
//! the independently planned attempt list in EXPECTED, before OBSERVED.
//! No claim is made that a locally submitted manifest attests its collector.
//!
//! Body v1 (lines, with TSV rows):
//!   f36-v1 / workload=integrated / platform=linux-chromium-headless
//!   evidence=fixture|recorded|not-run / profile=release
//!   capture=none / profiling=none
//!   EXPECTED: gate<TAB>attempt<TAB>endpoint
//!   OBSERVED: gate<TAB>attempt<TAB>endpoint<TAB>outcome<TAB>lower<TAB>upper
//! Bounds are integer nanoseconds or bytes. Non-correct rows use '-' twice.
//! This format is neither the P20 C2 ledger nor a native Windows receipt.

use std::{collections::BTreeMap, fmt::Write as _};

const MAX_BODY: usize = 1024 * 1024;
const MAX_LINE: usize = 384;
const MAX_PLAN: usize = 10_000;
const MAX_OBSERVED: usize = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Cold,
    Warm,
    Tab,
    Ram,
}

impl Gate {
    const ALL: [Self; 4] = [Self::Cold, Self::Warm, Self::Tab, Self::Ram];

    fn parse(value: &str) -> Result<Self, &'static str> {
        Self::ALL
            .into_iter()
            .find(|gate| gate.name() == value)
            .ok_or("F36_INVALID_GATE")
    }

    fn name(self) -> &'static str {
        match self {
            Self::Cold => "cold100",
            Self::Warm => "warm50",
            Self::Tab => "tab10",
            Self::Ram => "ram100",
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Cold => "host-spawn-to-correct-frame-proxy",
            Self::Warm => "warm-reopen-to-correct-frame-proxy",
            Self::Tab => "trusted-tab-input-to-correct-frame-proxy",
            Self::Ram => "app-cgroup-v2-memory-peak",
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::Ram => "bytes",
            _ => "ns",
        }
    }

    fn limit(self) -> u64 {
        match self {
            Self::Cold => 100_000_000,
            Self::Warm => 50_000_000,
            Self::Tab => 10_000_000,
            Self::Ram => 100_000_000, // decimal MB
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Evidence {
    Fixture,
    Recorded,
    NotRun,
}

impl Evidence {
    fn name(self) -> &'static str {
        match self {
            Self::Fixture => "fixture",
            Self::Recorded => "recorded",
            Self::NotRun => "not-run",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Observation {
    Missing,
    Correct { lower: u64, upper: u64 },
    Missed,
    Duplicate,
}

impl Observation {
    fn definite_failure(self, gate: Gate) -> bool {
        match self {
            Self::Missed => true,
            Self::Correct { lower, .. } => lower > gate.limit(),
            Self::Missing | Self::Duplicate => false,
        }
    }
}

struct Attempt {
    gate: Gate,
    observation: Observation,
    had_definite_failure: bool,
}

fn valid_attempt(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn scalar(value: &str) -> Result<u64, &'static str> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("F36_INVALID_NUMBER");
    }
    value.parse().map_err(|_| "F36_INVALID_NUMBER")
}

fn identity(gate: &str, id: &str, endpoint: &str) -> Result<Gate, &'static str> {
    let gate = Gate::parse(gate)?;
    if !valid_attempt(id) || endpoint != gate.endpoint() {
        return Err("F36_INVALID_IDENTITY");
    }
    Ok(gate)
}

fn observation(
    gate: Gate,
    outcome: &str,
    lower: &str,
    upper: &str,
) -> Result<Observation, &'static str> {
    match outcome {
        "correct" => {
            let (lower, upper) = (scalar(lower)?, scalar(upper)?);
            if upper == 0 || lower > upper || (gate == Gate::Ram && lower != upper) {
                return Err("F36_INVALID_BOUNDS");
            }
            Ok(Observation::Correct { lower, upper })
        }
        "missed" | "timeout" | "wrong" | "stale" | "dropped" | "hidden"
            if lower == "-" && upper == "-" =>
        {
            Ok(Observation::Missed)
        }
        _ => Err("F36_INVALID_OUTCOME"),
    }
}

#[derive(Default)]
struct Stats {
    planned: usize,
    missing: usize,
    duplicate: usize,
    duplicate_red: usize,
    reported_missed: usize,
    definite_late: usize,
    uncertain: usize,
    upper_ns_or_bytes: Vec<u64>,
}

impl Stats {
    fn add(&mut self, attempt: &Attempt) {
        let gate = attempt.gate;
        self.planned += 1;
        match attempt.observation {
            Observation::Missing => self.missing += 1,
            Observation::Duplicate => {
                self.duplicate += 1;
                if attempt.had_definite_failure {
                    self.duplicate_red += 1;
                }
            }
            Observation::Missed => self.reported_missed += 1,
            Observation::Correct { lower, upper } => {
                self.upper_ns_or_bytes.push(upper);
                if lower > gate.limit() {
                    self.definite_late += 1;
                } else if upper > gate.limit() {
                    self.uncertain += 1;
                }
            }
        }
    }

    fn red(&self) -> bool {
        self.reported_missed > 0 || self.definite_late > 0 || self.duplicate_red > 0
    }

    fn incomplete(&self) -> bool {
        self.planned == 0 || self.missing > 0 || self.duplicate > 0 || self.uncertain > 0
    }

    fn misses(&self) -> usize {
        self.missing + self.duplicate + self.reported_missed + self.definite_late + self.uncertain
    }

    fn percentile(&self, pct: usize) -> Option<u64> {
        // Called only after sorting this bounded, exact list of upper bounds.
        let rank = (self.upper_ns_or_bytes.len() * pct).div_ceil(100);
        rank.checked_sub(1)
            .and_then(|index| self.upper_ns_or_bytes.get(index).copied())
    }
}

/// This checker performs no I/O or execution; it reports scope-local evidence
/// only. Reject malformed input without echoing its bytes or identifiers.
pub fn check(input: &str, args: &[String]) -> Result<String, &'static str> {
    if !args.is_empty() {
        return Err("F36_ARGUMENTS");
    }
    if input.len() > MAX_BODY
        || input
            .bytes()
            .any(|b| !matches!(b, b'\n' | b'\t' | b'!'..=b'~'))
        || input.lines().any(|line| line.len() > MAX_LINE)
    {
        return Err("F36_BODY_LIMIT_OR_BYTES");
    }

    let mut lines = input.lines();
    if lines.next() != Some("f36-v1") || lines.next() != Some("workload=integrated") {
        return Err("F36_WORKLOAD");
    }
    let platform = match lines.next() {
        Some("platform=linux-chromium-headless") => "linux-chromium-headless",
        Some("platform=linux-chromium-headed") => "linux-chromium-headed",
        _ => return Err("F36_PLATFORM"),
    };
    let evidence = match lines.next() {
        Some("evidence=fixture") => Evidence::Fixture,
        Some("evidence=recorded") => Evidence::Recorded,
        Some("evidence=not-run") => Evidence::NotRun,
        _ => return Err("F36_EVIDENCE_KIND"),
    };
    if lines.next() != Some("profile=release")
        || lines.next() != Some("capture=none")
        || lines.next() != Some("profiling=none")
        || lines.next() != Some("EXPECTED")
    {
        return Err("F36_NOT_CLEAN_RELEASE");
    }

    let mut plan = BTreeMap::new();
    loop {
        let line = lines.next().ok_or("F36_MISSING_OBSERVED")?;
        if line == "OBSERVED" {
            break;
        }
        if plan.len() == MAX_PLAN || evidence == Evidence::NotRun {
            return Err("F36_PLAN_LIMIT_OR_NOT_RUN");
        }
        let mut fields = line.split('\t');
        let (Some(gate), Some(id), Some(endpoint), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("F36_EXPECTED_ROW");
        };
        let gate = identity(gate, id, endpoint)?;
        if plan
            .insert(
                id,
                Attempt {
                    gate,
                    observation: Observation::Missing,
                    had_definite_failure: false,
                },
            )
            .is_some()
        {
            return Err("F36_DUPLICATE_PLAN");
        }
    }

    for (index, line) in lines.enumerate() {
        if index == MAX_OBSERVED || evidence == Evidence::NotRun {
            return Err("F36_OBSERVATION_LIMIT_OR_NOT_RUN");
        }
        let mut fields = line.split('\t');
        let (
            Some(gate),
            Some(id),
            Some(endpoint),
            Some(outcome),
            Some(lower),
            Some(upper),
            None,
        ) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        )
        else {
            return Err("F36_OBSERVED_ROW");
        };
        let gate = identity(gate, id, endpoint)?;
        let value = observation(gate, outcome, lower, upper)?;
        let attempt = plan.get_mut(id).ok_or("F36_UNPLANNED_ATTEMPT")?;
        if attempt.gate != gate {
            return Err("F36_WRONG_GATE_FOR_ATTEMPT");
        }
        // An ambiguous attempt cannot contribute a duration or pass. A
        // structurally valid definite miss is nevertheless not erased by
        // appending a conflicting row, in either input order.
        attempt.had_definite_failure |= value.definite_failure(gate);
        attempt.observation = if attempt.observation == Observation::Missing {
            value
        } else {
            Observation::Duplicate
        };
    }

    let mut by_gate: [Stats; 4] = std::array::from_fn(|_| Stats::default());
    for attempt in plan.values() {
        by_gate[attempt.gate as usize].add(attempt);
    }
    let within = if evidence == Evidence::Fixture { "READY" } else { "PASS" };
    let status = if evidence == Evidence::NotRun {
        "NOT_RUN"
    } else if by_gate.iter().any(Stats::red) {
        "RED"
    } else if by_gate.iter().any(Stats::incomplete) {
        "INCOMPLETE"
    } else {
        within
    };
    let mut result = format!(
        "status={status}\nworkload=integrated\nplatform={platform}\nevidence={}\n\
         capture=none\nprofiling=none\nthreshold_scope=submitted_linux_proxy_samples_only\n\
         native_windows=NOT_RUN\nphysical_presentation=NOT_RUN\nrelease_readiness=NOT_EVALUATED\n\
         io_status=NOT_RUN\nio_policy=unset\nconcurrency_status=NOT_RUN\nconcurrency_policy=unset\n\
         cost_status=NOT_RUN\ncost_policy=unset\n",
        evidence.name(),
    );
    for gate in Gate::ALL {
        let stats = &mut by_gate[gate as usize];
        stats.upper_ns_or_bytes.sort_unstable();
        let key = gate.name();
        let gate_status = if stats.planned == 0 {
            "NOT_RUN"
        } else if stats.red() {
            "RED"
        } else if stats.incomplete() {
            "INCOMPLETE"
        } else {
            within
        };
        writeln!(
            result,
            "{key}.status={gate_status}\n{key}.endpoint={}\n{key}.unit={}\n{key}.limit={}\n\
             {key}.planned={}\n{key}.measured={}\n{key}.misses={}\n{key}.missing={}\n\
             {key}.duplicate={}\n{key}.duplicate_red={}\n{key}.reported_missed={}\n{key}.definite_late={}\n{key}.uncertain={}",
            gate.endpoint(),
            gate.unit(),
            gate.limit(),
            stats.planned,
            stats.upper_ns_or_bytes.len(),
            stats.misses(),
            stats.missing,
            stats.duplicate,
            stats.duplicate_red,
            stats.reported_missed,
            stats.definite_late,
            stats.uncertain,
        )
        .expect("formatting into a String cannot fail");
        for (label, percentile) in [("p50", 50), ("p95", 95), ("p99", 99), ("max", 100)] {
            let raw = stats.percentile(percentile).map_or_else(|| "NA".into(), |v| v.to_string());
            writeln!(result, "{key}.{label}={raw}").expect("formatting into a String cannot fail");
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(kind: &str, rows: &[(Gate, &str, &str, &str, &str)]) -> String {
        let mut text = format!(
            "f36-v1\nworkload=integrated\nplatform=linux-chromium-headless\nevidence={kind}\n\
             profile=release\ncapture=none\nprofiling=none\nEXPECTED\n"
        );
        for (gate, id, _, _, _) in rows {
            writeln!(text, "{}\t{id}\t{}", gate.name(), gate.endpoint()).unwrap();
        }
        text.push_str("OBSERVED\n");
        for (gate, id, state, low, high) in rows {
            if *state != "absent" {
                writeln!(
                    text,
                    "{}\t{id}\t{}\t{state}\t{low}\t{high}",
                    gate.name(),
                    gate.endpoint()
                )
                .unwrap();
            }
        }
        text
    }

    fn boundary_rows() -> [(Gate, &'static str, &'static str, &'static str, &'static str); 4] {
        [
            (Gate::Cold, "cold-1", "correct", "100000000", "100000000"),
            (Gate::Warm, "warm-1", "correct", "50000000", "50000000"),
            (Gate::Tab, "tab-1", "correct", "10000000", "10000000"),
            (Gate::Ram, "ram-1", "correct", "100000000", "100000000"),
        ]
    }

    #[test]
    fn exact_upper_thresholds_and_no_native_or_cost_promotion() {
        let report = check(&body("recorded", &boundary_rows()), &[]).unwrap();
        assert!(report.starts_with("status=PASS\n"));
        for key in ["native_windows", "cost_status", "io_status", "concurrency_status"] {
            assert!(report.contains(&format!("{key}=NOT_RUN\n")));
        }
        assert!(report.contains("release_readiness=NOT_EVALUATED\n"));
        assert!(report.contains("ram100.max=100000000\n"));
        assert!(report.contains("tab10.misses=0\n"));
    }

    #[test]
    fn fixture_within_limits_is_ready_not_pass() {
        let report = check(&body("fixture", &boundary_rows()), &[]).unwrap();
        assert!(report.starts_with("status=READY\n"));
        assert!(report.contains("evidence=fixture\n"));
        assert!(!report.contains("=PASS\n"));
    }

    #[test]
    fn one_nanosecond_over_is_red_crossing_is_uncertain_and_counts_as_miss() {
        let mut rows = boundary_rows();
        rows[2].3 = "10000001";
        rows[2].4 = "10000001";
        let red = check(&body("recorded", &rows), &[]).unwrap();
        assert!(red.starts_with("status=RED\n"));
        assert!(red.contains("tab10.definite_late=1\n"));
        rows[2].3 = "10000000";
        let crossed = check(&body("recorded", &rows), &[]).unwrap();
        assert!(crossed.starts_with("status=INCOMPLETE\n"));
        assert!(crossed.contains("tab10.uncertain=1\n"));
        assert!(crossed.contains("tab10.misses=1\n"));
    }

    #[test]
    fn one_byte_over_ram_cap_is_red() {
        let mut rows = boundary_rows();
        rows[3].3 = "100000001";
        rows[3].4 = "100000001";
        let report = check(&body("recorded", &rows), &[]).unwrap();
        assert!(report.starts_with("status=RED\n"));
        assert!(report.contains("ram100.definite_late=1\n"));
    }

    #[test]
    fn gaps_and_duplicates_are_not_accepted_and_known_red_is_preserved() {
        let mut rows = boundary_rows();
        rows[0].2 = "absent";
        let dup = "tab10\ttab-1\ttrusted-tab-input-to-correct-frame-proxy\tcorrect\t9\t9\n";
        let report = check(&(body("recorded", &rows) + dup), &[]).unwrap();
        assert!(report.starts_with("status=INCOMPLETE\n"));
        assert!(report.contains("cold100.missing=1\n"));
        assert!(report.contains("tab10.duplicate=1\n"));
        assert!(report.contains("tab10.measured=0\n"));
        rows[1] = (Gate::Warm, "warm-1", "timeout", "-", "-");
        let partial_red = check(&(body("recorded", &rows) + dup), &[]).unwrap();
        assert!(partial_red.starts_with("status=RED\n"));
        assert!(partial_red.contains("warm50.reported_missed=1\n"));
    }

    #[test]
    fn duplicate_excludes_distribution_but_not_definite_late_in_either_order() {
        let prefix = "tab10\ttab-1\ttrusted-tab-input-to-correct-frame-proxy";
        for (first, second) in [("10000001", "10000000"), ("10000000", "10000001")] {
            let mut rows = boundary_rows();
            rows[2].3 = first;
            rows[2].4 = first;
            let duplicate = format!("{prefix}\tcorrect\t{second}\t{second}\n");
            let report = check(&(body("recorded", &rows) + &duplicate), &[]).unwrap();
            assert!(report.starts_with("status=RED\n"));
            assert!(report.contains("tab10.duplicate=1\n"));
            assert!(report.contains("tab10.duplicate_red=1\n"));
            assert!(report.contains("tab10.misses=1\n"));
            assert!(report.contains("tab10.measured=0\n"));
            assert!(report.contains("tab10.max=NA\n"));
        }
    }

    #[test]
    fn duplicate_preserves_reported_failure_but_uncertainty_alone_is_not_red() {
        let prefix = "tab10\ttab-1\ttrusted-tab-input-to-correct-frame-proxy";
        let clean = body("recorded", &boundary_rows());
        let report = check(&(clean.clone() + &format!("{prefix}\ttimeout\t-\t-\n")), &[]).unwrap();
        assert!(report.starts_with("status=RED\n"));
        assert!(report.contains("tab10.duplicate_red=1\n"));
        let crossed = format!("{prefix}\tcorrect\t10000000\t10000001\n");
        let report = check(&(clean + &crossed), &[]).unwrap();
        assert!(report.starts_with("status=INCOMPLETE\n"));
        assert!(report.contains("tab10.duplicate_red=0\n"));
        assert!(report.contains("tab10.misses=1\n"));
    }

    #[test]
    fn explicit_not_run_is_distinguished_from_an_empty_recording() {
        assert!(check(&body("not-run", &[]), &[])
            .unwrap()
            .starts_with("status=NOT_RUN\n"));
        assert!(check(&body("recorded", &[]), &[])
            .unwrap()
            .starts_with("status=INCOMPLETE\n"));
        assert!(check(&body("not-run", &boundary_rows()), &[]).is_err());
    }

    #[test]
    fn nearest_rank_includes_late_upper_bounds_not_unmeasured_samples() {
        let mut rows = boundary_rows().to_vec();
        rows.extend([
            (Gate::Tab, "tab-a", "correct", "5", "5"),
            (Gate::Tab, "tab-b", "correct", "6", "8"),
            (Gate::Tab, "tab-c", "correct", "10000001", "10000002"),
            (Gate::Tab, "tab-d", "hidden", "-", "-"),
        ]);
        let report = check(&body("recorded", &rows), &[]).unwrap();
        assert!(report.contains("tab10.measured=4\n"));
        assert!(report.contains("tab10.p50=8\n"));
        assert!(report.contains("tab10.p95=10000002\n"));
        assert!(report.contains("tab10.p99=10000002\n"));
        assert!(report.contains("tab10.max=10000002\n"));
        assert!(report.contains("tab10.misses=2\n"));
    }

    #[test]
    fn rejects_other_workloads_bad_endpoints_and_capture() {
        let source = body("recorded", &boundary_rows());
        for (from, to) in [
            ("workload=integrated", "workload=p20"),
            ("platform=linux-chromium-headless", "platform=windows-webview2"),
            ("capture=none", "capture=video"),
            ("profiling=none", "profiling=wpr"),
            ("profile=release", "profile=debug"),
            ("trusted-tab-input-to-correct-frame-proxy", "latest-mark"),
            ("app-cgroup-v2-memory-peak", "process-rss-sample"),
        ] {
            assert!(check(&source.replace(from, to), &[]).is_err());
        }
    }

    #[test]
    fn rejects_unknown_ids_duplicate_plan_cross_gate_and_bad_numbers() {
        let source = body("recorded", &boundary_rows());
        assert_eq!(
            check(
                &(source.clone() + "tab10\tunknown\ttrusted-tab-input-to-correct-frame-proxy\tcorrect\t1\t1\n"),
                &[]
            ),
            Err("F36_UNPLANNED_ATTEMPT")
        );
        assert_eq!(
            check(
                &(source.clone() + "tab10\twarm-1\ttrusted-tab-input-to-correct-frame-proxy\tcorrect\t1\t1\n"),
                &[]
            ),
            Err("F36_WRONG_GATE_FOR_ATTEMPT")
        );
        assert_eq!(
            check(
                &source.replace(
                    "OBSERVED\n",
                    "tab10\ttab-1\ttrusted-tab-input-to-correct-frame-proxy\nOBSERVED\n"
                ),
                &[]
            ),
            Err("F36_DUPLICATE_PLAN")
        );
        for bad in ["-1", "+1", "1.0", "1e2", "01", "18446744073709551616"] {
            assert!(check(&source.replace("\t10000000\t10000000\n", &format!("\t{bad}\t{bad}\n")), &[]).is_err());
        }
        assert!(check(&source.replace("\t10000000\t10000000\n", "\t11\t10\n"), &[]).is_err());
        assert!(check(&source.replace("\t100000000\t100000000\n", "\t1\t2\n"), &[]).is_err());
    }

    #[test]
    fn bounds_input_and_rejects_extra_fields_without_echo() {
        let source = body("recorded", &boundary_rows());
        assert_eq!(check(&"x".repeat(MAX_BODY + 1), &[]), Err("F36_BODY_LIMIT_OR_BYTES"));
        assert_eq!(check(&(source.clone() + &"x".repeat(MAX_LINE + 1)), &[]), Err("F36_BODY_LIMIT_OR_BYTES"));
        assert_eq!(check(&(source.clone() + "cost=0\n"), &[]), Err("F36_OBSERVED_ROW"));
        assert_eq!(check(&(source + "\x1b"), &[]), Err("F36_BODY_LIMIT_OR_BYTES"));
    }
}
