//! In-memory admission model for the controlled coordination example only.
//! No persistence, native provider, grant broker, scheduler, or process monitor.
//! Each admission holds one fixture slot and one named worktree until an exact
//! fixture settlement. Spending is measured in synthetic units, not billing.
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct ExecutionKey {
    pub mission: String,
    pub generation: u64,
    pub execution: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AdmissionError {
    Invalid,
    UnknownMission,
    Stale,
    Stopped,
    Conflict,
    Capacity,
    Budget,
    UnknownExecution,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Admit {
    Admitted,
    /// Already recorded, never a signal to execute again.
    Replay,
}

/// A fixture supplies synthetic observations. In a real host, a terminal
/// result or proof of no send and independently verified release would be
/// separate observations; an interrupt acknowledgment is not either proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FixtureOutcome {
    Unknown,
    CompletedAndReleased,
    FailedAndReleased,
    NeverSentAndReleased,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Settlement {
    Quarantined,
    /// The current fixture result may be applied; capacity was released.
    Applied,
    /// Capacity was released, but no result may be applied.
    Released,
    Replay,
}

#[derive(Clone, Copy)]
struct Mission {
    generation: u64,
    stopped: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Held,
    Unknown,
    Settled(FixtureOutcome),
}

struct Execution {
    worktree: String,
    cost: u64,
    status: Status,
}

pub(crate) struct Admission {
    slots: usize,
    remaining: u64,
    missions: BTreeMap<String, Mission>,
    executions: BTreeMap<ExecutionKey, Execution>,
}

impl Admission {
    pub(crate) fn new(slots: usize, max_cost: u64) -> Result<Self, AdmissionError> {
        if slots == 0 || max_cost == 0 {
            return Err(AdmissionError::Invalid);
        }
        Ok(Self {
            slots,
            remaining: max_cost,
            missions: BTreeMap::new(),
            executions: BTreeMap::new(),
        })
    }

    /// One immutable generation per fixture mission. A stopped identity
    /// cannot be silently reopened by registering it again.
    pub(crate) fn register(
        &mut self,
        mission: &str,
        generation: u64,
    ) -> Result<(), AdmissionError> {
        if !valid(mission) || generation == 0 {
            return Err(AdmissionError::Invalid);
        }
        if self.missions.contains_key(mission) {
            return self.require_open(mission, generation);
        }
        self.missions.insert(
            mission.to_owned(),
            Mission {
                generation,
                stopped: false,
            },
        );
        Ok(())
    }

    pub(crate) fn admit(
        &mut self,
        key: ExecutionKey,
        worktree: &str,
        cost: u64,
    ) -> Result<Admit, AdmissionError> {
        if !valid(&key.execution) || !valid(worktree) || cost == 0 {
            return Err(AdmissionError::Invalid);
        }
        self.require_open(&key.mission, key.generation)?;
        if let Some(previous) = self.executions.get(&key) {
            return if previous.worktree == worktree && previous.cost == cost {
                Ok(Admit::Replay)
            } else {
                Err(AdmissionError::Conflict)
            };
        }
        let next = self
            .remaining
            .checked_sub(cost)
            .ok_or(AdmissionError::Budget)?;
        if self.in_flight() >= self.slots
            || self
                .executions
                .values()
                .any(|e| e.holds_slot() && e.worktree == worktree)
        {
            return Err(AdmissionError::Capacity);
        }
        self.executions.insert(
            key,
            Execution {
                worktree: worktree.to_owned(),
                cost,
                status: Status::Held,
            },
        );
        self.remaining = next;
        Ok(Admit::Admitted)
    }

    /// A fence, not a release. The exact held/unknown rows remain chargeable.
    pub(crate) fn stop(&mut self, mission: &str, generation: u64) -> Result<(), AdmissionError> {
        let state = self
            .missions
            .get_mut(mission)
            .ok_or(AdmissionError::UnknownMission)?;
        if state.generation != generation {
            return Err(AdmissionError::Stale);
        }
        state.stopped = true;
        Ok(())
    }

    pub(crate) fn observe(
        &mut self,
        key: &ExecutionKey,
        outcome: FixtureOutcome,
    ) -> Result<Settlement, AdmissionError> {
        let stopped = self.current(&key.mission, key.generation)?.stopped;
        let entry = self
            .executions
            .get_mut(key)
            .ok_or(AdmissionError::UnknownExecution)?;
        match entry.status {
            Status::Settled(previous) => {
                return if previous == outcome {
                    Ok(Settlement::Replay)
                } else {
                    Err(AdmissionError::Conflict)
                };
            }
            Status::Unknown if outcome == FixtureOutcome::Unknown => {
                return Ok(Settlement::Replay);
            }
            _ => {}
        }
        if outcome == FixtureOutcome::Unknown {
            entry.status = Status::Unknown;
            return Ok(Settlement::Quarantined);
        }
        let applies = !stopped
            && entry.status == Status::Held
            && outcome == FixtureOutcome::CompletedAndReleased;
        if outcome == FixtureOutcome::NeverSentAndReleased {
            // Refunding once is safe only after the fixture's explicit proof
            // of no send. Unknown or a failed send never implies a refund.
            self.remaining = self
                .remaining
                .checked_add(entry.cost)
                .ok_or(AdmissionError::Conflict)?;
        }
        entry.status = Status::Settled(outcome);
        Ok(if applies {
            Settlement::Applied
        } else {
            Settlement::Released
        })
    }

    pub(crate) fn in_flight(&self) -> usize {
        self.executions.values().filter(|e| e.holds_slot()).count()
    }

    pub(crate) fn remaining(&self) -> u64 {
        self.remaining
    }

    fn current(&self, mission: &str, generation: u64) -> Result<Mission, AdmissionError> {
        let state = self
            .missions
            .get(mission)
            .copied()
            .ok_or(AdmissionError::UnknownMission)?;
        if state.generation != generation {
            return Err(AdmissionError::Stale);
        }
        Ok(state)
    }

    fn require_open(&self, mission: &str, generation: u64) -> Result<(), AdmissionError> {
        if self.current(mission, generation)?.stopped {
            return Err(AdmissionError::Stopped);
        }
        Ok(())
    }
}

impl Execution {
    fn holds_slot(&self) -> bool {
        matches!(self.status, Status::Held | Status::Unknown)
    }
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && id.len() <= 128 && !id.chars().any(char::is_control)
}

fn key(mission: &str, execution: &str, generation: u64) -> ExecutionKey {
    ExecutionKey {
        mission: mission.into(),
        generation,
        execution: execution.into(),
    }
}

pub(super) fn controlled_preview() -> Result<serde_json::Value, &'static str> {
    fn fixture<T>(r: Result<T, AdmissionError>) -> Result<T, &'static str> {
        r.map_err(|_| "unexpected fixture admission state")
    }

    let mut ledger = fixture(Admission::new(2, 4))?;
    fixture(ledger.register("one", 1))?;
    fixture(ledger.register("two", 1))?;
    let a = key("one", "role-turn-1", 1);
    let b = key("two", "role-turn-1", 1);
    let c = key("two", "role-turn-2", 1);
    let admitted = fixture(ledger.admit(a.clone(), "worktree-a", 1))? == Admit::Admitted;
    let held_unknown = fixture(ledger.observe(&a, FixtureOutcome::Unknown))?
        == Settlement::Quarantined
        && ledger.in_flight() == 1
        && ledger.remaining() == 3;
    let shared_waited = ledger.admit(c.clone(), "worktree-a", 1) == Err(AdmissionError::Capacity);
    let independent_ran = fixture(ledger.admit(b.clone(), "worktree-b", 1))? == Admit::Admitted
        && fixture(ledger.observe(&b, FixtureOutcome::CompletedAndReleased))?
            == Settlement::Applied;
    fixture(ledger.stop("one", 1))?;
    let late = fixture(ledger.observe(&a, FixtureOutcome::CompletedAndReleased))?;
    let replay = fixture(ledger.observe(&a, FixtureOutcome::CompletedAndReleased))?;
    let failed_kept_charge = fixture(ledger.admit(c.clone(), "worktree-a", 1))? == Admit::Admitted
        && fixture(ledger.observe(&c, FixtureOutcome::FailedAndReleased))? == Settlement::Released
        && ledger.remaining() == 1;
    if !(admitted
        && held_unknown
        && shared_waited
        && independent_ran
        && late == Settlement::Released
        && replay == Settlement::Replay
        && ledger.in_flight() == 0
        && failed_kept_charge)
    {
        return Err("fixture violated admission/settlement invariants");
    }
    Ok(serde_json::json!({
        "fixtureOnly": true,
        "nativeExecution": "not_run",
        "slotLimit": 2,
        "unknownKeptSlot": held_unknown,
        "sharedWorktreeWaited": shared_waited,
        "independentFixtureAdvanced": independent_ran,
        "lateResultApplied": false,
        "duplicateSettlementChangedAccounting": false,
        "remainingSyntheticUnits": ledger.remaining(),
        "failedFixtureKeptCharge": failed_kept_charge,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(slots: usize, budget: u64) -> Admission {
        let mut a = Admission::new(slots, budget).unwrap();
        a.register("m:1", 7).unwrap();
        a.register("m:2", 9).unwrap();
        a
    }

    #[test]
    fn unsupported_or_changed_identity_cannot_consume_capacity() {
        assert!(matches!(Admission::new(0, 1), Err(AdmissionError::Invalid)));
        assert!(matches!(Admission::new(1, 0), Err(AdmissionError::Invalid)));
        let mut a = example(2, 5);
        let src = key("m:1", "same", 7);
        assert_eq!(a.register("m:1", 8), Err(AdmissionError::Stale));
        assert_eq!(
            a.admit(key("absent", "same", 7), "left", 1),
            Err(AdmissionError::UnknownMission)
        );
        for wrong in [
            key("m:1", "", 7),
            key("m:1", "a\0b", 7),
            key("m:1", "a\nb", 7),
            key("m:1", " same", 7),
        ] {
            assert_eq!(a.admit(wrong, "left", 1), Err(AdmissionError::Invalid));
        }
        assert_eq!(
            a.admit(src.clone(), "left", 0),
            Err(AdmissionError::Invalid)
        );
        assert_eq!(a.admit(src.clone(), "", 1), Err(AdmissionError::Invalid));
        assert_eq!(
            a.admit(key("m:1", "same", 8), "left", 1),
            Err(AdmissionError::Stale)
        );
        assert_eq!(a.admit(src.clone(), "left", 1), Ok(Admit::Admitted));
        assert_eq!(a.admit(src.clone(), "left", 1), Ok(Admit::Replay));
        assert_eq!(
            a.admit(src.clone(), "right", 1),
            Err(AdmissionError::Conflict)
        );
        assert_eq!(a.admit(src, "left", 2), Err(AdmissionError::Conflict));
        assert_eq!((a.in_flight(), a.remaining()), (1, 4));
    }

    #[test]
    fn unknown_holds_same_worktree_and_capacity_without_blocking_other_worktree() {
        use FixtureOutcome::*;
        let mut a = example(2, 5);
        let x = key("m:1", "first", 7);
        let y = key("m:2", "first", 9);
        let z = key("m:2", "second", 9);
        a.admit(x.clone(), "left", 2).unwrap();
        assert_eq!(a.observe(&x, Unknown), Ok(Settlement::Quarantined));
        assert_eq!(a.observe(&x, Unknown), Ok(Settlement::Replay));
        assert_eq!(a.admit(y.clone(), "left", 1), Err(AdmissionError::Capacity));
        assert_eq!(a.admit(y.clone(), "right", 1), Ok(Admit::Admitted));
        assert_eq!(
            a.admit(z.clone(), "spare", 1),
            Err(AdmissionError::Capacity)
        );
        assert_eq!((a.in_flight(), a.remaining()), (2, 2));
        assert_eq!(a.observe(&y, CompletedAndReleased), Ok(Settlement::Applied));
        assert_eq!(
            a.observe(&x, CompletedAndReleased),
            Ok(Settlement::Released)
        );
        assert_eq!(a.admit(z, "left", 1), Ok(Admit::Admitted));
        assert_eq!((a.in_flight(), a.remaining()), (1, 1));
    }

    #[test]
    fn late_completion_after_stop_only_releases_exact_old_obligation_once() {
        use FixtureOutcome::*;
        let mut a = example(2, 5);
        let x = key("m:1", "first", 7);
        let y = key("m:2", "first", 9);
        a.admit(x.clone(), "left", 1).unwrap();
        assert_eq!(a.stop("m:1", 8), Err(AdmissionError::Stale));
        a.stop("m:1", 7).unwrap();
        a.stop("m:1", 7).unwrap();
        assert_eq!(a.register("m:1", 7), Err(AdmissionError::Stopped));
        assert_eq!(a.register("m:1", 8), Err(AdmissionError::Stale));
        assert_eq!(
            a.admit(key("m:1", "later", 7), "right", 1),
            Err(AdmissionError::Stopped)
        );
        assert_eq!(a.admit(x.clone(), "left", 1), Err(AdmissionError::Stopped));
        assert_eq!(
            a.observe(&y, CompletedAndReleased),
            Err(AdmissionError::UnknownExecution)
        );
        assert_eq!(a.admit(y.clone(), "right", 1), Ok(Admit::Admitted));
        assert_eq!(
            a.observe(&x, CompletedAndReleased),
            Ok(Settlement::Released)
        );
        assert_eq!(a.observe(&x, CompletedAndReleased), Ok(Settlement::Replay));
        assert_eq!(a.observe(&x, Unknown), Err(AdmissionError::Conflict));
        assert_eq!(
            a.observe(&x, NeverSentAndReleased),
            Err(AdmissionError::Conflict)
        );
        assert_eq!((a.in_flight(), a.remaining()), (1, 3));
        assert_eq!(a.observe(&y, CompletedAndReleased), Ok(Settlement::Applied));
        assert_eq!(a.observe(&y, CompletedAndReleased), Ok(Settlement::Replay));
        assert_eq!((a.in_flight(), a.remaining()), (0, 3));
    }

    #[test]
    fn budget_is_charged_per_execution_and_refunded_only_on_explicit_no_send() {
        use FixtureOutcome::*;
        let mut a = example(2, u64::MAX);
        let huge = key("m:1", "huge", 7);
        let other = key("m:2", "one", 9);
        let failed = key("m:2", "failed", 9);
        a.admit(huge.clone(), "left", u64::MAX).unwrap();
        assert_eq!(
            a.admit(other.clone(), "right", 1),
            Err(AdmissionError::Budget)
        );
        assert_eq!(a.observe(&huge, Unknown), Ok(Settlement::Quarantined));
        assert_eq!((a.in_flight(), a.remaining()), (1, 0));
        assert_eq!(
            a.observe(&huge, NeverSentAndReleased),
            Ok(Settlement::Released)
        );
        assert_eq!(
            a.observe(&huge, NeverSentAndReleased),
            Ok(Settlement::Replay)
        );
        assert_eq!(a.admit(huge, "left", u64::MAX), Ok(Admit::Replay));
        assert_eq!((a.in_flight(), a.remaining()), (0, u64::MAX));
        a.admit(failed.clone(), "right", 1).unwrap();
        assert_eq!(
            a.observe(&failed, FailedAndReleased),
            Ok(Settlement::Released)
        );
        assert_eq!(
            a.observe(&failed, FailedAndReleased),
            Ok(Settlement::Replay)
        );
        assert_eq!(a.admit(other, "right", 1), Ok(Admit::Admitted));
        assert_eq!((a.in_flight(), a.remaining()), (1, u64::MAX - 2));
    }

    #[test]
    fn preview_labels_fixture_only_and_keeps_native_unobserved() {
        let out = controlled_preview().unwrap();
        assert_eq!(out["fixtureOnly"], true);
        assert_eq!(out["nativeExecution"], "not_run");
        assert_eq!(out["unknownKeptSlot"], true);
        assert_eq!(out["lateResultApplied"], false);
        assert_eq!(out["remainingSyntheticUnits"], 1);
        assert_eq!(out["failedFixtureKeptCharge"], true);
    }
}
