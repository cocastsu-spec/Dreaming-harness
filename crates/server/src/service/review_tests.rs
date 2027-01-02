//! Domain inputs are a synthetic fixture, not a live model. The store, host,
//! command checks and owner projection are production implementations.
use super::*;
use dreaming_slp::{Artifact, Criterion, Evidence, ManifestPin, TaskSpec, Verdict};
use Action::{Assign, Plan, RequestReview, Review, Submit};

fn reviewed() -> Mission {
    reviewed_with("m", &["check".into()])
}

fn reviewed_with(id: &str, criteria: &[String]) -> Mission {
    reviewed_with_receipt(id, criteria, sha256(b"receipt"))
}

fn reviewed_with_receipt(id: &str, criteria: &[String], receipt: String) -> Mission {
    reviewed_with_receipts(id, criteria, |_| receipt.clone())
}

fn reviewed_with_receipts(
    id: &str,
    criteria: &[String],
    receipt_for: impl Fn(&str) -> String,
) -> Mission {
    let mut mission = Mission::new(id.into(), "Goal".into(), "lead".into(), 2).unwrap();
    let pin = ManifestPin {
        profile_id: "private-pin".into(),
        profile_version: 1,
        manifest_digest: sha256(b"pin"),
    };
    let task = "scope%3A一".to_string();
    let checks = criteria.iter().map(|id| Criterion {
        id: id.clone(),
        oracle: "private-oracle".into(),
        expected: "ok".into(),
    }).collect::<Vec<_>>();
    let artifact = Artifact {
        commit: "a".repeat(40),
        digest: sha256(b"tree"),
    };
    let reviewer = "reviewer/β";
    let apply = |m: &mut Mission, actor, action| {
        m.apply(actor, m.revision(), action).unwrap();
    };
    apply(
        &mut mission,
        "lead",
        Action::Start {
            manifest: pin.clone(),
        },
    );
    apply(
        &mut mission,
        "lead",
        Plan {
            tasks: vec![TaskSpec {
                id: task.clone(),
                objective: "Work".into(),
                dependencies: vec![],
                criteria: checks.clone(),
            }],
            integration: checks,
        },
    );
    apply(
        &mut mission,
        "lead",
        Assign {
            task: task.clone(),
            engineer: "eng".into(),
            worktree: "wt".into(),
            manifest: pin.clone(),
        },
    );
    let attempt_id = mission.task(&task).unwrap().attempt_id.clone();
    apply(
        &mut mission,
        "eng",
        Submit {
            task: task.clone(),
            attempt_id: attempt_id.clone(),
            artifact: artifact.clone(),
        },
    );
    apply(
        &mut mission,
        "lead",
        RequestReview {
            task: task.clone(),
            reviewer: reviewer.into(),
            checkout: "private-checkout".into(),
            manifest: pin,
            artifact: artifact.clone(),
        },
    );
    apply(
        &mut mission,
        reviewer,
        Review {
            task,
            attempt_id,
            artifact: artifact.clone(),
            verdict: Verdict::Pass {
                evidence: criteria.iter().rev().map(|id| Evidence {
                    criterion: id.clone(),
                    artifact: artifact.clone(),
                    receipt: receipt_for(id),
                }).collect(),
            },
        },
    );
    mission
}

#[test]
fn paired_project_history_survives_restart_without_granting_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("app");
    let project = dir.path().join("project");
    let other = dir.path().join("unrelated");
    std::fs::create_dir(&project).unwrap();
    std::fs::create_dir(&other).unwrap();
    let mut host = Service::open(&data, &project).unwrap();
    let mission = reviewed();
    let mut expected =
        serde_json::to_value(mission.task("scope%3A一").unwrap().review_history()).unwrap();
    assert!(expected[0].get("criterionReceipts").is_none());
    expected[0]["criterionReceipts"] = json!([{"criterionId":"check",
        "receiptDigest":sha256(b"receipt")}]);
    host.store
        .mutate(
            OWNER,
            "fixture",
            &"review",
            |state: &mut Snapshot<Project>, tx| {
                tx.begin(mission.id())?;
                state.state.missions.push(mission);
                Ok(())
            },
        )
        .unwrap();
    drop(host);
    assert!(Service::open(&data, &other).is_err());
    let mut host = Service::open(&data, &project).unwrap();
    let view = host.view().unwrap();
    let mission = &view.missions[0];
    assert!(mission.reviews.is_empty());
    assert_eq!(mission.tasks[0].review_rounds, Some(1));
    let rows = &mission.tasks[0].reviews;
    assert_eq!(serde_json::to_value(rows).unwrap(), expected);
    assert_eq!(rows[0].receipt_digests, [sha256(b"receipt")]);
    assert_eq!(rows[0].decision, "pass");
    assert!(!rows[0].accepted);
    assert!(!serde_json::to_string(&view).unwrap().contains("private-"));
    let forged = Command {
        request_id: "r".into(),
        action: "accept".into(),
        project_id: view.project_id.clone(),
        mission_id: Some(mission.id.clone()),
        generation: Some(mission.generation),
        expected_revision: Some(mission.revision),
        payload: json!({"accepted":true}),
    };
    assert!(host.command(forged).is_err());
    assert_eq!(host.view().unwrap(), view);
}


