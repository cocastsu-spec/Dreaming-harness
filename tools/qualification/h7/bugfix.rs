//! Offline bugfix acceptance reducer. No code under review is run here.
//!
//! A trusted runner must supply complete, independently bound results: exact
//! tested source, same frozen test bytes and configuration, and elapsed
//! monotonic time including retries/backoff. This module checks that contract;
//! it does not discover tests, verify digests against disk or attest to origin.
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Revision<'a> {
    pub commit: &'a str,
    pub tree: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Budget {
    pub deadline_ns: u64,
    pub max_attempts_per_case: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Conditions<'a> {
    pub suite_sha256: &'a str,
    pub config_sha256: &'a str,
    pub budget: Budget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Assertion<'a> {
    pub id: &'a str,
    pub expected: &'a str,
    pub actual: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaseKind<'a> {
    Trigger(Assertion<'a>),
    Regression,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case<'a> {
    pub id: &'a str,
    pub kind: CaseKind<'a>,
}

#[derive(Debug)]
pub struct Plan<'a> {
    pub baseline: Revision<'a>,
    pub candidate: Revision<'a>,
    pub conditions: Conditions<'a>,
    pub cases: &'a [Case<'a>],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome<'a> {
    Passed,
    AssertionFailed(Assertion<'a>),
    OtherFailure,
    Skipped,
    TimedOut,
    BuildError,
    RunnerError,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attempt<'a> {
    pub case: &'a str,
    pub number: u32,
    pub started_ns: u64,
    pub finished_ns: u64,
    pub outcome: Outcome<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Run<'a> {
    pub revision: Revision<'a>,
    pub conditions: Conditions<'a>,
    /// Relative to the same origin as attempt timings, through terminal
    /// observation (not later cleanup). A finish at the deadline is too late.
    pub elapsed_ns: u64,
    pub complete: bool,
    pub attempts: &'a [Attempt<'a>],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Arm {
    Baseline,
    Candidate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    InvalidPlan,
    RevisionMismatch,
    ConditionsMismatch,
    IncompleteRun,
    DeadlineReached,
    MissingCase,
    UnexpectedCase,
    AttemptOrder,
    AttemptBudget,
    AttemptTiming,
    MixedOutcomes,
    ExpectedAssertion,
    UnexpectedAssertion,
    ExpectedPass,
    OtherFailure,
    Skipped,
    TimedOut,
    BuildError,
    RunnerError,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Issue {
    pub arm: Option<Arm>,
    pub case: Option<String>,
    pub attempt: Option<u32>,
    pub reason: Reason,
}

#[derive(Debug)]
pub struct Review<'a> {
    /// The original observations are retained, including expected red and
    /// every unsuccessful attempt. Callers must not publish private logs.
    baseline: &'a Run<'a>,
    candidate: &'a Run<'a>,
    issues: Vec<Issue>,
}

impl<'a> Review<'a> {
    pub fn passed(&self) -> bool {
        self.issues.is_empty()
    }

    pub fn baseline(&self) -> &'a Run<'a> {
        self.baseline
    }

    pub fn candidate(&self) -> &'a Run<'a> {
        self.candidate
    }

    pub fn issues(&self) -> &[Issue] {
        &self.issues
    }
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && value.bytes().any(|b| b != b'0')
}

fn valid_revision(rev: Revision<'_>) -> bool {
    matches!(rev.commit.len(), 40 | 64)
        && hex(rev.commit, rev.commit.len())
        && hex(rev.tree, rev.commit.len())
}

