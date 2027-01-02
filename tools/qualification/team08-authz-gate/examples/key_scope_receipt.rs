//! Offline qualification, never linked by Dreaming. No IO beyond fixed receipts.
//! The synthetic equality below stands in for the trusted key verifier; it does
//! not implement product authentication, exchange keys, or call any provider.
use team08_authz_gate::{Decision, Gate, Operation, Scope, State};

const RIGHT: &[u8] = b"local-fixture-A";
const WRONG: &[u8] = b"local-fixture-B";
const PROMPT: &[u8] = b"local-fixture-message";
const REQUEST_ID: &str = "fixture-request-not-for-logs";

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum Status {
    Denied,
    Witness,
}
/// This is the sole audit encoder. ID is a local sequence, NOT user-supplied.
/// No arbitrary strings, gate errors, key/header, or operation payload accepted.
fn record(seq: u32, status: Status) -> String {
    let s = match status {
        Status::Denied => "denied",
        Status::Witness => "witness",
    };
    format!(r#"{{"id":{seq},"status":"{s}"}}"#)
}
#[derive(Copy, Clone)]
enum Target {
    Provider,
    Tool,
}
#[derive(Default, Debug, PartialEq)]
struct Counts {
    provider: u32,
    tool: u32,
}
impl Counts {
    fn observe(&mut self, target: Target) {
        match target {
            Target::Provider => self.provider += 1,
            Target::Tool => self.tool += 1,
        }
    }
}

/// Existing gate is the only dispatch boundary exercised. Its callback is a
/// process-local counter; it cannot perform work. In production, raw auth and
/// scope derivation both belong to trusted adapters, not this fixture.
fn check(
    key: Option<&[u8]>,
    active: Option<&Scope>,
    grant: State,
    target: Target,
    counts: &mut Counts,
) -> Status {
    let expected = Scope::new("project-a", "tab-a", 9).unwrap();
    let tool = match target {
        Target::Provider => "fixture.provider",
        Target::Tool => "fixture.tool",
    };
    let op = Operation::new(tool, PROMPT).unwrap();
    let mut gate = Gate::new();
    gate.register(REQUEST_ID, expected.clone(), op.clone()).unwrap();
    match grant {
        State::EnabledOnce | State::Revoked => {
            gate.decide(REQUEST_ID, &expected, &op, Decision::AllowOnce).unwrap();
            if grant == State::Revoked {
                gate.revoke(REQUEST_ID, &expected).unwrap();
            }
        }
        State::Denied => gate.decide(REQUEST_ID, &expected, &op, Decision::Deny).unwrap(),
        State::Pending => (),
        _ => unreachable!(),
    }
    // Missing, empty and unrecognized credentials fail before any callback.
    // Ordinary equality is used for invented fixture bytes only.
    let outcome = if key != Some(RIGHT) {
        Status::Denied
    } else if let Some(scope) = active {
        match gate.dispatch(REQUEST_ID, scope, &op, |_| counts.observe(target)) {
            Ok(()) => Status::Witness,
            Err(_) => Status::Denied,
        }
    } else {
        Status::Denied
    };
    let after = if outcome == Status::Witness { State::Used } else { grant };
    assert_eq!(gate.state(REQUEST_ID, &expected), after);
    outcome
}

fn matrix() -> Vec<String> {
    let good = Scope::new("project-a", "tab-a", 9).unwrap();
    let project = Scope::new("project-b", "tab-a", 9).unwrap();
    let tab = Scope::new("project-a", "tab-b", 9).unwrap();
    let stale = Scope::new("project-a", "tab-a", 8).unwrap();
    let keys = [None, Some(&[][..]), Some(WRONG), Some(RIGHT)];
    let scopes = [None, Some(&project), Some(&tab), Some(&stale), Some(&good)];
    let mut rows = Vec::new();
    for target in [Target::Provider, Target::Tool] {
        for grant in [State::EnabledOnce, State::Pending, State::Denied, State::Revoked] {
            for key in keys {
                for active in scopes {
                    let mut observed = Counts::default();
                    let expected = if key == Some(RIGHT) && active == Some(&good) && grant == State::EnabledOnce {
                        Status::Witness
                    } else {
                        Status::Denied
                    };
                    let actual = check(key, active, grant, target, &mut observed);
                    assert_eq!(actual, expected);
                    let want = match (expected, target) {
                        (Status::Witness, Target::Provider) => Counts { provider: 1, tool: 0 },
                        (Status::Witness, Target::Tool) => Counts { provider: 0, tool: 1 },
                        (Status::Denied, _) => Counts::default(),
                    };
                    assert_eq!(observed, want);
                    let id = 1 + rows.len() as u32;
                    rows.push(record(id, actual));
                }
            }
        }
    }
    rows
}
fn main() {
    for row in matrix() {
        println!("{row}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_empty_wrong_key_or_scope_yields_no_provider_or_tool_witness() {
        let rows = matrix();
        assert_eq!(rows.len(), 160);
        assert_eq!(rows.iter().filter(|s| s.ends_with(r#","status":"witness"}"#)).count(), 2);
    }
    #[test]
    fn audit_is_exact_record_with_only_internal_id_and_closed_status() {
        let rows = matrix();
        for (i, row) in rows.iter().enumerate() {
            let i = i + 1;
            let expected = if i == 20 || i == 100 { "witness" } else { "denied" };
            assert_eq!(row, &format!(r#"{{"id":{i},"status":"{expected}"}}"#));
            for needle in [RIGHT, WRONG, PROMPT, REQUEST_ID.as_bytes()] {
                assert!(!row.as_bytes().windows(needle.len()).any(|part| part == needle));
            }
        }
    }
}
