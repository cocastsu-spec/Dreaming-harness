//! Production claims and SQLite fences, no provider invocation.
use super::*;
use tempfile::TempDir;

mod budgets;
mod recovery;

fn fixture() -> (TempDir, Service, String) {
    fixture_mode("ask")
}
fn fixture_mode(mode: &str) -> (TempDir, Service, String) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut service = Service::open(&root.path().join("data"), &project).unwrap();
    let mut mission = Mission::new("work%3A1".into(), "Goal".into(), "lead%3A1".into(), 2).unwrap();
    let mut profiles = ProfileService::default();
    for role in ["lead", "engineer", "reviewer"] {
        let mut grants = vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
        if role == "engineer" {
            grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));
        }
        profiles
            .apply(
                "profile.create",
                json!({"id":role,"name":role,"profileVersion":0,
            "profile":{"role":role,"runtime":"codex","provider_instance":"codex","model":"fixture",
            "reasoning":null,"mode":mode,"system_prompt":"fixture","skills":[],"grants":grants,
            "worktree":"mission","environment":"project","supervisor_default":false}}),
            )
            .unwrap();
    }
    let plan =
        orchestration::start(&mut mission, &profiles, "lead", 1, &project, &service.data).unwrap();
    let id = key(&mission);
    service
        .store
        .mutate::<Project>(OWNER, "create", &"seed", |snap, tx| {
            tx.begin(mission.id())?;
            let exec = Execution::begin(tx, &mission, plan)?;
            snap.state.executions.insert(mission.id().into(), exec);
            snap.state.profiles = profiles;
            snap.state.missions.push(mission);
            Ok(())
        })
        .unwrap();
    (root, service, id)
}
fn stop(service: &mut Service) -> Workspace {
    service
        .command(Command {
            request_id: "stop".into(),
            action: "stop".into(),
            project_id: service.id.clone(),
            mission_id: Some("work%3A1".into()),
            generation: Some(1),
            expected_revision: Some(1),
            payload: json!({}),
        })
        .unwrap()
}
#[test]
fn restart_quarantines_unconfirmed_claim_even_after_stop() {
    let (root, mut service, id) = fixture();
    let job = service.store.next_queued(KIND).unwrap().unwrap();
    assert_eq!(job, (id.clone(), "work%3A1".to_owned()));
    service.store.dispatch(&id, |_| ()).unwrap();
    drop(service);
    let mut service =
        Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    let row = &service.view().unwrap().missions[0];
    assert_eq!(row.execution.as_ref().unwrap().phase, "recovery");
    let w = stop(&mut service);
    assert_eq!(w.missions[0].status, "stopping");
    assert_eq!(w.missions[0].execution.as_ref().unwrap().phase, "recovery");
    assert_eq!(service.store.outstanding("work%3A1").unwrap(), [id]);
}
#[test]
fn stop_fences_live_turn_and_discards_late_success() {
    let (_root, mut service, id) = fixture();
    let mut project = service.store.read::<Project>().unwrap().state;
    let outcome = Outcome {
        mission: project.missions.pop().unwrap(),
        plan: project.executions.remove("work%3A1").unwrap().plan,
        done: false,
        receipt: sha256(b"late"),
    };
    let flag = Arc::new(AtomicBool::new(false));
    service.store.dispatch(&id, |_| ()).unwrap();
    service.scheduler.active.insert(
        "work%3A1".into(),
        Active {
            cancel: flag.clone(),
            parallel: false,
        },
    );
    assert_eq!(stop(&mut service).missions[0].status, "stopping");
    assert!(flag.load(Ordering::Acquire));
    service
        .finish_step(&id, "work%3A1", 1, 1, Ok(outcome))
        .unwrap();
    let view = service.view().unwrap();
    let row = &view.missions[0];
    assert_eq!(row.status, "stopped");
    assert_eq!(row.generation, 2);
    assert!(row.execution.as_ref().unwrap().receipt.is_none());
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    assert!(service.store.outstanding("work%3A1").unwrap().is_empty());
    assert_eq!(stop(&mut service).revision, view.revision);
}
#[test]
fn queued_stop_never_hands_off_or_blocks_reopen() {
    let (root, mut service, id) = fixture();
    assert_eq!(stop(&mut service).missions[0].status, "stopped");
    assert!(service.store.dispatch(&id, |_| panic!("stopped")).is_err());
    drop(service);
    let service = Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    assert_eq!(
        service.view().unwrap().missions[0]
            .execution
            .as_ref()
            .unwrap()
            .phase,
        "stopped"
    );
}
#[test]
fn terminal_failure_and_unconfirmed_shutdown_have_distinct_recovery_states() {
    for (why, phase) in [("invalid result", "blocked"), (UNCERTAIN, "recovery")] {
        let (_root, mut service, id) = fixture();
        service.store.dispatch(&id, |_| ()).unwrap();
        service
            .finish_step(&id, "work%3A1", 1, 1, Err(why))
            .unwrap();
        let w = service.view().unwrap();
        let row = w.missions[0].execution.as_ref().unwrap();
        assert_eq!(row.phase, phase);
        assert_eq!(row.error.as_deref(), Some(why));
        assert!(service.store.next_queued(KIND).unwrap().is_none());
        assert_eq!(
            stop(&mut service).missions[0].status,
            if why == UNCERTAIN {
                "stopping"
            } else {
                "stopped"
            }
        );
    }
}

