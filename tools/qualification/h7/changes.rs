//! In-memory qualification of approved rubric changes. No production authority,
//! persistence, grants, tool execution or cryptographic receipt verification.
//! Role, digest and runner receipt values here are supplied by the test host.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Digest = [u8; 32];
type Id = &'static str;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Owner,
    Reviewer,
    Runner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Err {
    Denied,
    Stale,
    Invalid,
    Duplicate,
}

type Result<T> = std::result::Result<T, Err>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Pin {
    revision: u64,
    digest: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Criterion {
    // Digest represents the complete, canonical criterion and oracle inputs.
    definition: Digest,
    depends_on: BTreeSet<Id>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Spec {
    pin: Pin,
    policy: Digest,
    criteria: BTreeMap<Id, Criterion>,
}

type Edges = BTreeMap<Id, BTreeSet<Id>>;

impl Spec {
    fn reverse(&self) -> Result<Edges> {
        if self.pin.revision == 0
            || self.pin.digest == [0; 32]
            || self.policy == [0; 32]
            || self.criteria.is_empty()
        {
            return Err(Err::Invalid);
        }
        let mut reverse = Edges::new();
        let mut in_degree = BTreeMap::new();
        let mut ready = VecDeque::new();
        for (&id, c) in &self.criteria {
            if id.is_empty() || c.definition == [0; 32] {
                return Err(Err::Invalid);
            }
            reverse.entry(id).or_default();
            for &dep in &c.depends_on {
                if !self.criteria.contains_key(dep) {
                    return Err(Err::Invalid);
                }
                reverse.entry(dep).or_default().insert(id);
            }
            in_degree.insert(id, c.depends_on.len());
            if c.depends_on.is_empty() {
                ready.push_back(id);
            }
        }
        let mut visited = 0;
        while let Some(id) = ready.pop_front() {
            visited += 1;
            for user in &reverse[id] {
                let count = in_degree.get_mut(user).ok_or(Err::Invalid)?;
                *count -= 1;
                if *count == 0 {
                    ready.push_back(user);
                }
            }
        }
        if visited != self.criteria.len() {
            return Err(Err::Invalid);
        }
        Ok(reverse)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Impact {
    changed: BTreeSet<Id>,
    affected: BTreeSet<Id>,
    retired: BTreeSet<Id>,
}

fn impact(before: &Spec, after: &Spec) -> Result<Impact> {
    let mut edges = before.reverse()?;
    for (id, users) in after.reverse()? {
        edges.entry(id).or_default().extend(users);
    }
    let changed: BTreeSet<_> = edges
        .keys()
        .copied()
        .filter(|id| before.policy != after.policy || before.criteria.get(id) != after.criteria.get(id))
        .collect();
    let retired = before
        .criteria
        .keys()
        .copied()
        .filter(|id| !after.criteria.contains_key(id))
        .collect();
    let mut queue: VecDeque<_> = changed.iter().copied().collect();
    let mut affected = changed.clone();
    while let Some(id) = queue.pop_front() {
        for &user in &edges[&id] {
            if affected.insert(user) {
                queue.push_back(user);
            }
        }
    }
    Ok(Impact { changed, affected, retired })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Approval {
    scope: Id,
    prior: Pin,
    next: Spec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Attempt {
    scope: Id,
    basis: Pin,
    criterion: Id,
    candidate: Digest,
    number: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Red,
    Green,
    // A known trial with no trustworthy verdict, e.g. incomplete runner output.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Pending,
    Red,
    Green,
    Flaky,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Revision { from: Pin, to: Pin, impact: Impact },
    Started(Attempt),
    Observed { attempt: Attempt, verdict: Verdict, receipt: Digest },
}

struct Ledger {
    scope: Id,
    spec: Spec,
    events: Vec<Event>,
    sequence: u64,
    pending: BTreeMap<u64, Attempt>,
    receipts: BTreeSet<Digest>,
}

impl Ledger {
    fn new(scope: Id, spec: Spec) -> Result<Self> {
        spec.reverse()?;
        if scope.is_empty() {
            return Err(Err::Invalid);
        }
        Ok(Self { scope, spec, events: Vec::new(), sequence: 0, pending: BTreeMap::new(), receipts: BTreeSet::new() })
    }

    // An owner-pinned proposal in this fixture. It binds the body, not only a
    // claimed digest. It is not a persisted or authenticated approval.
    fn approve(&self, role: Role, proposed: &Spec) -> Result<Approval> {
        if role != Role::Owner {
            return Err(Err::Denied);
        }
        if self.spec.pin.revision.checked_add(1) != Some(proposed.pin.revision)
            || self.spec.pin.digest == proposed.pin.digest
        {
            return Err(Err::Stale);
        }
        if impact(&self.spec, proposed)?.changed.is_empty() {
            return Err(Err::Invalid);
        }
        Ok(Approval { scope: self.scope, prior: self.spec.pin, next: proposed.clone() })
    }

    fn revise(&mut self, role: Role, approval: &Approval, proposed: Spec) -> Result<Impact> {
        if role != Role::Owner {
            return Err(Err::Denied);
        }
        if self.approve(role, &proposed)? != *approval {
            return Err(Err::Stale);
        }
        let diff = impact(&self.spec, &proposed)?;
        self.events.push(Event::Revision { from: self.spec.pin, to: proposed.pin, impact: diff.clone() });
        self.spec = proposed;
        Ok(diff)
    }

    fn begin(&mut self, role: Role, basis: Pin, criterion: Id, candidate: Digest) -> Result<Attempt> {
        if role != Role::Runner {
            return Err(Err::Denied);
        }
        if basis != self.spec.pin {
            return Err(Err::Stale);
        }
        if !self.spec.criteria.contains_key(criterion) || candidate == [0; 32] {
            return Err(Err::Invalid);
        }
        let number = self.sequence.checked_add(1).ok_or(Err::Invalid)?;
        let attempt = Attempt { scope: self.scope, basis, criterion, candidate, number };
        self.sequence = number;
        self.pending.insert(number, attempt);
        self.events.push(Event::Started(attempt));
        Ok(attempt)
    }

    fn observe(&mut self, role: Role, attempt: Attempt, verdict: Verdict, receipt: Digest) -> Result<()> {
        if role != Role::Runner {
            return Err(Err::Denied);
        }
        if receipt == [0; 32] {
            return Err(Err::Invalid);
        }
        if self.pending.get(&attempt.number) != Some(&attempt) {
            return Err(Err::Stale);
        }
        if !self.receipts.insert(receipt) {
            return Err(Err::Duplicate);
        }
        // History also records the late result of a previously launched run.
        // It cannot act as current evidence for the replacement rubric.
        self.pending.remove(&attempt.number);
        self.events.push(Event::Observed { attempt, verdict, receipt });
        Ok(())
    }

    fn current(&self, criterion: Id, candidate: Digest) -> Option<Status> {
        let same_subject = |a: &Attempt| {
            a.basis == self.spec.pin && a.criterion == criterion && a.candidate == candidate
        };
        let current_attempt = self.events.iter().rev().find_map(|event| match event {
            Event::Started(a) if same_subject(a) => Some(a),
            _ => None,
        })?;
        let latest = self.events.iter().rev().find_map(|event| match event {
            Event::Observed { attempt, verdict, .. } if attempt == current_attempt => Some(*verdict),
            _ => None,
        });
        Some(match latest {
            None => Status::Pending,
            Some(Verdict::Unknown) => Status::Unknown,
            Some(Verdict::Red) => Status::Red,
            Some(Verdict::Green) => {
                // A later GREEN on the same subject is an observation, not a
                // license to clear the recorded assertion failure.
                if self.events.iter().any(|event| matches!(
                    event, Event::Observed { attempt, verdict: Verdict::Red, .. }
                    if same_subject(attempt)
                )) {
                    Status::Flaky
                } else {
                    Status::Green
                }
            }
        })
    }
}

fn fixture() -> Spec {
    let rule = |definition, deps: &[Id]| Criterion {
        definition: [definition; 32],
        depends_on: deps.iter().copied().collect(),
    };
    Spec {
        pin: Pin { revision: 1, digest: [1; 32] },
        policy: [8; 32],
        criteria: BTreeMap::from([
            ("compile", rule(2, &[])),
            ("contract", rule(3, &["compile"])),
            ("integrate", rule(4, &["contract", "unrelated"])),
            ("unrelated", rule(5, &[])),
        ]),
    }
}

fn changed(spec: &Spec) -> Spec {
    let mut next = spec.clone();
    next.pin = Pin { revision: 2, digest: [9; 32] };
    next.criteria.get_mut("compile").unwrap().definition = [6; 32];
    next
}

pub fn smoke() -> bool {
    let check = || -> Result<bool> {
        let base = fixture();
        let mut l = Ledger::new("smoke", base.clone())?;
        let candidate = [77; 32];
        let a = l.begin(Role::Runner, base.pin, "compile", candidate)?;
        l.observe(Role::Runner, a, Verdict::Red, [71; 32])?;
        let next = changed(&base);
        let p = l.approve(Role::Owner, &next)?;
        if l.revise(Role::Reviewer, &p, next.clone()) != Err(Err::Denied) {
            return Ok(false);
        }
        let impact = l.revise(Role::Owner, &p, next)?;
        let historical_red = l.events.iter().any(|e| matches!(e, Event::Observed { attempt, verdict: Verdict::Red, .. } if *attempt == a));
        let b = l.begin(Role::Runner, l.spec.pin, "compile", candidate)?;
        l.observe(Role::Runner, b, Verdict::Green, [72; 32])?;
        let c = l.begin(Role::Runner, l.spec.pin, "contract", candidate)?;
        l.observe(Role::Runner, c, Verdict::Unknown, [73; 32])?;
        Ok(historical_red
            && impact.affected == BTreeSet::from(["compile", "contract", "integrate"])
            && l.current("compile", candidate) == Some(Status::Green)
            && l.current("contract", candidate) == Some(Status::Unknown))
    };
    check().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_runs_positive_and_denied_paths() {
        assert!(smoke());
    }

    #[test]
    fn both_graphs_contribute_and_retirement_is_explicit() {
        let before = fixture();
        let mut after = changed(&before);
        after.criteria.remove("compile");
        after.criteria.get_mut("contract").unwrap().depends_on.clear();
        let diff = impact(&before, &after).unwrap();
        assert_eq!(diff.retired, BTreeSet::from(["compile"]));
        assert_eq!(diff.changed, BTreeSet::from(["compile", "contract"]));
        assert_eq!(diff.affected, BTreeSet::from(["compile", "contract", "integrate"]));
    }

    #[test]
    fn invalid_graph_has_no_impacted_subset_or_approval() {
        let before = fixture();
        let ledger = Ledger::new("case", before.clone()).unwrap();
        let mut after = changed(&before);
        let compile = after.criteria.get_mut("compile").unwrap();
        compile.depends_on = BTreeSet::from(["integrate"]);
        assert_eq!(ledger.approve(Role::Owner, &after), Err(Err::Invalid));
        after.criteria.get_mut("compile").unwrap().depends_on = BTreeSet::from(["unknown"]);
        assert_eq!(ledger.approve(Role::Owner, &after), Err(Err::Invalid));
    }

    #[test]
    fn approvals_are_role_scope_body_and_revision_bound() {
        let before = fixture();
        let mut a = Ledger::new("case-a", before.clone()).unwrap();
        let mut b = Ledger::new("case-b", before.clone()).unwrap();
        let next = changed(&before);
        assert_eq!(a.approve(Role::Reviewer, &next), Err(Err::Denied));
        let p = a.approve(Role::Owner, &next).unwrap();
        assert_eq!(b.revise(Role::Owner, &p, next.clone()), Err(Err::Stale));
        let mut substituted = next.clone();
        substituted.criteria.get_mut("contract").unwrap().definition = [12; 32];
        assert_eq!(a.revise(Role::Owner, &p, substituted), Err(Err::Stale));
        assert_eq!(a.spec, before);
        assert!(a.events.is_empty());
        a.revise(Role::Owner, &p, next.clone()).unwrap();
        assert_eq!(a.revise(Role::Owner, &p, next), Err(Err::Stale));
        assert_eq!(a.events.len(), 1);
    }

    #[test]
    fn global_policy_change_cannot_leave_an_unaffected_lane() {
        let before = fixture();
        let mut after = before.clone();
        after.pin = changed(&before).pin;
        after.policy = [66; 32];
        let diff = impact(&before, &after).unwrap();
        assert_eq!(diff.affected, before.criteria.keys().copied().collect());
    }

    #[test]
    fn late_old_green_is_historical_and_red_survives_appended_green() {
        let mut l = Ledger::new("case", fixture()).unwrap();
        let candidate = [91; 32];
        let r = l.begin(Role::Runner, l.spec.pin, "compile", candidate).unwrap();
        l.observe(Role::Runner, r, Verdict::Red, [1; 32]).unwrap();
        let late = l.begin(Role::Runner, l.spec.pin, "compile", candidate).unwrap();
        let c = l.begin(Role::Runner, l.spec.pin, "unrelated", candidate).unwrap();
        l.observe(Role::Runner, c, Verdict::Green, [2; 32]).unwrap();
        let old = l.events.clone();
        let next = changed(&l.spec);
        let approval = l.approve(Role::Owner, &next).unwrap();
        l.revise(Role::Owner, &approval, next).unwrap();
        l.observe(Role::Runner, late, Verdict::Green, [3; 32]).unwrap();
        assert_eq!(l.current("compile", candidate), None);
        assert_eq!(l.current("unrelated", candidate), None); // unaffected is not requalified
        assert_eq!(l.current("compile", [99; 32]), None);
        let g = l.begin(Role::Runner, l.spec.pin, "compile", candidate).unwrap();
        l.observe(Role::Runner, g, Verdict::Green, [4; 32]).unwrap();
        assert_eq!(l.current("compile", candidate), Some(Status::Green));
        assert_eq!(l.events[..old.len()], old);
    }

    #[test]
    fn red_then_green_with_same_subject_remains_flaky() {
        let mut l = Ledger::new("case", fixture()).unwrap();
        let candidate = [91; 32];
        let red = l.begin(Role::Runner, l.spec.pin, "compile", candidate).unwrap();
        l.observe(Role::Runner, red, Verdict::Red, [1; 32]).unwrap();
        assert_eq!(l.current("compile", candidate), Some(Status::Red));
        let green = l.begin(Role::Runner, l.spec.pin, "compile", candidate).unwrap();
        assert_eq!(l.current("compile", candidate), Some(Status::Pending));
        l.observe(Role::Runner, green, Verdict::Green, [2; 32]).unwrap();
        assert_eq!(l.current("compile", candidate), Some(Status::Flaky));
        let fresh_candidate = [92; 32];
        let fresh = l.begin(Role::Runner, l.spec.pin, "compile", fresh_candidate).unwrap();
        l.observe(Role::Runner, fresh, Verdict::Green, [3; 32]).unwrap();
        assert_eq!(l.current("compile", fresh_candidate), Some(Status::Green));
    }

    #[test]
    fn rejected_or_out_of_order_results_do_not_replace_latest() {
        let mut l = Ledger::new("case", fixture()).unwrap();
        let candidate = [91; 32];
        let x = l.begin(Role::Runner, l.spec.pin, "compile", candidate).unwrap();
        let y = l.begin(Role::Runner, l.spec.pin, "compile", candidate).unwrap();
        assert_eq!(l.observe(Role::Reviewer, y, Verdict::Green, [2; 32]), Err(Err::Denied));
        let unrelated = Attempt { criterion: "unrelated", ..y };
        assert_eq!(l.observe(Role::Runner, unrelated, Verdict::Green, [2; 32]), Err(Err::Stale));
        l.observe(Role::Runner, y, Verdict::Red, [2; 32]).unwrap();
        assert_eq!(l.observe(Role::Runner, x, Verdict::Green, [2; 32]), Err(Err::Duplicate));
        l.observe(Role::Runner, x, Verdict::Green, [3; 32]).unwrap();
        assert_eq!(l.current("compile", candidate), Some(Status::Red));
    }
}
