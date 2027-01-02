//! Transport fixture only. All Git, policy and domain transitions below are real.
use super::*;
use std::{fs, process::Command};

fn profiles() -> ProfileService {
    let mut profiles = ProfileService::default();
    for role in ["lead", "engineer", "reviewer"] {
        let mut grants = vec![];
        for file in ["one.txt", "two.txt"] {
            grants.push(json!({"capability":"read","resource":format!("tracked:{file}")}));
            if role == "engineer" {
                grants.push(json!({"capability":"write","resource":format!("tracked:{file}")}));
            }
        }
        profiles.apply("profile.create",json!({
            "id":role,"name":role,"profileVersion":0,"profile":{
                "role":role,"runtime":"codex","provider_instance":"codex","model":"fixture","reasoning":null,
                "mode":"ask","system_prompt":format!("Pinned {role} prompt"),"skills":[],"grants":grants,
                "worktree":"mission","environment":"project","supervisor_default":false
            }
        })).unwrap();
    }
    profiles
}

fn mission() -> Mission {
    Mission::new(
        "m%3A1".into(),
        "Update two independent text files".into(),
        "lead%3A1".into(),
        2,
    )
    .unwrap()
}

fn fixture(request: &str) -> String {
    let q: Value = serde_json::from_str(request).unwrap();
    match q["operation"].as_str().unwrap(){
        "plan"=>json!({"type":"plan","tasks":[
            {"id":"one","objective":"Update one","dependencies":[],"criteria":[{"id":"c","oracle":"tracked:one.txt","expected":"revised"}]},
            {"id":"two","objective":"Update two","dependencies":[],"criteria":[{"id":"d","oracle":"tracked:two.txt","expected":"second"}]}],
            "integration":[{"id":"i","oracle":"tracked:one.txt","expected":"revised"}],"assign":["one","two"]}),
        "decide"=>{
            if !q["stage"].is_null(){
                if q["integrationReview"]["decision"]=="pass" {
                    json!({"type":"complete","commit":q["stage"]["commit"]})
                }else{json!({"type":"request_integration_review"})}
            }else if let Some(task)=q["tasks"].as_array().unwrap().iter().find(|t|t["status"]!="accepted"){
                match task["status"].as_str().unwrap(){
                    "handback"=>json!({"type":"request_review","task":task["id"]}),
                    "revision_required"=>json!({"type":"revise","task":task["id"]}),
                    "reviewed"=>json!({"type":"accept","task":task["id"],"commit":task["commit"]}),
                    _=>panic!("unexpected state")
                }
            }else{json!({"type":"stage"})}
        },
        "engineer"=>{
            if q["task"]=="two"{ json!({"type":"submit","edits":{"two.txt":"second\n"}}) }
            else if q["priorReview"].is_null() { json!({"type":"submit","edits":{"one.txt":"needs review\n"}}) }
            else{assert_eq!(q["priorReview"]["decision"]["finding"],"missing required literal"); json!({"type":"submit","edits":{"one.txt":"revised\n"}}) }
        },
        "stage"=>json!({"type":"staged","edits":{}}),
        "review" if q["allChecksPassed"]==false=>json!({"type":"request_changes","commit":q["commit"],"finding":"missing required literal"}),
        "review"=>json!({"type":"pass","commit":q["commit"]}),
        _=>panic!("unexpected operation"),
    }.to_string()
}

// Fixture only: peerReply is existing untrusted provider text, not evidence
// for role, Mission or scope. The legacy decision projection must omit this.
const SCOPE_CANARY: &str = "provider-scope-canary";

fn fixture_with_scope_canary(request: &str) -> String {
    let mut reply: Value = serde_json::from_str(&fixture(request)).unwrap();
    reply["peerReply"] = Value::String(json!({
        "actor":SCOPE_CANARY,
        "observedScopeV1":{"origin":"proposal","role":"reviewer","missionGeneration":999,"missionRevision":999}
    }).to_string());
    reply.to_string()
}

