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
fn restored_resume_requires_complete_prerequisite_pin_roster() {
    let mut m = start();
    run(&mut m, LEAD, plan(vec![task("x", &[]), task("y", &["x"])]));
    run(&mut m, LEAD, assign("x", "codex%3A:1", "one"));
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
    run(&mut m, LEAD, assign("y", "b", "two"));
    let attempt = attempt(&m, "y");
    let assignment = m.task("y").unwrap().assignment_id.clone();
    let pins = m.task("y").unwrap().pins.clone();
    assert_eq!(pins, BTreeMap::from([("x".into(), artifact(1))]));
    run(
        &mut m,
        "b",
        Wait {
            task: "y".into(),
            attempt_id: attempt.clone(),
            reason: "waiting for input".into(),
        },
    );
    let persisted = serde_json::to_value(&m).unwrap();
    // A syntactically valid restored task can lose a map entry while the
    // immutable graph, accepted artifact and assignment remain intact.
    let mut incomplete = persisted.clone();
    assert_eq!(
        incomplete["tasks"]["y"]["pins"].as_object_mut().unwrap().remove("x"),
        Some(serde_json::to_value(artifact(1)).unwrap())
    );
    let mut restored: Mission = serde_json::from_value(incomplete).unwrap();
    assert_eq!(restored.task("y").unwrap().status, TaskStatus::Waiting);
    fail(
        &mut restored,
        LEAD,
        Resume { task: "y".into() },
        Error::Dependency,
    );

    let mut intact: Mission = serde_json::from_value(persisted).unwrap();
    let previous_intent = intact.pending().get("y").unwrap().clone();
    let next = run(&mut intact, LEAD, Resume { task: "y".into() });
    assert_eq!(next.len(), 1);
    let intent = &next[0];
    assert_eq!(intent.kind, "engineer.continue");
    assert_eq!(intent.payload["attempt_id"], attempt);
    assert_eq!(intent.payload["assignment_id"], assignment);
    assert_eq!(intent.payload["actor"], "b");
    assert_eq!(intent.payload["worktree"], "two");
    assert_eq!(intent.payload["dependencies"], serde_json::to_value(&pins).unwrap());
    assert_eq!(intact.task("y").unwrap().pins, pins);
    assert_eq!(intact.task("y").unwrap().status, TaskStatus::Running);
    assert_eq!(intact.pending().get("y"), Some(&intent.id));
    assert_ne!(intent.id, previous_intent);
    assert!(intact.task("y").unwrap().wait_reason.is_none());
    assert_eq!(intact.task("y").unwrap().attempt_id, attempt);
    assert_eq!(intact.task("y").unwrap().assignment_id, assignment);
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
        Self::with_mode(actor, role, tree, Mode::Supervised)
    }
    fn with_mode(actor: &str, role: Role, tree: &str, mode: Mode) -> Self {
        let mut profiles = ProfileService::default();
        let mut profile = profiles.detail(LOCAL_PLANNING, 1).unwrap().clone();
        profile.role = role;
        profile.mode = mode;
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
    assert!(before[0].criterion_receipts().is_none());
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
    assert!(reached[0].criterion_receipts().is_none());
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
    assert!(lines[0].criterion_receipts().is_none()); // RequestChanges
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

// Use the existing native admission fixture with a real resolved manifest,
// scoped dispatch and candidate observation; no external checkout or provider.
fn pending_candidate_fixture(mode: Mode) -> (Mission, Party, Party, Intent, Artifact) {
    let lead = Party::new(LEAD, Role::Lead, "lead");
    let engineer = Party::new("engineer", Role::Engineer, "one");
    let reviewer = Party::with_mode("reviewer", Role::Reviewer, "two", mode);
    let mut m = Mission::new("mission".into(), "objective".into(), LEAD.into(), 2).unwrap();
    let first = m.start_native(lead.manifest.clone()).unwrap();
    authorized(
        &mut m,
        lead.command(Some(&first[0].id), Observation::None),
        plan(vec![task("x", &[]), task("other", &[])]),
    );
    let empty = BTreeMap::new();
    let assigned = authorized(
        &mut m,
        lead.command(None, engineer.target(&empty, None)),
        Assign {
            task: "x".into(),
            engineer: "engineer".into(),
            worktree: "one".into(),
            manifest: engineer.pin(),
        },
    );
    let candidate = artifact(1);
    let submission = Submit {
        task: "x".into(),
        attempt_id: attempt(&m, "x"),
        artifact: candidate.clone(),
    };
    authorized(
        &mut m,
        engineer.command(
            Some(&assigned[0].id),
            Observation::Candidate {
                artifact: &candidate,
                inputs: &empty,
                checks: &[],
                input_checks: &InputChecks::new(),
            },
        ),
        submission,
    );
    let intent = request_candidate(&mut m, &lead, &reviewer, &candidate);
    (m, lead, reviewer, intent, candidate)
}

fn request_candidate(
    m: &mut Mission,
    lead: &Party,
    reviewer: &Party,
    candidate: &Artifact,
) -> Intent {
    let empty = BTreeMap::new();
    authorized(
        m,
        lead.command(None, reviewer.target(&empty, Some(candidate))),
        RequestReview {
            task: "x".into(),
            reviewer: "reviewer".into(),
            checkout: "two".into(),
            manifest: reviewer.pin(),
            artifact: candidate.clone(),
        },
    )
    .remove(0)
}

fn assert_candidate_projection(
    m: &Mission,
    intent: &Intent,
    actor: &str,
    manifest: &Manifest,
    expected: Option<&Artifact>,
) {
    let before = serde_json::to_vec(m).unwrap();
    assert_eq!(m.pending_review_candidate(intent, actor, manifest), expected);
    assert_eq!(serde_json::to_vec(m).unwrap(), before);
}

#[test]
fn pending_review_candidate_exact_after_reload_and_checkpoint() {
    let (mut m, _, reviewer, intent, candidate) = pending_candidate_fixture(Mode::Supervised);
    assert_eq!(m.task("x").unwrap().review_rounds(), 1);
    assert_eq!(m.pending().get("x"), Some(&intent.id));
    assert_candidate_projection(&m, &intent, "reviewer", &reviewer.manifest, Some(&candidate));
    let generation = m.generation();
    let ids = [intent.id.clone()].into();
    let old_revision = m.revision();
    m.permission_checkpoint(generation, &ids).unwrap();
    assert!(m.revision() > old_revision);
    let bytes = serde_json::to_vec(&m).unwrap();
    let restored: Mission = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
    assert_candidate_projection(
        &restored, &intent, "reviewer", &reviewer.manifest, Some(&candidate),
    );
    assert_eq!(restored.task("x").unwrap().review_rounds(), 1);
    assert_eq!(restored.task("x").unwrap().review_history()[0].decision, ReviewDecision::Unresolved);
}

#[test]
fn pending_review_candidate_rejects_wrong_intent_or_manifest() {
    let (m, lead, reviewer, intent, _) = pending_candidate_fixture(Mode::Supervised);
    for actor in ["reviewer-other", LEAD, "engineer", ""] {
        assert_candidate_projection(&m, &intent, actor, &reviewer.manifest, None);
    }
    let unrelated = Party::new("reviewer-other", Role::Reviewer, "two");
    let wrong_tree = Party::new("reviewer", Role::Reviewer, "different");
    for wrong in [&lead.manifest, &unrelated.manifest, &wrong_tree.manifest] {
        assert_candidate_projection(&m, &intent, "reviewer", wrong, None);
    }
    // Keep the exact pin while changing the deserialized resolved snapshot.
    let mut invalid = serde_json::to_value(&reviewer.manifest).unwrap();
    invalid["snapshot"]["effective_model"] = serde_json::json!("tampered");
    let invalid: Manifest = serde_json::from_value(invalid).unwrap();
    assert_eq!(invalid.pin(), reviewer.manifest.pin());
    assert_candidate_projection(&m, &intent, "reviewer", &invalid, None);

    let mut wrong = intent.clone();
    wrong.kind = "integration.review".into();
    assert_candidate_projection(&m, &wrong, "reviewer", &reviewer.manifest, None);
    wrong = intent.clone();
    wrong.generation += 1;
    assert_candidate_projection(&m, &wrong, "reviewer", &reviewer.manifest, None);
    wrong = intent.clone();
    wrong.id = sha256(b"other pending id");
    assert_candidate_projection(&m, &wrong, "reviewer", &reviewer.manifest, None);

    for (key, replacement) in [
        ("task_id", serde_json::json!("other")),
        ("assignment_id", serde_json::json!(sha256(b"wrong assignment"))),
        ("attempt_id", serde_json::json!(sha256(b"wrong attempt"))),
        ("mission_id", serde_json::json!("other-mission")),
        ("generation", serde_json::json!(2)),
        ("dependencies", serde_json::json!({"unexpected":artifact(2)})),
        ("criteria", serde_json::json!([])),
        ("extra_unknown", serde_json::json!(true)),
    ] {
        let mut wrong = intent.clone();
        wrong.payload[key] = replacement;
        assert_candidate_projection(&m, &wrong, "reviewer", &reviewer.manifest, None);
    }
    let mut wrong = intent.clone();
    wrong.payload["candidate"]["digest"] = serde_json::json!(sha256(b"same commit, wrong digest"));
    assert_candidate_projection(&m, &wrong, "reviewer", &reviewer.manifest, None);
    wrong = intent.clone();
    wrong.payload["reviewer"]["actor"] = serde_json::json!("other-reviewer");
    assert_candidate_projection(&m, &wrong, "reviewer", &reviewer.manifest, None);
    wrong = intent.clone();
    wrong.payload["reviewer"]["worktree"] = serde_json::json!("other-tree");
    assert_candidate_projection(&m, &wrong, "reviewer", &reviewer.manifest, None);
}

#[test]
fn pending_review_candidate_omits_legacy_or_inconsistent_persisted_source() {
    let (m, _, reviewer, intent, _) = pending_candidate_fixture(Mode::Supervised);
    let original = serde_json::to_value(m).unwrap();
    let reject = |changed: serde_json::Value| {
        let restored: Mission = serde_json::from_value(changed).unwrap();
        assert_candidate_projection(&restored, &intent, "reviewer", &reviewer.manifest, None);
    };
    let mut changed = original.clone();
    changed.as_object_mut().unwrap().remove("native_lead");
    reject(changed);
    let mut changed = original.clone();
    changed["lead_manifest"]["manifest_digest"] = serde_json::json!(sha256(b"other lead pin"));
    reject(changed);
    let mut changed = original.clone();
    changed["native_lead"]["snapshot"]["worktree"] = serde_json::json!("tampered tree");
    reject(changed);
    let mut changed = original.clone();
    changed["pending"]["other"] = serde_json::json!(intent.id);
    reject(changed);
    let mut changed = original.clone();
    changed["pending"].as_object_mut().unwrap().remove("x");
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["assignment"]["actor"] = serde_json::json!("reviewer");
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["assignment"]["worktree"] = serde_json::json!("two");
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["artifact"]["digest"] = serde_json::json!(sha256(b"changed artifact"));
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["reviews"][0]["attempt_id"] = serde_json::json!(sha256(b"stale"));
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["reviews"][0]["decision"] = serde_json::json!(passed(1));
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["reviews"][0]["interrupted"] = serde_json::json!({
        "intent_id":intent.id, "receipt_digest":sha256(b"closed"), "reason":"quota"
    });
    reject(changed.clone());
    changed["tasks"]["x"]["reviews"][0]["decision"] = serde_json::json!(passed(1));
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["spec"]["dependencies"] = serde_json::json!(["other"]);
    reject(changed);
    let mut changed = original.clone();
    // Only Stage can populate this field, and that transition leaves Running.
    changed["staging"] = serde_json::json!({
        "writer":{"actor":"writer","worktree":"stage","manifest":pin()},
        "inputs":{},"artifact":null,"reviews":[]
    });
    reject(changed);
    let mut changed = original.clone();
    changed["tasks"]["x"]["status"] = serde_json::json!("reviewed");
    reject(changed);
    let mut changed = original;
    changed["generation"] = serde_json::json!(2);
    reject(changed);
}

#[test]
fn pending_review_candidate_omits_non_supervised_and_consumed_but_accepts_fresh_review() {
    // Actual native reducer accepts this Ask job, but it is not a Supervised
    // setup approval candidate. The projection must not conflate them.
    let (ask, _, ask_reviewer, ask_intent, _) = pending_candidate_fixture(Mode::Ask);
    assert_eq!(ask.pending().get("x"), Some(&ask_intent.id));
    assert_candidate_projection(&ask, &ask_intent, "reviewer", &ask_reviewer.manifest, None);

    let (mut m, lead, reviewer, previous, candidate) = pending_candidate_fixture(Mode::Supervised);
    m.reconcile_review(
        Principal::Reconciler,
        m.revision(),
        ended(Some("x"), &previous.id, &sha256(b"review ended")),
    )
    .unwrap();
    assert_candidate_projection(&m, &previous, "reviewer", &reviewer.manifest, None);
    let fresh = request_candidate(&mut m, &lead, &reviewer, &candidate);
    assert_ne!(fresh.id, previous.id);
    assert_eq!(m.task("x").unwrap().review_rounds(), 2);
    assert_candidate_projection(&m, &previous, "reviewer", &reviewer.manifest, None);
    assert_candidate_projection(&m, &fresh, "reviewer", &reviewer.manifest, Some(&candidate));

    // A second unresolved, consumed or contradictory historical row is not
    // a unique subject, even though the latest intent still remains pending.
    let recorded = serde_json::to_value(&m).unwrap();
    let reject = |bad: serde_json::Value| {
        let restored: Mission = serde_json::from_value(bad).unwrap();
        assert_candidate_projection(&restored, &fresh, "reviewer", &reviewer.manifest, None);
    };
    let mut malformed = recorded.clone();
    malformed["tasks"]["x"]["reviews"][0].as_object_mut().unwrap().remove("interrupted");
    reject(malformed.clone());
    // A prior PASS could not precede a new pending task review.
    malformed["tasks"]["x"]["reviews"][0]["decision"] = serde_json::json!(passed(1));
    reject(malformed.clone());
    // RequestChanges must have minted a new attempt through Revise.
    malformed["tasks"]["x"]["reviews"][0]["decision"] =
        serde_json::json!(Verdict::RequestChanges { finding: "Repair".into() });
    reject(malformed);
    let mut malformed = recorded.clone();
    malformed["tasks"]["x"]["reviews"][0]["artifact"]["digest"] =
        serde_json::json!(sha256(b"same attempt and commit, different digest"));
    reject(malformed);
    let mut malformed = recorded.clone();
    malformed["tasks"]["x"]["reviews"][0]["artifact"]["commit"] =
        serde_json::json!(artifact(2).commit);
    reject(malformed);
    let mut malformed = recorded.clone();
    malformed["tasks"]["x"]["reviews"][0]["interrupted"]["intent_id"] = serde_json::json!(fresh.id);
    reject(malformed);
    let mut malformed = recorded;
    malformed["tasks"]["x"]["reviews"][0]["interrupted"]["receipt_digest"] = serde_json::json!("bad");
    reject(malformed);

    let verdict = passed(1);
    let Verdict::Pass { evidence } = &verdict else { unreachable!() };
    let action = decision(&m, 1, verdict.clone());
    authorized(
        &mut m,
        reviewer.command(
            Some(&fresh.id),
            Observation::Candidate {
                artifact: &candidate,
                inputs: &BTreeMap::new(),
                checks: evidence,
                input_checks: &InputChecks::new(),
            },
        ),
        action,
    );
    assert_candidate_projection(&m, &fresh, "reviewer", &reviewer.manifest, None);
    let history = m.task("x").unwrap().review_history();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].decision, ReviewDecision::Interrupted);
    assert_eq!(history[1].decision, ReviewDecision::Pass);
    assert!(!history[1].accepted);
}

