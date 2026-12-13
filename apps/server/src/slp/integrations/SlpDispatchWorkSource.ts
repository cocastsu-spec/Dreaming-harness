import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Scope from "effect/Scope";
import { SqlClient } from "effect/sql/SqlClient";

import * as ServerConfig from "../../config.ts";
import { ServerEnvironment } from "../../environment/ServerEnvironment.ts";
import { ProviderInstanceRegistry } from "../../provider/ProviderInstanceRegistry.ts";
import { CommandReceiptStoreV2 } from "../../orchestration-v2/CommandReceiptStore.ts";
import { EffectOutboxV2 } from "../../orchestration-v2/EffectOutbox.ts";
import { ProjectionStoreV2 } from "../../orchestration-v2/ProjectionStore.ts";
import { ThreadLaunchService } from "../../orchestration-v2/ThreadLaunchService.ts";
import { ThreadManagementService } from "../../orchestration-v2/ThreadManagementService.ts";
import { HostResources } from "../../resourceTelemetry/HostResources.ts";
import { GitVcsDriver } from "../../vcs/GitVcsDriver.ts";
import { WorkflowAgents } from "../../workflows/WorkflowAgents.ts";
import { initialAssignmentPreparationPhase } from "../domain/allocations/ResourceAdmission.ts";
import {
  makeSlpCommandUow,
  SlpCommandError,
  SlpCommandUow,
  type SlpPreparedAssignmentResolver,
} from "../persistence/SlpCommandUow.ts";
import {
  makeSlpIntentStore,
  type SlpClaim,
  type SlpDispatchIntent,
  type SlpIntentStore,
  type SlpSettlement,
} from "../persistence/SlpIntentStore.ts";
import {
  makeSlpResourceReservations,
  SlpResourceReservations,
} from "../persistence/SlpResourceReservations.ts";
import { makeSlpRoleAuthority } from "../persistence/SlpRoleAuthority.ts";
import { makeSlpRuntimeBindings, type SlpSendPermit } from "../persistence/SlpRuntimeBindings.ts";
import {
  makeSlpAccountGrants,
  type AccountLaunchSelection,
} from "../persistence/SlpAccountGrants.ts";
import { makeSlpAccountAuthority, SlpAccountAuthority } from "./accounts/SlpAccountAuthority.ts";
import { makeSlpRunbox, SlpRunbox } from "./runboxes/SlpRunbox.ts";
import { makeSlpNativeSendGate, SlpNativeSendGate } from "./SlpNativeSendGate.ts";
import { makeSlpGitArtifactCapture, makeSlpIntegrationGitVerifier } from "./SlpGitArtifact.ts";
import { makeSlpNativeRecoveryObserver, makeSlpRestart } from "./SlpRestart.ts";
import { makeSlpAssignmentPreparation } from "./SlpAssignmentPreparation.ts";
import { makeSlpMissionOrchestration } from "./SlpMissionOrchestration.ts";
import { makeSlpStageProducer } from "./SlpStageProducer.ts";
import {
  makeSlpT3AdmissionBridge,
  type SlpAdmissionBridge,
  type SlpAdmissionEvidence,
} from "./SlpT3AdmissionBridge.ts";

const maxAccountReadinessClaims = 3;