#[test]
fn file_grants_skills_and_archival_are_checked_before_send() {
    for bad in [
        "tracked:../file.rs",
        "tracked:.git/config",
        "tracked:a\\b.rs",
        "tracked:password.txt",
        "tracked:a/../x.rs",
        "tracked:src/*.rs",
        "tracked:a.rs:stream",
    ] {
        assert!(dreaming_slp::checkout::mission::tracked(bad).is_none());
    }
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().canonicalize().unwrap();
    let mut svc = profiles();
    let mut p = svc.detail("lead", 1).unwrap().clone();
    let digest = sha256(b"use the formatter");
    p.skills.push(dreaming_slp::Skill {
        id: "format".into(),
        version: "1".into(),
        digest: digest.clone(),
        required: true,
    });
    svc.apply(
        "profile.edit",
        json!({"id":"lead","name":"Lead","profileVersion":1,"profile":p}),
    )
    .unwrap();
    assert!(start(&mut mission(), &svc, "lead", 2, &data, &data).is_err());
    fs::create_dir(data.join("skills")).unwrap();
    let path = data.join("skills").join(format!("{}.md", &digest[7..]));
    fs::write(&path, "wrong bytes").unwrap();
    assert!(start(&mut mission(), &svc, "lead", 2, &data, &data).is_err());
    fs::write(&path, "use the formatter").unwrap();
    let mut m = mission();
    let plan = start(&mut m, &svc, "lead", 2, &data, &data).unwrap();
    assert_eq!(svc.lead_view(&m).unwrap().profile_version, 2);
    p.system_prompt = "Later".into();
    svc.apply(
        "profile.edit",
        json!({"id":"lead","name":"Lead","profileVersion":2,"profile":p}),
    )
    .unwrap();
    assert!(plan.current(&svc));
    assert!(!svc.lead_view(&m).unwrap().current);
    svc.apply("profile.archive", json!({"id":"lead","profileVersion":3}))
        .unwrap();
    assert!(!plan.current(&svc));
}

