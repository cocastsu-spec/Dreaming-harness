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

struct Party {
    payload: LaunchPayload,
    receipt: LaunchReceipt,
    manifest: Manifest,
}

impl Party {
    fn new(actor: &str, role: Role, tree: &str) -> Self {
        let mut profiles = ProfileService::default();
        let mut profile = profiles.detail(LOCAL_PLANNING, 1).unwrap().clone();
        profile.role = role;
        profile.runtime = "codex".into();
        profile.provider_instance = "provider".into();
        profile.worktree = tree.into();
        profile.model = "test-model".into();
        profiles
            .apply(
                "profile.create",
                serde_json::json!({
                    "id":actor,"name":actor,"profileVersion":0,"profile":profile
                }),
            )
            .unwrap();
        let scope = LaunchScope {
            actor: actor.into(),
            role,
            mission_id: Some("mission".into()),
            provider: "codex".into(),
            instance_id: "provider".into(),
            thread_id: format!("thread-{actor}"),
            session_id: format!("session-{actor}"),
            generation: 1,
            context_epoch: 1,
            model: "test-model".into(),
            injection: Injection::AdditionalContext,
        };
        let host = LaunchContext {
            environment: profile.environment,
            worktree: tree.into(),
            context_id: scope.context_id(),
            provider_instance: profile.provider_instance,
            runtime: profile.runtime,
            model: profile.model,
            reasoning: None,
            injection: Injection::AdditionalContext,
            system: Default::default(),
            operator: Default::default(),
            supported: Default::default(),
            enforced: Default::default(),
            approvals_supported: true,
            skill_bodies: Default::default(),
        };
        let manifest = profiles.resolve(actor, 1, role, &host).unwrap();
        let payload = profiles
            .prepare_launch(manifest.pin(), scope, &host)
            .unwrap();
        let receipt = payload
            .receipt(&payload.additional_context().unwrap(), None)
            .unwrap();
        Self {
            manifest,
            payload,
            receipt,
        }
    }
    fn pin(&self) -> ManifestPin {
        self.manifest.pin().clone()
    }
    fn command<'a>(
        &'a self,
        reply_to: Option<&'a str>,
        observation: Observation<'a>,
    ) -> Principal<'a> {
        Principal::Native(NativeCommand {
            launch: &self.payload,
            delivery: &self.receipt,
            reply_to,
            observation,
        })
    }
    fn target<'a>(
        &'a self,
        inputs: &'a BTreeMap<String, Artifact>,
        candidate: Option<&'a Artifact>,
    ) -> Observation<'a> {
        Observation::Dispatch {
            actor: &self.payload.scope().actor,
            manifest: &self.manifest,
            inputs,
            candidate,
        }
    }
}

fn authorized(m: &mut Mission, source: Principal<'_>, action: Action) -> Vec<Intent> {
    m.apply_as(source, m.revision(), action).unwrap()
}
fn refused(m: &mut Mission, source: Principal<'_>, action: Action, error: Error) {
    let before = serde_json::to_vec(&m).unwrap();
    assert_eq!(m.apply_as(source, m.revision(), action), Err(error));
    assert_eq!(serde_json::to_vec(&m).unwrap(), before);
}

#[test]
fn provider_origin_is_not_a_browser_claim_and_cannot_override_stop() {
    let lead = Party::new(LEAD, Role::Lead, "lead");
    let mut m = Mission::new("mission".into(), "objective".into(), LEAD.into(), 2).unwrap();
    let start = Start {
        manifest: lead.pin(),
    };
    refused(&mut m, Principal::Reconciler, start.clone(), Error::Denied);
    let pending = authorized(&mut m, Principal::Operator, start);
    let graph = plan(vec![task("x", &[])]);
    refused(&mut m, Principal::Operator, graph.clone(), Error::Denied);
    refused(
        &mut m,
        lead.command(Some("other-turn"), Observation::None),
        graph.clone(),
        Error::Stale,
    );
    let id = &pending[0].id;
    let supervisor = Party::new(LEAD, Role::Supervisor, "lead");
    refused(
        &mut m,
        supervisor.command(Some(id), Observation::None),
        graph.clone(),
        Error::Denied,
    );
    let mut rejected = lead.receipt.clone();
    rejected.provider_acknowledged = Some(false);
    refused(
        &mut m,
        Principal::Native(NativeCommand {
            launch: &lead.payload,
            delivery: &rejected,
            reply_to: Some(id),
            observation: Observation::None,
        }),
        graph.clone(),
        Error::MissingReceipt,
    );
    authorized(&mut m, Principal::Operator, Stop);
    refused(
        &mut m,
        lead.command(Some(id), Observation::None),
        graph,
        Error::Stale,
    );
    let quiet = Quiesced {
        generation: 2,
        stopped_intents: [id.clone()].into(),
    };
    refused(&mut m, Principal::Operator, quiet.clone(), Error::Denied);
    authorized(&mut m, Principal::Reconciler, quiet);
    assert_eq!(m.status(), Status::Stopped);
}

