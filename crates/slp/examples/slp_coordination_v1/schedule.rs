//! Controlled, single-owner queue. No provider, runtime, persistence or clocks.
use super::admission::{
    Admission, AdmissionError, Admit, ExecutionKey, FixtureOutcome, Settlement,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, Eq, PartialEq)]
struct Work {
    key: ExecutionKey,
    tree: String,
    cost: u64,
    parallel: bool,
}

struct Live {
    work: Work,
    // The local loop may stop following the turn, but Admission still charges
    // its native permit and the worktree until a complete release observation.
    unknown: bool,
}

#[derive(Debug, Eq, PartialEq)]
enum Dispatch {
    Started(Work),
    BudgetBlocked(Work),
}

#[derive(Debug, Eq, PartialEq)]
enum Error {
    Invalid,
    QueueFull,
    Admission(AdmissionError),
}

impl From<AdmissionError> for Error {
    fn from(value: AdmissionError) -> Self {
        Self::Admission(value)
    }
}

struct Scheduler {
    admission: Admission,
    max_active: usize,
    max_pending: usize,
    ready: VecDeque<Work>,
    parked: BTreeMap<String, Work>,
    live: BTreeMap<String, Live>,
}

impl Scheduler {
    fn new(
        max_active: usize,
        native_permits: usize,
        max_pending: usize,
        budget: u64,
    ) -> Result<Self, Error> {
        if max_active == 0 || max_pending == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            admission: Admission::new(native_permits, budget)?,
            max_active,
            max_pending,
            ready: VecDeque::new(),
            parked: BTreeMap::new(),
            live: BTreeMap::new(),
        })
    }

    fn offer(&mut self, work: Work, owner_wait: bool) -> Result<(), Error> {
        let mission = &work.key.mission;
        if self.parked.contains_key(mission)
            || self.live.contains_key(mission)
            || self.ready.iter().any(|w| &w.key.mission == mission)
            || work.key.execution.is_empty()
            || work.tree.is_empty()
            || work.cost == 0
        {
            return Err(Error::Invalid);
        }
        if self.ready.len() + self.parked.len() >= self.max_pending {
            return Err(Error::QueueFull);
        }
        if owner_wait {
            self.parked.insert(mission.clone(), work);
        } else {
            self.ready.push_back(work);
        }
        Ok(())
    }

    // An owner-wait does not enter FIFO until approved. Resume takes a fresh
    // position; its work identity is unchanged.
    fn approve(&mut self, mission: &str) -> Result<(), Error> {
        let entry = self.parked.remove(mission).ok_or(Error::Invalid)?;
        self.ready.push_back(entry);
        Ok(())
    }

    fn dispatch(&mut self) -> Result<Option<Dispatch>, Error> {
        if self.live.values().any(|live| !live.work.parallel)
            || self.live.values().filter(|live| !live.unknown).count() >= self.max_active
        {
            return Ok(None);
        }
        for (i, work) in self.ready.iter().enumerate() {
            // The legacy head, and any legacy entry reached after skipping a
            // blocked tree, is a barrier. Never start legacy out of order.
            if !work.parallel && (i != 0 || !self.live.is_empty()) {
                return Ok(None);
            }
            // Bypass only a known held tree, and only for other trees. A queued
            // successor cannot share the held tree. Once the holder releases,
            // its tree *and* a native permit become available for the oldest
            // ready waiter. No other dispatch occurs in between on this owner.
            if self.live.values().any(|live| live.work.tree == work.tree) {
                continue;
            }
            match self
                .admission
                .admit(work.key.clone(), &work.tree, work.cost)
            {
                Ok(Admit::Admitted) => {
                    let started = self.ready.remove(i).ok_or(Error::Invalid)?;
                    self.live.insert(
                        started.key.mission.clone(),
                        Live {
                            work: started.clone(),
                            unknown: false,
                        },
                    );
                    return Ok(Some(Dispatch::Started(started)));
                }
                // With conflicting trees filtered, lack of a shared permit
                // blocks the whole queue. Do not burn attempts probing it.
                Err(AdmissionError::Capacity) => return Ok(None),
                Err(AdmissionError::Budget) => {
                    return Ok(Some(Dispatch::BudgetBlocked(
                        self.ready.remove(i).ok_or(Error::Invalid)?,
                    )));
                }
                Ok(Admit::Replay) => return Err(Error::Invalid),
                Err(other) => return Err(other.into()),
            }
        }
        Ok(None)
    }

    fn observe(
        &mut self,
        key: &ExecutionKey,
        outcome: FixtureOutcome,
    ) -> Result<Settlement, Error> {
        let live = self.live.get_mut(&key.mission).ok_or(Error::Invalid)?;
        if live.work.key != *key {
            return Err(Error::Invalid);
        }
        let status = self.admission.observe(key, outcome)?;
        match status {
            Settlement::Quarantined => live.unknown = true,
            Settlement::Applied | Settlement::Released => {
                self.live.remove(&key.mission);
            }
            Settlement::Replay => {}
        }
        Ok(status)
    }
}