fn reply(q: &str) -> String {
    match serde_json::from_str::<Value>(q).unwrap()["operation"].as_str() {
        Some("plan")=>json!({"type":"plan","tasks":[{"id":"edit","objective":"Update","dependencies":[],"criteria":[{"id":"a","oracle":"tracked:sample.txt","expected":"changed"}]}],
            "integration":[{"id":"i","oracle":"tracked:sample.txt","expected":"changed"}],"assign":["edit"]}),
        Some("engineer")=>json!({"type":"submit","edits":{"sample.txt":"changed\n"}}),
        _=>panic!("unexpected provider turn")
    }.to_string()
}

async fn settle_fixture(service: &mut Service, exe: &Path, unexpected: bool) {
    let mut state = service.store.read::<Project>().unwrap().state;
    let m = state.missions.pop().unwrap();
    let exec = state.executions.remove(m.id()).unwrap();
    let (id, stream) = service.store.next_queued(KIND).unwrap().unwrap();
    let rev = m.revision();
    service.store.dispatch(&id, |_| ()).unwrap();
    let result = exec
        .plan
        .fixture_step(
            m,
            &state.profiles,
            dreaming_slp::checkout::mission::Repository {
                root: Path::new(&service.path),
                executable: exe,
                data: &service.data,
            },
            if unexpected {
                |_| panic!("approval must not replay the provider turn")
            } else {
                reply
            },
        )
        .await;
    service
        .finish_step(&id, &stream, 1, rev, Ok(result))
        .unwrap();
}

fn decision_command(service: &Service, key: &str, allow: bool) -> Command {
    let row = &service.view().unwrap().missions[0];
    let gate = row.execution.as_ref().unwrap().approval.as_ref().unwrap();
    Command {
        action: "mission.approval".into(),
        request_id: key.into(),
        project_id: service.id.clone(),
        mission_id: Some(row.id.clone()),
        generation: Some(row.generation),
        expected_revision: Some(row.revision),
        payload: json!({"id":gate.id,"allow":allow}),
    }
}