#[tokio::test]
async fn isolated_replies_drive_git_revision_acceptance_and_integration() {
    let temp = tempfile::Builder::new()
        .prefix("dreaming SLP %3A λ ")
        .tempdir()
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("main");
    let data = root.join("data");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&data).unwrap();
    let exe = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file() && p.is_absolute())
        .unwrap()
        .canonicalize()
        .unwrap();
    let git = |args: &[&str]| {
        let mut command = Command::new(&exe);
        command
            .current_dir(&source)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args([
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@localhost",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args);
        #[cfg(windows)]
        if let Some(path) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", path);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "fixture Git failed {:?}", args);
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "--template=", "-b", "main", "-q"]);
    for path in ["one.txt", "two.txt"] {
        fs::write(source.join(path), "seed\n").unwrap();
    }
    git(&["add", "--", "one.txt", "two.txt"]);
    git(&["commit", "-qm", "seed"]);
    let profiles = profiles();
    let mut m = mission();
    let mut plan = start(&mut m, &profiles, "lead", 1, &source, &data).unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = observed.clone();
    let scoped = Arc::new(std::sync::Mutex::new(Vec::new()));
    let scope_capture = scoped.clone();
    let host = Host {
        profiles: &profiles,
        repo: Repository {
            executable: &exe,
            root: &source,
            data: &data,
        },
        cancel: Arc::new(AtomicBool::new(false)),
        runtime: NativeRuntime::from_env(),
        observe: Observe {
            event: Arc::new(move |mission, actor, kind, text, scope| {
                assert_eq!(mission, "m%3A1");
                let record = scope.and_then(|w| w.record_for(mission, actor, kind));
                let mut events = capture.lock().unwrap();
                events.push((actor.to_owned(), kind.to_owned(), text.to_owned()));
                scope_capture.lock().unwrap().push((actor.to_owned(), kind.to_owned(), record));
            }),
            mail: Arc::new(|_, _, _| None),
        },
        fixture: Some(fixture_with_scope_canary),
    };
    let mut original = None;
    let mut parallel_epoch_checked = false;
    for _ in 0..20 {
        let phase = plan.phase().to_owned();
        // Two actual synthetic worker jobs share the immutable snapshot. Keep
        // the second witness as the result loop does for a Proposed result.
        let parallel = if plan.jobs.len() == 2 {
            let job = plan.jobs[1].clone();
            let task = m.pending().iter().find(|(_, id)| **id == job.intent.id).unwrap().0;
            let bound = workflow::job_observation_witness(&m, &job, task).unwrap();
            // Model a resumed file job at the genuine domain permission
            // checkpoint, without a proposal restore or approval route.
            let mut resumed = m.clone();
            resumed.permission_checkpoint(m.generation(), &m.pending().values().cloned().collect()).unwrap();
            let resumed_scope = workflow::job_observation_witness(&resumed, &job, task).unwrap();
            let resumed_record = resumed_scope.record_for(m.id(), &job.actor, "fileWrite").unwrap();
            assert_eq!(resumed_record.mission_revision, resumed.revision());
            assert!(resumed_record.mission_revision > m.revision());
            let mut wrong_job = job.clone();
            wrong_job.intent.payload["actor"] = json!("wrong-actor");
            assert!(workflow::job_observation_witness(&m, &wrong_job, task).is_none());
            let mut dup = serde_json::to_value(&m).unwrap();
            dup["pending"]["duplicate-fixture-task"] = json!(job.intent.id);
            let duplicate: Mission = serde_json::from_value(dup).unwrap();
            assert!(workflow::job_observation_witness(&duplicate, &job, task).is_none());
            Some((job, bound, m.revision(), plan.receipts.len()))
        } else {
            None
        };
        let outcome = host
            .advance(m, plan)
            .await
            .unwrap_or_else(|e| panic!("{phase}: {e}"));
        if let Some((job, original_scope, original_epoch, count)) = parallel {
            // This fixture's jobs finish; use the second real fixture receipt
            // as a synthetic Proposed receipt after the reducer advanced.
            // Actual approval routing is deliberately not invoked.
            assert!(outcome.mission.revision() > original_epoch);
            let (_, delivery) = outcome.plan.receipts[count..].iter()
                .find(|(_, receipt)| receipt.scope.actor == job.actor).unwrap();
            assert_eq!(delivery.scope.context_epoch, original_epoch);
            let approval = original_scope.clone().from_proposal(delivery, &job.manifest).unwrap();
            let record = approval.record_for(mission().id(), &job.actor, "approval").unwrap();
            assert_eq!(record.origin, ObservationOrigin::Proposal);
            assert_eq!(record.role, ObservationRole::Engineer);
            assert_eq!(record.mission_revision, original_epoch);
            let mut wrong = delivery.clone();
            wrong.scope.context_epoch = outcome.mission.revision();
            assert!(original_scope.clone().from_proposal(&wrong, &job.manifest).is_none());
            wrong = delivery.clone();
            wrong.scope.context_epoch = original_epoch - 1;
            assert!(original_scope.clone().from_proposal(&wrong, &job.manifest).is_none());
            wrong = delivery.clone();
            wrong.scope.actor = "other".into();
            assert!(original_scope.clone().from_proposal(&wrong, &job.manifest).is_none());
            wrong = delivery.clone();
            wrong.scope.mission_id = Some("other".into());
            assert!(original_scope.clone().from_proposal(&wrong, &job.manifest).is_none());
            wrong = delivery.clone();
            wrong.scope.generation += 1;
            assert!(original_scope.clone().from_proposal(&wrong, &job.manifest).is_none());
            wrong = delivery.clone();
            wrong.scope.role = Role::Reviewer;
            assert!(original_scope.clone().from_proposal(&wrong, &job.manifest).is_none());
            wrong = delivery.clone();
            wrong.pin.profile_version += 1;
            assert!(original_scope.from_proposal(&wrong, &job.manifest).is_none());
            parallel_epoch_checked = true;
        }
        m = outcome.mission;
        plan = serde_json::from_slice(&serde_json::to_vec(&outcome.plan).unwrap()).unwrap();
        if let Some(task) = m.task("one") {
            let current = (
                task.engineer().unwrap().to_owned(),
                task.worktree().unwrap().to_owned(),
            );
            assert_eq!(&current, original.get_or_insert(current.clone()));
            assert_ne!(task.worktree(), m.task("two").unwrap().worktree());
        }
        if outcome.done {
            break;
        }
    }
    assert_eq!(m.status(), Status::Completed);
    assert!(parallel_epoch_checked);
    {
        let scopes = scoped.lock().unwrap();
        let events = observed.lock().unwrap();
        assert_eq!(scopes.len(), events.len());
        assert!(events.iter().all(|(_, _, text)| !text.contains(SCOPE_CANARY)));
        assert!(scopes.iter().any(|(_, kind, scope)| kind == "fileRead"
            && scope.is_some_and(|s| s.role == ObservationRole::Reviewer)));
        for ((actor, kind, text), (scoped_actor, scoped_kind, record)) in events.iter().zip(scopes.iter()) {
            assert_eq!((actor, kind), (scoped_actor, scoped_kind));
            let record = record.expect("fixture host event must have bound scope");
            assert!(record.valid_for_kind(kind));
            assert!(record.mission_generation > 0 && record.mission_revision > 0);
            match kind.as_str() {
                "active" | "decision" => assert_eq!(record.origin, ObservationOrigin::Launch),
                "fileRead" | "fileWrite" => assert_eq!(record.origin, ObservationOrigin::Job),
                _ => panic!("unexpected fixture observation: {text}"),
            }
            if actor == "lead%3A1" {
                assert_eq!(record.role, ObservationRole::Lead);
            }
            if kind == "fileWrite" {
                assert_eq!(record.role, ObservationRole::Engineer);
            }
        }
    }
    {
        let events = observed.lock().unwrap();
        for expected in ["active", "decision", "fileRead", "fileWrite"] {
            assert!(events.iter().any(|(_, kind, _)| kind == expected));
        }
        assert!(events.iter().any(|(actor, kind, text)| actor == "lead%3A1"
            && kind == "decision"
            && text.contains("plan")));
        assert!(!events
            .iter()
            .any(|(_, _, text)| text.contains("Pinned ") || text.contains("needs review")));
    }
    assert_eq!(m.task("one").unwrap().review_rounds(), 2);
    assert_eq!(m.task("two").unwrap().review_rounds(), 1);
    assert!(m.integration_history().last().unwrap().accepted);
    assert!(plan.receipts.iter().all(|(turn, r)| turn.contains("%3A")
        && r.scope.thread_id.contains("%3A")
        && r.provider_acknowledged.is_none()));
    assert_eq!(
        git(&[
            "show",
            &format!("{}:one.txt", m.staged_artifact().unwrap().commit)
        ]),
        "revised\n"
    );
    assert_eq!(
        git(&[
            "show",
            &format!("{}:two.txt", m.staged_artifact().unwrap().commit)
        ]),
        "second\n"
    );
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert_eq!(
        fs::read_to_string(source.join("one.txt")).unwrap(),
        "seed\n"
    );
}

