//! In-memory fixture for a controlled workflow preview, not a durable journal,
//! proof verifier, provider adapter, or grant. No I/O or retry on observation.
use dreaming_slp::sha256;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    owner: &'static str,
    project: &'static str,
    mission: &'static str,
}

#[derive(Clone, Copy)]
struct Request<'a> {
    scope: Scope,
    revision: u64,
    step: &'a str,
    operation: &'a str,
}

type Pins = BTreeMap<String, String>;
type Graph = BTreeMap<String, BTreeSet<String>>;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Claimed,
    Known(String),
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
enum Reserve {
    Started,
    Replay(State),
}

#[derive(Debug, PartialEq, Eq)]
enum Commit {
    Recorded,
    Replay,
}

struct Row {
    revision: u64,
    step: String,
    pins: Pins,
    state: State,
}

struct Ledger {
    scope: Scope,
    revision: u64,
    graph: Graph,
    // An operation ID is unique across revisions within an owner-scoped run.
    audit: BTreeMap<String, Row>,
    current: BTreeMap<String, String>,
}

fn id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.trim() == s && !s.chars().any(char::is_control)
}

fn digest(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn graph(definitions: &[(&str, &[&str])]) -> Result<Graph> {
    let mut g = Graph::new();
    for (step, parents) in definitions {
        let edges: BTreeSet<String> = parents.iter().map(|p| (*p).to_owned()).collect();
        if !id(step) || edges.len() != parents.len() || g.insert((*step).into(), edges).is_some() {
            return Err("invalid graph");
        }
    }
    if g.is_empty() || g.values().flatten().any(|parent| !g.contains_key(parent)) {
        return Err("invalid graph");
    }
    // A simple frontier scan is enough for the small static fixture.
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    while visited.len() < g.len() {
        let ready: Vec<_> = g
            .iter()
            .filter(|(step, parents)| {
                !visited.contains(step.as_str())
                    && parents.iter().all(|p| visited.contains(p.as_str()))
            })
            .map(|(step, _)| step.as_str())
            .collect();
        if ready.is_empty() {
            return Err("cyclic graph");
        }
        visited.extend(ready);
    }
    Ok(g)
}

impl Ledger {
    fn new(scope: Scope, revision: u64, definitions: &[(&str, &[&str])]) -> Result<Self> {
        if revision == 0
            || ![scope.owner, scope.project, scope.mission]
                .into_iter()
                .all(id)
        {
            return Err("invalid scope or revision");
        }
        Ok(Self {
            scope,
            revision,
            graph: graph(definitions)?,
            current: BTreeMap::new(),
            audit: BTreeMap::new(),
        })
    }

    fn check(&self, r: Request<'_>) -> Result<()> {
        if r.scope != self.scope {
            return Err("foreign scope");
        }
        if r.revision != self.revision {
            return Err("stale revision");
        }
        if !self.graph.contains_key(r.step) || !id(r.operation) {
            return Err("unknown step or invalid operation");
        }
        Ok(())
    }

    fn dependencies(&self, step: &str) -> Result<Pins> {
        self.graph
            .get(step)
            .ok_or("unknown step")?
            .iter()
            .map(|parent| {
                let row = self
                    .current
                    .get(parent)
                    .and_then(|op| self.audit.get(op))
                    .ok_or("dependency not confirmed")?;
                match &row.state {
                    State::Known(artifact) => Ok((parent.clone(), artifact.clone())),
                    State::Claimed | State::Unknown => Err("dependency not confirmed"),
                }
            })
            .collect()
    }

    fn reserve(&mut self, r: Request<'_>, pins: &[(&str, &str)]) -> Result<Reserve> {
        self.check(r)?;
        let mut request_pins = Pins::new();
        for (step, artifact) in pins {
            if !digest(artifact)
                || request_pins
                    .insert((*step).into(), (*artifact).into())
                    .is_some()
            {
                return Err("invalid dependency pins");
            }
        }
        if let Some(prior) = self.audit.get(r.operation) {
            return if prior.revision == r.revision
                && prior.step == r.step
                && prior.pins == request_pins
            {
                Ok(Reserve::Replay(prior.state.clone()))
            } else {
                Err("operation conflict")
            };
        }
        if self.current.contains_key(r.step) {
            return Err("step already has an operation");
        }
        if self.dependencies(r.step)? != request_pins {
            return Err("dependency pins changed");
        }
        self.audit.insert(
            r.operation.into(),
            Row {
                revision: r.revision,
                step: r.step.into(),
                pins: request_pins,
                state: State::Claimed,
            },
        );
        self.current.insert(r.step.into(), r.operation.into());
        Ok(Reserve::Started)
    }

    // Only synthetic host observations used in this fixture are accepted.
    // None models an unknown outcome, not a failure or a successful test.
    fn observe(&mut self, r: Request<'_>, artifact: Option<&str>) -> Result<Commit> {
        self.check(r)?;
        if self.current.get(r.step).map(String::as_str) != Some(r.operation) {
            return Err("operation not claimed");
        }
        let next = match artifact {
            Some(pin) if digest(pin) => State::Known(pin.into()),
            Some(_) => return Err("invalid artifact pin"),
            None => State::Unknown,
        };
        let row = self
            .audit
            .get_mut(r.operation)
            .ok_or("operation not claimed")?;
        if row.state == next {
            return Ok(Commit::Replay);
        }
        if row.state != State::Claimed {
            return Err("terminal observation conflict");
        }
        row.state = next;
        Ok(Commit::Recorded)
    }

    // A new revision starts a fresh frontier; old proof remains audit only.
    // Outstanding claims (including unknown) need reconciliation first.
    fn advance_revision(&mut self, expected: u64, next: u64) -> Result<()> {
        if self.revision != expected || expected.checked_add(1) != Some(next) {
            return Err("stale revision");
        }
        if self
            .current
            .values()
            .any(|operation| !matches!(&self.audit[operation].state, State::Known(_)))
        {
            return Err("unreconciled operation");
        }
        self.revision = next;
        self.current.clear();
        Ok(())
    }
}

const SCOPE: Scope = Scope {
    owner: "owner",
    project: "fixture-project",
    mission: "fixture-mission",
};
const STEPS: &[(&str, &[&str])] = &[("root", &[]), ("dependent", &["root"])];
fn request(step: &'static str, operation: &'static str, revision: u64) -> Request<'static> {
    Request {
        scope: SCOPE,
        revision,
        step,
        operation,
    }
}

