use super::*;

// Baseline SlpMissionReviewStore requires the retained rejected artifact and
// an applied, matching review before continuing the same Engineer assignment.
fn returned_for_revision() -> (Mission, Party, Party) {
    let lead = Party::new(LEAD, Role::Lead, "lead");
    let engineer = Party::new("codex%3A:1", Role::Engineer, "tree");
    let reviewer = Party::new("reviewer", Role::Reviewer, "review-tree");
    let mut mission = Mission::new("mission".into(), "repair".into(), LEAD.into(), 2).unwrap();
    let first = authorized(
        &mut mission,
        Principal::Operator,
        Start {
            manifest: lead.pin(),
        },
    );
    authorized(
        &mut mission,
        lead.command(Some(&first[0].id), Observation::None),
        plan(vec![task("x", &[])]),
    );
    let deps = BTreeMap::new();
    let work = authorized(
        &mut mission,
        lead.command(None, engineer.target(&deps, None)),
        Assign {
            task: "x".into(),
            engineer: "codex%3A:1".into(),
            worktree: "tree".into(),
            manifest: engineer.pin(),
        },
    );
    let rejected = artifact(1);
    let proofs = InputChecks::new();
    let seen = || Observation::Candidate {
        artifact: &rejected,
        inputs: &deps,
        checks: &[],
        input_checks: &proofs,
    };
    let attempt_id = attempt(&mission, "x");
    authorized(
        &mut mission,
        engineer.command(Some(&work[0].id), seen()),
        Submit {
            task: "x".into(),
            attempt_id,
            artifact: rejected.clone(),
        },
    );
    let review = authorized(
        &mut mission,
        lead.command(None, reviewer.target(&deps, Some(&rejected))),
        RequestReview {
            task: "x".into(),
            reviewer: "reviewer".into(),
            checkout: "review-tree".into(),
            manifest: reviewer.pin(),
            artifact: rejected.clone(),
        },
    );
    let changes = decision(
        &mission,
        1,
        Verdict::RequestChanges {
            finding: "Fix the red check".into(),
        },
    );
    authorized(
        &mut mission,
        reviewer.command(Some(&review[0].id), seen()),
        changes,
    );
    let recovered = serde_json::from_slice(&serde_json::to_vec(&mission).unwrap()).unwrap();
    (recovered, lead, engineer)
}

#[test]
fn revision_requires_the_retained_handback_before_issuing_one_repair() {
    let (mut mission, lead, engineer) = returned_for_revision();
    let repair = Revise { task: "x".into() };
    let rejected = artifact(1);
    let deps = BTreeMap::new();
    let mut stale_digest = rejected.clone();
    stale_digest.digest = sha256(b"changed proof");
    let mut stale_commit = rejected.clone();
    stale_commit.commit = artifact(2).commit;
    for stale in [None, Some(&stale_digest), Some(&stale_commit)] {
        refused(
            &mut mission,
            lead.command(None, engineer.target(&deps, stale)),
            repair.clone(),
            Error::Stale,
        );
    }
    let changed = BTreeMap::from([("extra".into(), artifact(2))]);
    refused(
        &mut mission,
        lead.command(None, engineer.target(&changed, Some(&rejected))),
        repair.clone(),
        Error::Stale,
    );
    for other in [
        Party::new("different", Role::Engineer, "tree"),
        Party::new("codex%3A:1", Role::Engineer, "another-checkout"),
    ] {
        refused(
            &mut mission,
            lead.command(None, other.target(&deps, Some(&rejected))),
            repair.clone(),
            Error::Denied,
        );
    }
    let old = attempt(&mission, "x");
    let assignment = mission.task("x").unwrap().assignment_id.clone();
    let admitted = || lead.command(None, engineer.target(&deps, Some(&rejected)));
    let next = authorized(&mut mission, admitted(), repair.clone());
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].kind, "engineer.revise");
    let body = &next[0].payload;
    assert_eq!(body["assignment_id"], assignment);
    assert_eq!(body["actor"], "codex%3A:1");
    assert_eq!(body["worktree"], "tree");
    assert_eq!(body["prior_review"]["attempt_id"], old);
    assert_eq!(
        body["prior_review"]["artifact"],
        serde_json::json!(rejected)
    );
    assert_eq!(
        body["prior_review"]["decision"]["finding"],
        "Fix the red check"
    );
    assert_ne!(attempt(&mission, "x"), old);
    assert_eq!(mission.task("x").unwrap().review_rounds(), 1);
    assert_eq!(mission.pending().get("x"), Some(&next[0].id));
    refused(&mut mission, admitted(), repair, Error::Conflict);
}