// Pure admitted local model of the real Lead -> Assign -> Submit ->
// RequestReview dispatch, using the same profile/actor/tree derivation and
// native continuation boundary. No subprocess, checkout, provider or tool.
fn review_setup_answer(
    profiles: &ProfileService,
    m: &Mission,
    actor: &str,
    manifest: &Manifest,
    data: &Path,
) -> transport::Answer {
    let profile = profiles.mission_profile(manifest.pin()).unwrap();
    let mut host = context(profile, &manifest.snapshot().worktree, data).unwrap();
    let scope = LaunchScope {
        actor: actor.into(),
        role: profile.role,
        mission_id: Some(m.id().into()),
        provider: profile.runtime.clone(),
        instance_id: profile.provider_instance.clone(),
        thread_id: format!("modeled-thread-{}", m.revision()),
        session_id: format!("modeled-session-{}", m.revision()),
        generation: m.generation(),
        context_epoch: m.revision(),
        model: profile.model.clone(),
        injection: Injection::AdditionalContext,
    };
    host.context_id = scope.context_id();
    let launch = profiles.prepare_launch(manifest.pin(), scope, &host).unwrap();
    let delivery = launch.receipt(&launch.additional_context().unwrap(), None).unwrap();
    transport::Answer {
        launch,
        delivery,
        turn: format!("modeled-turn-{}", m.revision()),
        text: String::new(),
    }
}

