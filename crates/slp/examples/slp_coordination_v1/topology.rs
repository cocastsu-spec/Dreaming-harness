//! Illustrative admission rule for a direct editor plus at most one Peer.
//! No grant, scheduler, provider spend or measurement is inferred here.
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Request {
    #[default]
    Direct,
    OnePeer,
    Fanout,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Contribution {
    IndependentRead,
    IsolatedWrite,
    OverlappingWrite,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    Direct,
    OnePeer,
    Deny(Denial),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Denial {
    FanoutNotQualified,
    MissingGrantOrJoin,
    NotSeparable,
    AlreadyClaimed,
    Budget,
}

/// Unitless fixture caps. These are neither time samples nor cost receipts.
#[derive(Clone, Copy)]
struct Allowance {
    ticks: u32,
    turns: u32,
    units: u32,
}

impl Allowance {
    fn nonzero(self) -> bool {
        self.ticks > 0 && self.turns > 0 && self.units > 0
    }

    fn remainder(self, part: Self) -> Option<Self> {
        Some(Self {
            ticks: self.ticks.checked_sub(part.ticks)?,
            turns: self.turns.checked_sub(part.turns)?,
            units: self.units.checked_sub(part.units)?,
        })
    }
}

#[derive(Clone, Copy)]
struct Check {
    contribution: Contribution,
    scoped_grant_and_join: bool,
    same_package_claimed: bool,
    available: Allowance,
    owner: Allowance,
    peer: Allowance,
    finish: Allowance,
}

// The request is explicit, not an automatic escalation. A refused opt-in is
// not an implicit direct continuation; dispatch is outside this example.
fn select(request: Request, check: Check) -> Plan {
    match request {
        Request::Direct => return Plan::Direct,
        Request::Fanout => return Plan::Deny(Denial::FanoutNotQualified),
        Request::OnePeer => {}
    }
    if !check.scoped_grant_and_join {
        return Plan::Deny(Denial::MissingGrantOrJoin);
    }
    if let Contribution::None | Contribution::OverlappingWrite = check.contribution {
        return Plan::Deny(Denial::NotSeparable);
    }
    if check.same_package_claimed {
        return Plan::Deny(Denial::AlreadyClaimed);
    }
    if ![check.owner, check.peer, check.finish]
        .into_iter()
        .all(Allowance::nonzero)
        || check
            .available
            .remainder(check.owner)
            .and_then(|left| left.remainder(check.peer))
            .and_then(|left| left.remainder(check.finish))
            .is_none()
    {
        return Plan::Deny(Denial::Budget);
    }
    Plan::OnePeer
}

fn fixture(contribution: Contribution) -> Check {
    Check {
        contribution,
        scoped_grant_and_join: true,
        same_package_claimed: false,
        available: Allowance {
            ticks: 9,
            turns: 3,
            units: 6,
        },
        owner: Allowance {
            ticks: 3,
            turns: 1,
            units: 2,
        },
        peer: Allowance {
            ticks: 5,
            turns: 1,
            units: 3,
        },
        finish: Allowance {
            ticks: 1,
            turns: 1,
            units: 1,
        },
    }
}

pub(super) fn controlled_preview() -> Result<Value, &'static str> {
    let admissible = fixture(Contribution::IndependentRead);
    let isolated = fixture(Contribution::IsolatedWrite);
    let coupled = fixture(Contribution::OverlappingWrite);
    let no_value = fixture(Contribution::None);
    if select(Request::default(), admissible) != Plan::Direct
        || select(Request::OnePeer, admissible) != Plan::OnePeer
        || select(Request::OnePeer, isolated) != Plan::OnePeer
        || select(Request::OnePeer, coupled) != Plan::Deny(Denial::NotSeparable)
        || select(Request::OnePeer, no_value) != Plan::Deny(Denial::NotSeparable)
        || select(Request::Fanout, admissible) != Plan::Deny(Denial::FanoutNotQualified)
    {
        return Err("topology_control");
    }
    Ok(json!({
        "qualification": "controlled_fixture_only",
        "default": "direct",
        "opt_in": "one_scoped_peer",
        "qualifiable_fanout": false,
        "independent_read_and_isolated_write_selection_checked": true,
        "overlap_or_no_contribution_denied": true,
        "peer_work_executed_by_selection": false
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_peer_requires_scope_join_and_no_duplicate_work_package() {
        let mut check = fixture(Contribution::IndependentRead);
        check.scoped_grant_and_join = false;
        assert_eq!(
            select(Request::OnePeer, check),
            Plan::Deny(Denial::MissingGrantOrJoin)
        );
        check.scoped_grant_and_join = true;
        check.same_package_claimed = true;
        assert_eq!(
            select(Request::OnePeer, check),
            Plan::Deny(Denial::AlreadyClaimed)
        );
    }

    #[test]
    fn every_cap_reserves_a_full_finish_before_admitting_the_peer() {
        let check = fixture(Contribution::IndependentRead);
        assert_eq!(select(Request::OnePeer, check), Plan::OnePeer);
        for available in [
            Allowance {
                ticks: 8,
                ..check.available
            },
            Allowance {
                turns: 2,
                ..check.available
            },
            Allowance {
                units: 5,
                ..check.available
            },
        ] {
            assert_eq!(
                select(Request::OnePeer, Check { available, ..check }),
                Plan::Deny(Denial::Budget)
            );
        }
    }

    #[test]
    fn no_zero_finish_or_arithmetic_wrap() {
        let mut check = fixture(Contribution::IndependentRead);
        check.finish.units = 0;
        assert_eq!(select(Request::OnePeer, check), Plan::Deny(Denial::Budget));
        check.finish.units = u32::MAX;
        check.available.units = u32::MAX;
        assert_eq!(select(Request::OnePeer, check), Plan::Deny(Denial::Budget));
    }

    #[test]
    fn direct_is_default_and_fanout_is_not_an_unqualified_fallback() {
        let check = fixture(Contribution::None);
        assert_eq!(select(Request::default(), check), Plan::Direct);
        assert_eq!(
            select(Request::OnePeer, check),
            Plan::Deny(Denial::NotSeparable)
        );
        assert_eq!(
            select(Request::Fanout, check),
            Plan::Deny(Denial::FanoutNotQualified)
        );
    }
}
