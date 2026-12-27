//! Opt-in whole-Mission budgets. Limits are pinned by the paired owner at
//! Start (not by a provider) and travel with the existing SQLite snapshot.
//! Turn units are a scheduling allowance, *not* a provider bill or token cap.
use super::*;
use dreaming_slp::Role;
use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) const TIME: &str = "Mission elapsed-time budget exhausted or clock unavailable.";
pub(super) const EXPIRED: &str = "Mission elapsed-time budget exhausted before dispatch.";
const TURNS: &str = "Insufficient mission turn budget for the next complete batch.";
const COST: &str = "Insufficient mission cost units for the next complete batch.";
const DEPTH: &str = "Mission dependency depth exceeds the owner limit.";
const INVALID: &str = "Invalid or unsupported mission budget.";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::service) struct Limits {
    version: u8,
    max_elapsed_ms: u32,
    max_turns: u32,
    max_depth: u8,
    #[serde(default)]
    parallel_missions: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost: Option<Cost>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cost {
    max_units: u64,
    lead: u32,
    engineer: u32,
    reviewer: u32,
}

impl Limits {
    fn check(&self) -> Result<(), &'static str> {
        if self.version != 1
            || self.max_elapsed_ms == 0
            || self.max_turns == 0
            || !(1..=32).contains(&self.max_depth)
            || self.cost.as_ref().is_some_and(|c| {
                c.max_units == 0 || c.lead == 0 || c.engineer == 0 || c.reviewer == 0
            })
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn reserve(&self, roles: impl Iterator<Item = Role>) -> Result<(), &'static str> {
        let mut turns = self.max_turns;
        let mut units = self.cost.as_ref().map_or(0, |c| c.max_units);
        for role in roles {
            turns = turns.checked_sub(1).ok_or(TURNS)?;
            if let Some(c) = &self.cost {
                let weight = match role {
                    Role::Lead => c.lead,
                    Role::Engineer => c.engineer,
                    Role::Reviewer => c.reviewer,
                    Role::Supervisor => return Err(INVALID),
                };
                units = units.checked_sub(u64::from(weight)).ok_or(COST)?;
            }
        }
        Ok(())
    }
}

// Count simultaneous layers, not dictionary order, number of tasks, or
// review attempts. A corrupt graph must neither recurse nor pass admission.
fn depth_within(m: &Mission, max_depth: u8) -> bool {
    let mut done = BTreeSet::new();
    for _ in 0..max_depth {
        let next: BTreeSet<_> = m
            .tasks()
            .iter()
            .filter(|(_, task)| task.spec.dependencies.iter().all(|d| done.contains(d)))
            .map(|(id, _)| id)
            .collect();
        if next.len() == m.tasks().len() {
            return true;
        }
        if next.len() == done.len() {
            return false;
        }
        done = next;
    }
    false
}

fn now_ms() -> Result<u64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| TIME)?
        .as_millis()
        .try_into()
        .map_err(|_| TIME)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Budget {
    started_ms: u64,
    limits: Limits,
}

impl Budget {
    fn elapsed_exhausted_at(&self, now: Option<u64>) -> bool {
        self.limits.check().is_ok()
            && now
                .and_then(|ms| ms.checked_sub(self.started_ms))
                .is_some_and(|elapsed| elapsed >= u64::from(self.limits.max_elapsed_ms))
    }

    // Only a positive, known elapsed allowance can schedule a future wake.
    // No allowance, malformed limits, future start, and clock failure are
    // not an expiry witness. A timer firing is never proof of retirement.
    fn queued_wake_delay(&self, now: Option<u64>) -> Option<Duration> {
        self.limits.check().ok()?;
        self.remaining(now?).ok()
    }

    fn remaining(&self, now: u64) -> Result<Duration, &'static str> {
        let elapsed = now.checked_sub(self.started_ms).ok_or(TIME)?;
        let remaining = u64::from(self.limits.max_elapsed_ms)
            .checked_sub(elapsed)
            .filter(|&ms| ms > 0)
            .ok_or(TIME)?;
        Ok(Duration::from_millis(remaining))
    }
}

impl Execution {
    pub(in crate::service) fn with_limits(mut self, limits: Option<Limits>) -> Result<Self, Error> {
        if let Some(limits) = limits {
            limits.check().map_err(Error::Rejected)?;
            limits
                .reserve(self.plan.reserved_roles())
                .map_err(Error::Rejected)?;
            self.budget = Some(Budget {
                started_ms: now_ms().map_err(Error::Rejected)?,
                limits,
            });
        }
        Ok(self)
    }

    pub(super) fn parallel(&self) -> bool {
        self.budget
            .as_ref()
            .is_some_and(|b| b.limits.parallel_missions)
    }

    // A failed or backward clock, or a malformed allowance, is not proof
    // that an otherwise queued effect may be permanently retired.
    pub(super) fn elapsed_budget_exhausted(&self) -> bool {
        self.budget
            .as_ref()
            .is_some_and(|b| b.elapsed_exhausted_at(now_ms().ok()))
    }

    pub(super) fn queued_expiry_wake_at(&self) -> Option<Instant> {
        let left = self.budget.as_ref()?.queued_wake_delay(now_ms().ok())?;
        Instant::now().checked_add(left)
    }

    pub(super) fn deadline(&self, m: &Mission) -> Result<Option<Instant>, &'static str> {
        let Some(b) = &self.budget else {
            return Ok(None);
        };
        b.limits.check()?;
        let start = Instant::now();
        let left = b.remaining(now_ms()?)?;
        b.limits.reserve(self.plan.reserved_roles())?;
        if !depth_within(m, b.limits.max_depth) {
            return Err(DEPTH);
        }
        Ok(Some(start + left))
    }
}