#[tokio::test]
async fn approved_patch_survives_restart_decline_and_stop_are_terminal() {
    let exe = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_absolute() && p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    for decision in ["approve", "decline", "stop", "exact_budget"] {
        let (root, mut service, _) = fixture_mode("supervised");
        if decision == "exact_budget" {
            // Exactly the Lead and one Engineer. Replaying an approved patch
            // must not charge the same turn twice, even across a restart.
            budgets::configure(
                &mut service,
                json!({
                    "version":1,"maxElapsedMs":60000,"maxTurns":2,"maxDepth":1,
                    "cost":{"maxUnits":7,"lead":2,"engineer":5,"reviewer":4}
                }),
            )
            .unwrap();
        }
        let project = root.path().join("project");
        let git = |args: &[&str]| {
            let mut command = std::process::Command::new(&exe);
            command
                .current_dir(&project)
                .env_clear()
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env(
                    "GIT_CONFIG_GLOBAL",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                )
                .args([
                    "-c",
                    "user.name=Fixture",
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
            assert!(output.status.success(), "fixture Git failed: {args:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        git(&["init", "--template=", "-b", "main", "-q"]);
        std::fs::write(project.join("sample.txt"), "seed\r\n").unwrap();
        git(&["add", "--", "sample.txt"]);
        git(&["commit", "-qm", "seed"]);
        settle_fixture(&mut service, &exe, false).await;
        assert!(service.store.next_queued(KIND).unwrap().is_none());
        assert_eq!(git(&["branch", "--format=%(refname)"]).lines().count(), 1);
        let setup = decision_command(&service, "setup", true);
        service.command(setup).unwrap();
        settle_fixture(&mut service, &exe, false).await;
        let row = service.view().unwrap().missions.remove(0);
        let gate = row.execution.unwrap().approval.unwrap();
        assert!(gate.summary.contains("-seed\r\n+changed\r\n"));
        let tree = std::fs::read_dir(root.path())
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with("dreaming-slp-"))
            .unwrap()
            .path();
        assert_eq!(std::fs::read(tree.join("sample.txt")).unwrap(), b"seed\r\n");
        assert!(service.store.next_queued(KIND).unwrap().is_none());
        let mut stale = decision_command(&service, "stale", true);
        stale.payload["id"] = json!("wrong");
        assert!(matches!(service.command(stale), Err(Error::Conflict)));
        let mut stale = decision_command(&service, "stale-generation", true);
        stale.generation = Some(42);
        assert!(matches!(service.command(stale), Err(Error::Conflict)));
        let approve = matches!(decision, "approve" | "exact_budget");
        let action = decision_command(&service, "gate", approve);
        drop(service);
        let mut service = Service::open(&root.path().join("data"), &project).unwrap();
        assert_eq!(
            service.view().unwrap().missions[0]
                .execution
                .as_ref()
                .unwrap()
                .approval
                .as_ref()
                .unwrap()
                .id,
            gate.id
        );
        if decision == "stop" {
            let mut stop = decision_command(&service, "stop", false);
            stop.action = "stop".into();
            stop.payload = json!({});
            let stopped = service.command(stop).unwrap();
            assert_eq!(stopped.missions[0].status, "stopped");
            assert!(matches!(service.command(action), Err(Error::Conflict)));
        } else {
            let w = service.command(action.clone()).unwrap();
            assert_eq!(
                service.command(action.clone()).unwrap().revision,
                w.revision
            );
            let mut replay = action;
            replay.request_id = "replay".into();
            assert!(matches!(service.command(replay), Err(Error::Conflict)));
            if approve {
                settle_fixture(&mut service, &exe, true).await;
                assert_eq!(
                    service.view().unwrap().missions[0].tasks[0].status,
                    "handback"
                );
                assert_eq!(
                    std::fs::read(tree.join("sample.txt")).unwrap(),
                    b"changed\r\n"
                );
                if decision == "exact_budget" {
                    let row = service
                        .view()
                        .unwrap()
                        .missions
                        .remove(0)
                        .execution
                        .unwrap();
                    assert_eq!(row.phase, "blocked");
                    assert!(row.error.unwrap().contains("turn budget"));
                    assert!(service.store.next_queued(KIND).unwrap().is_none());
                }
            } else {
                assert_eq!(w.missions[0].execution.as_ref().unwrap().phase, "blocked");
            }
        }
        if !approve {
            assert!(service.store.next_queued(KIND).unwrap().is_none());
            assert_eq!(std::fs::read(tree.join("sample.txt")).unwrap(), b"seed\r\n");
        }
        assert_eq!(
            std::fs::read(project.join("sample.txt")).unwrap(),
            b"seed\r\n"
        );
        assert!(git(&["status", "--porcelain"]).is_empty());
    }
}

// Real disposable Git repository + selected Store mission, with the same
// modeled native roles as the existing approval fixture. No provider CLI
// or external repository. Drive the actual worker/approval transitions.
fn setup_target_git(exe: &Path, project: &Path, args: &[&str]) -> String {
    let mut command = std::process::Command::new(exe);
    command.current_dir(project).env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
               "-c", "core.autocrlf=false"])
        .args(args);
    #[cfg(windows)]
    if let Some(path) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", path);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "fixture Git failed: {args:?}");
    String::from_utf8(output.stdout).unwrap()
}

async fn setup_target_fixture() -> (TempDir, Service, std::path::PathBuf, String) {
    let exe = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_absolute() && p.is_file()).unwrap().canonicalize().unwrap();
    let (root, mut service, _) = fixture_mode("supervised");
    let project = root.path().join("project");
    setup_target_git(&exe, &project, &["init", "--template=", "-b", "main", "-q"]);
    std::fs::write(project.join("sample.txt"), b"seed\n").unwrap();
    setup_target_git(&exe, &project, &["add", "--", "sample.txt"]);
    setup_target_git(&exe, &project, &["commit", "-qm", "seed"]);
    let base = setup_target_git(&exe, &project, &["rev-parse", "HEAD"]).trim().to_owned();

    // Engineer private checkout setup and proposed patch are genuine
    // old gates, but neither may advertise a TASK review setup subject.
    settle_fixture(&mut service, &exe, false).await;
    let w = service.view().unwrap();
    let execution = w.missions[0].execution.as_ref().unwrap();
    assert_eq!(execution.phase, "awaiting_approval");
    assert!(execution.approval.is_some() && execution.task_review_setup_target.is_none());
    let setup = decision_command(&service, "target-engineer-setup", true);
    service.command(setup).unwrap();
    settle_fixture(&mut service, &exe, false).await;
    let w = service.view().unwrap();
    let execution = w.missions[0].execution.as_ref().unwrap();
    assert!(execution.approval.as_ref().unwrap().summary.contains("Apply and commit"));
    assert!(execution.task_review_setup_target.is_none());
    let patch = decision_command(&service, "target-engineer-patch", true);
    service.command(patch).unwrap();
    settle_fixture(&mut service, &exe, true).await; // no provider replay of the approved patch
    let w = service.view().unwrap();
    assert_eq!(w.missions[0].tasks[0].status, "handback");
    assert!(w.missions[0].execution.as_ref().unwrap().task_review_setup_target.is_none());

    // The next real Lead decision requests review, rather than directly
    // constructing an invented approval or modifying private counters.
    let mut state = service.store.read::<Project>().unwrap().state;
    let mission = state.missions.pop().unwrap();
    let execution = state.executions.remove(mission.id()).unwrap();
    let (id, stream) = service.store.next_queued(KIND).unwrap().unwrap();
    assert_eq!(stream, mission.id());
    let (generation, revision) = (mission.generation(), mission.revision());
    service.store.dispatch(&id, |_| ()).unwrap();
    let result = execution.plan.fixture_step(
        mission, &state.profiles,
        dreaming_slp::checkout::mission::Repository {
            root: Path::new(&service.path), executable: &exe, data: &service.data,
        },
        |request| {
            let q: Value = serde_json::from_str(request).unwrap();
            assert_eq!(q["operation"], "decide");
            assert_eq!(q["tasks"][0]["id"], "edit");
            assert_eq!(q["tasks"][0]["status"], "handback");
            json!({"type":"request_review","task":"edit"}).to_string()
        },
    ).await;
    service.finish_step(&id, &stream, generation, revision, Ok(result)).unwrap();
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    (root, service, exe, base)
}