#[test]
fn checked_mission_reverifies_checkout_and_every_staged_task_before_completion() {
    let lead = Party::new(LEAD, Role::Lead, "lead");
    let engineer = Party::new("engineer", Role::Engineer, "one");
    let reviewer = Party::new("reviewer", Role::Reviewer, "two");
    let writer = Party::new("writer", Role::Engineer, "stage");
    let mut m = Mission::new("mission".into(), "objective".into(), LEAD.into(), 2).unwrap();
    let first = authorized(
        &mut m,
        Principal::Operator,
        Start {
            manifest: lead.pin(),
        },
    );
    let command = plan(vec![task("x", &[])]);
    authorized(
        &mut m,
        lead.command(Some(&first[0].id), Observation::None),
        command,
    );
    let empty = BTreeMap::new();
    let candidate = artifact(1);
    let assign = Assign {
        task: "x".into(),
        engineer: "engineer".into(),
        worktree: "one".into(),
        manifest: engineer.pin(),
    };
    refused(
        &mut m,
        lead.command(None, reviewer.target(&empty, None)),
        assign.clone(),
        Error::Denied,
    );
    let assigned = authorized(
        &mut m,
        lead.command(None, engineer.target(&empty, None)),
        assign,
    );
    let wait = Wait {
        task: "x".into(),
        attempt_id: attempt(&m, "x"),
        reason: "waiting".into(),
    };
    refused(
        &mut m,
        engineer.command(Some(&assigned[0].id), Observation::None),
        wait.clone(),
        Error::MissingReceipt,
    );
    authorized(
        &mut m,
        engineer.command(Some(&assigned[0].id), Observation::SlotYielded),
        wait,
    );
    let next = authorized(
        &mut m,
        lead.command(None, engineer.target(&empty, None)),
        Resume { task: "x".into() },
    );
    let task_proofs = match passed(1) {
        Verdict::Pass { evidence } => evidence,
        _ => unreachable!(),
    };
    let empty_checks = InputChecks::new();
    let seen = || Observation::Candidate {
        artifact: &candidate,
        inputs: &empty,
        checks: &task_proofs,
        input_checks: &empty_checks,
    };
    let submission = Submit {
        task: "x".into(),
        attempt_id: attempt(&m, "x"),
        artifact: candidate.clone(),
    };
    refused(
        &mut m,
        engineer.command(Some(&assigned[0].id), seen()),
        submission.clone(),
        Error::Stale,
    );
    authorized(
        &mut m,
        engineer.command(Some(&next[0].id), seen()),
        submission,
    );
    let request = RequestReview {
        task: "x".into(),
        reviewer: "reviewer".into(),
        checkout: "two".into(),
        manifest: reviewer.pin(),
        artifact: candidate.clone(),
    };
    let pending = authorized(
        &mut m,
        lead.command(None, reviewer.target(&empty, Some(&candidate))),
        request.clone(),
    );
    let first = &pending[0].id;
    m.reconcile_review(
        Principal::Reconciler,
        m.revision(),
        ended(Some("x"), first, &sha256(b"quota")),
    )
    .unwrap();
    let pending = authorized(
        &mut m,
        lead.command(None, reviewer.target(&empty, Some(&candidate))),
        request,
    );
    let pass = decision(&m, 1, passed(1));
    refused(
        &mut m,
        reviewer.command(Some(first), seen()),
        pass.clone(),
        Error::Stale,
    );
    authorized(&mut m, reviewer.command(Some(&pending[0].id), seen()), pass);
    let accept = Accept {
        task: "x".into(),
        artifact: candidate.clone(),
    };
    let missing = Observation::Candidate {
        artifact: &candidate,
        inputs: &empty,
        checks: &[],
        input_checks: &empty_checks,
    };
    refused(
        &mut m,
        lead.command(None, missing),
        accept.clone(),
        Error::Stale,
    );
    authorized(&mut m, lead.command(None, seen()), accept);

    let inputs = BTreeMap::from([("x".to_string(), candidate.clone())]);
    let stage = Stage {
        writer: "writer".into(),
        worktree: "stage".into(),
        manifest: writer.pin(),
    };
    let staged = authorized(
        &mut m,
        lead.command(None, writer.target(&inputs, None)),
        stage,
    );
    let merged = artifact(2);
    let checks = match passed(2) {
        Verdict::Pass { evidence } => evidence,
        _ => unreachable!(),
    };
    let merged_proof = BTreeMap::from([("x".to_string(), checks.clone())]);
    let absent = || Observation::Candidate {
        artifact: &merged,
        inputs: &inputs,
        checks: &checks,
        input_checks: &empty_checks,
    };
    let verified = || Observation::Candidate {
        artifact: &merged,
        inputs: &inputs,
        checks: &checks,
        input_checks: &merged_proof,
    };
    authorized(
        &mut m,
        writer.command(Some(&staged[0].id), absent()),
        Staged {
            inputs: inputs.clone(),
            artifact: merged.clone(),
        },
    );
    let review = RequestIntegrationReview {
        reviewer: "reviewer".into(),
        checkout: "two".into(),
        manifest: reviewer.pin(),
        artifact: merged.clone(),
    };
    let pending = authorized(
        &mut m,
        lead.command(None, reviewer.target(&inputs, Some(&merged))),
        review.clone(),
    );
    let first = &pending[0].id;
    m.reconcile_review(
        Principal::Reconciler,
        m.revision(),
        ended(None, first, &sha256(b"integration quota")),
    )
    .unwrap();
    assert_eq!(
        m.interrupted_integration().unwrap().reason,
        Interruption::Quota
    );
    assert_eq!(m.active(), 0);
    let pending = authorized(
        &mut m,
        lead.command(None, reviewer.target(&inputs, Some(&merged))),
        review,
    );
    assert_eq!(m.active(), 1);
    let verdict = ReviewIntegration {
        artifact: merged.clone(),
        verdict: passed(2),
    };
    refused(
        &mut m,
        reviewer.command(Some(first), verified()),
        verdict.clone(),
        Error::Stale,
    );
    let review_id = &pending[0].id;
    refused(
        &mut m,
        reviewer.command(Some(review_id), absent()),
        verdict.clone(),
        Error::MissingReceipt,
    );
    let old = BTreeMap::from([("x".to_string(), task_proofs.clone())]);
    let stale = Observation::Candidate {
        artifact: &merged,
        inputs: &inputs,
        checks: &checks,
        input_checks: &old,
    };
    refused(
        &mut m,
        reviewer.command(Some(review_id), stale),
        verdict.clone(),
        Error::Stale,
    );
    authorized(
        &mut m,
        reviewer.command(Some(review_id), verified()),
        verdict,
    );
    m = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    let complete = Complete {
        artifact: merged.clone(),
    };
    refused(
        &mut m,
        lead.command(None, absent()),
        complete.clone(),
        Error::MissingReceipt,
    );
    let before = m.integration_history();
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|r| !r.accepted));
    assert_eq!(before[0].reason, Some(Interruption::Quota));
    assert_eq!(before[0].decision, ReviewDecision::Interrupted);
    assert_eq!(before[0].receipt_digests, [sha256(b"integration quota")]);
    assert_eq!(before[1].decision, ReviewDecision::Pass);
    assert_eq!(before[1].commit, merged.commit);
    assert_ne!(before[0].attempt_id, before[1].attempt_id);
    authorized(&mut m, lead.command(None, verified()), complete);
    assert_eq!(m.status(), Status::Completed);
    let after = m.integration_history();
    assert!(!after[0].accepted);
    assert!(after[1].accepted);
    let reached = m.task("x").unwrap().review_history();
    assert_eq!(reached[0].receipt_digests, [sha256(b"quota")]);
    assert_eq!(reached[0].attempt_id, reached[1].attempt_id);
    assert_eq!(reached[1].commit, candidate.commit);
    assert!(reached[1].accepted);
}

