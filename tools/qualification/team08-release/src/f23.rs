//! Read-only field 23: issue, review, PR, CI and local package evidence.
//!
//! The caller verifies the common candidate envelope and receipt payload, and
//! supplies an independently obtained plan pin as the only module argument.
//! This reducer validates the supplied receipts, not live GitHub state, merge
//! eligibility or release permission.
//! It has no repository, network, subprocess, or publication capability.
//!
//! Strict TSV, first line "f23.v1". All expect rows precede receipts. Pin
//! SHA-256 of the exact initial header and contiguous expect rows, including
//! LF after every plan row; do not derive a trusted pin from bundled evidence:
//! expect KIND ID SOURCE BASE_SUBJECT HEAD_SUBJECT ATTEMPTS MIN_TOTAL
//! before ID SOURCE BASE_SUBJECT RAW CONCLUSION TOTAL PASS FAIL SKIP
//! after  ID SOURCE HEAD_SUBJECT RAW CONCLUSION TOTAL PASS FAIL SKIP
//! attempt ID SOURCE HEAD_SUBJECT NUMBER RAW CONCLUSION TOTAL PASS FAIL SKIP
//! KIND is issue/review/pr/ci/package. Each kind needs a requirement. Tags
//! are opaque aliases or previously verified digests; they are never echoed.
//! Package is a local readiness receipt, not evidence of publication.
//! before is the comparable protected baseline and must have a different
//! subject from the candidate. after must equal the final
//! attempt exactly, and its total cannot be below before. All attempted rows,
//! including prior red rows, are mandatory, with attempt numbers 1..=N.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

const MAX_BYTES: usize = 512 * 1024;
const MAX_ROWS: usize = 4096;
const MAX_PLANS: usize = 128;
const MAX_ATTEMPTS: u32 = 64;
const MAX_TESTS: u64 = 1_000_000_000;
const ALL_KINDS: u8 = 0b1_1111;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Success,
    Failure,
    Pending,
    Skipped,
    Neutral,
    NotRun,
    Blocked,
    Cancelled,
    TimedOut,
    Stale,
}