export const makeSlpPreparedAssignmentResolver = (
  runbox: SlpRunbox["Service"],
  grants: ReturnType<typeof makeSlpAccountGrants>,
  environmentId: string,
): SlpPreparedAssignmentResolver =>
  Effect.fn("SlpDispatchWorkSource.resolvePreparedAssignment")(
    function* ({ command, repository }: Parameters<SlpPreparedAssignmentResolver>[0]) {
      const { projectId, missionId, generation, taskId, attemptId } = command.target;
      const scope = { projectId, missionId, generation, environmentId };
      const { engineerId, workspaceRef } = command.payload;
      const prepared = yield* runbox.resolveAssignment({
        scope,
        repository,
        workspaceRef,
        engineerId,
        taskId,
        attemptId,
      });
      const ref = prepared?.lease.request.accountGrantRef;
      if (prepared === undefined || ref === undefined) return undefined;
      const request = prepared.lease.request;
      if (
        request.phase === initialAssignmentPreparationPhase &&
        (request.jobId !== command.payload.assignmentId ||
          request.operationKey !== command.operationKey)
      )
        return undefined;
      const grant = yield* grants.current(
        { ...scope, principal: engineerId },
        ref.grantId,
        ref.policyRevision,
      );
      if (grant === undefined || grant.identityRef !== ref.accountId) return undefined;
      return {
        environmentId,
        grantRevision: grant.policyRevision,
        accountUseGrantRef: grant.grantId,
        resourceLeaseRef: prepared.lease.id,
        requestedProfileRef: prepared.lease.request.requirements.profile,
        effectiveProfileRef: prepared.manifest.manifestDigest,
        workspaceBase: prepared.manifest.baseCommit,
        worktreePath: prepared.manifest.paths.workspace,
        branch: prepared.manifest.branch,
        selection: grant.effective,
      };
    },
    Effect.orElseSucceed(() => undefined),
  );

export interface SlpDispatchAuthority {
  readonly authorize: (
    intent: SlpDispatchIntent,
  ) => Effect.Effect<"intact" | "unknown" | "revoked" | "waiting">;
  readonly authorizeSend?: (
    permit: SlpSendPermit,
    selection?: AccountLaunchSelection,
  ) => Effect.Effect<boolean>;
  readonly withDispatchPolicy?: <A, E, R>(
    intent: SlpDispatchIntent,
    action: Effect.Effect<A, E, R>,
  ) => Effect.Effect<A, E, R>;
}

export class SlpDispatchAuthorityService extends Context.Service<
  SlpDispatchAuthorityService,
  SlpDispatchAuthority
>()("t3/slp/integrations/SlpDispatchWorkSource/SlpDispatchAuthorityService") {}

function settlement(evidence: SlpAdmissionEvidence): SlpSettlement {
  switch (evidence.kind) {
    case "accepted":
      return { state: "ACCEPTED", receiptRef: evidence.receiptRef, runId: evidence.runId };
    case "rejected":
      return { state: "REJECTED", reason: evidence.reason };
    case "uncertain":
      return { state: "UNCERTAIN", reason: evidence.reason };
    case "absent":
      return { state: "UNCERTAIN", reason: "Native admission is not confirmed" };
  }
}

export const makeSlpStopReconciler =
  (runbox: SlpRunbox["Service"], environmentId: string, scope: Scope.Scope) => (stopId: string) =>
    Effect.gen(function* () {
      // The native interrupt can settle after its receipt. Never poll beyond this service's lifetime.
      for (const delay of [0, 250, 500, 1_000, 2_000, 4_000, 8_000, 16_000, 30_000]) {
        if (delay > 0) yield* Effect.sleep(delay);
        if (yield* runbox.reconcileStop(stopId, environmentId)) return;
      }
    }).pipe(
      Effect.catch((error) => Effect.logWarning("SLP worktree remains fenced", stopId, error)),
      Effect.forkIn(scope),
      Effect.asVoid,
    );

