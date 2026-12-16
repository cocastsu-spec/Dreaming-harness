//! Synthetic provider/context observations, real local Git and custody.
//! These tests prove the handoff boundary, not a native provider execution.
use super::Repo;
use dreaming_slp::{
    checkout::{Custody, Registration},
    turn_grant::*,
    *,
};
use serde_json::json;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

const BODY: &str = "Task data: update the note.";
const TASK: &str = "notes";

struct Fixture {
    mission: Mission,
    profiles: ProfileService,
    scope: LaunchScope,
    host: LaunchContext,
    intent: String,
    digest: String,
    custody: Custody,
    // Drop after the held lease.
    repo: Repo,
}

fn role(
    profiles: &mut ProfileService,
    role: Role,
    actor: &str,
) -> (LaunchScope, LaunchContext, Manifest) {
    let grants: BTreeSet<_> = [Grant {
        capability: Capability::Read,
        resource: "tracked:seed".into(),
    }]
    .into();
    let scope = LaunchScope {
        actor: actor.into(),
        role,
        mission_id: Some("m".into()),
        provider: "codex".into(),
        instance_id: "codex".into(),
        thread_id: actor.into(),
        session_id: format!("session-{actor}"),
        generation: 1,
        context_epoch: 1,
        model: "test-model".into(),
        injection: Injection::AdditionalContext,
    };
    let host = LaunchContext {
        environment: "project".into(),
        worktree: format!("slp-{}", &sha256(actor.as_bytes())[7..]),
        context_id: scope.context_id(),
        provider_instance: scope.instance_id.clone(),
        runtime: scope.provider.clone(),
        model: scope.model.clone(),
        reasoning: None,
        injection: scope.injection,
        system: grants.clone(),
        operator: grants.clone(),
        supported: grants.clone(),
        enforced: grants.clone(),
        approvals_supported: true,
        skill_bodies: Default::default(),
    };
    let profile = Profile {
        role,
        provider_instance: scope.instance_id.clone(),
        runtime: scope.provider.clone(),
        model: scope.model.clone(),
        reasoning: None,
        system_prompt: format!("Private instructions for {actor}"),
        skills: vec![],
        mode: Mode::Supervised,
        grants,
        environment: "project".into(),
        worktree: "mission".into(),
        supervisor_default: false,
    };
    profiles
        .apply(
            "profile.create",
            json!({"id":actor, "name":actor, "profileVersion":0,"profile":profile}),
        )
        .unwrap();
    let manifest = profiles.resolve(actor, 1, role, &host).unwrap();
    (scope, host, manifest)
}

impl Fixture {
    fn new() -> Self {
        let mut profiles = ProfileService::default();
        let (lead_scope, lead_host, lead) = role(&mut profiles, Role::Lead, "lead");
        let (scope, host, worker) = role(&mut profiles, Role::Engineer, "worker");
        let mut mission = Mission::new("m".into(), "goal".into(), "lead".into(), 2).unwrap();
        let launch = profiles
            .prepare_launch(lead.pin(), lead_scope, &lead_host)
            .unwrap();
        let delivery = launch
            .receipt(&launch.additional_context().unwrap(), None)
            .unwrap();
        let plan = mission.start_native(lead).unwrap().pop().unwrap();
        let check = Criterion {
            id: "ok".into(),
            oracle: "tracked:seed".into(),
            expected: "base".into(),
        };
        let task = TaskSpec {
            id: TASK.into(),
            objective: BODY.into(),
            dependencies: vec![],
            criteria: vec![check.clone()],
        };
        mission
            .apply_as(
                Principal::Native(NativeCommand {
                    launch: &launch,
                    delivery: &delivery,
                    reply_to: Some(&plan.id),
                    observation: Observation::None,
                }),
                mission.revision(),
                Action::Plan {
                    tasks: vec![task],
                    integration: vec![check],
                },
            )
            .unwrap();
        let intent = mission
            .apply_as(
                Principal::Native(NativeCommand {
                    launch: &launch,
                    delivery: &delivery,
                    reply_to: None,
                    observation: Observation::Dispatch {
                        actor: &scope.actor,
                        manifest: &worker,
                        inputs: &Default::default(),
                        candidate: None,
                    },
                }),
                mission.revision(),
                Action::Assign {
                    task: TASK.into(),
                    engineer: scope.actor.clone(),
                    worktree: host.worktree.clone(),
                    manifest: worker.pin().clone(),
                },
            )
            .unwrap()
            .pop()
            .unwrap()
            .id;
        let repo = Repo::new();
        repo.tree("assigned");
        let custody = lease(&repo, &host, &intent, "first");
        Self {
            mission,
            profiles,
            scope,
            host,
            intent,
            digest: sha256(BODY.as_bytes()),
            custody,
            repo,
        }
    }