#[test]
fn pending_review_candidate_accepts_real_new_attempt_after_request_changes() {
    let (mut m, lead, reviewer, first, candidate) =
        pending_candidate_fixture(Mode::Supervised);
    let engineer = Party::new("engineer", Role::Engineer, "one");
    let old_attempt = attempt(&m, "x");
    let empty = BTreeMap::new();
    let repair = decision(&m, 1, Verdict::RequestChanges { finding: "Repair".into() });
    authorized(
        &mut m,
        reviewer.command(
            Some(&first.id),
            Observation::Candidate {
                artifact: &candidate, inputs: &empty, checks: &[], input_checks: &InputChecks::new(),
            },
        ),
        repair,
    );
    assert_candidate_projection(&m, &first, "reviewer", &reviewer.manifest, None);
    let revised = authorized(
        &mut m,
        lead.command(None, engineer.target(&empty, Some(&candidate))),
        Revise { task: "x".into() },
    );
    let new_attempt = attempt(&m, "x");
    assert_ne!(old_attempt, new_attempt);
    let second = artifact(2);
    authorized(
        &mut m,
        engineer.command(
            Some(&revised[0].id),
            Observation::Candidate {
                artifact: &second, inputs: &empty, checks: &[], input_checks: &InputChecks::new(),
            },
        ),
        Submit { task:"x".into(), attempt_id:new_attempt, artifact:second.clone() },
    );
    let fresh = request_candidate(&mut m, &lead, &reviewer, &second);
    let restored: Mission = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    assert_candidate_projection(&restored, &first, "reviewer", &reviewer.manifest, None);
    assert_candidate_projection(&restored, &fresh, "reviewer", &reviewer.manifest, Some(&second));
    assert_eq!(restored.task("x").unwrap().review_history()[0].decision, ReviewDecision::RequestChanges);

    // Blank findings or an apparent interruption that crosses attempts
    // cannot make that same pending source valid.
    let mut wrong = serde_json::to_value(&restored).unwrap();
    wrong["tasks"]["x"]["reviews"][0]["decision"] =
        serde_json::json!(Verdict::RequestChanges { finding: " ".into() });
    let bad: Mission = serde_json::from_value(wrong.clone()).unwrap();
    assert_candidate_projection(&bad, &fresh, "reviewer", &reviewer.manifest, None);
    wrong["tasks"]["x"]["reviews"][0]["decision"] = serde_json::Value::Null;
    wrong["tasks"]["x"]["reviews"][0]["interrupted"] = serde_json::json!({
        "intent_id":first.id, "receipt_digest":sha256(b"old ended"), "reason":"quota"
    });
    let bad: Mission = serde_json::from_value(wrong).unwrap();
    assert_candidate_projection(&bad, &fresh, "reviewer", &reviewer.manifest, None);
}