fn review_setup_model(mode: Mode) -> (ProfileService, Mission, Plan, Artifact) {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path();
    let mut svc = profiles();
    let mut profile = svc.detail("reviewer", 1).unwrap().clone();
    profile.mode = mode;
    svc.apply("profile.edit", json!({
        "id":"reviewer","name":"reviewer","profileVersion":1,"profile":profile
    })).unwrap();
    let mut m = mission();
    let mut plan = start(&mut m, &svc, "lead", 1, data, data).unwrap();
    plan.base = "a".repeat(40);
    let original = plan.jobs.pop().unwrap();
    let lead = original.manifest;
    let lead_actor = original.actor;
    let criterion = Criterion {
        id: "c".into(), oracle: "tracked:one.txt".into(), expected: "revised".into(),
    };
    let first = review_setup_answer(&svc, &m, &lead_actor, &lead, data);
    first.apply(&mut m, Action::Plan {
        tasks: vec![dreaming_slp::TaskSpec {
            id: "one".into(), objective: "Update one".into(),
            dependencies: vec![], criteria: vec![criterion.clone()],
        }],
        integration: vec![criterion],
    }, Some(&original.intent.id), Observation::None).unwrap();
    let engineer_actor = format!("engineer:{}", sha256(format!("{}\0one", m.id()).as_bytes()));
    let engineer_seed = plan.team.get("engineer").unwrap();
    let engineer = svc.resolve_role_tree(
        engineer_seed,
        &context(svc.mission_profile(engineer_seed.pin()).unwrap(),
                 &tree_id(&m, &engineer_actor), data).unwrap(),
    ).unwrap();
    let empty = BTreeMap::new();
    let assigned = first.apply(&mut m, Action::Assign {
        task: "one".into(), engineer: engineer_actor.clone(),
        worktree: engineer.snapshot().worktree.clone(), manifest: engineer.pin().clone(),
    }, None, Observation::Dispatch {
        actor: &engineer_actor, manifest: &engineer, inputs: &empty, candidate: None,
    }).unwrap().remove(0);
    plan.receipts.push((first.turn, first.delivery));
    let artifact = Artifact { commit: "b".repeat(40), digest: sha256(b"modeled-candidate") };
    let attempt_id = m.task("one").unwrap().attempt_id.clone();
    let submit = review_setup_answer(&svc, &m, &engineer_actor, &engineer, data);
    submit.apply(&mut m, Action::Submit {
        task: "one".into(), attempt_id, artifact: artifact.clone(),
    }, Some(&assigned.id), Observation::Candidate {
        artifact: &artifact, inputs: &empty, checks: &[], input_checks: &InputChecks::new(),
    }).unwrap();
    plan.receipts.push((submit.turn, submit.delivery));
    let reviewer_actor = format!("reviewer:{}:{}", m.id(), m.revision());
    let seed = plan.team.get("reviewer").unwrap();
    let reviewer = svc.resolve_role_tree(
        seed,
        &context(svc.mission_profile(seed.pin()).unwrap(),
                 &tree_id(&m, &reviewer_actor), data).unwrap(),
    ).unwrap();
    let request = review_setup_answer(&svc, &m, &lead_actor, &lead, data);
    let intent = request.apply(&mut m, Action::RequestReview {
        task: "one".into(), reviewer: reviewer_actor.clone(),
        checkout: reviewer.snapshot().worktree.clone(), manifest: reviewer.pin().clone(),
        artifact: artifact.clone(),
    }, None, Observation::Dispatch {
        actor: &reviewer_actor, manifest: &reviewer, inputs: &empty, candidate: Some(&artifact),
    }).unwrap().remove(0);
    plan.jobs.push(Job { intent, actor: reviewer_actor, manifest: reviewer });
    plan.receipts.push((request.turn, request.delivery));
    // Exactly the actual Host::advance suspension rules, no artificial
    // awaiting_approval status for the Ask-mode negative.
    assert_eq!(plan.suspend(&mut m).unwrap(), mode == Mode::Supervised);
    (svc, m, plan, artifact)
}

#[test]
fn restored_duplicate_role_turn_batch_is_rejected_before_dispatch() {
    // The existing modeled Ask-mode review setup uses real ledger and
    // profile admission, but no checkout, subprocess or provider.
    let (profiles, mission, plan, _) = review_setup_model(Mode::Ask);
    assert_eq!(plan.jobs.len(), 1);
    assert_eq!(workflow::validate_independent_batch(&[]), Ok(()));
    assert_eq!(workflow::validate_independent_batch(&plan.jobs), Ok(()));

    let mut persisted = serde_json::to_value(&plan).unwrap();
    let jobs = persisted["jobs"].as_array_mut().unwrap();
    let exact_job = jobs[0].clone();
    jobs.push(exact_job);
    let restored: Plan = serde_json::from_value(persisted).unwrap();
    assert_eq!(restored.jobs.len(), 2);
    assert!(restored.current(&profiles));
    assert_eq!(restored.require_approval(&mission), Ok(()));
    assert_eq!(restored.jobs[0].manifest.snapshot().mode, Mode::Ask);
    assert_eq!(mission.status(), Status::Running);
    let id = &restored.jobs[0].intent.id;
    assert_eq!(mission.pending().get("one"), Some(id));
    assert_eq!(restored.jobs[0].intent.id, restored.jobs[1].intent.id);
    assert_eq!(
        serde_json::to_vec(&restored.jobs[0]).unwrap(),
        serde_json::to_vec(&restored.jobs[1]).unwrap()
    );

    let before_plan = serde_json::to_vec(&restored).unwrap();
    let before_mission = serde_json::to_vec(&mission).unwrap();
    assert_eq!(workflow::validate_independent_batch(&restored.jobs), Err(STALE));
    assert_eq!(serde_json::to_vec(&restored).unwrap(), before_plan);
    assert_eq!(serde_json::to_vec(&mission).unwrap(), before_mission);

    // This is only a positive witness for the duplicate-ID predicate;
    // other admission checks still validate any actual distinct dispatch.
    let mut distinct = restored.jobs.clone();
    distinct[1].intent.id = sha256(b"distinct-batch-predicate-fixture");
    assert_ne!(distinct[0].intent.id, distinct[1].intent.id);
    assert_eq!(workflow::validate_independent_batch(&distinct), Ok(()));
}