    fn live(&self) -> LiveTurnV1<'_> {
        LiveTurnV1 {
            turn_id: "turn",
            scope: &self.scope,
            profiles: &self.profiles,
            host: &self.host,
            authority: AuthorityV1::Native(WorkspaceGrantV1 {
                owner: "owner",
                project: "project",
                epoch: 4,
                turn_id: "turn",
                scope_id: &self.host.context_id,
                custody: &self.custody,
                capabilities: &self.host.enforced,
            }),
            context: ContextV1 {
                scope_id: &self.host.context_id,
                intent_id: &self.intent,
                turn_id: "turn",
                grant_epoch: 4,
                custody_receipt: self.custody.receipt(),
                digest: &self.digest,
                content: BODY,
            },
        }
    }

    fn reserve(&self) -> TicketV1 {
        self.mission
            .reserve_engineer_turn_v1(TASK, &self.intent, &self.live())
            .unwrap()
    }

    fn release(&mut self) {
        self.custody
            .release("owner", "project", &self.intent, 1)
            .unwrap();
    }
}

fn lease(repo: &Repo, host: &LaunchContext, intent: &str, id: &str) -> Custody {
    Custody::acquire(Registration {
        owner: "owner".into(),
        project_id: "project".into(),
        task: intent.into(),
        generation: 1,
        worktree_id: host.worktree.clone(),
        lease_id: id.into(),
        expires: Instant::now() + Duration::from_secs(120),
        executable: repo.git.clone(),
        repository: repo.main.clone(),
        worktree: repo.root.join("assigned"),
        branch: Some("assigned".into()),
        head: repo.base.clone(),
    })
    .unwrap()
}

fn denied(ticket: TicketV1, mission: &Mission, live: LiveTurnV1<'_>) -> Error {
    ticket
        .dispatch(mission, &live, |_| -> Result<(), Error> {
            panic!("an invalid claim reached the adapter")
        })
        .unwrap_err()
}

#[test]
fn hands_off_exact_scope_and_data_without_claiming_an_action_or_receipt() {
    let mut f = Fixture::new();
    let ticket = f.reserve();
    let before = serde_json::to_value(&f.mission).unwrap();
    assert!(ticket.binding().starts_with("sha256:"));
    let mut calls = 0;
    let result = ticket.dispatch(&f.mission, &f.live(), |handoff| {
        calls += 1;
        assert_eq!(handoff.task_id, TASK);
        assert_eq!(handoff.turn_id, "turn");
        assert_eq!(handoff.intent_id, f.intent);
        assert_eq!(handoff.workspace.custody.receipt(), f.custody.receipt());
        assert_eq!(handoff.workspace.capabilities, &f.host.enforced);
        assert_eq!(handoff.content, BODY);
        assert_eq!(handoff.launch.scope(), &f.scope);
        assert_eq!(handoff.launch.prompt(), "Private instructions for worker");
        Ok("handoff only")
    });
    assert_eq!(result, Ok("handoff only"));
    assert_eq!(calls, 1);
    assert_eq!(serde_json::to_value(&f.mission).unwrap(), before);
    f.release();
}