// A real modeled ProfileService role-tree allocation, as the server
// binds an admitted mission template to one actor. Seed and actual tree
// differ; the production companion receives the seed, not this resolved
// authority-bearing Manifest, and never calls resolve_role_tree itself.
fn modeled_engineer_seed_and_assignment(mode: Mode) -> (Manifest, Party) {
    let mut profiles = ProfileService::default();
    let mut profile = profiles.detail(LOCAL_PLANNING, 1).unwrap().clone();
    profile.role = Role::Engineer;
    profile.mode = mode;
    profile.runtime = "codex".into();
    profile.provider_instance = "provider".into();
    profile.worktree = "mission".into();
    profile.model = "test-model".into();
    profiles.apply("profile.create", serde_json::json!({
        "id":"engineer","name":"Engineer","profileVersion":0,"profile":profile
    })).unwrap();
    let seed_tree = format!("slp-{}", &sha256(b"mission\0engineer-seed")[7..]);
    let actual_tree = format!("slp-{}", &sha256(b"mission\0engineer")[7..]);
    let scope = LaunchScope {
        actor: "engineer".into(), role: Role::Engineer,
        mission_id: Some("mission".into()), provider: "codex".into(),
        instance_id: "provider".into(), thread_id: "thread-engineer".into(),
        session_id: "session-engineer".into(), generation: 1, context_epoch: 1,
        model: "test-model".into(), injection: Injection::AdditionalContext,
    };
    let mut host = LaunchContext {
        environment: profile.environment,
        worktree: seed_tree,
        context_id: scope.context_id(), provider_instance: profile.provider_instance,
        runtime: profile.runtime, model: profile.model, reasoning: None,
        injection: Injection::AdditionalContext, system: Default::default(),
        operator: Default::default(), supported: Default::default(),
        enforced: Default::default(), approvals_supported: true,
        skill_bodies: Default::default(),
    };
    let seed = profiles.resolve("engineer", 1, Role::Engineer, &host).unwrap();
    host.worktree = actual_tree;
    let manifest = profiles.resolve_role_tree(&seed, &host).unwrap();
    let mut expected = seed.snapshot().clone();
    expected.worktree.clone_from(&host.worktree);
    assert_eq!(manifest.snapshot(), &expected);
    assert_ne!(manifest.snapshot().worktree, seed.snapshot().worktree);
    assert_ne!(manifest.pin(), seed.pin());
    let payload = profiles.prepare_launch(manifest.pin(), scope, &host).unwrap();
    let receipt = payload.receipt(&payload.additional_context().unwrap(), None).unwrap();
    (seed, Party { manifest, payload, receipt })
}