impl Outcome {
    fn parse(s: &str) -> Result<Self, &'static str> {
        Ok(match s {
            "success" => Self::Success,
            "failure" => Self::Failure,
            "pending" => Self::Pending,
            "skipped" => Self::Skipped,
            "neutral" => Self::Neutral,
            "not_run" => Self::NotRun,
            "blocked" => Self::Blocked,
            "cancelled" => Self::Cancelled,
            "timed_out" => Self::TimedOut,
            "stale" => Self::Stale,
            _ => return Err("f23_invalid_outcome"),
        })
    }

    fn red(self) -> bool {
        matches!(self, Self::Failure | Self::Blocked | Self::Cancelled | Self::TimedOut)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Counts {
    total: u64,
    pass: u64,
    fail: u64,
    skip: u64,
}

impl Counts {
    fn parse(row: &[&str]) -> Result<Self, &'static str> {
        let [total, pass, fail, skip] = row else {
            return Err("f23_bad_receipt_row");
        };
        let c = Self {
            total: number(total, MAX_TESTS)?,
            pass: number(pass, MAX_TESTS)?,
            fail: number(fail, MAX_TESTS)?,
            skip: number(skip, MAX_TESTS)?,
        };
        if c.total != c.pass + c.fail + c.skip {
            return Err("f23_counter_accounting");
        }
        Ok(c)
    }

    fn add(&mut self, other: Self) {
        // At most MAX_ROWS rows, each counter at most MAX_TESTS.
        self.total += other.total;
        self.pass += other.pass;
        self.fail += other.fail;
        self.skip += other.skip;
    }

    fn render(self, prefix: &str, out: &mut String) {
        // All callers use static prefix names; all data printed are integers.
        writeln!(out, "{prefix}_total={}", self.total).unwrap();
        writeln!(out, "{prefix}_pass={}", self.pass).unwrap();
        writeln!(out, "{prefix}_fail={}", self.fail).unwrap();
        writeln!(out, "{prefix}_skip={}", self.skip).unwrap();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Receipt<'a> {
    source: &'a str,
    subject: &'a str,
    raw: Outcome,
    conclusion: Outcome,
    counts: Counts,
}

impl<'a> Receipt<'a> {
    fn parse(source: &'a str, subject: &'a str, row: &[&str]) -> Result<Self, &'static str> {
        let [raw, conclusion, rest @ ..] = row else {
            return Err("f23_bad_receipt_row");
        };
        let raw = Outcome::parse(raw)?;
        let conclusion = Outcome::parse(conclusion)?;
        let counts = Counts::parse(rest)?;
        if raw == Outcome::NotRun && counts.total != 0 {
            return Err("f23_not_run_with_counts");
        }
        Ok(Self { source, subject, raw, conclusion, counts })
    }

    fn verdict(self, min: u64) -> ReceiptVerdict {
        if self.raw.red() || self.conclusion.red() || self.counts.fail != 0 {
            // A positive job conclusion does not erase a pre-override failure.
            ReceiptVerdict::Red
        } else if self.raw == Outcome::Success
            && self.conclusion == Outcome::Success
            && self.counts.total >= min
            && self.counts.skip == 0
        {
            ReceiptVerdict::Verified
        } else if self.raw == Outcome::NotRun && self.conclusion == Outcome::NotRun {
            ReceiptVerdict::NotRun
        } else {
            ReceiptVerdict::Incomplete
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReceiptVerdict {
    Verified,
    Red,
    NotRun,
    Incomplete,
}

#[derive(Default)]
struct Stage {
    expected: usize,
    matched: usize,
    missing: usize,
    mismatch: usize,
    verified: usize,
    red: usize,
    not_run: usize,
    incomplete: usize,
    counts: Counts,
}

impl Stage {
    fn record<'a>(
        &mut self,
        receipt: Option<Receipt<'a>>,
        source: &str,
        subject: &str,
        min: u64,
    ) -> Option<Receipt<'a>> {
        self.expected += 1;
        let Some(r) = receipt else {
            self.missing += 1;
            return None;
        };
        if r.source != source || r.subject != subject {
            self.mismatch += 1;
            return None;
        }
        self.matched += 1;
        self.counts.add(r.counts);
        match r.verdict(min) {
            ReceiptVerdict::Verified => self.verified += 1,
            ReceiptVerdict::Red => self.red += 1,
            ReceiptVerdict::NotRun => self.not_run += 1,
            ReceiptVerdict::Incomplete => self.incomplete += 1,
        }
        Some(r)
    }

    fn render(self, prefix: &str, out: &mut String) {
        for (key, n) in [
            ("expected", self.expected),
            ("matched", self.matched),
            ("missing", self.missing),
            ("mismatch", self.mismatch),
            ("verified", self.verified),
            ("red", self.red),
            ("not_run", self.not_run),
            ("incomplete", self.incomplete),
        ] {
            writeln!(out, "{prefix}_{key}={n}").unwrap();
        }
        self.counts.render(prefix, out);
    }
}

struct Requirement<'a> {
    source: &'a str,
    before_subject: &'a str,
    head_subject: &'a str,
    attempts: u32,
    min: u64,
    before: Option<Receipt<'a>>,
    after: Option<Receipt<'a>>,
    observed: BTreeMap<u32, Receipt<'a>>,
}

fn tag(s: &str) -> Result<&str, &'static str> {
    if (1..=96).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        Ok(s)
    } else {
        Err("f23_invalid_tag")
    }
}

fn number(s: &str, max: u64) -> Result<u64, &'static str> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0'))
        || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("f23_invalid_number");
    }
    s.parse::<u64>().ok().filter(|x| *x <= max).ok_or("f23_invalid_number")
}

fn kind(s: &str) -> Result<u8, &'static str> {
    Ok(match s {
        "issue" => 1,
        "review" => 2,
        "pr" => 4,
        "ci" => 8,
        "package" => 16,
        _ => return Err("f23_invalid_kind"),
    })
}