#[test]
fn no_automatic_retry_or_broker_fallback_if_the_handoff_is_uncertain() {
    let mut f = Fixture::new();
    let mut calls = 0;
    let result = f.reserve().dispatch(&f.mission, &f.live(), |_| {
        calls += 1;
        Err::<(), _>(Error::Outstanding)
    });
    assert_eq!(result, Err(Error::Outstanding));
    assert_eq!(calls, 1);
    assert_eq!(f.mission.pending().get(TASK), Some(&f.intent));
    f.release();
}

#[test]
fn withheld_and_revoked_native_authority_deny_even_with_an_active_profile() {
    let mut f = Fixture::new();
    for authority in [AuthorityV1::Withheld, AuthorityV1::Revoked] {
        let mut live = f.live();
        live.authority = authority;
        assert_eq!(
            f.mission
                .reserve_engineer_turn_v1(TASK, &f.intent, &live)
                .err(),
            Some(Error::Denied)
        );
        assert_eq!(denied(f.reserve(), &f.mission, live), Error::Denied);
    }
    f.release();
}

#[test]
fn epoch_turn_owner_project_or_grant_substitution_is_not_admitted() {
    let mut f = Fixture::new();
    let empty = BTreeSet::new();
    for case in 0..8 {
        let mut live = f.live();
        let AuthorityV1::Native(g) = &mut live.authority else {
            unreachable!()
        };
        match case {
            0 => g.epoch += 1,
            1 => g.turn_id = "another",
            2 => g.owner = "another",
            3 => g.project = "another",
            4 => g.capabilities = &empty,
            5 => {
                g.turn_id = "another";
                live.turn_id = "another";
                live.context.turn_id = "another";
            }
            6 => {
                g.epoch += 1;
                live.context.grant_epoch = g.epoch;
            }
            _ => g.scope_id = "another",
        }
        let reason = denied(f.reserve(), &f.mission, live);
        assert!(
            matches!(reason, Error::Stale | Error::Denied),
            "case {case}"
        );
    }
    f.release();
}

#[test]
fn context_bytes_session_intent_and_context_epoch_must_match_the_claim() {
    let mut f = Fixture::new();
    let changed = sha256(b"changed");
    for case in 0..4 {
        let mut live = f.live();
        match case {
            0 => live.context.content = "changed",
            1 => {
                live.context.content = "changed";
                live.context.digest = &changed;
            }
            2 => live.context.intent_id = "another",
            _ => live.context.scope_id = "another",
        }
        assert!(matches!(
            denied(f.reserve(), &f.mission, live),
            Error::Stale | Error::MissingReceipt
        ));
    }
    let ticket = f.reserve();
    f.scope.context_epoch += 1;
    f.host.context_id = f.scope.context_id();
    assert_eq!(denied(ticket, &f.mission, f.live()), Error::Stale);
    let ticket = f.reserve();
    f.scope.session_id = "replacement".into();
    f.host.context_id = f.scope.context_id();
    assert_eq!(denied(ticket, &f.mission, f.live()), Error::Stale);
    f.release();
}

#[test]
fn archived_pinned_profiles_or_withdrawn_grants_fence_dispatch() {
    let mut f = Fixture::new();
    for actor in ["lead", "worker"] {
        let mut profiles = f.profiles.clone();
        profiles
            .apply("profile.archive", json!({"id":actor, "profileVersion":1}))
            .unwrap();
        let mut live = f.live();
        live.profiles = &profiles;
        assert_eq!(denied(f.reserve(), &f.mission, live), Error::Denied);
    }
    let ticket = f.reserve();
    f.host.operator.clear();
    assert_eq!(denied(ticket, &f.mission, f.live()), Error::Unsupported);
    f.release();
}