#[test]
fn task_review_setup_proof_preserves_gate_hash_summary_reload_and_decisions() {
    let (svc, m, plan, artifact) = review_setup_model(Mode::Supervised);
    let gate = plan.approval(&m).unwrap();
    let job = &plan.jobs[0];
    let expected_summary = format!(
        "Create private Git checkout {} for \"one\".\nBase: {}\ndependencies: {{}}\ncandidate: {}\n",
        job.manifest.snapshot().worktree, plan.base, job.intent.payload["candidate"],
    );
    assert_eq!(gate.summary, expected_summary);
    assert_eq!(gate.id, sha256(&serde_json::to_vec(&(
        "slp:approval:v1", m.id(), m.generation(), &plan.base, &plan.jobs,
        &plan.approvals.proposals, &expected_summary,
    )).unwrap()));
    let plan_bytes = serde_json::to_vec(&plan).unwrap();
    let mission_bytes = serde_json::to_vec(&m).unwrap();
    let profile_bytes = serde_json::to_vec(&svc).unwrap();
    let expected = approval::TaskReviewSetupProof {
        base_commit: &plan.base,
        candidate_commit: &artifact.commit,
        candidate_digest: &artifact.digest,
    };
    assert_eq!(plan.task_review_setup_proof(&m, &svc), Some(expected));
    assert_eq!(serde_json::to_vec(&plan).unwrap(), plan_bytes);
    assert_eq!(serde_json::to_vec(&m).unwrap(), mission_bytes);
    assert_eq!(serde_json::to_vec(&svc).unwrap(), profile_bytes);
    let again = plan.approval(&m).unwrap();
    assert_eq!((&again.id, &again.summary), (&gate.id, &gate.summary));

    let restored: Plan = serde_json::from_slice(&plan_bytes).unwrap();
    let state: Mission = serde_json::from_slice(&mission_bytes).unwrap();
    let restored_profiles: ProfileService = serde_json::from_slice(&profile_bytes).unwrap();
    assert_eq!(restored.task_review_setup_proof(&state, &restored_profiles),
        Some(approval::TaskReviewSetupProof {
            base_commit: &plan.base, candidate_commit: &artifact.commit,
            candidate_digest: &artifact.digest,
        }));
    assert_eq!(restored.approval(&state).unwrap().id, gate.id);
    assert_eq!(restored.approval(&state).unwrap().summary, gate.summary);
    for allow in [true, false] {
        let mut decided = restored.clone();
        let mut state = state.clone();
        let revision = state.revision();
        decided.decide(&mut state, &gate.id, allow).unwrap();
        assert!(state.revision() > revision);
        assert_eq!(decided.phase(), if allow { "approved" } else { "declined" });
        assert!(decided.approval(&state).is_none());
        assert!(decided.task_review_setup_proof(&state, &svc).is_none());
        assert!(decided.decide(&mut state, &gate.id, allow).is_err());
        // Even a contradictory reopened phase cannot present a consumed gate
        // as a new pending proof; decide's old stale decision check remains.
        decided.phase = "awaiting_approval".into();
        assert_eq!(decided.approval(&state).unwrap().id, gate.id);
        assert!(decided.task_review_setup_proof(&state, &svc).is_none());
        assert!(decided.decide(&mut state, &gate.id, allow).is_err());
    }
}