fn exact_setup_target(service: &Service, base: &str) -> (dreaming_ui_contract::MissionApproval, TaskReviewSetupTarget) {
    let snap = service.store.read::<Project>().unwrap();
    let before = serde_json::to_vec(&snap.state).unwrap();
    let mission = &snap.state.missions[0];
    let artifact = mission.task("edit").unwrap().artifact.as_ref().unwrap();
    let plan = &snap.state.executions[mission.id()].plan;
    let old_gate = plan.approval(mission).unwrap();
    assert!(service.store.quiet_at_revision(mission.id(), mission.generation(), snap.revision).unwrap());
    assert!(service.store.outstanding(mission.id()).unwrap().is_empty());
    let view = service.view().unwrap();
    assert_eq!(view.revision, snap.revision);
    let row = &view.missions[0];
    assert_eq!((row.id.as_str(), row.generation, row.revision),
               (mission.id(), mission.generation(), mission.revision()));
    let execution = row.execution.as_ref().unwrap();
    assert_eq!(execution.phase, "awaiting_approval");
    assert_eq!(serde_json::to_vec(execution.approval.as_ref().unwrap()).unwrap(),
               serde_json::to_vec(&old_gate).unwrap());
    let target = execution.task_review_setup_target.as_ref().unwrap();
    assert_eq!(target.base_commit, base);
    assert_eq!(target.candidate_commit, artifact.commit);
    assert_eq!(target.candidate_digest, artifact.digest);
    assert_ne!(target.base_commit, target.candidate_commit);
    let after = service.store.read::<Project>().unwrap();
    assert_eq!(after.revision, snap.revision);
    assert_eq!(serde_json::to_vec(&after.state).unwrap(), before);
    assert!(service.store.next_queued(KIND).unwrap().is_none());
    assert!(service.store.outstanding(mission.id()).unwrap().is_empty());
    (old_gate, target.clone())
}