fn ended<'a>(task: Option<&'a str>, intent: &'a str, receipt: &'a str) -> TerminalReview<'a> {
    TerminalReview {
        mission_id: "mission",
        generation: 1,
        task,
        reviewer: "reviewer",
        intent_id: intent,
        receipt_digest: receipt,
        reason: Interruption::Quota,
    }
}

#[test]
fn quota_releases_only_the_terminated_review_and_keeps_its_consumed_round() {
    let mut m = Mission::new("mission".into(), "objective".into(), LEAD.into(), 1).unwrap();
    run(&mut m, LEAD, Start { manifest: pin() });
    run(&mut m, LEAD, plan(vec![task("x", &[]), task("y", &[])]));
    run(&mut m, LEAD, assign("x", "codex%3A:1", "one"));
    submit(&mut m, 1);
    let first = attempt(&m, "x");
    let assignment = m.task("x").unwrap().assignment_id.clone();
    let mut previous = String::new();
    for round in 1..=6 {
        let intent = run(&mut m, LEAD, review(1, "reviewer"));
        let id = &intent[0].id;
        let receipt = sha256(id.as_bytes());
        let revision = m.revision();
        let terminal = || ended(Some("x"), id, &receipt);
        if round > 1 {
            assert_eq!(
                m.reconcile_review(
                    Principal::Reconciler,
                    revision,
                    ended(Some("x"), id, &previous)
                ),
                Err(Error::Duplicate)
            );
        }
        previous = receipt[7..].to_string();
        assert_eq!(
            m.reconcile_review(Principal::Operator, revision, terminal()),
            Err(Error::Denied)
        );
        assert_eq!(
            m.reconcile_review(
                Principal::Reconciler,
                revision,
                TerminalReview {
                    reviewer: "other",
                    ..terminal()
                }
            ),
            Err(Error::Denied)
        );
        assert_eq!(
            m.reconcile_review(
                Principal::Reconciler,
                revision,
                TerminalReview {
                    intent_id: "other",
                    ..terminal()
                }
            ),
            Err(Error::Stale)
        );
        assert_eq!(m.active(), 1);
        m.reconcile_review(Principal::Reconciler, revision, terminal())
            .unwrap();
        assert_eq!(
            m.reconcile_review(Principal::Reconciler, revision, terminal()),
            Err(Error::Conflict)
        );
        assert_eq!(
            m.reconcile_review(Principal::Reconciler, m.revision(), terminal()),
            Err(Error::Stale)
        );
        m = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(m.active(), 0);
        assert!(!m.pending().contains_key("x"));
        let t = m.task("x").unwrap();
        assert_eq!(t.review_rounds(), round);
        assert_eq!(t.interrupted_review().unwrap().receipt_digest, receipt);
        assert_eq!(t.assignment_id, assignment);
        assert_eq!(t.attempt_id, first);
        assert_eq!(t.engineer(), Some("codex%3A:1"));
        assert_eq!(t.artifact, Some(artifact(1)));
        if round < 6 {
            assert_eq!(t.status, TaskStatus::ReviewPaused);
        }
        let pass = decision(&m, 1, passed(1));
        fail(&mut m, "reviewer", pass, Error::Conflict);
        if round == 1 {
            run(&mut m, LEAD, assign("y", "worker", "two"));
            fail(&mut m, LEAD, review(1, "reviewer"), Error::Capacity);
            let id = attempt(&m, "y");
            run(
                &mut m,
                "worker",
                Wait {
                    task: "y".into(),
                    attempt_id: id,
                    reason: "input".into(),
                },
            );
        }
    }
    assert_eq!(m.task("x").unwrap().status, TaskStatus::Blocked);
    fail(&mut m, LEAD, review(1, "reviewer"), Error::ReviewLimit);
    run(&mut m, LEAD, Resume { task: "y".into() });
    assert_eq!(m.active(), 1);
}