#[test]
fn task_review_setup_proof_omits_nonsetup_ambiguous_legacy_and_bad_subjects() {
    let (svc, m, plan, artifact) = review_setup_model(Mode::Supervised);
    let reject = |changed: &Plan, mission: &Mission| {
        let before = (serde_json::to_vec(changed).unwrap(), serde_json::to_vec(mission).unwrap());
        assert!(changed.task_review_setup_proof(mission, &svc).is_none());
        assert_eq!(serde_json::to_vec(changed).unwrap(), before.0);
        assert_eq!(serde_json::to_vec(mission).unwrap(), before.1);
    };
    let mut changed = plan.clone();
    changed.phase = "review.start".into();
    reject(&changed, &m);
    changed = plan.clone();
    changed.jobs.clear();
    reject(&changed, &m);
    changed = plan.clone();
    let duplicate = changed.jobs[0].clone();
    changed.jobs.push(duplicate);
    reject(&changed, &m);
    changed = plan.clone();
    changed.stage = Some(artifact.clone());
    reject(&changed, &m);
    for base in ["", "abc", &"A".repeat(40), &"a".repeat(64)] {
        changed = plan.clone();
        changed.base = base.into();
        reject(&changed, &m);
    }
    changed = plan.clone();
    changed.jobs[0].intent.kind = "integration.review".into();
    reject(&changed, &m);
    changed = plan.clone();
    changed.jobs[0].actor.push_str("-wrong");
    reject(&changed, &m);
    changed = plan.clone();
    changed.jobs[0].intent.payload["candidate"]["digest"] = json!(sha256(b"other artifact"));
    reject(&changed, &m);
    changed = plan.clone();
    changed.jobs[0].intent.payload["candidate"]["commit"] = json!("c".repeat(40));
    reject(&changed, &m);
    changed = plan.clone();
    changed.jobs[0].intent.payload["attempt_id"] = json!(sha256(b"old attempt"));
    reject(&changed, &m);
    changed = plan.clone();
    changed.jobs[0].manifest = plan.team["reviewer"].clone();
    reject(&changed, &m);
    changed = plan.clone();
    changed.approvals.proposals.insert(plan.jobs[0].intent.id.clone(), approval::Proposal {
        head: artifact.commit.clone(), edits: BTreeMap::new(), patch: "modeled patch".into(),
        delivery: plan.receipts[1].1.clone(), turn: plan.receipts[1].0.clone(),
    });
    reject(&changed, &m);
    let mut malformed = serde_json::to_value(&m).unwrap();
    malformed["pending"]["duplicate"] = json!(plan.jobs[0].intent.id);
    let duplicate: Mission = serde_json::from_value(malformed).unwrap();
    reject(&plan, &duplicate);
    let old_gate = plan.approval(&m).unwrap();
    let job = &plan.jobs[0];
    let mut wrong_actor = serde_json::to_value(&m).unwrap();
    wrong_actor["tasks"]["one"]["assignment"]["actor"] = json!("other-engineer");
    let mut wrong_tree = serde_json::to_value(&m).unwrap();
    wrong_tree["tasks"]["one"]["assignment"]["worktree"] = json!("other-tree");
    let mut wrong_pin = serde_json::to_value(&m).unwrap();
    wrong_pin["tasks"]["one"]["assignment"]["manifest"]["manifest_digest"] =
        json!(sha256(b"wrong but well-formed private assignment"));
    for bad in [wrong_actor, wrong_tree, wrong_pin] {
        let changed: Mission = serde_json::from_value(bad).unwrap();
        let gate = plan.approval(&changed).unwrap();
        assert_eq!((&gate.id, &gate.summary), (&old_gate.id, &old_gate.summary));
        assert_eq!(changed.pending_review_candidate(&job.intent, &job.actor, &job.manifest),
                   Some(&artifact));
        reject(&plan, &changed);
    }
    // Paired alternate actor, derived tree and perfectly canonical
    // seed-derived pin are still not the host's actual deterministic TASK
    // writer. The SLP companion checks a supplied assignment, not which
    // actor this particular broker would have allocated; Plan must supply
    // that actor independently rather than trusting the private record.
    let alternate_actor = format!("engineer:{}", sha256(b"other task allocation"));
    let alternate_tree = tree_id(&m, &alternate_actor);
    let seed = &plan.team["engineer"];
    let mut alternate_snapshot = seed.snapshot().clone();
    alternate_snapshot.worktree.clone_from(&alternate_tree);
    let pin = seed.pin();
    let alternate_pin = ManifestPin {
        profile_id: pin.profile_id.clone(),
        profile_version: pin.profile_version,
        manifest_digest: sha256(&serde_json::to_vec(&(
            &pin.profile_id, pin.profile_version, &alternate_snapshot,
        )).unwrap()),
    };
    let mut paired = serde_json::to_value(&m).unwrap();
    paired["tasks"]["one"]["assignment"]["actor"] = json!(alternate_actor);
    paired["tasks"]["one"]["assignment"]["worktree"] = json!(alternate_tree);
    paired["tasks"]["one"]["assignment"]["manifest"] = json!(alternate_pin);
    let paired: Mission = serde_json::from_value(paired).unwrap();
    let gate = plan.approval(&paired).unwrap();
    assert_eq!((&gate.id, &gate.summary), (&old_gate.id, &old_gate.summary));
    assert_eq!(paired.pending_review_candidate(&job.intent, &job.actor, &job.manifest),
               Some(&artifact));
    assert_eq!(paired.pending_review_candidate_with_engineer(
        &job.intent, &job.actor, &job.manifest, &alternate_actor, &alternate_tree, seed,
    ), Some(&artifact));
    reject(&plan, &paired);
    let mut missing_binding = serde_json::to_value(&m).unwrap();
    missing_binding["tasks"]["one"].as_object_mut().unwrap().remove("assignment");
    let missing_binding: Mission = serde_json::from_value(missing_binding).unwrap();
    reject(&plan, &missing_binding);
    let mut legacy = serde_json::to_value(&m).unwrap();
    legacy.as_object_mut().unwrap().remove("native_lead");
    let legacy: Mission = serde_json::from_value(legacy).unwrap();
    reject(&plan, &legacy);
    let (ask_svc, ask_mission, mut ask, _) = review_setup_model(Mode::Ask);
    assert!(ask.approval(&ask_mission).is_none());
    ask.phase = "awaiting_approval".into();
    assert!(ask.approval(&ask_mission).is_none());
    assert!(ask.task_review_setup_proof(&ask_mission, &ask_svc).is_none());
}