export const makeSlpDispatchWorkSource = Effect.fn("SlpDispatchWorkSource.make")(function (
  store: SlpIntentStore,
  gate: SlpNativeSendGate["Service"],
  bridge: SlpAdmissionBridge,
  reservations: SlpResourceReservations["Service"],
  authority?: SlpDispatchAuthority,
  reconcileStop?: (stopId: string) => Effect.Effect<void>,
  verifyRevision?: (intent: SlpDispatchIntent) => Effect.Effect<boolean>,
) {
  const claim = (workerId: string, mode: "normal" | "recovery") =>
    authority === undefined ? Effect.undefined : store.claim(workerId, mode);

  const nextClaimableAt =
    authority === undefined ? Effect.succeed(Option.none<DateTime.Utc>()) : store.nextClaimableAt();

  const inspect = (intent: Parameters<SlpAdmissionBridge["lookup"]>[0]) =>
    bridge.lookup(intent).pipe(
      Effect.timeout("5 seconds"),
      Effect.orElseSucceed((): SlpAdmissionEvidence => ({
        kind: "uncertain",
        reason: "Timed out reading native admission evidence",
      })),
    );

  const execute = Effect.fn("SlpDispatchWorkSource.execute")(function* (work: SlpClaim) {
    if (authority === undefined) return;
    const { intent } = work;
    const executeClaim = Effect.gen(function* () {
      if (!(yield* store.claimIsCurrent(work))) return;
      const proof = yield* authority.authorize(intent);
      let candidate = intent;

      if (candidate.action === "stop" && candidate.runId === null) {
        const prior =
          candidate.sourceIntentId === null
            ? undefined
            : yield* store.get(candidate.sourceIntentId);
        if (prior === undefined) {
          yield* store.settle(work, {
            state: "UNCERTAIN",
            reason: "The original native run is unknown",
          });
          return;
        }
        const evidence =
          prior.state === "ACCEPTED" && prior.nativeRunId !== null
            ? { kind: "accepted" as const, runId: prior.nativeRunId }
            : yield* inspect(prior);
        if (evidence.kind !== "accepted") {
          const unsent =
            proof === "intact" && evidence.kind === "absent" && prior.state === "CANCELLED";
          yield* store.settle(
            work,
            unsent
              ? { state: "CANCELLED" }
              : {
                  state: "UNCERTAIN",
                  reason: "The original native run is still awaiting reconciliation",
                },
          );
          return;
        }
        candidate = { ...candidate, runId: evidence.runId };
      }

      const before = yield* inspect(candidate);
      if (before.kind !== "absent") {
        yield* store.settle(work, settlement(before));
        return;
      }
      if (work.intent.reconcileOnly) {
        yield* store.settle(work, {
          state: "UNCERTAIN",
          reason: "Reconciliation found no positive native evidence",
        });
        return;
      }
      if (candidate.pauseIncidentId && !(yield* store.canForward(work))) {
        // A stale PREPARED pause has never issued an interrupt. An earlier attempted send remains uncertain.
        yield* store.settle(work, work.attempt === 1
          ? { state: "CANCELLED" }
          : { state: "UNCERTAIN", reason: "The original pause requires its exact interrupt receipt" });
        return;
      }
      if (proof === "waiting") {
        if (!(yield* store.canForward(work))) {
          yield* store.settle(work, { state: "CANCELLED" });
        } else if (work.attempt >= maxAccountReadinessClaims) {
          yield* store.settle(work, {
            state: "UNCERTAIN",
            reason: "Current provider account eligibility could not be confirmed after rechecking",
          });
        }
        // An intact owner confirmed absence. The persisted claim deadline schedules the next check.
        return;
      }
      if (proof !== "intact") {
        yield* store.settle(
          work,
          proof === "revoked"
            ? { state: "CANCELLED" }
            : {
                state: "UNCERTAIN",
                reason: "The native receipt owner cannot prove intact history",
              },
        );
        return;
      }
      if (!(yield* store.canForward(work))) {
        yield* store.settle(work, { state: "CANCELLED" });
        return;
      }
      if (
        candidate.plan?.revision &&
        (candidate.action !== "continue" || !verifyRevision || !(yield* verifyRevision(candidate)))
      ) {
        yield* store.settle(work, { state: "CANCELLED" });
        return;
      }
      if (candidate.action !== "stop") {
        const resource = yield* Effect.result(
          candidate.plan === undefined
            ? Effect.succeed(false)
            : reservations.canDispatch({
                ...candidate.plan,
                projectId: candidate.projectId,
                missionId: candidate.missionId,
                generation: candidate.generation,
                bindingId: candidate.bindingId,
              }),
        );
        if (resource._tag === "Failure") {
          yield* store.settle(work, {
            state: "UNCERTAIN",
            reason: "Persisted resource authority is unavailable",
          });
          return;
        }
        if (!resource.success) {
          yield* store.settle(work, { state: "CANCELLED" });
          return;
        }
      }

      if (candidate.action !== "stop" && !(yield* gate.slots.available(candidate))) {
        yield* store.deferForCapacity(work);
        return;
      }
      // An admission error can arrive after T3 committed. Always resolve from the owner's readback.
      yield* bridge.forward(candidate).pipe(Effect.timeout("5 seconds"), Effect.ignore);
      const after = yield* inspect(candidate);
      yield* store.settle(work, settlement(after));
    });
    yield* gate.withMission(
      intent.projectId,
      intent.missionId,
      authority.withDispatchPolicy?.(intent, executeClaim) ?? executeClaim,
    );
    if (intent.action === "stop" && intent.sourceIntentId !== null && reconcileStop !== undefined) {
      const settled = yield* store.get(intent.intentId);
      if (settled?.state === "ACCEPTED") yield* reconcileStop(intent.intentId);
    }
  });

  return Effect.succeed({ claim, execute, nextClaimableAt });
});

