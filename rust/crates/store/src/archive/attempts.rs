//! Frozen links, not executable assignments or inferred verdicts.
//! R1 revises a task by moving slp_assignments.attempt_id. The review snapshot
//! retains the original per-attempt relationship, including for older attempts.
use super::{required, Connection, Deserialize, Error, FrozenTask, Result, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FrozenAttempt {
    pub id: String,
    pub review: Option<FrozenReviewRecord>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FrozenReviewRecord {
    pub previous_attempt_id: Option<String>,
    pub assignment_id: String,
    pub review_id: Option<String>,
    pub decision_recorded: bool,
    pub acceptance_recorded: bool,
}

/// An ID is meaningful only within this owner-selected project/mission/task.
/// Never compare opaque IDs as timestamps or traverse into a sibling task.
pub(super) fn read(
    db: &Connection,
    project: &str,
    mission: &str,
    owner: &str,
    task: &FrozenTask,
    reviews: bool,
) -> Result<Vec<FrozenAttempt>> {
    let scope = [project, mission, task.id.as_str()];
    let mut stmt = db.prepare(
        "SELECT attempt_id FROM main.slp_attempts
         WHERE project_id COLLATE BINARY=?1 AND mission_id COLLATE BINARY=?2
           AND task_id COLLATE BINARY=?3",
    )?;
    let mut attempts = BTreeMap::new();
    for row in stmt.query_map(scope, |r| r.get::<_, String>(0))? {
        let id = row?;
        required(&id)?;
        if attempts.insert(id, None).is_some() {
            return Err(Error::Invalid);
        }
    }
    if !attempts.contains_key(&task.attempt_id) {
        return Err(Error::Invalid);
    }
    if reviews {
        let operations = super::table(db, "slp_operations")?;
        let mut stmt = db.prepare(
            "SELECT attempt_id, previous_attempt_id, assignment_id, review_id,
                    review_decision_json IS NOT NULL, acceptance_json IS NOT NULL
             FROM main.slp_mission_review_attempts
             WHERE project_id COLLATE BINARY=?1 AND mission_id COLLATE BINARY=?2
               AND task_id COLLATE BINARY=?3",
        )?;
        let mut ids = BTreeSet::new();
        let mut rows = stmt.query(scope)?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let at = attempts.get_mut(&id).ok_or(Error::Invalid)?;
            let mut item = FrozenReviewRecord {
                previous_attempt_id: row.get(1)?,
                assignment_id: row.get(2)?,
                review_id: row.get(3)?,
                decision_recorded: row.get(4)?,
                acceptance_recorded: row.get(5)?,
            };
            required(&item.assignment_id)?;
            if let Some(reference) = &item.review_id {
                required(reference)?;
                if !ids.insert(reference.clone()) {
                    return Err(Error::Invalid);
                }
                if operations {
                    check_request(db, project, mission, owner, reference)?;
                } else {
                    // A partial legacy export cannot establish operation scope.
                    item.review_id = None;
                }
            }
            if at.replace(item).is_some() {
                return Err(Error::Invalid);
            }
        }
        check_links(&attempts)?;
        if super::table(db, "slp_assignments")? {
            // A retained assignment may point at a newer attempt, never
            // another project, mission or task. Do not read workspace/grants.
            let mut lookup = db.prepare(
                "SELECT attempt_id FROM main.slp_assignments WHERE assignment_id COLLATE BINARY=?1
                   AND project_id COLLATE BINARY=?2 AND mission_id COLLATE BINARY=?3
                   AND task_id COLLATE BINARY=?4",
            )?;
            for snapshot in attempts.values().flatten() {
                let mut matches =
                    lookup.query([snapshot.assignment_id.as_str(), project, mission, &task.id])?;
                let linked: String = matches.next()?.ok_or(Error::Invalid)?.get(0)?;
                if !attempts.contains_key(&linked) || matches.next()?.is_some() {
                    return Err(Error::Invalid);
                }
            }
        }
    }
    Ok(attempts
        .into_iter()
        .map(|(id, review)| FrozenAttempt { id, review })
        .collect())
}

// Migration 122 references only operation_id. Re-check the original scope
// before disclosing that ID. In R1 a native Lead, not the human operator,
// owns its request (SlpCommandUow.ts). Retired bindings remain historical
// evidence only; no current principal, grant or provider session is restored.
fn check_request(
    db: &Connection,
    project: &str,
    mission: &str,
    owner: &str,
    reference: &str,
) -> Result<()> {
    let mut stmt = db.prepare_cached(
        "SELECT stable_owner_id FROM main.slp_operations
         WHERE operation_id COLLATE BINARY=?1 AND project_id COLLATE BINARY=?2
           AND mission_id COLLATE BINARY=?3 AND action COLLATE BINARY='slp.review.request'",
    )?;
    let mut rows = stmt.query([reference, project, mission])?;
    let requester: String = rows.next()?.ok_or(Error::Invalid)?.get(0)?;
    required(&requester)?;
    if rows.next()?.is_some() {
        return Err(Error::Invalid);
    }
    if requester == owner {
        return Ok(());
    }
    if !super::table(db, "slp_role_actors")? {
        return Err(Error::Invalid);
    }
    let actors: u64 = db.query_row(
        "SELECT count(*) FROM main.slp_role_actors
         WHERE actor_id COLLATE BINARY=?1 AND project_id COLLATE BINARY=?2
           AND mission_id COLLATE BINARY=?3 AND role COLLATE BINARY='Lead'",
        [requester.as_str(), project, mission],
        |row| row.get(0),
    )?;
    if actors != 1 {
        return Err(Error::Invalid);
    }
    Ok(())
}

// A predecessor must have its own 122 snapshot, not merely a 120 attempt.
// Validate every path iteratively, without recursion on arbitrary export size.
fn check_links(attempts: &BTreeMap<String, Option<FrozenReviewRecord>>) -> Result<()> {
    let mut done = BTreeSet::new();
    for (id, record) in attempts {
        if record.is_none() || done.contains(id) {
            continue;
        }
        let mut path = BTreeSet::new();
        let mut next = Some(id);
        while let Some(current) = next {
            if done.contains(current) {
                break;
            }
            if !path.insert(current) {
                return Err(Error::Invalid);
            }
            let snapshot = attempts
                .get(current)
                .and_then(Option::as_ref)
                .ok_or(Error::Invalid)?;
            next = snapshot.previous_attempt_id.as_ref();
        }
        done.extend(path);
    }
    Ok(())
}