#[test]
fn exhausted_staging_without_verdict_does_not_complete_or_schedule_repair() {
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
    run(
        &mut m,
        "writer",
        Staged {
            inputs: BTreeMap::from([("x".into(), artifact(1))]),
            artifact: artifact(2),
        },
    );
    let request = RequestIntegrationReview {
        reviewer: "reviewer".into(),
        checkout: "qa".into(),
        manifest: pin(),
        artifact: artifact(2),
    };
    for n in 1..=6 {
        let review = run(&mut m, LEAD, request.clone());
        let id = &review[0].id;
        let receipt = sha256(id.as_bytes());
        m.reconcile_review(
            Principal::Reconciler,
            m.revision(),
            TerminalReview {
                reason: Interruption::EndedWithoutVerdict,
                ..ended(None, id, &receipt)
            },
        )
        .unwrap();
        assert_eq!(m.integration_rounds(), n);
        assert!(m.pending().is_empty());
        assert_eq!(m.active(), 0);
        fail(
            &mut m,
            "reviewer",
            ReviewIntegration {
                artifact: artifact(2),
                verdict: passed(2),
            },
            Error::Stale,
        );
        fail(
            &mut m,
            LEAD,
            Complete {
                artifact: artifact(2),
            },
            Error::Stale,
        );
        m = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    }
    assert!(m.integration_blocked());
    fail(&mut m, LEAD, request, Error::ReviewLimit);
    assert_eq!(
        m.interrupted_integration().unwrap().reason,
        Interruption::EndedWithoutVerdict
    );
}

