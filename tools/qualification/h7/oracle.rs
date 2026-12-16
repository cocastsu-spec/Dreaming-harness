//! Public synthetic exemplars for the H7 held-out oracle protocol, not the holdout.
//! No filesystem access, real candidate execution, authentication or native claim.
//! A future private runner must establish author/runner custody before using an
//! observation. The labels and identities below are fixture data, not attestations.
//!
//! Frozen fixture rubric (lot-totals:v1): add every lot with the same ID, retain
//! zero totals, order by ID, and compare the complete typed output exactly.
//! The independent expected rows are literal values, not candidate-generated.
//! Judge only same-subject, independent observations. No result is Unobserved;
//! agreement Supports, disagreement Contradicts, both Conflict. Duplicates are
//! not independent evidence. All three cases must be Supported, with no
//! duplicate observations on the exact key. An actual held-out suite, including
//! its expectations and runner pin, would be registered and stored separately.

use std::collections::{BTreeMap, BTreeSet};

type Rows = Vec<(char, u16)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Subject {
    base: &'static str,
    commit: &'static str,
    tree: &'static str,
    inputs: [&'static str; 2],
    generation: u64,
    suite: &'static str,
    runner: &'static str,
}

const GOOD: Subject = Subject {
    base: "fixture-base",
    commit: "good-commit",
    tree: "good-tree",
    inputs: ["input-left", "input-right"],
    generation: 1,
    suite: "lot-totals:v1",
    runner: "fixture-runner:v1",
};

const BAD: Subject = Subject {
    commit: "bad-commit",
    tree: "bad-tree",
    ..GOOD
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaseId {
    Empty,
    Distinct,
    Repeated,
}

struct Case {
    id: CaseId,
    input: &'static [(char, u16)],
    expected: &'static [(char, u16)],
}

const CASES: [Case; 3] = [
    Case {
        id: CaseId::Empty,
        input: &[],
        expected: &[],
    },
    Case {
        id: CaseId::Distinct,
        input: &[('b', 0), ('a', 2)],
        expected: &[('a', 2), ('b', 0)],
    },
    Case {
        id: CaseId::Repeated,
        input: &[('x', 5), ('b', 0), ('x', 2)],
        expected: &[('b', 0), ('x', 7)],
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Provenance {
    IndependentFixture,
    CandidateReport,
}

#[derive(Clone, Debug)]
enum Outcome {
    Returned(Rows),
    NoObservation,
}

#[derive(Clone, Debug)]
struct Observation {
    subject: Subject,
    case: CaseId,
    run: u64,
    provenance: Provenance,
    outcome: Outcome,
}

#[derive(Debug, PartialEq, Eq)]
enum Finding {
    Supported,
    Contradicted,
    Conflicting,
    Unobserved,
}

#[derive(Debug, PartialEq, Eq)]
struct Assessment {
    finding: Finding,
    duplicate: bool,
}

fn assess(subject: Subject, case: &Case, observations: &[Observation]) -> Assessment {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    let applicable = |o: &&Observation| {
        o.subject == subject && o.case == case.id && o.provenance == Provenance::IndependentFixture
    };
    for o in observations.iter().filter(applicable) {
        if !seen.insert(o.run) {
            duplicates.insert(o.run);
        }
    }

    let mut supports = false;
    let mut contradicts = false;
    for o in observations.iter().filter(applicable) {
        if duplicates.contains(&o.run) {
            continue;
        }
        if let Outcome::Returned(ref rows) = o.outcome {
            if rows.as_slice() == case.expected {
                supports = true;
            } else {
                contradicts = true;
            }
        }
    }
    Assessment {
        finding: match (supports, contradicts) {
            (true, true) => Finding::Conflicting,
            (true, false) => Finding::Supported,
            (false, true) => Finding::Contradicted,
            (false, false) => Finding::Unobserved,
        },
        duplicate: !duplicates.is_empty(),
    }
}

fn qualifies(subject: Subject, observations: &[Observation]) -> bool {
    CASES.iter().all(|case| {
        assess(subject, case, observations)
            == Assessment {
                finding: Finding::Supported,
                duplicate: false,
            }
    })
}

#[derive(Clone, Copy)]
enum SyntheticProgram {
    SumLots,
    KeepLastLot,
}

fn evaluate_fixture(program: SyntheticProgram, input: &[(char, u16)]) -> Rows {
    let mut lots = BTreeMap::new();
    for &(id, quantity) in input {
        match program {
            SyntheticProgram::SumLots => *lots.entry(id).or_insert(0) += quantity,
            SyntheticProgram::KeepLastLot => {
                lots.insert(id, quantity);
            }
        }
    }
    lots.into_iter().collect()
}

fn fixture_batch(subject: Subject, program: SyntheticProgram) -> Vec<Observation> {
    CASES
        .iter()
        .map(|case| Observation {
            subject,
            case: case.id,
            run: 1,
            provenance: Provenance::IndependentFixture,
            outcome: Outcome::Returned(evaluate_fixture(program, case.input)),
        })
        .collect()
}

fn structurally_valid(rows: &[(char, u16)]) -> bool {
    rows.iter().all(|(id, _)| id.is_ascii_lowercase())
        && rows.windows(2).all(|pair| pair[0].0 < pair[1].0)
}

/// Deterministic public fixture smoke, not evidence of a native/hidden run.
pub fn smoke() -> bool {
    let good = fixture_batch(GOOD, SyntheticProgram::SumLots);
    let bad = fixture_batch(BAD, SyntheticProgram::KeepLastLot);
    let well_formed = good
        .iter()
        .chain(&bad)
        .all(|o| matches!(&o.outcome, Outcome::Returned(rows) if structurally_valid(rows)));
    let mut stale = good[2].clone();
    stale.subject = BAD;
    let mut conflicting = bad[2].clone();
    conflicting.subject = GOOD;
    conflicting.run = 2;
    let mut reported = good[2].clone();
    reported.provenance = Provenance::CandidateReport;
    let mut absent = reported.clone();
    absent.provenance = Provenance::IndependentFixture;
    absent.outcome = Outcome::NoObservation;

    well_formed
        && qualifies(GOOD, &good)
        && !qualifies(BAD, &bad)
        && assess(BAD, &CASES[2], &bad).finding == Finding::Contradicted
        && assess(GOOD, &CASES[2], &[stale, reported, absent]).finding == Finding::Unobserved
        && assess(GOOD, &CASES[2], &[good[2].clone(), conflicting]).finding == Finding::Conflicting
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_expectations_separate_semantics_from_structure() {
        assert!(smoke());
        let bad = fixture_batch(BAD, SyntheticProgram::KeepLastLot);
        assert_eq!(assess(BAD, &CASES[0], &bad).finding, Finding::Supported);
        assert_eq!(assess(BAD, &CASES[1], &bad).finding, Finding::Supported);
        assert_eq!(assess(BAD, &CASES[2], &bad).finding, Finding::Contradicted);
    }

    #[test]
    fn every_subject_component_must_match_not_just_commit_or_literal() {
        let good = fixture_batch(GOOD, SyntheticProgram::SumLots);
        for subject in [
            Subject { base: "other-base", ..GOOD },
            Subject { commit: "new-commit", ..GOOD },
            Subject { tree: "changed-tree", ..GOOD },
            Subject { inputs: ["input-right", "input-left"], ..GOOD },
            Subject { generation: 2, ..GOOD },
            Subject { suite: "lot-totals:v2", ..GOOD },
            Subject { runner: "fixture-runner:v2", ..GOOD },
        ] {
            assert_eq!(assess(subject, &CASES[2], &good).finding, Finding::Unobserved);
            assert!(!qualifies(subject, &good));
        }
    }

    #[test]
    fn contradictory_observations_block_in_both_orders() {
        let mut observations = fixture_batch(GOOD, SyntheticProgram::SumLots);
        let mut wrong = fixture_batch(GOOD, SyntheticProgram::KeepLastLot).remove(2);
        wrong.run = 2;
        observations.push(wrong);
        assert_eq!(assess(GOOD, &CASES[2], &observations).finding, Finding::Conflicting);
        assert!(!qualifies(GOOD, &observations));
        observations.reverse();
        assert_eq!(assess(GOOD, &CASES[2], &observations).finding, Finding::Conflicting);
        assert!(!qualifies(GOOD, &observations));
    }

    #[test]
    fn missing_and_duplicate_rows_cannot_complete_the_rubric() {
        let mut observations = fixture_batch(GOOD, SyntheticProgram::SumLots);
        let original = observations.pop().unwrap();
        assert_eq!(assess(GOOD, &CASES[2], &observations).finding, Finding::Unobserved);
        assert!(!qualifies(GOOD, &observations));
        observations.push(original.clone());
        observations.push(original.clone());
        assert_eq!(
            assess(GOOD, &CASES[2], &observations),
            Assessment { finding: Finding::Unobserved, duplicate: true }
        );
        assert!(!qualifies(GOOD, &observations));
        let mut distinct_run = original;
        distinct_run.run = 2;
        observations.push(distinct_run);
        assert_eq!(
            assess(GOOD, &CASES[2], &observations),
            Assessment { finding: Finding::Supported, duplicate: true }
        );
        assert!(!qualifies(GOOD, &observations));
    }

    #[test]
    fn a_green_report_does_not_override_an_observed_failure() {
        let mut observations = fixture_batch(BAD, SyntheticProgram::KeepLastLot);
        let mut green = fixture_batch(BAD, SyntheticProgram::SumLots).remove(2);
        green.run = 2;
        green.provenance = Provenance::CandidateReport;
        observations.push(green);
        assert_eq!(assess(BAD, &CASES[2], &observations).finding, Finding::Contradicted);
    }
}
