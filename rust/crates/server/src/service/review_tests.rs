//! Domain inputs are a synthetic fixture, not a live model. The store, host,
//! command checks and owner projection are production implementations.
use super::*;
use dreaming_slp::{Artifact, Criterion, Evidence, ManifestPin, TaskSpec, Verdict};
use Action::{Assign, Plan, RequestReview, Review, Submit};

fn reviewed() -> Mission {
    let mut mission = Mission::new("m".into(), "Goal".into(), "lead".into(), 2).unwrap();
    let pin = ManifestPin {
        profile_id: "private-pin".into(),
        profile_version: 1,
        manifest_digest: sha256(b"pin"),
    };
    let task = "scope%3A一".to_string();
    let checks = vec![Criterion {
        id: "check".into(),
        oracle: "private-oracle".into(),
        expected: "ok".into(),
    }];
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
                evidence: vec![Evidence {
                    criterion: "check".into(),
                    artifact,
                    receipt: sha256(b"receipt"),
                }],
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
    let expected =
        serde_json::to_value(mission.task("scope%3A一").unwrap().review_history()).unwrap();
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