#[test]
fn history_is_scoped_and_a_verdict_is_not_an_acceptance() {
    let mut m = start();
    run(
        &mut m,
        LEAD,
        plan(vec![task("x", &[]), task("private-y", &[])]),
    );
    run(&mut m, LEAD, assign("x", "codex%3A:1", "private-worktree"));
    submit(&mut m, 1);
    let reviewer = "native%3A:độc lập/🔥";
    let original = attempt(&m, "x");
    run(&mut m, LEAD, review(1, reviewer));
    assert_eq!(
        m.task("x").unwrap().review_history()[0].decision,
        ReviewDecision::Unresolved
    );
    let finding = "Preserve literal <diff> & Unicode 🗂";
    let repair = decision(
        &m,
        1,
        Verdict::RequestChanges {
            finding: finding.into(),
        },
    );
    run(&mut m, reviewer, repair);
    run(&mut m, LEAD, Revise { task: "x".into() });
    submit(&mut m, 2);
    run(&mut m, LEAD, review(2, reviewer));
    let pass = decision(&m, 2, passed(2));
    run(&mut m, reviewer, pass);
    assert!(m.integration_history().is_empty());
    assert!(m.task("private-y").unwrap().review_history().is_empty());
    let before = serde_json::to_vec(&m).unwrap();
    let lines = m.task("x").unwrap().review_history();
    assert!(lines.iter().all(|line| !line.accepted));
    let public = serde_json::to_value(lines).unwrap();
    assert_eq!(
        public,
        serde_json::json!([
            {"round":1,"reviewer":reviewer,"attemptId":original,"commit":artifact(1).commit,
            "digest":artifact(1).digest,"decision":"request_changes","finding":finding,
            "reason":null,"receiptDigests":[],"accepted":false},
            {"round":2,"reviewer":reviewer,"attemptId":attempt(&m,"x"),"commit":artifact(2).commit,
            "digest":artifact(2).digest,"decision":"pass","finding":null,
            "reason":null,"receiptDigests":[sha256(b"receipt")],"accepted":false}
        ])
    );
    assert_eq!(serde_json::to_vec(&m).unwrap(), before);
    run(
        &mut m,
        LEAD,
        Accept {
            task: "x".into(),
            artifact: artifact(2),
        },
    );
    let restored: Mission = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    let history = restored.task("x").unwrap().review_history();
    assert!(!history[0].accepted);
    assert!(history[1].accepted);
    assert_eq!(history[0].finding, Some(finding));
}

#[test]
fn stopped_review_is_unresolved_not_implicitly_passed_or_rejected() {
    let mut m = single();
    submit(&mut m, 1);
    let requested = run(&mut m, LEAD, review(1, "reviewer"));
    run(&mut m, LEAD, Stop);
    let generation = m.generation();
    run(
        &mut m,
        LEAD,
        Quiesced {
            generation,
            stopped_intents: [requested[0].id.clone()].into(),
        },
    );
    let history = m.task("x").unwrap().review_history();
    assert_eq!(history[0].decision, ReviewDecision::Unresolved);
    assert!(!history[0].accepted);
    assert!(history[0].receipt_digests.is_empty());
}

#[path = "mission/revision.rs"]
mod revision;