fn work(mission: &str, execution: &str, tree: &str, parallel: bool, cost: u64) -> Work {
    Work {
        key: ExecutionKey {
            mission: mission.to_owned(),
            generation: 1,
            execution: execution.to_owned(),
        },
        tree: tree.to_owned(),
        cost,
        parallel,
    }
}

fn require(condition: bool) -> Result<(), Error> {
    condition.then_some(()).ok_or(Error::Invalid)
}

fn start(s: &mut Scheduler, expect: &Work) -> Result<(), Error> {
    require(s.dispatch()? == Some(Dispatch::Started(expect.clone())))
}

pub(super) fn controlled_preview() -> Result<Value, &'static str> {
    fn exercise() -> Result<Value, Error> {
        let mut s = Scheduler::new(2, 2, 8, 20)?;
        for id in ["A", "B", "C", "D"] {
            s.admission.register(id, 1)?;
        }
        let a = work("A", "first", "tree-1", true, 2);
        let b = work("B", "first", "tree-2", true, 2);
        let c = work("C", "first", "tree-1", true, 2);
        let d = work("D", "first", "tree-3", true, 2);
        s.offer(a.clone(), true)?;
        require(s.dispatch()?.is_none() && s.admission.in_flight() == 0)?;
        s.approve("A")?;
        start(&mut s, &a)?;
        require(s.observe(&a.key, FixtureOutcome::Unknown)? == Settlement::Quarantined)?;
        s.offer(c.clone(), false)?;
        s.offer(b.clone(), false)?;
        s.offer(d.clone(), false)?;
        start(&mut s, &b)?;
        require(s.admission.in_flight() == 2 && s.dispatch()?.is_none())?;
        require(s.observe(&a.key, FixtureOutcome::CompletedAndReleased)? == Settlement::Released)?;
        start(&mut s, &c)?;
        require(s.dispatch()?.is_none())?;
        require(s.observe(&b.key, FixtureOutcome::CompletedAndReleased)? == Settlement::Applied)?;
        start(&mut s, &d)?;
        require(s.observe(&c.key, FixtureOutcome::CompletedAndReleased)? == Settlement::Applied)?;
        require(s.observe(&d.key, FixtureOutcome::CompletedAndReleased)? == Settlement::Applied)?;
        require(s.admission.in_flight() == 0 && s.admission.remaining() == 12)?;
        Ok(json!({
            "mode": "process_memory_fixture_only",
            "owner_wait_held_permits": 0,
            "disjoint_started_before_unknown_released": true,
            "held_tree_started_after_release": true,
            "another_dispatch_blocked_at_shared_cap": true,
            "launch_order": ["A", "B", "C", "D"],
            "physical_processes_observed": false,
            "production_stop_wake_red": "separate_unrun_hypothesis"
        }))
    }
    exercise().map_err(|_| "controlled scheduler fixture expectations failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Scheduler {
        let mut s = Scheduler::new(2, 2, 3, 10).unwrap();
        for mission in ["A", "B", "L", "C", "D"] {
            s.admission.register(mission, 1).unwrap();
        }
        s
    }

    #[test]
    fn preview_exercises_a_parked_then_unknown_while_disjoint_b_starts() {
        let report = controlled_preview().unwrap();
        assert_eq!(report["launch_order"], json!(["A", "B", "C", "D"]));
        assert_eq!(report["physical_processes_observed"], false);
    }

    #[test]
    fn owner_wait_does_not_block_or_keep_fifo_position() {
        let mut s = fixture();
        let a = work("A", "first", "tree-a", true, 1);
        let b = work("B", "first", "tree-b", true, 1);
        let c = work("C", "first", "tree-c", true, 1);
        s.offer(a.clone(), true).unwrap();
        s.offer(b.clone(), false).unwrap();
        start(&mut s, &b).unwrap();
        s.offer(c.clone(), false).unwrap();
        s.approve("A").unwrap();
        start(&mut s, &c).unwrap();
        assert_eq!(s.dispatch().unwrap(), None);
        s.observe(&b.key, FixtureOutcome::CompletedAndReleased)
            .unwrap();
        start(&mut s, &a).unwrap();
    }

    #[test]
    fn ready_legacy_head_never_yields_to_younger_parallel_work() {
        let mut s = fixture();
        let a = work("A", "first", "tree-a", true, 1);
        let l = work("L", "first", "tree-l", false, 1);
        let b = work("B", "first", "tree-b", true, 1);
        s.offer(a.clone(), false).unwrap();
        s.offer(l.clone(), false).unwrap();
        s.offer(b.clone(), false).unwrap();
        start(&mut s, &a).unwrap();
        assert_eq!(s.dispatch().unwrap(), None);
        s.observe(&a.key, FixtureOutcome::CompletedAndReleased)
            .unwrap();
        start(&mut s, &l).unwrap();
        s.observe(&l.key, FixtureOutcome::Unknown).unwrap();
        assert_eq!(s.dispatch().unwrap(), None);
        s.observe(&l.key, FixtureOutcome::CompletedAndReleased)
            .unwrap();
        start(&mut s, &b).unwrap();
    }

    #[test]
    fn hot_successor_requeues_after_older_runnable_steps() {
        let mut s = fixture();
        let a = work("A", "first", "tree-a", true, 1);
        let next_a = work("A", "second", "tree-a", true, 1);
        let b = work("B", "first", "tree-b", true, 1);
        let c = work("C", "first", "tree-c", true, 1);
        let d = work("D", "first", "tree-d", true, 1);
        s.offer(a.clone(), false).unwrap();
        start(&mut s, &a).unwrap();
        s.offer(b.clone(), false).unwrap();
        start(&mut s, &b).unwrap();
        s.offer(c.clone(), false).unwrap();
        s.offer(d.clone(), false).unwrap();
        s.observe(&a.key, FixtureOutcome::CompletedAndReleased)
            .unwrap();
        s.offer(next_a.clone(), false).unwrap();
        start(&mut s, &c).unwrap();
        s.observe(&c.key, FixtureOutcome::CompletedAndReleased)
            .unwrap();
        start(&mut s, &d).unwrap();
        s.observe(&d.key, FixtureOutcome::CompletedAndReleased)
            .unwrap();
        start(&mut s, &next_a).unwrap();
    }

    #[test]
    fn backlog_is_bounded_and_over_budget_work_never_claims() {
        let mut s = fixture();
        let a = work("A", "first", "tree-a", true, 11);
        let b = work("B", "first", "tree-b", true, 1);
        let c = work("C", "first", "tree-c", true, 1);
        let d = work("D", "first", "tree-d", true, 1);
        s.offer(a.clone(), false).unwrap();
        s.offer(b.clone(), false).unwrap();
        s.offer(c, true).unwrap();
        assert_eq!(s.offer(d, false), Err(Error::QueueFull));
        assert_eq!(s.dispatch().unwrap(), Some(Dispatch::BudgetBlocked(a)));
        assert_eq!(s.admission.in_flight(), 0);
        assert_eq!(s.admission.remaining(), 10);
        start(&mut s, &b).unwrap();
    }
}