export const makeRoleRetirement = (
  sql: Parameters<typeof makeSlpRoleAuthority>[0],
  gate: SlpNativeSendGate["Service"],
  runbox: Pick<SlpRunbox["Service"], "stop">,
  environmentId: string,
) => {
  const roles = makeSlpRoleAuthority(sql),
    grants = makeSlpAccountGrants(sql);
  return Effect.fn("SlpRolePreparation.retire")(
    function* (
      scope: { projectId: string; missionId: string },
      actorId: string,
      threadId: string,
      generation: number,
      incident?: { operationId: string; runId: string },
    ) {
      const retired = yield* gate.withMission(
        scope.projectId,
        scope.missionId,
        sql.withTransaction(
          Effect.gen(function* () {
            const [binding] = yield* sql<{
              bindingId: string;
              leaseId: string;
              grantId: string;
              revision: number;
              repository: string;
              hostEpoch: number;
              revoked: number;
              state: string;
            }>`
        SELECT b.binding_id AS bindingId,b.resource_lease_ref AS leaseId,b.account_use_grant_ref AS grantId,b.grant_revision AS revision,
          p.workspace_root AS repository,r.host_epoch AS hostEpoch,b.revoked,r.state
        FROM slp_runtime_bindings b JOIN slp_resource_reservations r ON r.binding_id=b.binding_id AND r.lease_id=b.resource_lease_ref
          AND r.project_id=b.project_id AND r.mission_id=b.mission_id AND r.environment_id=b.environment_id
          AND r.mission_generation=b.generation AND r.principal=${actorId}
        JOIN slp_binding_slot_owners o ON o.binding_id=b.binding_id AND o.actor_id=${actorId}
        JOIN slp_role_actors actor ON actor.actor_id=o.actor_id AND actor.project_id=b.project_id AND actor.mission_id=b.mission_id
        JOIN projection_projects p ON p.project_id=b.project_id
        WHERE b.project_id=${scope.projectId} AND b.mission_id=${scope.missionId} AND b.generation=${generation} AND b.thread_id=${threadId}
          AND b.environment_id=${environmentId}
          AND EXISTS(SELECT 1 FROM slp_missions m WHERE m.project_id=b.project_id AND m.mission_id=b.mission_id
            AND m.generation=b.generation)
          AND (b.revoked<>0 OR (actor.generation=b.generation AND actor.revoked=0 AND actor.thread_id=b.thread_id
            AND (actor.role<>'Engineer' OR actor.assignment_id=b.assignment_id))) AND (
            (b.assignment_id IS NULL AND b.role_actor_id=actor.actor_id AND r.role_actor_id=b.role_actor_id)
            OR (actor.role='Engineer' AND r.assignment_id=b.assignment_id AND EXISTS(
              SELECT 1 FROM slp_mission_review_attempts review JOIN slp_tasks task USING(project_id,mission_id,task_id)
              WHERE review.project_id=b.project_id AND review.mission_id=b.mission_id AND review.assignment_id=b.assignment_id
                AND review.engineer_id=actor.actor_id AND review.attempt_id=task.current_attempt_id AND task.status='ACCEPTED'
                AND review.acceptance_json IS NOT NULL AND NOT EXISTS (
                  SELECT 1 FROM slp_integration_plans stage WHERE stage.project_id=b.project_id AND stage.mission_id=b.mission_id
                    AND stage.task_id=task.task_id AND NOT EXISTS(SELECT 1 FROM slp_integration_results published
                      WHERE published.project_id=stage.project_id AND published.mission_id=stage.mission_id))
            )))`;
            if (!binding) return undefined;
            if (!binding.revoked) {
              yield* gate.slots.reconcile(scope);
              yield* roles.retireThread(scope, actorId, threadId, generation, incident);
              yield* sql`UPDATE slp_runtime_bindings SET revoked=1 WHERE binding_id=${binding.bindingId}`;
              yield* grants.revoke(
                { ...scope, generation, environmentId, principal: actorId },
                binding.grantId,
                binding.revision,
              );
            } else {
              const [uncertain] =
                yield* sql`SELECT 1 FROM slp_turn_slots WHERE binding_id=${binding.bindingId} AND state<>'RELEASED'
          UNION ALL SELECT 1 FROM slp_role_actors WHERE actor_id=${actorId} AND thread_id=${threadId} LIMIT 1`;
              if (uncertain) return undefined;
            }
            return binding;
          }),
        ),
      );
      if (!retired) return false;
      if (retired.state === "RELEASED") return true;
      const { lease } = yield* runbox.stop(
        {
          scope: { ...scope, generation, environmentId },
          repository: retired.repository,
          authority: {
            principal: actorId,
            hostEpoch: retired.hostEpoch,
            jobGeneration: generation,
            authorityRevision: retired.revision,
          },
        },
        retired.leaseId,
      );
      return lease.state === "RELEASED";
    },
    Effect.orElseSucceed(() => false),
  );
};
export class SlpRolePreparation extends Context.Service<
  SlpRolePreparation,
  Effect.Success<ReturnType<typeof makeSlpAssignmentPreparation>>["role"] & {
    retire: ReturnType<typeof makeRoleRetirement>;
    selectProfile: Effect.Success<ReturnType<typeof makeSlpAssignmentPreparation>>["selectProfile"];
  }