fn label(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

fn valid_plan(plan: &Plan<'_>) -> bool {
    let mut seen = BTreeSet::new();
    let mut trigger = false;
    let mut regression = false;
    valid_revision(plan.baseline)
        && valid_revision(plan.candidate)
        && plan.baseline.commit.len() == plan.candidate.commit.len()
        && plan.baseline.commit != plan.candidate.commit
        && plan.baseline.tree != plan.candidate.tree
        && hex(plan.conditions.suite_sha256, 64)
        && hex(plan.conditions.config_sha256, 64)
        && plan.conditions.budget.deadline_ns > 0
        && plan.conditions.budget.max_attempts_per_case > 0
        && plan.cases.iter().all(|c| {
            label(c.id)
                && seen.insert(c.id)
                && match c.kind {
                    CaseKind::Trigger(red) => {
                        trigger = true;
                        label(red.id) && red.expected != red.actual
                    }
                    CaseKind::Regression => {
                        regression = true;
                        true
                    }
                }
        })
        && trigger
        && regression
}

fn outcome_reason(
    actual: Outcome<'_>,
    expected_red: Option<Assertion<'_>>,
) -> Option<Reason> {
    Some(match (actual, expected_red) {
        (Outcome::Passed, None) => return None,
        (Outcome::Passed, Some(_)) => Reason::ExpectedAssertion,
        (Outcome::AssertionFailed(red), Some(expected)) if red == expected => return None,
        (Outcome::AssertionFailed(_), Some(_)) => Reason::UnexpectedAssertion,
        (Outcome::AssertionFailed(_), None) => Reason::ExpectedPass,
        (Outcome::OtherFailure, _) => Reason::OtherFailure,
        (Outcome::Skipped, _) => Reason::Skipped,
        (Outcome::TimedOut, _) => Reason::TimedOut,
        (Outcome::BuildError, _) => Reason::BuildError,
        (Outcome::RunnerError, _) => Reason::RunnerError,
    })
}

fn check_arm(plan: &Plan<'_>, run: &Run<'_>, arm: Arm, issues: &mut Vec<Issue>) {
    let revision = match arm {
        Arm::Baseline => plan.baseline,
        Arm::Candidate => plan.candidate,
    };
    let mut issue = |case: Option<&str>, attempt: Option<u32>, reason| {
        issues.push(Issue {
            arm: Some(arm),
            case: case.map(str::to_owned),
            attempt,
            reason,
        });
    };
    if run.revision != revision {
        issue(None, None, Reason::RevisionMismatch);
    }
    if run.conditions != plan.conditions {
        issue(None, None, Reason::ConditionsMismatch);
    }
    if !run.complete {
        issue(None, None, Reason::IncompleteRun);
    }
    let budget = plan.conditions.budget;
    if run.elapsed_ns >= budget.deadline_ns {
        issue(None, None, Reason::DeadlineReached);
    }

    let mut by_case = BTreeMap::new();
    for attempt in run.attempts {
        by_case.entry(attempt.case).or_insert_with(Vec::new).push(attempt);
    }
    for case in plan.cases {
        let Some(attempts) = by_case.remove(case.id) else {
            issue(Some(case.id), None, Reason::MissingCase);
            continue;
        };
        if attempts.len() > budget.max_attempts_per_case as usize {
            issue(Some(case.id), None, Reason::AttemptBudget);
        }
        let first = attempts[0].outcome;
        let mut prior_finish = 0;
        let expected_red = match (arm, case.kind) {
            (Arm::Baseline, CaseKind::Trigger(red)) => Some(red),
            _ => None,
        };
        for (i, a) in attempts.into_iter().enumerate() {
            let location = (Some(case.id), Some(a.number));
            if i + 1 != a.number as usize {
                issue(location.0, location.1, Reason::AttemptOrder);
            }
            if a.started_ns < prior_finish
                || a.started_ns > a.finished_ns
                || a.finished_ns > run.elapsed_ns
            {
                issue(location.0, location.1, Reason::AttemptTiming);
            }
            if a.finished_ns >= budget.deadline_ns {
                issue(location.0, location.1, Reason::DeadlineReached);
            }
            prior_finish = a.finished_ns;
            if a.outcome != first {
                issue(location.0, location.1, Reason::MixedOutcomes);
            }
            if let Some(reason) = outcome_reason(a.outcome, expected_red) {
                issue(location.0, location.1, reason);
            }
        }
    }
    for (case, attempts) in by_case {
        for attempt in attempts {
            issue(Some(case), Some(attempt.number), Reason::UnexpectedCase);
        }
    }
}

/// Both arms must execute every frozen case. A retry cannot erase a mismatch.
pub fn review<'a>(plan: &Plan<'_>, baseline: &'a Run<'a>, candidate: &'a Run<'a>) -> Review<'a> {
    let mut issues = Vec::new();
    if valid_plan(plan) {
        check_arm(plan, baseline, Arm::Baseline, &mut issues);
        check_arm(plan, candidate, Arm::Candidate, &mut issues);
    } else {
        issues.push(Issue {
            arm: None,
            case: None,
            attempt: None,
            reason: Reason::InvalidPlan,
        });
    }
    Review { baseline, candidate, issues }
}