#[tokio::test]
async fn task_review_setup_target_readback_reopens_and_preserves_exact_old_decisions() {
    for allow in [true, false] {
        let (root, service, exe, base) = setup_target_fixture().await;
        let project = root.path().join("project");
        let (gate, target) = exact_setup_target(&service, &base);
        // This is the actual retained commit produced by the modeled
        // workflow's Git capture, not an invented subject or task title.
        assert_eq!(setup_target_git(&exe, &project, &["show",
            &format!("{}:sample.txt", target.candidate_commit)]), "changed\n");
        assert_eq!(std::fs::read(project.join("sample.txt")).unwrap(), b"seed\n");
        assert_eq!(exact_setup_target(&service, &base), (gate.clone(), target.clone()));
        drop(service);
        let mut service = Service::open(&root.path().join("data"), &project).unwrap();
        assert_eq!(exact_setup_target(&service, &base), (gate.clone(), target.clone()));

        let mut stale = decision_command(&service, "wrong-review-id", allow);
        stale.payload["id"] = json!("wrong");
        assert!(matches!(service.command(stale), Err(Error::Conflict)));
        let mut stale = decision_command(&service, "wrong-review-revision", allow);
        stale.expected_revision = Some(stale.expected_revision.unwrap() - 1);
        assert!(matches!(service.command(stale), Err(Error::Conflict)));
        assert_eq!(exact_setup_target(&service, &base), (gate.clone(), target));

        let decision = decision_command(&service, "explicit-review-setup", allow);
        assert_eq!(decision.payload, json!({"id":gate.id,"allow":allow}));
        let decided = service.command(decision.clone()).unwrap();
        let execution = decided.missions[0].execution.as_ref().unwrap();
        assert!(execution.task_review_setup_target.is_none() && execution.approval.is_none());
        if allow {
            assert_eq!(execution.phase, "approved");
            assert!(service.store.next_queued(KIND).unwrap().is_some());
        } else {
            assert!(execution.error.is_some());
            assert!(service.store.next_queued(KIND).unwrap().is_none());
        }
        assert_eq!(service.command(decision.clone()).unwrap().revision, decided.revision);
        let mut replay = decision;
        replay.request_id = "new-request-old-gate".into();
        assert!(matches!(service.command(replay), Err(Error::Conflict)));
    }
}