#[test]
fn task_review_setup_proof_binds_exact_unarchived_historical_team_and_job() {
    let (svc, m, plan, _) = review_setup_model(Mode::Supervised);
    assert!(plan.task_review_setup_proof(&m, &svc).is_some());
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path();
    let mut missing = plan.clone();
    missing.team.remove("engineer");
    assert!(missing.task_review_setup_proof(&m, &svc).is_none());
    let mut duplicate = plan.clone();
    duplicate.team.insert("engineer".into(), plan.team["reviewer"].clone());
    assert!(duplicate.task_review_setup_proof(&m, &svc).is_none());

    for key in ["lead", "engineer", "reviewer"] {
        let mut archived = svc.clone();
        let version = plan.team[key].pin().profile_version;
        archived.apply("profile.archive", json!({"id":key,"profileVersion":version})).unwrap();
        assert!(plan.task_review_setup_proof(&m, &archived).is_none());

        // Ordinary edits preserve historical resolution, but a new profile
        // revision must not be substituted for the old Mission or job pin.
        let mut edited = svc.clone();
        let mut body = edited.detail(key, version).unwrap().clone();
        body.system_prompt.push_str(" later edit");
        edited.apply("profile.edit", json!({
            "id":key,"name":key,"profileVersion":version,"profile":body
        })).unwrap();
        assert!(plan.task_review_setup_proof(&m, &edited).is_some());
        let member = &plan.team[key];
        let replacement = edited.resolve(key, version + 1, body.role,
            &context(&body, &member.snapshot().worktree, data).unwrap()).unwrap();
        let mut wrong = plan.clone();
        wrong.team.insert(key.into(), replacement.clone());
        assert!(wrong.task_review_setup_proof(&m, &edited).is_none());
        if key == "reviewer" {
            let newer_job = edited.resolve_role_tree(&replacement,
                &context(&body, &plan.jobs[0].manifest.snapshot().worktree, data).unwrap(),
            ).unwrap();
            let mut wrong = plan.clone();
            wrong.jobs[0].manifest = newer_job;
            assert!(wrong.task_review_setup_proof(&m, &edited).is_none());
        }
    }
    let mut wrong = plan.clone();
    let mut raw = serde_json::to_value(&wrong.team["engineer"]).unwrap();
    raw["snapshot"]["prompt_digest"] = json!(sha256(b"wrong engineer prompt"));
    wrong.team.insert("engineer".into(), serde_json::from_value(raw).unwrap());
    assert!(wrong.task_review_setup_proof(&m, &svc).is_none());
    // A corrupt snapshot with a retained canonical pin is not a valid role
    // binding even if all visible names and the old gate can be rendered.
    let mut wrong = plan.clone();
    let mut raw = serde_json::to_value(&wrong.jobs[0].manifest).unwrap();
    raw["snapshot"]["requested_model"] = json!("wrong-model");
    wrong.jobs[0].manifest = serde_json::from_value(raw).unwrap();
    assert!(wrong.task_review_setup_proof(&m, &svc).is_none());
    let mut wrong = plan.clone();
    let mut raw = serde_json::to_value(&wrong.team["lead"]).unwrap();
    raw["snapshot"]["prompt_digest"] = json!(sha256(b"wrong prompt"));
    wrong.team.insert("lead".into(), serde_json::from_value(raw).unwrap());
    assert!(wrong.task_review_setup_proof(&m, &svc).is_none());
}