// Synthetic witness only. The same comparison observes all arms of this
// integer toy; it does not run or claim to qualify an external product.
fn observe(case: &'static str, expected: &'static str, actual: &'static str) -> Outcome<'static> {
    if actual == expected {
        Outcome::Passed
    } else {
        Outcome::AssertionFailed(Assertion { id: case, expected, actual })
    }
}

const BASELINE: Revision<'static> = Revision {
    commit: "1111111111111111111111111111111111111111",
    tree: "2222222222222222222222222222222222222222",
};
const CANDIDATE: Revision<'static> = Revision {
    commit: "3333333333333333333333333333333333333333",
    tree: "4444444444444444444444444444444444444444",
};
const CONDITIONS: Conditions<'static> = Conditions {
    suite_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    config_sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    budget: Budget { deadline_ns: 100, max_attempts_per_case: 2 },
};
const TRIGGER: &str = "rounding-bulk";
const REGRESSION: &str = "rounding-basic";
const CASES: [Case<'static>; 2] = [
    Case {
        id: TRIGGER,
        kind: CaseKind::Trigger(Assertion { id: TRIGGER, expected: "8", actual: "6" }),
    },
    Case { id: REGRESSION, kind: CaseKind::Regression },
];
const PLAN: Plan<'static> = Plan {
    baseline: BASELINE, candidate: CANDIDATE, conditions: CONDITIONS, cases: &CASES,
};

fn rows(value: &'static str) -> [Attempt<'static>; 2] {
    [
        Attempt {
            case: TRIGGER, number: 1, started_ns: 0, finished_ns: 10,
            outcome: observe(TRIGGER, "8", value),
        },
        Attempt {
            case: REGRESSION, number: 1, started_ns: 10, finished_ns: 20,
            outcome: observe(REGRESSION, "250", "250"),
        },
    ]
}

fn run<'a>(revision: Revision<'a>, attempts: &'a [Attempt<'a>]) -> Run<'a> {
    Run { revision, conditions: CONDITIONS, elapsed_ns: 30, complete: true, attempts }
}