fn plan_prefix(input: &str) -> Result<&str, &'static str> {
    const HEADER: &str = "f23.v1\n";
    let rest = input.strip_prefix(HEADER).ok_or("f23_unsupported_schema")?;
    let mut len = HEADER.len();
    for row in rest.split_inclusive('\n').take_while(|r| r.starts_with("expect\t")) {
        if !row.ends_with('\n') || row.contains('\r') {
            return Err("f23_invalid_plan_line_ending");
        }
        len += row.len();
    }
    Ok(&input[..len])
}

fn pin_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.bytes().any(|b| b != b'0')
}

pub fn check(input: &str, args: &[String]) -> Result<String, &'static str> {
    let [expected_plan] = args else {
        return Err("f23_expected_plan_argument");
    };
    if !pin_sha(expected_plan) {
        return Err("f23_expected_plan_argument");
    }
    if input.len() > MAX_BYTES {
        return Err("f23_input_limit");
    }
    let pinned = plan_prefix(input)?;
    if format!("{:x}", Sha256::digest(pinned.as_bytes())) != *expected_plan {
        return Err("f23_plan_digest_mismatch");
    }
    let mut lines = input.lines();
    if lines.next() != Some("f23.v1") {
        return Err("f23_unsupported_schema");
    }
    let mut plans = BTreeMap::<&str, Requirement<'_>>::new();
    let mut kinds = 0;
    let mut in_receipts = false;
    for (i, line) in lines.enumerate() {
        if i == MAX_ROWS {
            return Err("f23_row_limit");
        }
        let parts: Vec<_> = line.splitn(13, '\t').collect();
        match parts.as_slice() {
            ["expect", group, id, source, base, head, attempts, min] => {
                if in_receipts {
                    return Err("f23_expected_after_receipts");
                }
                if plans.len() == MAX_PLANS {
                    return Err("f23_plan_limit");
                }
                let id = tag(id)?;
                let source = tag(source)?;
                let before_subject = tag(base)?;
                let head_subject = tag(head)?;
                if before_subject == head_subject {
                    return Err("f23_subjects_not_distinct");
                }
                let attempts = number(attempts, u64::from(MAX_ATTEMPTS))? as u32;
                let min = number(min, MAX_TESTS)?;
                if attempts == 0 || min == 0 {
                    return Err("f23_empty_requirement");
                }
                kinds |= kind(group)?;
                if plans.insert(id, Requirement {
                    source, before_subject, head_subject, attempts, min,
                    before: None, after: None, observed: BTreeMap::new(),
                }).is_some() {
                    return Err("f23_duplicate_requirement");
                }
            }
            [stage @ ("before" | "after"), id, source, subject, rest @ ..] => {
                in_receipts = true;
                let plan = plans.get_mut(tag(id)?).ok_or("f23_unplanned_receipt")?;
                let receipt = Receipt::parse(tag(source)?, tag(subject)?, rest)?;
                let slot = if *stage == "before" { &mut plan.before } else { &mut plan.after };
                if slot.replace(receipt).is_some() {
                    return Err("f23_duplicate_receipt");
                }
            }
            ["attempt", id, source, subject, n, rest @ ..] => {
                in_receipts = true;
                let plan = plans.get_mut(tag(id)?).ok_or("f23_unplanned_receipt")?;
                let n = number(n, u64::from(plan.attempts))? as u32;
                if n == 0 {
                    return Err("f23_attempt_out_of_range");
                }
                let receipt = Receipt::parse(tag(source)?, tag(subject)?, rest)?;
                if plan.observed.insert(n, receipt).is_some() {
                    return Err("f23_duplicate_receipt");
                }
            }
            _ => return Err("f23_bad_row"),
        }
    }

    let mut before = Stage::default();
    let mut after = Stage::default();
    let mut attempts = Stage::default();
    let mut drift = 0;
    let mut regression = 0;
    let mut contradiction = 0;
    for p in plans.values() {
        let b = before.record(p.before, p.source, p.before_subject, p.min);
        let a = after.record(p.after, p.source, p.head_subject, p.min);
        let mut final_attempt = None;
        for i in 1..=p.attempts {
            let got = attempts.record(p.observed.get(&i).copied(), p.source, p.head_subject, p.min);
            if i == p.attempts {
                final_attempt = got;
            }
        }
        if let (Some(a), Some(last)) = (a, final_attempt) {
            if a.counts != last.counts {
                drift += 1;
            }
            if (a.raw, a.conclusion) != (last.raw, last.conclusion) {
                contradiction += 1;
            }
        }
        if let (Some(b), Some(a)) = (b, a) {
            if a.counts.total < b.counts.total && a.raw == Outcome::Success {
                regression += 1;
            }
        }
    }

    let status = if before.red + after.red + attempts.red != 0 || regression != 0 {
        "RED"
    } else if kinds != ALL_KINDS || before.mismatch + after.mismatch + attempts.mismatch != 0 {
        "INCOMPLETE"
    } else if after.matched == after.not_run && attempts.matched == attempts.not_run {
        "NOT_RUN"
    } else if drift + contradiction != 0
        || before.verified != before.expected
        || after.verified != after.expected
        || attempts.verified != attempts.expected
    {
        "INCOMPLETE"
    } else {
        "READY"
    };

    let mut out = format!(
        "status={status}\nscope=OFFLINE_EVIDENCE_ONLY\npublication=NOT_PERFORMED\n\
         required_checks={}\nmissing_kinds={}\ncounter_drift={drift}\n\
         counter_regression={regression}\nterminal_contradiction={contradiction}\n",
        plans.len(),
        (ALL_KINDS ^ kinds).count_ones(),
    );
    before.render("before", &mut out);
    after.render("after", &mut out);
    attempts.render("attempt", &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUPS: [&str; 5] = ["issue", "review", "pr", "ci", "package"];

    fn plan(groups: &[&str], ci_attempts: u32) -> String {
        let mut x = "f23.v1\n".to_owned();
        for g in groups {
            let n = if *g == "ci" { ci_attempts } else { 1 };
            writeln!(x, "expect\t{g}\t{g}\tprivate-source\tbase\thead\t{n}\t1").unwrap();
        }
        x
    }

    fn ready() -> String {
        let mut x = plan(&GROUPS, 1);
        for g in GROUPS {
            writeln!(x, "before\t{g}\tprivate-source\tbase\tsuccess\tsuccess\t2\t2\t0\t0").unwrap();
            writeln!(x, "after\t{g}\tprivate-source\thead\tsuccess\tsuccess\t2\t2\t0\t0").unwrap();
            writeln!(x, "attempt\t{g}\tprivate-source\thead\t1\tsuccess\tsuccess\t2\t2\t0\t0").unwrap();
        }
        x
    }

    fn pinned_for_test(input: &str) -> [String; 1] {
        [format!("{:x}", Sha256::digest(plan_prefix(input).unwrap().as_bytes()))]
    }

    fn checked(input: &str) -> String {
        check(input, &pinned_for_test(input)).unwrap()
    }

    #[test]
    fn complete_evidence_is_ready_only_and_values_are_sanitized() {
        let out = checked(&ready());
        assert!(out.starts_with("status=READY\nscope=OFFLINE_EVIDENCE_ONLY\npublication=NOT_PERFORMED\n"));
        assert!(out.contains("before_total=10\n"));
        assert!(out.contains("after_pass=10\n"));
        assert!(out.contains("attempt_expected=5\n"));
        assert!(!out.contains("private-source"));
    }

    #[test]
    fn missing_kind_and_missing_receipt_cannot_pass() {
        assert!(checked(&plan(&GROUPS[..4], 1)).contains("status=INCOMPLETE\n"));
        let x = ready().replace(
            "attempt\tci\tprivate-source\thead\t1\tsuccess\tsuccess\t2\t2\t0\t0\n",
            "",
        );
        let out = checked(&x);
        assert!(out.starts_with("status=INCOMPLETE\n"));
        assert!(out.contains("attempt_missing=1\n"));
    }

    #[test]
    fn all_planned_without_candidate_receipts_is_not_run() {
        let out = checked(&plan(&GROUPS, 1));
        assert!(out.starts_with("status=NOT_RUN\n"));
        assert!(out.contains("attempt_missing=5\n"));
    }

    #[test]
    fn stale_subject_and_wrong_source_never_credit_counters() {
        for replacement in ["after\tci\tprivate-source\tstale", "after\tci\twrong\thead"] {
            let out = checked(&ready().replace("after\tci\tprivate-source\thead", replacement));
            assert!(out.starts_with("status=INCOMPLETE\n"));
            assert!(out.contains("after_mismatch=1\n"));
            assert!(out.contains("after_total=8\n"));
            assert!(!out.contains("stale"));
        }
    }

    #[test]
    fn retry_and_continue_on_error_keep_the_first_red() {
        let mut x = ready()
            .replace("expect\tci\tci\tprivate-source\tbase\thead\t1\t1",
                     "expect\tci\tci\tprivate-source\tbase\thead\t2\t1")
            .replace("attempt\tci\tprivate-source\thead\t1\tsuccess",
                     "attempt\tci\tprivate-source\thead\t2\tsuccess");
        x.push_str("attempt\tci\tprivate-source\thead\t1\tfailure\tsuccess\t2\t1\t1\t0\n");
        let out = checked(&x);
        assert!(out.starts_with("status=RED\n"));
        assert!(out.contains("attempt_red=1\n"));
        assert!(out.contains("attempt_fail=1\n"));
        assert!(out.contains("after_fail=0\n"));
        assert!(out.contains("attempt_expected=6\n"));
    }

    #[test]
    fn skipped_and_neutral_are_not_completed_test_evidence() {
        for status in ["skipped", "neutral", "stale", "pending"] {
            let out = checked(&ready().replace(
                "after\tci\tprivate-source\thead\tsuccess",
                &format!("after\tci\tprivate-source\thead\t{status}"),
            ));
            assert!(out.starts_with("status=INCOMPLETE\n"));
        }
        let out = checked(&ready().replace(
            "after\tci\tprivate-source\thead\tsuccess\tsuccess\t2\t2\t0\t0",
            "after\tci\tprivate-source\thead\tsuccess\tsuccess\t2\t1\t0\t1",
        ));
        assert!(out.starts_with("status=INCOMPLETE\n"));
        assert!(out.contains("after_skip=1\n"));
    }

    #[test]
    fn after_snapshot_must_match_attempt_and_keep_baseline_floor() {
        let changed = ready().replace(
            "after\tci\tprivate-source\thead\tsuccess\tsuccess\t2\t2",
            "after\tci\tprivate-source\thead\tsuccess\tsuccess\t3\t3",
        );
        let out = checked(&changed);
        assert!(out.starts_with("status=INCOMPLETE\n"));
        assert!(out.contains("counter_drift=1\n"));
        let smaller = ready()
            .lines()
            .map(|line| {
                if line.starts_with("after\tci\t") || line.starts_with("attempt\tci\t") {
                    line.replace("\t2\t2\t0\t0", "\t1\t1\t0\t0")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let out = checked(&smaller);
        assert!(out.starts_with("status=RED\n"));
        assert!(out.contains("counter_regression=1\n"));
        assert!(out.contains("before_total=10\n"));
        assert!(out.contains("after_total=9\n"));
    }

    #[test]
    fn invalid_duplicate_unplanned_outcomes_and_bounds_fail_closed() {
        let x = ready();
        let pin = pinned_for_test(&x);
        assert_eq!(check(&(x.clone() + "before\tci\tprivate-source\tbase\tsuccess\tsuccess\t2\t2\t0\t0\n"), &pin), Err("f23_duplicate_receipt"));
        assert_eq!(check(&x.replace("before\tci\t", "before\tunknown\t"), &pin), Err("f23_unplanned_receipt"));
        assert_eq!(check(&x.replace("success\tsuccess\t2\t2\t0\t0", "success\tsuccess\t2\t3\t0\t0"), &pin), Err("f23_counter_accounting"));
        assert_eq!(check(&x.replace("\tsuccess", "\texecuted"), &pin), Err("f23_invalid_outcome"));
        assert_eq!(check(&x.replace("before\tci\tprivate-source", "before\tci\thttp://untrusted.example"), &pin), Err("f23_invalid_tag"));
        assert_eq!(check(&"x".repeat(MAX_BYTES + 1), &pin), Err("f23_input_limit"));
        assert_eq!(check(&x, &["publish".to_owned()]), Err("f23_expected_plan_argument"));
    }

    #[test]
    fn independently_pinned_plan_prevents_laundering_a_red_attempt() {
        let mut red = ready()
            .replace("expect\tci\tci\tprivate-source\tbase\thead\t1\t1",
                     "expect\tci\tci\tprivate-source\tbase\thead\t2\t1")
            .replace("attempt\tci\tprivate-source\thead\t1\tsuccess",
                     "attempt\tci\tprivate-source\thead\t2\tsuccess");
        let failed = "attempt\tci\tprivate-source\thead\t1\tfailure\tsuccess\t2\t1\t1\t0\n";
        red.push_str(failed);
        let pin = pinned_for_test(&red);
        assert!(check(&red, &pin).unwrap().starts_with("status=RED\n"));
        let missing = red.replace(failed, "");
        let out = check(&missing, &pin).unwrap();
        assert!(out.starts_with("status=INCOMPLETE\n"));
        assert!(out.contains("attempt_missing=1\n"));
        // It takes an edit to the plan as well as to the evidence to erase the
        // required retry slot. An independently supplied pin catches it.
        let shrunk = missing
            .replace("expect\tci\tci\tprivate-source\tbase\thead\t2\t1",
                     "expect\tci\tci\tprivate-source\tbase\thead\t1\t1")
            .replace("attempt\tci\tprivate-source\thead\t2\tsuccess",
                     "attempt\tci\tprivate-source\thead\t1\tsuccess");
        assert_eq!(check(&shrunk, &pin), Err("f23_plan_digest_mismatch"));
        let changed = missing.replace("expect\tci\tci\tprivate-source\tbase\thead",
                                      "expect\tci\tci\tprivate-source\tbase\tother");
        assert_eq!(check(&changed, &pin), Err("f23_plan_digest_mismatch"));
    }

    #[test]
    fn plan_pin_uses_exact_lf_bytes_and_cannot_be_optional() {
        let input = ready();
        let pin = pinned_for_test(&input);
        assert_eq!(check(&input, &[]), Err("f23_expected_plan_argument"));
        assert_eq!(check(&input, &["0".repeat(64)]), Err("f23_expected_plan_argument"));
        assert_eq!(check(&input, &["A".repeat(64)]), Err("f23_expected_plan_argument"));
        let reordered = input.replace(
            "expect\tissue\tissue\tprivate-source\tbase\thead\t1\t1\nexpect\treview\treview\tprivate-source\tbase\thead\t1\t1\n",
            "expect\treview\treview\tprivate-source\tbase\thead\t1\t1\nexpect\tissue\tissue\tprivate-source\tbase\thead\t1\t1\n",
        );
        assert_eq!(check(&reordered, &pin), Err("f23_plan_digest_mismatch"));
        assert_eq!(check("f23.v1\nexpect\tissue\tissue\tprivate-source\tbase\thead\t1\t1", &pin),
                   Err("f23_invalid_plan_line_ending"));
    }

    #[test]
    fn baseline_subject_cannot_equal_candidate_subject() {
        let input = ready().replace(
            "expect\treview\treview\tprivate-source\tbase\thead",
            "expect\treview\treview\tprivate-source\thead\thead",
        );
        assert_eq!(check(&input, &pinned_for_test(&input)), Err("f23_subjects_not_distinct"));
    }
}
