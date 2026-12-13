use dreaming_slp::*;
use std::collections::BTreeMap;
use Action::*;

const LEAD: &str = "native%3A:lead/🔥";
fn pin() -> ManifestPin {
    ManifestPin {
        profile_id: "stable".into(),
        profile_version: 1,
        manifest_digest: sha256(b"profile"),
    }
}
fn criterion() -> Criterion {
    Criterion {
        id: "check".into(),
        oracle: "cargo test --locked".into(),
        expected: "exit 0".into(),
    }
}
fn task(id: &str, deps: &[&str]) -> TaskSpec {
    TaskSpec {
        id: id.into(),
        objective: format!("deliver {id}"),
        dependencies: deps.iter().map(|s| s.to_string()).collect(),
        criteria: vec![criterion()],
    }
}
fn artifact(n: u8) -> Artifact {
    Artifact {
        commit: format!("{n:040x}"),
        digest: sha256(&[n]),
    }
}
fn passed(n: u8) -> Verdict {
    Verdict::Pass {
        evidence: vec![Evidence {
            criterion: "check".into(),
            artifact: artifact(n),
            receipt: sha256(b"receipt"),
        }],
    }
}
fn plan(tasks: Vec<TaskSpec>) -> Action {
    Plan {
        tasks,
        integration: vec![criterion()],
    }
}
fn run(m: &mut Mission, who: &str, action: Action) -> Vec<Intent> {
    m.apply(who, m.revision(), action).unwrap()
}
fn fail(m: &mut Mission, who: &str, action: Action, err: Error) {
    let before = serde_json::to_value(&m).unwrap();
    assert_eq!(m.apply(who, m.revision(), action), Err(err));
    assert_eq!(serde_json::to_value(&m).unwrap(), before);
}
fn start() -> Mission {
    let mut m = Mission::new("mission".into(), "Build the thing".into(), LEAD.into(), 2).unwrap();
    let plans = run(&mut m, LEAD, Start { manifest: pin() });
    assert_eq!(plans[0].kind, "lead.plan");
    assert_eq!(plans[0].payload["lead"], LEAD);
    assert_eq!(plans[0].payload["objective"], "Build the thing");
    m
}
fn assign(id: &str, engineer: &str, tree: &str) -> Action {
    Assign {
        task: id.into(),
        engineer: engineer.into(),
        worktree: tree.into(),
        manifest: pin(),
    }
}
fn attempt(m: &Mission, id: &str) -> String {
    m.task(id).unwrap().attempt_id.clone()
}
fn submit(m: &mut Mission, n: u8) {
    let id = attempt(m, "x");
    run(
        m,
        "codex%3A:1",
        Submit {
            task: "x".into(),
            attempt_id: id,
            artifact: artifact(n),
        },
    );
}
fn review(n: u8, reviewer: &str) -> Action {
    RequestReview {
        task: "x".into(),
        reviewer: reviewer.into(),
        checkout: "review-tree".into(),
        manifest: pin(),
        artifact: artifact(n),
    }
}
fn decision(m: &Mission, n: u8, verdict: Verdict) -> Action {
    Review {
        task: "x".into(),
        attempt_id: attempt(m, "x"),
        artifact: artifact(n),
        verdict,
    }
}
fn single() -> Mission {
    let mut m = start();
    run(&mut m, LEAD, plan(vec![task("x", &[])]));
    run(
        &mut m,
        LEAD,
        assign("x", "codex%3A:1", "C:\\Thử nghiệm\\💡"),
    );
    m
}
#[test]
fn invalid_graph_or_stale_write_is_atomic() {
    let mut m = start();
    fail(&mut m, "stranger", plan(vec![]), Error::Denied);
    fail(
        &mut m,
        LEAD,
        plan(vec![task("x", &["y"]), task("y", &["x"])]),
        Error::Cycle,
    );
    fail(
        &mut m,
        LEAD,
        plan(vec![task("x", &["missing"])]),
        Error::Dependency,
    );
    fail(
        &mut m,
        LEAD,
        plan(vec![task("x", &[]), task("x", &[])]),
        Error::Duplicate,
    );
    fail(
        &mut m,
        LEAD,
        plan(vec![task("x", &[]), task("y", &["x", "x"])]),
        Error::Duplicate,
    );
    let mut empty = task("x", &[]);
    empty.criteria.clear();
    fail(&mut m, LEAD, plan(vec![empty]), Error::Invalid);
    assert_eq!(
        m.apply(LEAD, 0, plan(vec![task("x", &[])])),
        Err(Error::Conflict)
    );
    run(&mut m, LEAD, plan(vec![task("x", &[])]));
    fail(
        &mut m,
        LEAD,
        plan(vec![task("new-id", &[])]),
        Error::Conflict,
    );
}
#[test]
fn two_slots_one_owner_wait_and_stable_worktree() {
    let mut m = start();
    run(
        &mut m,
        LEAD,
        plan(vec![task("x", &[]), task("y", &[]), task("z", &[])]),
    );
    run(&mut m, LEAD, assign("x", "a", "one"));
    fail(&mut m, LEAD, assign("y", "a", "two"), Error::Conflict);
    fail(&mut m, LEAD, assign("y", "b", "one"), Error::Conflict);
    run(&mut m, LEAD, assign("y", "b", "two"));
    fail(&mut m, LEAD, assign("z", "c", "three"), Error::Capacity);
    let a = attempt(&m, "x");
    run(
        &mut m,
        "a",
        Wait {
            task: "x".into(),
            attempt_id: a.clone(),
            reason: "waiting for human".into(),
        },
    );
    assert_eq!(m.active(), 1);
    run(&mut m, LEAD, assign("z", "c", "three"));
    fail(&mut m, LEAD, Resume { task: "x".into() }, Error::Capacity);
    let b = attempt(&m, "y");
    run(
        &mut m,
        "b",
        Wait {
            task: "y".into(),
            attempt_id: b,
            reason: "waiting for quota".into(),
        },
    );
    let r = run(&mut m, LEAD, Resume { task: "x".into() });
    assert_eq!(r[0].payload["attempt_id"], a);
    assert_eq!(r[0].payload["actor"], "a");
}
#[test]
fn dependency_pin_requires_accepted_candidate() {
    let mut m = start();
    run(&mut m, LEAD, plan(vec![task("x", &[]), task("y", &["x"])]));
    run(&mut m, LEAD, assign("x", "codex%3A:1", "one"));
    submit(&mut m, 1);
    fail(&mut m, LEAD, assign("y", "b", "two"), Error::Dependency);
    fail(&mut m, LEAD, review(1, "codex%3A:1"), Error::Denied);
    run(&mut m, LEAD, review(1, "reviewer"));
    let action = decision(&m, 1, passed(1));
    fail(&mut m, "codex%3A:1", action.clone(), Error::Denied);
    let stale = decision(&m, 1, passed(2));
    fail(&mut m, "reviewer", stale, Error::Stale);
    run(&mut m, "reviewer", action);
    fail(
        &mut m,
        LEAD,
        Accept {
            task: "x".into(),
            artifact: artifact(2),
        },
        Error::Stale,
    );
    run(
        &mut m,
        LEAD,
        Accept {
            task: "x".into(),
            artifact: artifact(1),
        },
    );
    run(&mut m, LEAD, assign("y", "b", "two"));
    assert_eq!(&m.task("y").unwrap().pins["x"], &artifact(1));
}
#[test]
fn finding_returns_to_same_owner_and_six_rounds_survive_restarts() {
    let mut m = single();
    let assignment = m.task("x").unwrap().assignment_id.clone();
    for round in 1..=6 {
        let old = attempt(&m, "x");
        submit(&mut m, round);
        run(&mut m, LEAD, review(round, "reviewer"));
        let changes = decision(
            &m,
            round,
            Verdict::RequestChanges {
                finding: format!("Fix {round}"),
            },
        );
        run(&mut m, "reviewer", changes);
        m = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(m.task("x").unwrap().review_rounds(), round as usize);
        if round != 6 {
            let next = run(&mut m, LEAD, Revise { task: "x".into() });
            assert_eq!(next[0].payload["actor"], "codex%3A:1");
            assert_eq!(next[0].payload["worktree"], "C:\\Thử nghiệm\\💡");
            assert_eq!(next[0].payload["assignment_id"], assignment);
            assert_ne!(attempt(&m, "x"), old);
            fail(
                &mut m,
                "codex%3A:1",
                Submit {
                    task: "x".into(),
                    attempt_id: old,
                    artifact: artifact(1),
                },
                Error::Stale,
            );
        }
    }
    fail(
        &mut m,
        LEAD,
        Revise { task: "x".into() },
        Error::ReviewLimit,
    );
    assert_eq!(m.task("x").unwrap().status, TaskStatus::Blocked);
}
#[test]
fn completion_requires_current_independent_staging_proof() {
    let mut m = single();
    let stage = Stage {
        writer: "writer".into(),
        worktree: "staging".into(),
        manifest: pin(),
    };
    fail(&mut m, LEAD, stage.clone(), Error::Outstanding);
    submit(&mut m, 1);
    run(&mut m, LEAD, review(1, "reviewer"));
    let pass = decision(&m, 1, passed(1));
    run(&mut m, "reviewer", pass);
    run(
        &mut m,
        LEAD,
        Accept {
            task: "x".into(),
            artifact: artifact(1),
        },
    );
    run(&mut m, LEAD, stage);
    let a = artifact(2);
    fail(
        &mut m,
        "writer",
        Staged {
            inputs: BTreeMap::new(),
            artifact: a.clone(),
        },
        Error::Stale,
    );
    run(
        &mut m,
        "writer",
        Staged {
            inputs: BTreeMap::from([("x".into(), artifact(1))]),
            artifact: a.clone(),
        },
    );
    let request = |who: &str| RequestIntegrationReview {
        reviewer: who.into(),
        checkout: "qa".into(),
        manifest: pin(),
        artifact: a.clone(),
    };
    fail(&mut m, LEAD, request("writer"), Error::Denied);
    fail(&mut m, LEAD, request("codex%3A:1"), Error::Denied);
    run(&mut m, LEAD, request("independent"));
    fail(
        &mut m,
        LEAD,
        Complete {
            artifact: a.clone(),
        },
        Error::Stale,
    );
    run(
        &mut m,
        "independent",
        ReviewIntegration {
            artifact: a.clone(),
            verdict: passed(2),
        },
    );
    fail(
        &mut m,
        LEAD,
        Complete {
            artifact: artifact(3),
        },
        Error::Stale,
    );
    run(&mut m, LEAD, Complete { artifact: a });
    assert_eq!(m.status(), Status::Completed);
}
#[test]
fn stop_fences_late_submit_and_requires_exact_receipts() {
    let mut m = single();
    let old = attempt(&m, "x");
    let stop = run(&mut m, LEAD, Stop);
    assert_eq!(m.generation(), 2);
    let intent = stop[0].payload["active"]["x"].as_str().unwrap().to_owned();
    fail(
        &mut m,
        "codex%3A:1",
        Submit {
            task: "x".into(),
            attempt_id: old,
            artifact: artifact(1),
        },
        Error::Conflict,
    );
    fail(
        &mut m,
        LEAD,
        Quiesced {
            generation: 1,
            stopped_intents: Default::default(),
        },
        Error::Stale,
    );
    fail(
        &mut m,
        LEAD,
        Quiesced {
            generation: 2,
            stopped_intents: Default::default(),
        },
        Error::Outstanding,
    );
    run(
        &mut m,
        LEAD,
        Quiesced {
            generation: 2,
            stopped_intents: [intent].into(),
        },
    );
    assert_eq!(m.status(), Status::Stopped);
    assert_eq!(m.active(), 0);
}

