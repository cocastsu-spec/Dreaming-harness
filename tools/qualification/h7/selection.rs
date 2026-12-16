//! H7 test selection and diagnosis over reviewed data. No discovery or test execution.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub id: &'a str,
    pub depends_on: &'a [&'a str],
}

#[derive(Clone, Copy)]
pub struct Case<'a> {
    pub id: &'a str,
    pub depends_on: &'a [&'a str],
    pub mandatory: bool,
}

#[derive(Clone, Copy)]
pub struct Catalog<'a> {
    pub complete: bool,
    pub inputs: &'a [Input<'a>],
    pub cases: &'a [Case<'a>],
}

#[derive(Debug, PartialEq, Eq)]
pub enum NeedsReview<'a> {
    Incomplete,
    InvalidId,
    DuplicateOrDangling(&'a str),
    DependencyCycle,
    RemovedCase(&'a str),
    UnknownChange(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reason<'a> {
    Required,
    CatalogChanged,
    InputPath {
        previous_catalog: bool,
        /// Ordered from the changed input to an input directly used by this case.
        inputs: Vec<&'a str>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Selected<'a> {
    pub case: &'a str,
    pub reason: Reason<'a>,
}

struct Checked<'a> {
    inputs: BTreeMap<&'a str, BTreeSet<&'a str>>,
    consumers: BTreeMap<&'a str, Vec<&'a str>>,
    cases: BTreeMap<&'a str, (bool, BTreeSet<&'a str>)>,
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

fn checked(catalog: Catalog<'_>) -> Result<Checked<'_>, NeedsReview<'_>> {
    if !catalog.complete {
        return Err(NeedsReview::Incomplete);
    }
    let mut inputs = BTreeMap::new();
    let mut consumers = BTreeMap::<_, Vec<_>>::new();
    for node in catalog.inputs {
        if !valid_id(node.id) {
            return Err(NeedsReview::InvalidId);
        }
        let edges: BTreeSet<_> = node.depends_on.iter().copied().collect();
        if edges.len() != node.depends_on.len() || inputs.insert(node.id, edges).is_some() {
            return Err(NeedsReview::DuplicateOrDangling(node.id));
        }
    }
    let mut incoming = BTreeMap::new();
    for (&id, edges) in &inputs {
        incoming.insert(id, edges.len());
        for &edge in edges {
            if !inputs.contains_key(edge) {
                return Err(NeedsReview::DuplicateOrDangling(edge));
            }
            consumers.entry(edge).or_default().push(id);
        }
    }
    let mut queue: VecDeque<_> = incoming
        .iter()
        .filter_map(|(&id, &count)| (count == 0).then_some(id))
        .collect();
    let mut visited = 0;
    while let Some(id) = queue.pop_front() {
        visited += 1;
        for consumer in consumers.get(id).into_iter().flatten() {
            let count = incoming.get_mut(consumer).expect("validated input");
            *count -= 1;
            if *count == 0 {
                queue.push_back(consumer);
            }
        }
    }
    if visited != inputs.len() {
        return Err(NeedsReview::DependencyCycle);
    }
    let mut cases = BTreeMap::new();
    for case in catalog.cases {
        if !valid_id(case.id) {
            return Err(NeedsReview::InvalidId);
        }
        let edges: BTreeSet<_> = case.depends_on.iter().copied().collect();
        if edges.len() != case.depends_on.len()
            || edges.iter().any(|id| !inputs.contains_key(id))
            || (edges.is_empty() && !case.mandatory)
            || cases.insert(case.id, (case.mandatory, edges)).is_some()
        {
            return Err(NeedsReview::DuplicateOrDangling(case.id));
        }
    }
    Ok(Checked { inputs, consumers, cases })
}

fn impact<'a>(
    catalog: &Checked<'a>,
    changed: &BTreeSet<&'a str>,
) -> BTreeMap<&'a str, Option<&'a str>> {
    let mut predecessor = BTreeMap::new();
    let mut queue = VecDeque::new();
    for &root in changed {
        if catalog.inputs.contains_key(root) {
            queue.push_back(root);
            predecessor.insert(root, None);
        }
    }
    while let Some(id) = queue.pop_front() {
        for &consumer in catalog.consumers.get(id).into_iter().flatten() {
            if let std::collections::btree_map::Entry::Vacant(entry) = predecessor.entry(consumer) {
                entry.insert(Some(id));
                queue.push_back(consumer);
            }
        }
    }
    predecessor
}

fn explain<'a>(
    edges: &BTreeSet<&'a str>,
    predecessors: &BTreeMap<&'a str, Option<&'a str>>,
    previous_catalog: bool,
) -> Option<Reason<'a>> {
    let &input = edges.iter().find(|id| predecessors.contains_key(*id))?;
    let mut inputs = vec![input];
    let mut node = input;
    while let Some(parent) = predecessors[node] {
        node = parent;
        inputs.push(node);
    }
    inputs.reverse();
    Some(Reason::InputPath { previous_catalog, inputs })
}