#[test]
fn revision_denies_inconsistent_restored_review_without_mutating_the_ledger() {
    let (mission, lead, engineer) = returned_for_revision();
    let deps = BTreeMap::new();
    let rejected = artifact(1);
    for (field, value) in [
        ("/attempt_id", serde_json::json!("different")),
        ("/artifact", serde_json::json!(artifact(2))),
        ("/decision", serde_json::Value::Null),
        ("/decision", serde_json::json!(passed(1))),
        ("/decision/finding", serde_json::json!(" ")),
        ("/reviewer/actor", serde_json::json!("codex%3A:1")),
        ("/reviewer/actor", serde_json::json!(LEAD)),
        ("/reviewer/worktree", serde_json::json!("tree")),
    ] {
        let mut snapshot = serde_json::to_value(&mission).unwrap();
        *snapshot["tasks"]["x"]["reviews"][0]
            .pointer_mut(field)
            .unwrap() = value;
        let mut recovered = serde_json::from_value(snapshot).unwrap();
        refused(
            &mut recovered,
            lead.command(None, engineer.target(&deps, Some(&rejected))),
            Revise { task: "x".into() },
            Error::Stale,
        );
        fail(
            &mut recovered,
            LEAD,
            Revise { task: "x".into() },
            Error::Stale,
        );
    }
}

#[test]
fn restored_pending_or_interrupted_review_cannot_be_overwritten_by_repair() {
    let (mission, lead, engineer) = returned_for_revision();
    let deps = BTreeMap::new();
    let rejected = artifact(1);
    for err in [Error::Outstanding, Error::Stale] {
        let mut snapshot = serde_json::to_value(&mission).unwrap();
        if err == Error::Outstanding {
            snapshot["pending"]["x"] = serde_json::json!(sha256(b"prior unresolved turn"));
        } else {
            snapshot["tasks"]["x"]["reviews"][0]["interrupted"] = serde_json::json!({
                "intent_id":sha256(b"prior interrupted turn"),
                "receipt_digest":sha256(b"terminal"),
                "reason":"quota",
            });
        }
        let mut recovered = serde_json::from_value(snapshot).unwrap();
        refused(
            &mut recovered,
            lead.command(None, engineer.target(&deps, Some(&rejected))),
            Revise { task: "x".into() },
            err,
        );
    }
}

#[test]
fn revision_cannot_reconstruct_missing_assignment_or_independent_reviewer() {
    let (mission, _, _) = returned_for_revision();
    for missing in [
        "/assignment_id",
        "/attempt_id",
        "/assignment/actor",
        "/assignment/worktree",
        "/reviews/0/reviewer/actor",
        "/reviews/0/reviewer/worktree",
        "/reviews/0/reviewer/manifest/manifest_digest",
    ] {
        let mut snapshot = serde_json::to_value(&mission).unwrap();
        *snapshot["tasks"]["x"].pointer_mut(missing).unwrap() = serde_json::json!(" ");
        let mut recovered = serde_json::from_value(snapshot).unwrap();
        fail(
            &mut recovered,
            LEAD,
            Revise { task: "x".into() },
            Error::Stale,
        );
    }
}