#[test]
fn sixth_integration_rejection_has_no_seventh_writer() {
    let mut m = single();
    submit(&mut m, 1);
    run(&mut m, LEAD, review(1, "reviewer"));
    let pass = decision(&m, 1, passed(1));
    run(&mut m, "reviewer", pass);
    run(
        &mut m,
        LEAD,
        Accept {
            task: "x".into(),
            artifact: artifact(1),
        },
    );
    run(
        &mut m,
        LEAD,
        Stage {
            writer: "writer".into(),
            worktree: "stage".into(),
            manifest: pin(),
        },
    );
    let stage = |n| Staged {
        inputs: BTreeMap::from([("x".into(), artifact(1))]),
        artifact: artifact(n),
    };
    for round in 1..=6 {
        run(&mut m, "writer", stage(round + 1));
        run(
            &mut m,
            LEAD,
            RequestIntegrationReview {
                reviewer: "external".into(),
                checkout: "other".into(),
                manifest: pin(),
                artifact: artifact(round + 1),
            },
        );
        let repair = run(
            &mut m,
            "external",
            ReviewIntegration {
                artifact: artifact(round + 1),
                verdict: Verdict::RequestChanges {
                    finding: format!("repair {round}"),
                },
            },
        );
        assert_eq!(repair.is_empty(), round == 6);
        m = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    }
    assert_eq!(m.integration_rounds(), 6);
    assert!(m.integration_blocked());
    assert!(m.pending().is_empty());
    assert!(
        m.apply("writer", m.revision(), stage(8)).is_err(),
        "accepted an unsolicited staging handback after cap"
    );
}

#[test]
fn active_actor_cannot_review_at_the_same_time() {
    let mut m = start();
    run(&mut m, LEAD, plan(vec![task("x", &[]), task("y", &[])]));
    run(&mut m, LEAD, assign("x", "codex%3A:1", "one"));
    run(&mut m, LEAD, assign("y", "reviewer", "two"));
    submit(&mut m, 1);
    assert!(
        m.apply(LEAD, m.revision(), review(1, "reviewer")).is_err(),
        "reviewer already executing y was issued a second concurrent intent"
    );
}

#[test]
fn reviewer_cannot_simultaneously_take_an_engineering_task() {
    let mut m = start();
    run(&mut m, LEAD, plan(vec![task("x", &[]), task("y", &[])]));
    run(&mut m, LEAD, assign("x", "codex%3A:1", "one"));
    submit(&mut m, 1);
    run(&mut m, LEAD, review(1, "reviewer"));
    fail(
        &mut m,
        LEAD,
        assign("y", "reviewer", "two"),
        Error::Conflict,
    );
    fail(
        &mut m,
        LEAD,
        assign("y", "other", "review-tree"),
        Error::Conflict,
    );
    run(&mut m, LEAD, assign("y", "other", "two"));
}