// Same actual native admission transitions as pending_candidate_fixture;
// keep both the exact historical seed and the actual allocated Engineer
// binding instead of reconstructing an attempt from a later receipt. Pure modeled inputs only.
fn pending_engineer_candidate_fixture(
    engineer_mode: Mode,
    reviewer_mode: Mode,
) -> (Mission, Party, Manifest, Party, Party, Intent, Artifact) {
    let lead = Party::new(LEAD, Role::Lead, "lead");
    let (seed, engineer) = modeled_engineer_seed_and_assignment(engineer_mode);
    let reviewer = Party::with_mode("reviewer", Role::Reviewer, "two", reviewer_mode);
    let mut m = Mission::new("mission".into(), "objective".into(), LEAD.into(), 2).unwrap();
    let first = m.start_native(lead.manifest.clone()).unwrap();
    authorized(
        &mut m,
        lead.command(Some(&first[0].id), Observation::None),
        plan(vec![task("x", &[])]),
    );
    let empty = BTreeMap::new();
    let assigned = authorized(
        &mut m,
        lead.command(None, engineer.target(&empty, None)),
        Assign {
            task: "x".into(),
            engineer: "engineer".into(),
            worktree: engineer.manifest.snapshot().worktree.clone(),
            manifest: engineer.pin(),
        },
    );
    let candidate = artifact(1);
    let submission = Submit {
        task: "x".into(),
        attempt_id: attempt(&m, "x"),
        artifact: candidate.clone(),
    };
    authorized(
        &mut m,
        engineer.command(
            Some(&assigned[0].id),
            Observation::Candidate {
                artifact: &candidate,
                inputs: &empty,
                checks: &[],
                input_checks: &InputChecks::new(),
            },
        ),
        submission,
    );
    let intent = request_candidate(&mut m, &lead, &reviewer, &candidate);
    (m, lead, seed, engineer, reviewer, intent, candidate)
}