#[test]
fn owner_workspace_criterion_pairs_are_exact_and_overflow_is_all_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("app");
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut host = Service::open(&data, &project).unwrap();
    for i in 0..4 {
        // Maximum valid native ID, with distinct UTF-8 content. Each row is
        // eligible; the fourth trips the complete Workspace byte budget.
        let criterion = format!("{}{}", "界".repeat(1365), i);
        assert_eq!(criterion.len(),4096);
        let mission = reviewed_with(&format!("mission-{i}"), &[criterion]);
        host.store.mutate(OWNER, &format!("fixture-{i}"), &"review",
            |state: &mut Snapshot<Project>, tx| {
                tx.begin(mission.id())?;
                state.state.missions.push(mission);
                Ok(())
            }).unwrap();
        let view = host.view().unwrap();
        assert_eq!(view.missions.len(), i+1);
        for mission in &view.missions {
            let row = &mission.tasks[0].reviews[0];
            assert_eq!(row.receipt_digests,[sha256(b"receipt")]);
            assert_eq!(row.decision,"pass");
            assert!(!row.accepted);
            assert!(mission.reviews.is_empty());
            if i < 3 {
                let pairs = row.criterion_receipts.as_ref().unwrap();
                assert_eq!(pairs.len(),1);
                let suffix=mission.id.strip_prefix("mission-").unwrap();
                assert_eq!(pairs[0].criterion_id,format!("{}{}", "界".repeat(1365),suffix));
                assert_eq!(pairs[0].receipt_digest,sha256(b"receipt"));
            } else {
                assert!(row.criterion_receipts.is_none());
                assert!(serde_json::to_value(row).unwrap().get("criterionReceipts").is_none());
            }
        }
    }
    drop(host);
    let reopened=Service::open(&data,&project).unwrap();
    let view=reopened.view().unwrap();
    assert!(view.missions.iter().all(|m|m.tasks[0].reviews[0].criterion_receipts.is_none()));
}

#[test]
fn owner_criterion_pairs_keep_separate_projects_even_with_identical_labels() {
    let dir = tempfile::tempdir().unwrap();
    let roots = [dir.path().join("project-a"),dir.path().join("project-b")];
    let data = [dir.path().join("data-a"),dir.path().join("data-b")];
    let receipts = [sha256(b"project-a-receipt"),sha256(b"project-b-receipt")];
    for i in 0..2 {
        std::fs::create_dir(&roots[i]).unwrap();
        let mut host=Service::open(&data[i],&roots[i]).unwrap();
        let mission=reviewed_with_receipt("same-mission", &["cà".into(),"ca\u{300}".into()],receipts[i].clone());
        host.store.mutate(OWNER,"same-fixture",&"review",
            |state:&mut Snapshot<Project>,tx| {
                tx.begin(mission.id())?;
                state.state.missions.push(mission);
                Ok(())
            }).unwrap();
    }
    for i in 0..2 {
        assert!(Service::open(&data[i],&roots[1-i]).is_err());
        let host=Service::open(&data[i],&roots[i]).unwrap();
        let view=host.view().unwrap();
        let row=&view.missions[0].tasks[0].reviews[0];
        let pairs=row.criterion_receipts.as_ref().unwrap();
        assert_eq!(pairs.iter().map(|p|p.criterion_id.as_str()).collect::<Vec<_>>(),["ca\u{300}","cà"]);
        assert!(pairs.iter().all(|p|p.receipt_digest==receipts[i]));
        let wire=serde_json::to_string(&view).unwrap();
        assert!(!wire.contains(&receipts[1-i]));
        assert!(!wire.contains("private-oracle") && !wire.contains("private-checkout") && !wire.contains("private-pin"));
    }
}

#[test]
fn owner_task_review_preserves_distinct_receipts_in_evidence_order() {
    // Plan A,B; the fixture applies a real Review with evidence in reverse.
    // Bind the two distinct receipts by criterion ID, not by position.
    let a = sha256(b"criterion-A-receipt");
    let b = sha256(b"criterion-B-receipt");
    assert_ne!(a, b);
    let mission = reviewed_with_receipts("two-criteria", &["A".into(), "B".into()], |id| {
        match id {
            "A" => a.clone(),
            "B" => b.clone(),
            _ => panic!("unexpected fixture criterion"),
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("app");
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut host = Service::open(&data, &project).unwrap();
    host.store.mutate(OWNER, "two-receipts", &"review", |state: &mut Snapshot<Project>, tx| {
        tx.begin(mission.id())?;
        state.state.missions.push(mission);
        Ok(())
    }).unwrap();
    drop(host);

    let host = Service::open(&data, &project).unwrap();
    let view = host.view().unwrap();
    let [mission] = view.missions.as_slice() else { panic!("expected one mission") };
    assert_eq!(mission.id, "two-criteria");
    assert!(mission.reviews.is_empty()); // No staging review in this fixture.
    let [task] = mission.tasks.as_slice() else { panic!("expected one task") };
    assert_eq!(task.id, "scope%3A一");
    let [row] = task.reviews.as_slice() else { panic!("expected one review") };
    assert_eq!(row.decision, "pass");
    assert!(!row.accepted);
    assert_eq!(row.receipt_digests, [b.clone(), a.clone()]);
    let pairs: Vec<_> = row.criterion_receipts.as_ref().unwrap().iter()
        .map(|p| (p.criterion_id.as_str(), p.receipt_digest.as_str())).collect();
    assert_eq!(pairs, [("B", b.as_str()), ("A", a.as_str())]);
    assert!(!pairs.contains(&("B", a.as_str())) && !pairs.contains(&("A", b.as_str())));
}