#[tokio::test]
async fn task_review_setup_target_omits_stale_duplicate_active_and_unsettled_readback_only() {
    let (root, mut service, _, base) = setup_target_fixture().await;
    let (gate, target) = exact_setup_target(&service, &base);
    let snapshot = service.store.read::<Project>().unwrap();
    let mission = &snapshot.state.missions[0];
    let id = mission.id().to_owned();
    let generation = mission.generation();
    let revision = mission.revision();

    // An obsolete Workspace revision and a duplicate Mission projection
    // must suppress only the new subject. Old gate facts remain untouched.
    let stale = service.execution_row(&snapshot.state, mission, snapshot.revision - 1)
        .unwrap().unwrap();
    assert_eq!(stale.phase, "awaiting_approval");
    assert_eq!(stale.approval.as_ref(), Some(&gate));
    assert!(stale.task_review_setup_target.is_none());
    let mut duplicate = service.store.read::<Project>().unwrap().state;
    let copy = duplicate.missions[0].clone();
    duplicate.missions.push(copy);
    let duplicate_row = service.execution_row(&duplicate, &duplicate.missions[0], snapshot.revision)
        .unwrap().unwrap();
    assert_eq!(duplicate_row.approval.as_ref(), Some(&gate));
    assert!(duplicate_row.task_review_setup_target.is_none());

    // Model the scheduler map only in this disposable fixture: when
    // active, even an unchanged old approval is not a quiet subject.
    service.scheduler.active.insert(id.clone(), Active {
        cancel: Arc::new(AtomicBool::new(false)), parallel: false,
    });
    let active = service.view().unwrap().missions[0].execution.clone().unwrap();
    assert_eq!(active.approval.as_ref(), Some(&gate));
    assert!(active.task_review_setup_target.is_none());
    service.scheduler.active.remove(&id);
    assert_eq!(exact_setup_target(&service, &base), (gate.clone(), target));

    // Deliberately inconsistent disposable persisted *broker* queue with
    // a still-pending internal review.start setup gate. The actual decision
    // already rejects this state via tx.quiet. No fake provider/handoff
    // result: only an actual queued row inserted by the test's Store fence.
    service.store.mutate::<Project>("fixture", "contradictory-queued-review", &revision, |_, tx| {
        tx.enqueue(&id, generation, "fixture-unsettled-review", KIND, &revision)
    }).unwrap();
    let pending = service.view().unwrap().missions[0].execution.clone().unwrap();
    assert_eq!(pending.phase, "awaiting_approval");
    assert_eq!(pending.approval.as_ref(), Some(&gate));
    assert!(pending.task_review_setup_target.is_none());
    assert!(service.store.outstanding(&id).unwrap().is_empty());
    let blocked = decision_command(&service, "quiet-gate-rejects", true);
    assert!(matches!(service.command(blocked), Err(Error::Conflict)));
    let pending = service.view().unwrap().missions[0].execution.clone().unwrap();
    assert_eq!(pending.approval.as_ref(), Some(&gate));
    assert!(pending.task_review_setup_target.is_none());

    // Claiming without delivery creates a real outstanding obligation,
    // then reopening quarantines it. Neither is proof of a new setup.
    service.store.dispatch("fixture-unsettled-review", |_| ()).unwrap();
    let recovery = service.view().unwrap().missions[0].execution.clone().unwrap();
    assert_eq!(recovery.phase, "recovery");
    assert!(recovery.task_review_setup_target.is_none() && recovery.approval.is_none());
    drop(service);
    let service = Service::open(&root.path().join("data"), &root.path().join("project")).unwrap();
    let recovery = service.view().unwrap().missions[0].execution.clone().unwrap();
    assert_eq!(recovery.phase, "recovery");
    assert!(recovery.task_review_setup_target.is_none() && recovery.approval.is_none());
    assert_eq!(service.store.outstanding(&id).unwrap(), ["fixture-unsettled-review"]);
}