pub fn smoke() -> bool {
    let baseline = rows("6");
    let fixed = rows("8");
    let not_fixed = rows("6");
    let baseline = run(BASELINE, &baseline);
    let fixed = run(CANDIDATE, &fixed);
    let not_fixed = run(CANDIDATE, &not_fixed);
    review(&PLAN, &baseline, &fixed).passed()
        && review(&PLAN, &baseline, &not_fixed).issues()
            == [Issue {
                arm: Some(Arm::Candidate),
                case: Some(TRIGGER.to_owned()),
                attempt: Some(1),
                reason: Reason::ExpectedPass,
            }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_green_and_stable_regression() {
        assert!(smoke());
        let before = rows("6");
        let mut after = rows("8");
        after[1].outcome = observe(REGRESSION, "250", "249");
        let baseline = run(BASELINE, &before);
        let candidate = run(CANDIDATE, &after);
        let result = review(&PLAN, &baseline, &candidate);
        assert_eq!(result.baseline().attempts[0].outcome, before[0].outcome);
        assert_eq!(result.issues()[0].case.as_deref(), Some(REGRESSION));
        assert_eq!(result.issues()[0].reason, Reason::ExpectedPass);
    }

    #[test]
    fn wrong_red_compile_error_skip_timeout_and_green_do_not_reproduce() {
        let after = rows("8");
        let candidate = run(CANDIDATE, &after);
        for (outcome, reason) in [
            (observe(TRIGGER, "8", "5"), Reason::UnexpectedAssertion),
            (Outcome::OtherFailure, Reason::OtherFailure),
            (Outcome::BuildError, Reason::BuildError),
            (Outcome::RunnerError, Reason::RunnerError),
            (Outcome::Skipped, Reason::Skipped),
            (Outcome::TimedOut, Reason::TimedOut),
            (Outcome::Passed, Reason::ExpectedAssertion),
        ] {
            let mut before = rows("6");
            before[0].outcome = outcome;
            let baseline = run(BASELINE, &before);
            let result = review(&PLAN, &baseline, &candidate);
            assert_eq!(result.issues().len(), 1);
            assert_eq!(result.issues()[0].arm, Some(Arm::Baseline));
            assert_eq!(result.issues()[0].reason, reason);
        }
    }

    #[test]
    fn loss_and_duplicate_are_not_successful_coverage() {
        let before = rows("6");
        let after = rows("8");
        let observed = [after[0], after[0]];
        let baseline = run(BASELINE, &before);
        let mut candidate = run(CANDIDATE, &observed);
        candidate.complete = false;
        let result = review(&PLAN, &baseline, &candidate);
        for reason in [Reason::MissingCase, Reason::AttemptOrder, Reason::IncompleteRun] {
            assert!(result.issues().iter().any(|i| i.reason == reason));
        }

        let unexpected = [after[0], after[1], Attempt { case: "extra", ..after[1] }];
        let candidate = run(CANDIDATE, &unexpected);
        assert_eq!(review(&PLAN, &baseline, &candidate).issues()[0].reason, Reason::UnexpectedCase);
    }

    #[test]
    fn retries_do_not_erase_faults_or_pass_after_deadline() {
        let before = rows("6");
        let [first, stable] = rows("8");
        let observed = [
            Attempt { outcome: Outcome::TimedOut, ..first },
            Attempt { number: 2, started_ns: 10, finished_ns: 30, ..first },
            Attempt { number: 3, started_ns: 30, finished_ns: 100, ..first },
            stable,
        ];
        let baseline = run(BASELINE, &before);
        let mut candidate = run(CANDIDATE, &observed);
        candidate.elapsed_ns = 100;
        let result = review(&PLAN, &baseline, &candidate);
        assert_eq!(result.candidate().attempts, observed);
        for reason in [Reason::TimedOut, Reason::MixedOutcomes, Reason::AttemptBudget, Reason::DeadlineReached] {
            assert!(result.issues().iter().any(|i| i.reason == reason));
        }
    }

    #[test]
    fn matches_frozen_revisions_tests_configuration_and_budget() {
        let before = rows("6");
        let after = rows("8");
        let baseline = run(BASELINE, &before);
        let clean = run(CANDIDATE, &after);
        for candidate in [
            Run { conditions: Conditions { suite_sha256: CONDITIONS.config_sha256, ..CONDITIONS }, ..clean },
            Run { conditions: Conditions { config_sha256: CONDITIONS.suite_sha256, ..CONDITIONS }, ..clean },
            Run { conditions: Conditions { budget: Budget { deadline_ns: 101, ..CONDITIONS.budget }, ..CONDITIONS }, ..clean },
        ] {
            assert_eq!(review(&PLAN, &baseline, &candidate).issues()[0].reason, Reason::ConditionsMismatch);
        }
        let stale = Run { revision: BASELINE, ..clean };
        assert_eq!(review(&PLAN, &baseline, &stale).issues()[0].reason, Reason::RevisionMismatch);

        let no_regressions = Plan { cases: &CASES[..1], ..PLAN };
        assert_eq!(review(&no_regressions, &baseline, &clean).issues()[0].reason, Reason::InvalidPlan);
    }
}