fn expect<T: PartialEq>(actual: T, want: T) -> Result<()> {
    if actual == want {
        Ok(())
    } else {
        Err("unexpected checkpoint result")
    }
}

/// Only assertion labels and fixture limits enter the aggregate report.
pub(super) fn controlled_preview() -> Result<Value> {
    let mut known = Ledger::new(SCOPE, 1, STEPS)?;
    let r = request("root", "op-a", 1);
    let child = request("dependent", "op-b", 1);
    let artifact = sha256(b"fixture A");
    expect(known.reserve(child, &[]), Err("dependency not confirmed"))?;
    expect(known.reserve(r, &[]), Ok(Reserve::Started))?;
    expect(known.reserve(r, &[]), Ok(Reserve::Replay(State::Claimed)))?;
    expect(known.observe(r, Some(&artifact)), Ok(Commit::Recorded))?;
    expect(known.observe(r, Some(&artifact)), Ok(Commit::Replay))?;
    expect(
        known.reserve(child, &[("root", &sha256(b"not A"))]),
        Err("dependency pins changed"),
    )?;
    expect(
        known.reserve(child, &[("root", &artifact)]),
        Ok(Reserve::Started),
    )?;
    expect(
        known.observe(child, Some(&sha256(b"fixture B"))),
        Ok(Commit::Recorded),
    )?;
    known.advance_revision(1, 2)?;
    expect(known.observe(r, Some(&artifact)), Err("stale revision"))?;
    expect(
        known.reserve(request("dependent", "op-c", 2), &[("root", &artifact)]),
        Err("dependency not confirmed"),
    )?;
    expect(known.audit.len(), 2)?;

    let mut unknown = Ledger::new(SCOPE, 1, STEPS)?;
    expect(unknown.reserve(r, &[]), Ok(Reserve::Started))?;
    expect(unknown.observe(r, None), Ok(Commit::Recorded))?;
    expect(unknown.reserve(r, &[]), Ok(Reserve::Replay(State::Unknown)))?;
    expect(
        unknown.reserve(request("root", "new-op", 1), &[]),
        Err("step already has an operation"),
    )?;
    expect(
        unknown.advance_revision(1, 2),
        Err("unreconciled operation"),
    )?;
    Ok(json!({
        "status": "fixture_only",
        "checkpoint": "in_memory_v1",
        "dependency": "exact_pin_required",
        "known": "same_operation_replays_receipt",
        "old_revision": "refused_audit_preserved",
        "unknown": "quarantined_no_auto_redrive"
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_or_cyclic_graph_cannot_claim_work() {
        let invalid: &[&[(&str, &[&str])]] = &[
            &[],
            &[("a", &["missing"])],
            &[("a", &[]), ("a", &[])],
            &[("a", &["a", "a"])],
            &[("a", &["b"]), ("b", &["a"])],
        ];
        for defs in invalid {
            assert!(Ledger::new(SCOPE, 1, defs).is_err());
        }
        assert!(Ledger::new(SCOPE, 0, STEPS).is_err());
    }

    #[test]
    fn ready_requires_exact_full_dependency_vector() {
        let mut ledger =
            Ledger::new(SCOPE, 1, &[("a", &[]), ("b", &[]), ("c", &["a", "b"])]).unwrap();
        let a = request("a", "first", 1);
        let b = request("b", "second", 1);
        let c = request("c", "child", 1);
        let x = sha256(b"x");
        let y = sha256(b"y");
        ledger.reserve(a, &[]).unwrap();
        ledger.observe(a, Some(&x)).unwrap();
        assert_eq!(
            ledger.reserve(c, &[("a", &x)]),
            Err("dependency not confirmed")
        );
        ledger.reserve(b, &[]).unwrap();
        ledger.observe(b, Some(&y)).unwrap();
        assert_eq!(
            ledger.reserve(c, &[("a", &x)]),
            Err("dependency pins changed")
        );
        assert_eq!(
            ledger.reserve(c, &[("a", &x), ("b", &y), ("b", &y)]),
            Err("invalid dependency pins")
        );
        assert_eq!(
            ledger.reserve(c, &[("a", &y), ("b", &x)]),
            Err("dependency pins changed")
        );
        assert_eq!(
            ledger.reserve(c, &[("a", &x), ("b", &y)]),
            Ok(Reserve::Started)
        );
        assert_eq!(
            ledger.reserve(c, &[("b", &y), ("a", &x)]),
            Ok(Reserve::Replay(State::Claimed))
        );
        assert_eq!(
            ledger.reserve(c, &[("b", &x), ("a", &y)]),
            Err("operation conflict")
        );
    }

    #[test]
    fn exact_operation_scope_and_immutable_terminal_receipt() {
        let mut ledger = Ledger::new(SCOPE, 1, STEPS).unwrap();
        let r = request("root", "lock", 1);
        let artifact = sha256(b"x");
        let mut other = r;
        other.scope.owner = "stranger";
        assert_eq!(ledger.reserve(other, &[]), Err("foreign scope"));
        assert_eq!(
            ledger.observe(r, Some(&artifact)),
            Err("operation not claimed")
        );
        ledger.reserve(r, &[]).unwrap();
        assert_eq!(
            ledger.reserve(request("dependent", "lock", 1), &[]),
            Err("operation conflict")
        );
        assert_eq!(
            ledger.observe(r, Some("not a digest")),
            Err("invalid artifact pin")
        );
        assert_eq!(ledger.observe(r, Some(&artifact)), Ok(Commit::Recorded));
        assert_eq!(
            ledger.observe(r, None),
            Err("terminal observation conflict")
        );
        assert_eq!(
            ledger.reserve(r, &[]),
            Ok(Reserve::Replay(State::Known(artifact.clone())))
        );
        ledger.advance_revision(1, 2).unwrap();
        assert_eq!(ledger.reserve(r, &[]), Err("stale revision"));
        assert_eq!(
            ledger.reserve(request("root", "lock", 2), &[]),
            Err("operation conflict")
        );
        assert_eq!(ledger.audit["lock"].state, State::Known(artifact));
    }

    #[test]
    fn unknown_is_quarantined_not_a_startable_slot() {
        let mut ledger = Ledger::new(SCOPE, 1, STEPS).unwrap();
        let r = request("root", "uncertain", 1);
        ledger.reserve(r, &[]).unwrap();
        assert_eq!(ledger.advance_revision(1, 2), Err("unreconciled operation"));
        ledger.observe(r, None).unwrap();
        assert_eq!(ledger.observe(r, None), Ok(Commit::Replay));
        assert_eq!(
            ledger.observe(r, Some(&sha256(b"late"))),
            Err("terminal observation conflict")
        );
        assert_eq!(
            ledger.reserve(request("dependent", "child", 1), &[]),
            Err("dependency not confirmed")
        );
        assert_eq!(ledger.reserve(r, &[]), Ok(Reserve::Replay(State::Unknown)));
        assert_eq!(
            ledger.reserve(request("root", "retry", 1), &[]),
            Err("step already has an operation")
        );
        assert_eq!(ledger.advance_revision(1, 2), Err("unreconciled operation"));
    }

    #[test]
    fn controlled_preview_is_non_qualifying() {
        let preview = controlled_preview().unwrap();
        assert_eq!(preview["status"], "fixture_only");
        assert_eq!(preview["unknown"], "quarantined_no_auto_redrive");
    }
}
