//! L3-120: reduce a complete bounded resource decision for one operation.
//! No path resolution, persisted rule lookup, grant, dispatch or I/O is done here.
use crate::{Operation, Scope};

/// Scoped identifiers and canonical operations must be supplied by the trusted
/// resource enumerator and policy broker, not inferred from presentation fields.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Binding<'a> {
    pub scope: &'a Scope,
    pub operation: &'a Operation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Primary {
    Allow,
    Ask,
    Deny,
    Unknown,
}

#[derive(Clone, Copy)]
pub struct DecisionRow {
    /// Opaque nonzero resource ID from the same snapshot. No path or user data.
    pub target: u32,
    pub primary: Primary,
}

#[derive(Clone, Copy)]
/// Must be produced only by a trusted broker. Re-resolve durable identity to
/// this snapshot’s target ID; never carry numeric IDs across snapshots.
pub struct PriorAllow<'a> {
    pub binding: Binding<'a>,
    pub target: u32,
}

pub struct Snapshot<'a> {
    pub binding: Binding<'a>,
    pub rows: &'a [DecisionRow],
    /// Already authenticated, current prior decisions. This leaf cannot establish
    /// their custody, recency or persistence. Stale/revoked grants must be excluded.
    pub saved: &'a [PriorAllow<'a>],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Interactive,
    Unattended,
}

/// These are preflight classifications, never a permission token. In particular
/// EligibleForGate is NOT permission to execute; recheck at the live boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Blocked,
    NeedsReview,
    EligibleForGate,
}

pub const MAX_TARGETS: usize = 64;

/// The caller must provide the complete authoritative request target list and
/// must bind it to the canonical operation. This leaf only checks correspondence
/// between that list and the policy snapshot; it cannot discover omitted targets.
pub fn classify(
    binding: Binding<'_>,
    targets: &[u32],
    snapshot: &Snapshot<'_>,
    mode: Mode,
) -> Outcome {
    if binding != snapshot.binding
        || targets.is_empty()
        || targets.len() > MAX_TARGETS
        || snapshot.rows.len() != targets.len()
        || snapshot.saved.len() > MAX_TARGETS
    {
        return Outcome::Blocked;
    }
    let mut unresolved = false;
    for (i, &target) in targets.iter().enumerate() {
        if target == 0 || targets[..i].contains(&target) {
            return Outcome::Blocked;
        }
        let mut matches = snapshot.rows.iter().filter(|r| r.target == target);
        let Some(row) = matches.next() else {
            return Outcome::Blocked;
        };
        if matches.next().is_some() {
            return Outcome::Blocked;
        }
        match row.primary {
            Primary::Deny | Primary::Unknown => return Outcome::Blocked,
            Primary::Allow => (),
            Primary::Ask => {
                if !snapshot
                    .saved
                    .iter()
                    .any(|p| p.binding == binding && p.target == target)
                {
                    unresolved = true;
                }
            }
        }
    }
    match (unresolved, mode) {
        (true, Mode::Interactive) => Outcome::NeedsReview,
        (true, Mode::Unattended) => Outcome::Blocked,
        (false, _) => Outcome::EligibleForGate,
    }
}