fn assert_engineer_candidate_projection(
    m: &Mission,
    intent: &Intent,
    reviewer: &Party,
    engineer_actor: &str,
    engineer_tree: &str,
    engineer_seed: &Manifest,
    expected: Option<&Artifact>,
) {
    let before = serde_json::to_vec(m).unwrap();
    assert_eq!(
        m.pending_review_candidate_with_engineer(
            intent, "reviewer", &reviewer.manifest, engineer_actor, engineer_tree, engineer_seed,
        ),
        expected,
    );
    assert_eq!(serde_json::to_vec(m).unwrap(), before);
}

#[test]
fn pending_review_candidate_with_engineer_exact_current_and_reload() {
    for mode in [Mode::Ask, Mode::Supervised, Mode::FullAccess] {
        let (mut m, _, seed, engineer, reviewer, intent, candidate) =
            pending_engineer_candidate_fixture(mode, Mode::Supervised);
        assert_candidate_projection(&m, &intent, "reviewer", &reviewer.manifest, Some(&candidate));
        assert_eq!(m.task("x").unwrap().engineer(), Some("engineer"));
        assert_ne!(seed.pin(), engineer.manifest.pin());
        assert_eq!(m.task("x").unwrap().worktree(), Some(engineer.manifest.snapshot().worktree.as_str()));
        assert_engineer_candidate_projection(
            &m, &intent, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, Some(&candidate),
        );
        let generation = m.generation();
        let revision = m.revision();
        m.permission_checkpoint(generation, &[intent.id.clone()].into()).unwrap();
        assert!(m.revision() > revision);
        let bytes = serde_json::to_vec(&m).unwrap();
        let restored: Mission = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
        assert_engineer_candidate_projection(
            &restored, &intent, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, Some(&candidate),
        );
    }
    // A genuinely admitted Ask Reviewer still has a pending review, but not
    // the Supervised setup subject this accessor is meant to qualify.
    let (m, _, seed, engineer, reviewer, intent, _) =
        pending_engineer_candidate_fixture(Mode::Ask, Mode::Ask);
    assert_eq!(m.pending().get("x"), Some(&intent.id));
    assert_engineer_candidate_projection(&m, &intent, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
}

#[test]
fn pending_review_candidate_with_engineer_omits_wrong_private_binding_and_manifest() {
    let (m, lead, seed, engineer, reviewer, intent, candidate) =
        pending_engineer_candidate_fixture(Mode::Ask, Mode::Supervised);
    for actor in ["", "other-engineer", LEAD, "reviewer"] {
        assert_engineer_candidate_projection(&m, &intent, &reviewer, actor, &engineer.manifest.snapshot().worktree, &seed, None);
    }
    let other = Party::with_mode("another-profile", Role::Engineer, "one", Mode::Ask);
    let actual_tree = engineer.manifest.snapshot().worktree.as_str();
    for wrong_tree in ["", "other-tree", seed.snapshot().worktree.as_str()] {
        assert_engineer_candidate_projection(&m, &intent, &reviewer, "engineer", wrong_tree, &seed, None);
    }
    let role = Party::with_mode("engineer", Role::Reviewer, "one", Mode::Ask);
    let mode = Party::with_mode("engineer", Role::Engineer, "one", Mode::Supervised);
    for wrong in [&other.manifest, &role.manifest, &mode.manifest, &lead.manifest] {
        assert_engineer_candidate_projection(&m, &intent, &reviewer, "engineer", actual_tree, wrong, None);
    }
    // A retained pin plus a tampered resolved snapshot is not canonical.
    let mut raw = serde_json::to_value(&seed).unwrap();
    raw["snapshot"]["prompt_digest"] = serde_json::json!(sha256(b"different prompt"));
    let corrupt: Manifest = serde_json::from_value(raw).unwrap();
    assert_eq!(corrupt.pin(), seed.pin());
    assert_engineer_candidate_projection(&m, &intent, &reviewer, "engineer", actual_tree, &corrupt, None);

    let original = serde_json::to_value(&m).unwrap();
    // These syntactically valid but different private assignment fields can
    // still satisfy the older Reviewer-only subject. They must not satisfy
    // this companion proof with the original exact Engineer.
    let mut bad_actor = original.clone();
    bad_actor["tasks"]["x"]["assignment"]["actor"] = serde_json::json!("other-engineer");
    let mut bad_tree = original.clone();
    bad_tree["tasks"]["x"]["assignment"]["worktree"] = serde_json::json!("other-tree");
    let mut bad_pin = original.clone();
    bad_pin["tasks"]["x"]["assignment"]["manifest"] = serde_json::json!(other.pin());
    for value in [bad_actor, bad_tree, bad_pin] {
        let changed: Mission = serde_json::from_value(value).unwrap();
        assert_candidate_projection(&changed, &intent, "reviewer", &reviewer.manifest, Some(&candidate));
        assert_engineer_candidate_projection(&changed, &intent, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
    }
    let mut missing = original.clone();
    missing["tasks"]["x"].as_object_mut().unwrap().remove("assignment");
    let missing: Mission = serde_json::from_value(missing).unwrap();
    assert_engineer_candidate_projection(&missing, &intent, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
    let mut legacy = original;
    legacy.as_object_mut().unwrap().remove("native_lead");
    let legacy: Mission = serde_json::from_value(legacy).unwrap();
    assert_engineer_candidate_projection(&legacy, &intent, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
}

#[test]
fn pending_review_candidate_with_engineer_exact_revised_attempt_not_old_intent() {
    let (mut m, lead, seed, engineer, reviewer, first, candidate) =
        pending_engineer_candidate_fixture(Mode::Ask, Mode::Supervised);
    let old_attempt = attempt(&m, "x");
    let empty = BTreeMap::new();
    let repair = decision(&m, 1, Verdict::RequestChanges { finding: "Repair".into() });
    authorized(
        &mut m,
        reviewer.command(
            Some(&first.id),
            Observation::Candidate {
                artifact: &candidate, inputs: &empty, checks: &[], input_checks: &InputChecks::new(),
            },
        ),
        repair,
    );
    assert_engineer_candidate_projection(&m, &first, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
    let revised = authorized(
        &mut m,
        lead.command(None, engineer.target(&empty, Some(&candidate))),
        Revise { task: "x".into() },
    );
    let new_attempt = attempt(&m, "x");
    assert_ne!(old_attempt, new_attempt);
    assert_eq!(m.task("x").unwrap().engineer(), Some("engineer"));
    assert_eq!(m.task("x").unwrap().worktree(), Some(engineer.manifest.snapshot().worktree.as_str()));
    let second = artifact(2);
    authorized(
        &mut m,
        engineer.command(
            Some(&revised[0].id),
            Observation::Candidate {
                artifact: &second, inputs: &empty, checks: &[], input_checks: &InputChecks::new(),
            },
        ),
        Submit { task: "x".into(), attempt_id: new_attempt, artifact: second.clone() },
    );
    let fresh = request_candidate(&mut m, &lead, &reviewer, &second);
    assert_ne!(first.id, fresh.id);
    let bytes = serde_json::to_vec(&m).unwrap();
    let restored: Mission = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
    assert_engineer_candidate_projection(&restored, &first, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
    assert_engineer_candidate_projection(
        &restored, &fresh, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, Some(&second),
    );
    // The fresh ID is not enough if the supplied attempt or candidate is old.
    let mut wrong = fresh.clone();
    wrong.payload["attempt_id"] = serde_json::json!(old_attempt);
    assert_engineer_candidate_projection(&restored, &wrong, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
    wrong = fresh.clone();
    wrong.payload["candidate"] = serde_json::json!(candidate);
    assert_engineer_candidate_projection(&restored, &wrong, &reviewer, "engineer", &engineer.manifest.snapshot().worktree, &seed, None);
    assert_eq!(restored.task("x").unwrap().review_history()[0].decision, ReviewDecision::RequestChanges);
}

#[path = "mission/revision.rs"]
mod revision;


#[test]
fn scoped_criterion_pairs_preserve_exact_evidence_and_old_domain_history_wire() {
    let nfc = "cà";
    let nfd = "ca\u{300}";
    let stage_id = nfc; // same raw ID, distinct staging artifact/receipt
    let mut m = start();
    let mut spec = task("x", &[]);
    spec.criteria = [nfc, nfd].into_iter().map(|id| Criterion { id: id.into(), ..criterion() }).collect();
    run(&mut m, LEAD, Plan {
        tasks: vec![spec],
        integration: vec![Criterion { id: stage_id.into(), ..criterion() }],
    });
    run(&mut m, LEAD, assign("x", "codex%3A:1", "one"));
    submit(&mut m, 1);
    run(&mut m, LEAD, review(1, "reviewer"));
    let duplicate_receipt = sha256(b"same-recorded-receipt");
    let duplicate = decision(&m, 1, Verdict::Pass { evidence: [nfc,nfc].into_iter().map(|id| Evidence {
        criterion:id.into(),artifact:artifact(1),receipt:duplicate_receipt.clone(),
    }).collect() });
    fail(&mut m, "reviewer", duplicate, Error::Stale);
    let wrong_subject = decision(&m, 1, Verdict::Pass { evidence: vec![
        Evidence { criterion:nfc.into(),artifact:artifact(9),receipt:duplicate_receipt.clone() },
        Evidence { criterion:nfd.into(),artifact:artifact(1),receipt:duplicate_receipt.clone() },
    ] });
    fail(&mut m, "reviewer", wrong_subject, Error::Stale);
    let verdict = Verdict::Pass { evidence: [nfd, nfc].into_iter().map(|id| Evidence {
        criterion: id.into(), artifact: artifact(1), receipt: duplicate_receipt.clone(),
    }).collect() };
    let action = decision(&m, 1, verdict);
    run(&mut m, "reviewer", action);
    let persisted = serde_json::to_value(&m).unwrap();
    let rows = m.task("x").unwrap().review_history();
    let pairs = rows[0].criterion_receipts().unwrap();
    assert_eq!(pairs.iter().map(|p|p.criterion_id).collect::<Vec<_>>(), [nfd,nfc]);
    assert_eq!(pairs.iter().map(|p|p.receipt_digest).collect::<Vec<_>>(), [duplicate_receipt.as_str(),duplicate_receipt.as_str()]);
    assert!(!rows[0].accepted);
    assert!(serde_json::to_value(&rows).unwrap()[0].get("criterionReceipts").is_none());
    assert_eq!(serde_json::to_value(&m).unwrap(), persisted);
    let mut malformed = persisted.clone();
    malformed["tasks"]["x"]["reviews"][0]["decision"]["evidence"][1]["criterion"] = serde_json::json!(nfd);
    let malformed: Mission = serde_json::from_value(malformed).unwrap();
    let rows = malformed.task("x").unwrap().review_history();
    assert!(rows[0].criterion_receipts().is_none());
    assert_eq!(rows[0].receipt_digests, [duplicate_receipt.as_str(),duplicate_receipt.as_str()]);
    let mut foreign = persisted.clone();
    foreign["tasks"]["x"]["reviews"][0]["decision"]["evidence"][0]["artifact"] =
        serde_json::to_value(artifact(9)).unwrap();
    let foreign: Mission = serde_json::from_value(foreign).unwrap();
    assert!(foreign.task("x").unwrap().review_history()[0].criterion_receipts().is_none());
    let mut missing = persisted.clone();
    missing["tasks"]["x"]["reviews"][0]["decision"]["evidence"].as_array_mut().unwrap().pop().unwrap();
    let missing: Mission = serde_json::from_value(missing).unwrap();
    assert!(missing.task("x").unwrap().review_history()[0].criterion_receipts().is_none());

    run(&mut m, LEAD, Accept {task:"x".into(),artifact:artifact(1)});
    run(&mut m, LEAD, Stage {writer:"writer".into(),worktree:"staging".into(),manifest:pin()});
    run(&mut m, "writer", Staged {
        inputs:BTreeMap::from([("x".into(),artifact(1))]), artifact:artifact(2),
    });
    run(&mut m, LEAD, RequestIntegrationReview {
        reviewer:"independent".into(),checkout:"qa".into(),manifest:pin(),artifact:artifact(2),
    });
    run(&mut m, "independent", ReviewIntegration {
        artifact:artifact(2),verdict:Verdict::Pass {evidence:vec![Evidence{
            criterion:stage_id.into(),artifact:artifact(2),receipt:sha256(b"stage-receipt"),
        }]},
    });
    let history=m.integration_history();
    let mapping=history[0].criterion_receipts().unwrap();
    assert_eq!(mapping.len(),1);
    assert_eq!(mapping[0].criterion_id,stage_id);
    assert_eq!(mapping[0].receipt_digest,sha256(b"stage-receipt"));
    let task_history=m.task("x").unwrap().review_history();
    assert_eq!(task_history[0].criterion_receipts().unwrap()[1].criterion_id,stage_id);
    assert_eq!(task_history[0].criterion_receipts().unwrap()[1].receipt_digest,duplicate_receipt);
    assert!(!history[0].accepted && task_history[0].accepted);
    assert!(serde_json::to_value(&history).unwrap()[0].get("criterionReceipts").is_none());
}