impl Running {
    // The deadline interrupts cooperatively. Keep the flag and claim until
    // the actual child terminates; an unconfirmed shutdown remains recovery.
    pub(super) async fn outcome(&mut self) -> Result<Outcome, &'static str> {
        let Some(deadline) = self.deadline else {
            return (&mut self.task).await.unwrap_or(Err(UNCERTAIN));
        };
        let result = match tokio::time::timeout_at(deadline, &mut self.task).await {
            Ok(joined) => joined,
            Err(_) => {
                self.cancel.store(true, Ordering::Release);
                (&mut self.task).await
            }
        }
        .unwrap_or(Err(UNCERTAIN));
        if Instant::now() >= deadline && !matches!(result, Err(UNCERTAIN)) {
            return Err(TIME);
        }
        result
    }

    pub(super) async fn settle(mut self, owner: Arc<Mutex<Service>>) -> Result<(), Error> {
        let outcome = self.outcome().await;
        tokio::task::spawn_blocking(move || {
            owner.lock().map_err(|_| Error::Invalid)?.finish_step(
                &self.id,
                &self.stream,
                self.generation,
                self.revision,
                outcome,
            )
        })
        .await
        .map_err(|_| Error::Invalid)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_slp::{Criterion, ManifestPin, TaskSpec};

    fn budget() -> Budget {
        Budget {
            started_ms: 42,
            limits: Limits {
                version: 1,
                max_elapsed_ms: 100,
                max_turns: 4,
                max_depth: 3,
                parallel_missions: true,
                cost: Some(Cost {
                    max_units: 13,
                    lead: 2,
                    engineer: 5,
                    reviewer: 1,
                }),
            },
        }
    }

    #[test]
    fn cumulative_cost_checks_every_role_before_accepting_a_batch() {
        use Role::*;
        let limits = budget().limits;
        assert_eq!(
            limits.reserve([Lead, Engineer, Engineer, Reviewer].into_iter()),
            Ok(())
        );
        assert_eq!(
            limits.reserve([Lead, Lead, Engineer, Engineer].into_iter()),
            Err(COST)
        );
        assert_eq!(limits.reserve([Reviewer; 5].into_iter()), Err(TURNS));
        assert_eq!(limits.reserve([Supervisor].into_iter()), Err(INVALID));
    }

    #[test]
    fn elapsed_counts_queue_and_owner_time_and_fails_closed_before_start() {
        let b = budget();
        assert_eq!(b.remaining(41), Err(TIME));
        assert_eq!(b.remaining(42), Ok(Duration::from_millis(100)));
        assert_eq!(b.remaining(141), Ok(Duration::from_millis(1)));
        assert_eq!(b.remaining(142), Err(TIME));
        assert_eq!(b.remaining(u64::MAX), Err(TIME));
    }

    #[test]
    fn queued_expiry_requires_elapsed_time_and_valid_limits() {
        let mut b = budget();
        assert!(!b.elapsed_exhausted_at(None));
        assert!(!b.elapsed_exhausted_at(Some(41)));
        assert!(!b.elapsed_exhausted_at(Some(42)));
        assert!(!b.elapsed_exhausted_at(Some(141)));
        assert!(b.elapsed_exhausted_at(Some(142)));
        assert!(b.elapsed_exhausted_at(Some(u64::MAX)));
        b.limits.version = 0;
        assert!(!b.elapsed_exhausted_at(Some(142)));
        b.limits.version = 1;
        b.limits.max_elapsed_ms = 0;
        assert!(!b.elapsed_exhausted_at(Some(142)));
    }

    #[test]
    fn queued_wake_requires_valid_positive_remaining_wall_time() {
        let mut b = budget();
        assert_eq!(b.queued_wake_delay(None), None);
        assert_eq!(b.queued_wake_delay(Some(41)), None);
        assert_eq!(b.queued_wake_delay(Some(42)), Some(Duration::from_millis(100)));
        assert_eq!(b.queued_wake_delay(Some(141)), Some(Duration::from_millis(1)));
        assert_eq!(b.queued_wake_delay(Some(142)), None);
        assert_eq!(b.queued_wake_delay(Some(u64::MAX)), None);
        b.limits.version = 0;
        assert_eq!(b.queued_wake_delay(Some(42)), None);
        b.limits.version = 1;
        b.limits.max_elapsed_ms = 0;
        assert_eq!(b.queued_wake_delay(Some(42)), None);
    }

    #[test]
    fn longest_dependency_path_counts_nodes_not_order_or_width() {
        let mut m = Mission::new("m".into(), "work".into(), "lead".into(), 2).unwrap();
        let manifest = ManifestPin {
            profile_id: "lead".into(),
            profile_version: 1,
            manifest_digest: sha256(b"pin"),
        };
        m.apply("lead", 0, Action::Start { manifest }).unwrap();
        let criteria = vec![Criterion {
            id: "c".into(),
            oracle: "o".into(),
            expected: "ok".into(),
        }];
        let task = |id: &str, deps: &[&str]| TaskSpec {
            id: id.into(),
            objective: "work".into(),
            dependencies: deps.iter().map(|x| x.to_string()).collect(),
            criteria: criteria.clone(),
        };
        m.apply(
            "lead",
            1,
            Action::Plan {
                tasks: vec![
                    task("z", &["c", "b"]),
                    task("b", &["a"]),
                    task("a", &[]),
                    task("c", &[]),
                ],
                integration: criteria,
            },
        )
        .unwrap();
        assert!(!depth_within(&m, 2));
        assert!(depth_within(&m, 3));
        assert!(depth_within(&m, 4));
    }
}