/// No unknown impact becomes an empty successful plan. The caller must establish
/// catalog completeness and the exhaustive changed-input list independently.
/// Err means review (or approved broader selection), not permission to run.
pub fn select<'a>(
    before: Catalog<'a>,
    after: Catalog<'a>,
    changed: &[&'a str],
) -> Result<Vec<Selected<'a>>, NeedsReview<'a>> {
    let before = checked(before)?;
    let after = checked(after)?;
    if let Some(&id) = before.cases.keys().find(|id| !after.cases.contains_key(*id)) {
        return Err(NeedsReview::RemovedCase(id));
    }
    let mut changes = BTreeSet::new();
    for &id in changed {
        if !before.inputs.contains_key(id) && !after.inputs.contains_key(id) {
            return Err(NeedsReview::UnknownChange(id));
        }
        changes.insert(id);
    }
    for &id in before.inputs.keys().chain(after.inputs.keys()) {
        if before.inputs.get(id) != after.inputs.get(id) {
            changes.insert(id);
        }
    }
    let old_impact = impact(&before, &changes);
    let new_impact = impact(&after, &changes);
    Ok(after.cases.iter().filter_map(|(&case, current)| {
        let previous = before.cases.get(case);
        let reason = if current.0 {
            Reason::Required
        } else if previous != Some(current) {
            Reason::CatalogChanged
        } else {
            explain(&current.1, &new_impact, false)
                .or_else(|| explain(&current.1, &old_impact, true))?
        };
        Some(Selected { case, reason })
    }).collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    AssertionFailed,
    Pass,
    Skipped,
    Blocked,
    RunnerError,
}

pub struct Attempt<'a> {
    /// Caller-bound identity of case, source, oracle, fixture and run conditions.
    pub context: &'a str,
    /// One-based, continuous order in the approved diagnostic series.
    pub number: usize,
    pub observation: Observation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Diagnosis {
    NoMatch,
    NotRun,
    InvalidEvidence,
    Skipped,
    Blocked,
    RunnerError,
    Failed,
    Flaky,
    Passed,
}

/// NoMatch is for an independently completed lookup, not an unavailable catalog.
/// Retries are observations only; no allowance or approval is implied here.
pub fn diagnose(expected_context: Option<&str>, attempts: &[Attempt<'_>]) -> Diagnosis {
    use Diagnosis::*;
    let Some(expected) = expected_context else {
        return if attempts.is_empty() { NoMatch } else { InvalidEvidence };
    };
    if !valid_id(expected) || attempts.iter().enumerate().any(|(i, attempt)| {
        attempt.context != expected || attempt.number != i + 1
    }) {
        return InvalidEvidence;
    }
    let Some(last) = attempts.last() else { return NotRun; };
    // Only comparable assertion failures can precede a diagnostic retry.
    if attempts[..attempts.len() - 1].iter().any(|a| a.observation != Observation::AssertionFailed) {
        return InvalidEvidence;
    }
    match last.observation {
        Observation::AssertionFailed => Failed,
        Observation::Pass if attempts.len() > 1 => Flaky,
        Observation::Pass => Passed,
        Observation::Skipped if attempts.len() == 1 => Skipped,
        Observation::Skipped | Observation::Blocked => Blocked,
        Observation::RunnerError => RunnerError,
    }
}

const INPUTS: &[Input<'_>] = &[
    Input { id: "shared", depends_on: &[] },
    Input { id: "member", depends_on: &["shared"] },
    Input { id: "unrelated", depends_on: &[] },
];
const CASES: &[Case<'_>] = &[
    Case { id: "member:test", depends_on: &["member"], mandatory: false },
];
const EXAMPLE: Catalog<'_> = Catalog { complete: true, inputs: INPUTS, cases: CASES };

pub fn smoke() -> bool {
    let failed = Attempt { context: "member:fixture", number: 1, observation: Observation::AssertionFailed };
    let passed = Attempt { context: "member:fixture", number: 2, observation: Observation::Pass };
    let out = select(EXAMPLE, EXAMPLE, &["shared"]);
    out == Ok(vec![Selected { case: "member:test", reason: Reason::InputPath {
        previous_catalog: false, inputs: vec!["shared", "member"],
    }}])
        && select(EXAMPLE, EXAMPLE, &["unknown"]) == Err(NeedsReview::UnknownChange("unknown"))
        && diagnose(Some("member:fixture"), &[]) == Diagnosis::NotRun
        && diagnose(Some("member:fixture"), &[failed, passed]) == Diagnosis::Flaky
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_and_flake_smoke() { assert!(smoke()); }

    #[test]
    fn empty_impact_is_distinct_from_unknown() {
        assert_eq!(select(EXAMPLE, EXAMPLE, &["unrelated"]), Ok(vec![]));
        assert_eq!(select(EXAMPLE, Catalog { complete: false, ..EXAMPLE }, &[]),
            Err(NeedsReview::Incomplete));
        assert_eq!(diagnose(None, &[]), Diagnosis::NoMatch);
        assert_eq!(diagnose(Some("x"), &[]), Diagnosis::NotRun);
    }

    #[test]
    fn removed_input_or_edge_cannot_hide_an_affected_case() {
        let after = Catalog { inputs: &[
            Input { id: "member", depends_on: &[] },
            Input { id: "unrelated", depends_on: &[] },
        ], ..EXAMPLE };
        assert_eq!(select(EXAMPLE, after, &["shared"]), Ok(vec![Selected {
            case: "member:test", reason: Reason::InputPath {
                previous_catalog: false, inputs: vec!["member"],
            },
        }]));
        assert_eq!(select(EXAMPLE, Catalog { cases: &[], ..EXAMPLE }, &[]),
            Err(NeedsReview::RemovedCase("member:test")));
    }

    #[test]
    fn bad_graph_never_selects_nothing_successfully() {
        let dangling = Catalog { inputs: &[Input { id: "member", depends_on: &["missing"] }], ..EXAMPLE };
        assert_eq!(select(EXAMPLE, dangling, &[]), Err(NeedsReview::DuplicateOrDangling("missing")));
        let cycle = Catalog { inputs: &[Input { id: "member", depends_on: &["member"] }], ..EXAMPLE };
        assert_eq!(select(EXAMPLE, cycle, &[]), Err(NeedsReview::DependencyCycle));
        let repeated = Catalog { cases: &[CASES[0], CASES[0]], ..EXAMPLE };
        assert_eq!(select(EXAMPLE, repeated, &[]), Err(NeedsReview::DuplicateOrDangling("member:test")));
    }

    #[test]
    fn diagnosis_separates_outcomes_and_checks_context_and_attempt_order() {
        let case = |number, observation| Attempt { context: "x", number, observation };
        for (observation, expected) in [
            (Observation::Pass, Diagnosis::Passed),
            (Observation::AssertionFailed, Diagnosis::Failed),
            (Observation::Skipped, Diagnosis::Skipped),
            (Observation::Blocked, Diagnosis::Blocked),
            (Observation::RunnerError, Diagnosis::RunnerError),
        ] {
            assert_eq!(diagnose(Some("x"), &[case(1, observation)]), expected);
        }
        assert_eq!(diagnose(Some("other"), &[case(1, Observation::Pass)]), Diagnosis::InvalidEvidence);
        assert_eq!(diagnose(Some("x"), &[case(2, Observation::Pass)]), Diagnosis::InvalidEvidence);
        assert_eq!(diagnose(Some("x"), &[case(1, Observation::RunnerError), case(2, Observation::Pass)]),
            Diagnosis::InvalidEvidence);
    }
}