>()("t3/slp/integrations/SlpRolePreparation") {}

export class SlpDispatchWorkSource extends Context.Service<
  SlpDispatchWorkSource,
  Effect.Success<ReturnType<typeof makeSlpDispatchWorkSource>>
>()("t3/slp/integrations/SlpDispatchWorkSource") {}

export const layer = Layer.effectContext(
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    const bindings = makeSlpRuntimeBindings(sql);
    const environment = yield* ServerEnvironment;
    const environmentId = yield* environment.getEnvironmentId;
    const registry = yield* ProviderInstanceRegistry;
    const accounts = yield* makeSlpAccountAuthority(sql, registry, environmentId);
    const authority: SlpDispatchAuthority = Option.getOrUndefined(
      yield* Effect.serviceOption(SlpDispatchAuthorityService),
    ) ?? {
      ...accounts,
      withDispatchPolicy: <A, E, R>(intent: SlpDispatchIntent, action: Effect.Effect<A, E, R>) =>
        intent.plan === undefined
          ? action
          : accounts.withPolicy(
              { projectId: intent.projectId, environmentId: intent.plan.environmentId },
              action,
            ),
    };
    const random = yield* SecureRandom.SecureRandom;
    const serverEpoch = yield* random.uuidV4();
    const authorizeSend: NonNullable<SlpDispatchAuthority["authorizeSend"]> = (permit, selection) =>
      (authority.authorizeSend?.(permit, selection) ?? Effect.succeed(false)).pipe(
        Effect.flatMap((granted) =>
          granted
            ? reservations
                .canDispatch({
                  ...permit,
                  generation: permit.expectedGeneration,
                })
                .pipe(Effect.orElseSucceed(() => false))
            : Effect.succeed(false),
        ),
      );
    const gate = yield* makeSlpNativeSendGate(bindings, authorizeSend, accounts.withPolicy);
    const reservations = makeSlpResourceReservations(
      sql,
      serverEpoch,
      gate.withMission,
      accounts.reservationGrant,
    );
    const recovered = yield* reservations.recover();
    const config = yield* ServerConfig.ServerConfig;
    const path = yield* Path.Path;
    const git = yield* GitVcsDriver;
    const hostResources = yield* HostResources;
    const runbox = yield* makeSlpRunbox(
      reservations,
      gate,
      git,
      path.join(config.stateDir, "slp-runboxes"),
    );
    const accountManagement = accounts.management(reservations, gate);
    const restart = makeSlpRestart(sql, serverEpoch);
    yield* Effect.addFinalizer(() => sql`UPDATE slp_dispatch_intents SET reconcile_only=1
      WHERE state='FORWARDED' AND server_epoch=${serverEpoch} AND binding_id IN (
        SELECT binding_id FROM slp_runtime_bindings WHERE environment_id=${environmentId})`
      .pipe(Effect.asVoid, Effect.catchCause((cause) => Effect.logWarning("SLP shutdown left work for startup readback", cause))));
    const observe = makeSlpNativeRecoveryObserver(
      yield* ProjectionStoreV2,
      registry,
      (id, identity) =>
        accountManagement.observe(id).pipe(
          Effect.map((current) => current.state === "VERIFIED" && current.identityRef === identity),
          Effect.orElseSucceed(() => false),
        ),
    );
    yield* restart.startup(recovered, runbox, observe, environmentId);
    const prepareAssignment = yield* makeSlpAssignmentPreparation(
      accountManagement, reservations, runbox, git, environmentId, hostResources.read, runbox.readAvailableDiskMiB,
    );
    const rolePreparation = Object.assign(prepareAssignment.role, {
      retire: makeRoleRetirement(sql, gate, runbox, environmentId),
      selectProfile: prepareAssignment.selectProfile,
    });
    const store = makeSlpIntentStore(sql, { serverEpoch, bindings });
    const outbox = yield* EffectOutboxV2;
    const verifyReviewHead: NonNullable<Parameters<typeof makeSlpCommandUow>[11]> =
      (input) => runbox.verifyReviewHead({ ...input, environmentId });
    const stage = makeSlpStageProducer(sql, gate, verifyReviewHead, store, bindings);
    const orchestration = makeSlpMissionOrchestration(
      sql, store, bindings, gate, reservations, rolePreparation, environmentId, outbox.notifyAvailable(), stage,
    );
    yield* orchestration.scanPending;
    // The existing server scope owns the heartbeat. Idle logical roles retain their workspace without a model turn.
    yield* Effect.gen(function* () {
      yield* accountManagement.renewBoundLeases();
      const scopes = yield* sql<{
        projectId: string;
        missionId: string;
      }>`SELECT DISTINCT project_id AS projectId,mission_id AS missionId FROM slp_turn_slots WHERE state<>'RELEASED'`;
      for (const scope of scopes) {
        const released = yield* gate.withMission(scope.projectId, scope.missionId, gate.slots.reconcile(scope));
        yield* orchestration.onSlotsReleased(scope, released);
      }
    }).pipe(
      Effect.catchCause((cause) => Effect.logWarning("SLP runtime maintenance failed", cause)),
      Effect.andThen(
        restart.maintain(environmentId, runbox, observe, reservations).pipe(
          Effect.catchCause((cause) => Effect.logWarning("SLP lifecycle reconciliation is pending", cause)),
        ),
      ),
      Effect.andThen(orchestration.scanPending),
      Effect.delay("15 seconds"),
      Effect.forever,
      Effect.forkScoped,
    );
    const launches = yield* ThreadLaunchService;
    const bridge = makeSlpT3AdmissionBridge(
      yield* WorkflowAgents,
      yield* ThreadManagementService,
      yield* CommandReceiptStoreV2,
      yield* ProjectionStoreV2,
      environmentId,
      (projectId, plan, workspace) =>
        Effect.gen(function* () {
          const [project] = yield* sql<{ workspaceRoot: string }>`
          SELECT workspace_root AS workspaceRoot FROM projection_projects
          WHERE project_id = ${projectId} AND deleted_at IS NULL AND archived_at IS NULL
        `;
          if (project === undefined) return false;
          return yield* runbox.verifyAssignment({
            ...plan,
            ...workspace,
            branch: workspace.branch,
            projectId,
            repository: project.workspaceRoot,
            baseCommit: plan.workspaceBase,
            manifestDigest: plan.effectiveProfileRef,
          });
        }).pipe(Effect.orElseSucceed(() => false)),
    );
    const reconcileStop = makeSlpStopReconciler(runbox, environmentId, yield* Scope.Scope);
    const source = yield* makeSlpDispatchWorkSource(
      store,
      gate,
      bridge,
      reservations,
      authority,
      reconcileStop,
      (intent) =>
        Effect.gen(function* () {
          const plan = intent.plan;
          const info = plan?.revision;
          if (
            !plan ||
            !info ||
            intent.environmentId !== environmentId ||
            intent.sourceIntentId !== info.sourceIntentId
          )
            return false;
          const { projectId, missionId, generation } = intent;
          const source = yield* store.revisionSource(
            { projectId, missionId, generation, assignmentId: info.assignmentId },
            intent.intentId,
          );
          if (
            !source ||
            source.previousId !== info.sourceIntentId ||
            source.nativeThreadId !== info.nativeThreadId ||
            source.original.threadId !== intent.threadId ||
            source.original.bindingId !== intent.bindingId
          )
            return false;
          const [project] = yield* sql<{ workspaceRoot: string }>`
          SELECT workspace_root AS workspaceRoot FROM projection_projects
          WHERE project_id = ${projectId} AND deleted_at IS NULL AND archived_at IS NULL
        `;
          if (!project) return false;
          return yield* runbox.verifyReviewHead({
            ...info,
            projectId,
            missionId,
            generation,
            environmentId,
            baseCommit: plan.workspaceBase,
            repository: project.workspaceRoot,
          });
        }).pipe(Effect.orElseSucceed(() => false)),
    );
    const captureArtifact = yield* makeSlpGitArtifactCapture;
    const verifyGit = yield* makeSlpIntegrationGitVerifier;
    return Context.make(SlpDispatchWorkSource, orchestration.schedule(source)).pipe(
      Context.add(SlpNativeSendGate, gate),
      Context.add(SlpRolePreparation, rolePreparation),
      Context.add(SlpAccountAuthority, accountManagement),
      Context.add(SlpResourceReservations, reservations),
      Context.add(SlpRunbox, runbox),
      Context.add(
        SlpCommandUow,
        makeSlpCommandUow(
          sql,
          store,
          bindings,
          gate,
          reservations,
          () => outbox.notifyAvailable(),
          launches.resolveFrozenWorkspaceBase,
          captureArtifact,
          makeSlpPreparedAssignmentResolver(runbox, makeSlpAccountGrants(sql), environmentId),
          prepareAssignment,
          reconcileStop,
          verifyReviewHead,
          {
            ...orchestration.extensions,
            refreshRecovery: (target) => restart.refresh(target, environmentId, runbox, observe)
              .pipe(Effect.mapError(() => new SlpCommandError({ code: "STALE_EVIDENCE" }))),
          },
          (id) =>
            registry.listInstances.pipe(
              Effect.map(
                (instances) => instances.find((i) => i.instanceId === id)?.displayName ?? null,
              ),
            ),
          (target) =>
            Effect.gen(function* () {
              if (!(yield* runbox.verifyIntegrationWorkspace(target)))
                return yield* new SlpCommandError({ code: "STALE_EVIDENCE" });
              return yield* verifyGit(target);
            }),
        ),
      ),
    );
  }),
);