#[test]
fn wait_stop_and_permission_checkpoint_fence_the_old_turn() {
    let mut f = Fixture::new();
    let mut waiting = f.mission.clone();
    waiting
        .apply(
            "worker",
            waiting.revision(),
            Action::Wait {
                task: TASK.into(),
                attempt_id: f.mission.task(TASK).unwrap().attempt_id.clone(),
                reason: "clarify".into(),
            },
        )
        .unwrap();
    assert_eq!(waiting.pending(), f.mission.pending());
    assert!(waiting
        .reserve_engineer_turn_v1(TASK, &f.intent, &f.live())
        .is_err());
    assert_eq!(denied(f.reserve(), &waiting, f.live()), Error::Stale);
    let mut stopping = f.mission.clone();
    stopping
        .apply_as(Principal::Operator, stopping.revision(), Action::Stop)
        .unwrap();
    assert_eq!(denied(f.reserve(), &stopping, f.live()), Error::Conflict);
    let mut advanced = f.mission.clone();
    advanced
        .permission_checkpoint(1, &[f.intent.clone()].into())
        .unwrap();
    assert_eq!(denied(f.reserve(), &advanced, f.live()), Error::Stale);
    f.release();
}

#[test]
fn lost_or_replaced_lease_never_inherits_a_pending_turn() {
    let mut f = Fixture::new();
    let released = f.reserve();
    let rotated = f.reserve();
    f.release();
    assert_eq!(denied(released, &f.mission, f.live()), Error::Stale);
    f.custody = lease(&f.repo, &f.host, &f.intent, "replacement");
    assert_eq!(denied(rotated, &f.mission, f.live()), Error::Stale);
    f.release();
}

#[test]
fn dirty_registered_tree_on_reservation_and_wrong_queued_work_are_refused() {
    let mut f = Fixture::new();
    assert!(f
        .mission
        .reserve_engineer_turn_v1(TASK, "wrong", &f.live())
        .is_err());
    assert!(f
        .mission
        .reserve_engineer_turn_v1("other", &f.intent, &f.live())
        .is_err());
    std::fs::write(f.repo.root.join("assigned/seed"), "local edits").unwrap();
    assert_eq!(
        f.mission
            .reserve_engineer_turn_v1(TASK, &f.intent, &f.live())
            .err(),
        Some(Error::Stale)
    );
    f.release();
}

#[test]
fn stale_context_cannot_be_reserved_against_a_new_turn_grant_or_lease() {
    let mut f = Fixture::new();
    for case in 0..3 {
        let mut live = f.live();
        match case {
            0 => live.context.turn_id = "old-turn",
            1 => live.context.grant_epoch -= 1,
            _ => live.context.custody_receipt = "old-lease",
        }
        assert_eq!(
            f.mission
                .reserve_engineer_turn_v1(TASK, &f.intent, &live)
                .err(),
            Some(Error::Stale)
        );
    }
    f.release();
}

#[test]
fn matching_scope_hash_does_not_allow_another_actor_role_mission_or_generation() {
    let mut f = Fixture::new();
    let original = f.scope.clone();
    for case in 0..4 {
        f.scope = original.clone();
        match case {
            0 => f.scope.actor = "different-worker".into(),
            1 => f.scope.role = Role::Lead,
            2 => f.scope.mission_id = Some("other".into()),
            _ => f.scope.generation += 1,
        }
        f.host.context_id = f.scope.context_id();
        assert!(matches!(
            f.mission
                .reserve_engineer_turn_v1(TASK, &f.intent, &f.live()),
            Err(Error::Denied | Error::Stale)
        ));
    }
    f.release();
}

#[test]
fn same_head_unstaged_bytes_after_reservation_block_context_delivery() {
    let mut f = Fixture::new();
    let ticket = f.reserve();
    let worktree = f.repo.root.join("assigned");
    let original = f.repo.run(&worktree, &["rev-parse", "HEAD"]);
    std::fs::write(worktree.join("seed"), "edited after reservation\n").unwrap();
    assert_eq!(f.repo.run(&worktree, &["rev-parse", "HEAD"]), original);
    assert_eq!(f.repo.run(&worktree, &["diff", "--name-only"]), "seed");
    let mut sends = 0;
    let result = ticket.dispatch(&f.mission, &f.live(), |_| {
        sends += 1;
        Ok(())
    });
    assert_eq!(sends, 0, "stale snapshot reached the adapter");
    assert_eq!(result, Err(Error::Stale));
    assert_eq!(
        std::fs::read(worktree.join("seed")).unwrap(),
        b"edited after reservation\n"
    );
    f.release();
}
