// @effect-diagnostics-next-line nodeBuiltinImport:off -- the recovery reference pins a specific set of persisted observations.
import * as NodeCrypto from "node:crypto";
import { SlpCommandError, ThreadId, type SlpMissionRecovery } from "@t3tools/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";
import type { ProjectionStoreV2 } from "../../orchestration-v2/ProjectionStore.ts";
import type { ProviderInstanceRegistry } from "../../provider/ProviderInstanceRegistry.ts";
import { makeSlpAccountGrants } from "../persistence/SlpAccountGrants.ts";
import type { SlpResourceReservations } from "../persistence/SlpResourceReservations.ts";
import type { ResourceLease } from "../domain/allocations/ResourceAdmission.ts";
import type { SlpRunbox } from "./runboxes/SlpRunbox.ts";
import { finishSlpMissionDrain } from "../persistence/SlpMissionDrain.ts";

type Scope = { projectId: string; missionId: string; generation: number };
type Reservation = SlpResourceReservations["Service"];
type Cut = Effect.Success<ReturnType<Reservation["recover"]>>[number];
type Observation = "idle" | "running" | "unknown";
type NativeOwner = {
  threadId: string;
  runId: string;
  messageId: string;
  providerInstanceId: string;
  providerSessionId: string;
  workspace: string;
  identityRef: string;
};
type ObserveNative = (owner: NativeOwner, interrupt: boolean) => Effect.Effect<Observation>;

const threadSnapshot = Schema.Struct({
  id: Schema.String,
  cwd: Schema.String,
  status: Schema.Struct({ type: Schema.String }),
  turns: Schema.Array(Schema.Struct({ id: Schema.String, status: Schema.String })),
});
export const classifySlpNativeSnapshot = (
  payload: unknown,
  thread: string,
  turn: string,
  workspace: string,
): Observation => {
  if (
    !Schema.is(threadSnapshot)(payload) ||
    payload.id !== thread ||
    payload.cwd !== workspace ||
    payload.turns.length === 0 ||
    payload.turns.at(-1)?.id !== turn
  )
    return "unknown";
  const current = payload.turns.at(-1)!;
  if (current.status === "inProgress") return "running";
  if (payload.status.type !== "idle" && payload.status.type !== "notLoaded") return "unknown";
  return payload.turns.every((item) => ["completed", "interrupted", "failed"].includes(item.status))
    ? "idle"
    : "unknown";
};

export const makeSlpNativeRecoveryObserver =
  (
    projection: ProjectionStoreV2["Service"],
    registry: ProviderInstanceRegistry["Service"],
    verifyIdentity: (id: string, identityRef: string) => Effect.Effect<boolean>,
  ): ObserveNative =>
  (owner, interrupt) =>
    Effect.gen(function* () {
      if (!(yield* verifyIdentity(owner.providerInstanceId, owner.identityRef)))
        return "unknown" as const;
      const threadId = ThreadId.make(owner.threadId);
      const records = yield* projection.getThreadRecords(threadId, [
        "runs",
        "attempts",
        "providerThreads",
        "providerTurns",
      ]);
      const thread = records.thread;
      const run = records.runs.find((row) => row.id === owner.runId);
      const attempt =
        run &&
        records.attempts.find((row) => row.id === run.activeAttemptId && row.runId === run.id);
      const pt = records.providerThreads.find(
        (row) => row.id === attempt?.providerThreadId && row.id === thread.activeProviderThreadId,
      );
      const turns = records.providerTurns.filter(
        (row) => row.runAttemptId === attempt?.id && row.providerThreadId === pt?.id,
      );
      const turn =
        attempt?.providerTurnId === null && turns.length === 1
          ? turns[0]
          : turns.find((row) => row.id === attempt?.providerTurnId);
      if (
        !run ||
        !attempt ||
        !pt ||
        !turn ||
        run.userMessageId !== owner.messageId ||
        pt.driver !== "codex" ||
        thread.id !== threadId ||
        run.threadId !== threadId ||
        run.providerThreadId !== pt.id ||
        run.providerInstanceId !== pt.providerInstanceId ||
        attempt.providerInstanceId !== pt.providerInstanceId ||
        thread.providerInstanceId !== pt.providerInstanceId ||
        turn.promptDropped ||
        pt.providerInstanceId !== owner.providerInstanceId ||
        pt.providerSessionId !== owner.providerSessionId ||
        pt.appThreadId !== threadId ||
        (pt.pendingBackgroundTasks?.length ?? 0) > 0 ||
        pt.nativeThreadRef?.strength !== "strong" ||
        !pt.nativeThreadRef.nativeId ||
        turn.nativeTurnRef?.strength !== "strong" ||
        !turn.nativeTurnRef.nativeId ||
        (attempt.nativeThreadId !== undefined &&
          attempt.nativeThreadId !== pt.nativeThreadRef.nativeId) ||
        pt.nativeThreadRef.driver !== pt.driver ||
        turn.nativeTurnRef.driver !== pt.driver ||
        (turn.nativeThreadRef &&
          (turn.nativeThreadRef.strength !== "strong" ||
            turn.nativeThreadRef.driver !== pt.driver ||
            turn.nativeThreadRef.nativeId !== pt.nativeThreadRef.nativeId)) ||
        thread.worktreePath !== owner.workspace ||
        thread.modelSelection.instanceId !== pt.providerInstanceId
      )
        return "unknown" as const;
      const instance = yield* registry.getInstance(pt.providerInstanceId);
      if (
        !instance?.enabled ||
        instance.driverKind !== "codex" ||
        instance.instanceId !== pt.providerInstanceId
      )
        return "unknown" as const;
      const adapterSession = yield* instance.orchestrationAdapter.openSession({
        threadId,
        providerSessionId: pt.providerSessionId,
        initialNativeThreadId: pt.nativeThreadRef.nativeId,
        modelSelection: thread.modelSelection,
        runtimePolicy: {
          runtimeMode: thread.runtimeMode,
          interactionMode: thread.interactionMode,
          cwd: owner.workspace,
        },
      });
      const nativeThread = pt.nativeThreadRef.nativeId;
      const nativeTurn = turn.nativeTurnRef.nativeId;
      const snapshot = () =>
        adapterSession
          .readThreadSnapshot({ providerThread: pt })
          .pipe(
            Effect.map((observed) =>
              classifySlpNativeSnapshot(
                observed.providerPayload,
                nativeThread,
                nativeTurn,
                owner.workspace,
              ),
            ),
          );
      const before = yield* snapshot();
      if (before !== "running" || !interrupt) return before;
      // The T3 projection can have been cancelled during startup while the native owner still reports this run.
      if (!adapterSession.interruptRecoveredTurn) return "unknown" as const;
      yield* adapterSession.interruptRecoveredTurn({ providerThread: pt, providerTurn: turn });
      return yield* snapshot();
    }).pipe(
      Effect.scoped,
      Effect.timeout("5 seconds"),
      Effect.orElseSucceed(() => "unknown" as const),
    );

export function makeSlpRestart(sql: SqlClient, serverEpoch: string) {
  const grants = makeSlpAccountGrants(sql);
  const certify = Effect.fn("SlpLifecycle.certifyRestart")(function* (
    { scope, lease }: Cut,
    runbox: SlpRunbox["Service"],
    observe: ObserveNative,
  ) {
    const ref = lease.request.accountGrantRef;
    if (!ref || lease.allocationEvidence?.profile !== "WORKTREE") return;
    const [owner] = yield* sql<
      NativeOwner & {
        epoch: string;
        leaseJson: string;
        bindingId: string;
        workspaceRef: string | null;
        repository: string;
        priorEpoch: string | null;
        recovering: number;
        stopCommitted: number;
        grantInstance: string;
      }
    >`SELECT r.server_epoch AS epoch,r.lease_json AS leaseJson,r.binding_id AS bindingId,
      json_extract(r.lease_json,'$.recovery.originEpoch') AS priorEpoch,(r.server_epoch<>${serverEpoch} OR
        json_extract(r.lease_json,'$.recovery.epoch') IS NOT NULL) AS recovering,
      (m.status='STOPPING' AND m.generation=b.generation+1 AND b.revoked=1) AS stopCommitted,
      g.account_id AS grantInstance,
      p.workspace_root AS repository,a.workspace_ref AS workspaceRef,b.thread_id AS threadId,
      b.native_run_id AS runId,s.message_id AS messageId,s.provider_instance_id AS providerInstanceId,
      s.provider_session_id AS providerSessionId,json_extract(t.payload_json,'$.worktreePath') AS workspace
      FROM slp_resource_reservations r JOIN slp_runtime_bindings b ON b.binding_id=r.binding_id
        AND b.resource_lease_ref=r.lease_id AND b.project_id=r.project_id AND b.mission_id=r.mission_id
        AND b.generation=r.mission_generation AND b.environment_id=r.environment_id
      JOIN slp_missions m ON m.project_id=r.project_id AND m.mission_id=r.mission_id
      JOIN slp_account_grants g ON g.grant_id=b.account_use_grant_ref AND g.project_id=b.project_id
        AND g.mission_id=b.mission_id AND g.generation=b.generation AND g.principal=r.principal
        AND g.policy_revision=b.grant_revision AND g.environment_id=b.environment_id AND json_extract(g.grant_json,'$.identityRef')=${ref.accountId}
      LEFT JOIN slp_assignments a ON a.assignment_id=b.assignment_id AND a.project_id=b.project_id
        AND a.mission_id=b.mission_id AND a.generation=b.generation AND a.engineer_id=r.principal
      JOIN projection_projects p ON p.project_id=r.project_id AND p.deleted_at IS NULL AND p.archived_at IS NULL
      LEFT JOIN slp_turn_slots s ON s.binding_id=b.binding_id AND s.thread_id=b.thread_id AND s.run_id=b.native_run_id
      LEFT JOIN orchestration_v2_projection_threads t ON t.thread_id=b.thread_id AND t.project_id=r.project_id
      WHERE r.lease_id=${lease.id} AND r.environment_id=${scope.environmentId}
        AND r.state IN ('DRAINING','QUARANTINED') AND r.project_id=${scope.projectId}
        AND r.mission_id=${scope.missionId} AND r.mission_generation=${scope.generation}
        AND r.principal=${lease.principal} AND r.host_epoch=${lease.hostEpoch}
        AND ((r.assignment_id=b.assignment_id AND a.assignment_id IS NOT NULL) OR
          (r.assignment_id IS NULL AND b.assignment_id IS NULL AND r.role_actor_id=b.role_actor_id AND b.role_actor_id=r.principal))
        AND EXISTS(SELECT 1 FROM slp_resource_hosts h WHERE h.host_id=r.host_id AND h.host_epoch=r.host_epoch)
        AND EXISTS(SELECT 1 FROM slp_mission_start_plans m WHERE m.project_id=r.project_id AND m.mission_id=r.mission_id AND m.execution_owner=1)`;
    if (!owner) return;
    const runboxOwner = {
      scope,
      repository: owner.repository,
      authority: {
        principal: lease.principal,
        hostEpoch: lease.hostEpoch,
        jobGeneration: scope.generation,
        authorityRevision: lease.request.authorityRevision,
      },
    };
    const hydrated = yield* runbox.rehydrateAssignment(runboxOwner, lease.id, owner.workspaceRef);
    if (!owner.recovering) return;
    let state: Observation | "unsent" = "unknown";
    if (
      hydrated &&
      owner.runId &&
      owner.providerSessionId &&
      owner.providerInstanceId &&
      owner.workspace &&
      owner.messageId
    ) {
      const local = (yield* runbox.inspect(runboxOwner, lease.id)).manifest;
      // A native read opens the exact frozen thread using the same registered, eligible account.
      if (
        owner.grantInstance === owner.providerInstanceId &&
        local?.paths.workspace === owner.workspace
      )
        state = yield* observe(
          { ...owner, identityRef: ref.accountId },
          Boolean(owner.stopCommitted),
        );
    } else if (hydrated && owner.runId === null) {
      const [unsent] =
        yield* sql`SELECT 1 FROM slp_dispatch_intents i WHERE i.binding_id=${owner.bindingId}
        AND i.action='start' AND i.state IN ('PREPARED','CANCELLED') AND i.claim_attempt=0 AND i.native_run_id IS NULL
        AND NOT EXISTS(SELECT 1 FROM slp_dispatch_intents sibling WHERE sibling.binding_id=i.binding_id AND sibling.intent_id<>i.intent_id)
        AND NOT EXISTS(SELECT 1 FROM slp_message_permits permit WHERE permit.binding_id=i.binding_id AND permit.enqueue_state IS NOT NULL)
        AND NOT EXISTS(SELECT 1 FROM orchestration_v2_projection_threads t WHERE t.thread_id=i.thread_id)`;
      if (unsent) state = "unsent";
    }
    const at = yield* Clock.currentTimeMillis;
    const recovery = {
      originEpoch: owner.priorEpoch ?? owner.epoch,
      epoch: serverEpoch,
      state,
      at,
      bindingId: owner.bindingId,
      workspaceRef: owner.workspaceRef,
      runId: owner.runId,
      hydrated,
    };
    const next =
      owner.stopCommitted && hydrated && (state === "idle" || state === "unsent")
        ? "DRAINING"
        : lease.state;
    yield* sql`UPDATE slp_resource_reservations SET server_epoch=${serverEpoch},state=${next},
      lease_json=json_set(lease_json,'$.recovery',json(${JSON.stringify(recovery)}),'$.state',${next})
      WHERE lease_id=${lease.id} AND server_epoch=${owner.epoch}
        AND json_remove(lease_json,'$.roleWorkspaceRef')=json_remove(${owner.leaseJson},'$.roleWorkspaceRef')
        AND binding_id=${owner.bindingId} AND state IN ('DRAINING','QUARANTINED')`;
  });

  const startup = Effect.fn("SlpLifecycle.startup")(function* (
    cuts: readonly Cut[],
    runbox: SlpRunbox["Service"],
    observe: ObserveNative,
    environmentId: string,
  ) {
    // A claimed operation might have crossed the native boundary before the old server lost its ACK.
    yield* sql`UPDATE slp_dispatch_intents SET reconcile_only=1 WHERE state='FORWARDED'
      AND server_epoch<>${serverEpoch} AND binding_id IN (SELECT binding_id FROM slp_runtime_bindings WHERE environment_id=${environmentId})`;
    for (const cut of cuts)
      if (cut.scope.environmentId === environmentId)
        yield* certify(cut, runbox, observe).pipe(
          Effect.catch((error) =>
            Effect.logWarning("SLP recovery remains fenced", cut.lease.id, error),
          ),
        );
  });

  const refresh = Effect.fn("SlpLifecycle.refresh")(function* (
    scope: Scope,
    environmentId: string,
    runbox: SlpRunbox["Service"],
    observe: ObserveNative,
  ) {
    const entries = yield* sql<{
      leaseJson: string;
    }>`SELECT lease_json AS leaseJson FROM slp_resource_reservations
      WHERE project_id=${scope.projectId} AND mission_id=${scope.missionId} AND mission_generation=${scope.generation}
        AND environment_id=${environmentId} AND state='QUARANTINED' AND server_epoch=${serverEpoch}`;
    for (const row of entries)
      yield* certify(
        {
          scope: { ...scope, environmentId },
          lease: JSON.parse(row.leaseJson) as ResourceLease,
        },
        runbox,
        observe,
      );
  });

  const maintain = Effect.fn("SlpLifecycle.maintain")(function* (
    environmentId: string,
    runbox: SlpRunbox["Service"],
    observe: ObserveNative,
    reservations: Reservation,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const rows = yield* sql<Scope & { leaseJson: string }>`SELECT r.project_id AS projectId,
      r.mission_id AS missionId,r.mission_generation AS generation,r.lease_json AS leaseJson
      FROM slp_resource_reservations r JOIN slp_missions m USING(project_id,mission_id)
      WHERE r.environment_id=${environmentId} AND r.state IN ('DRAINING','QUARANTINED')
        AND (m.status='STOPPING' OR (r.state='QUARANTINED' AND (
          r.server_epoch<>${serverEpoch} OR json_extract(r.lease_json,'$.recovery.at')<${now - 30_000})))`;
    for (const { leaseJson, ...scope } of rows) {
      const lease = JSON.parse(leaseJson) as ResourceLease;
      yield* certify({ scope: { ...scope, environmentId }, lease }, runbox, observe).pipe(
        Effect.catch((error) => Effect.logWarning("SLP allocation still fenced", lease.id, error)),
      );
    }
    const candidates = yield* sql<{
      id: string;
    }>`SELECT i.intent_id AS id FROM slp_dispatch_intents i
      JOIN slp_runtime_bindings b USING(binding_id) JOIN slp_resource_reservations r ON r.binding_id=b.binding_id
      WHERE r.environment_id=${environmentId} AND b.revoked=1 AND r.state='DRAINING' AND
        ((i.action='start' AND i.state='CANCELLED') OR (i.action='stop' AND i.state='ACCEPTED' AND i.source_intent_id IS NOT NULL))`;
    for (const item of candidates)
      yield* runbox
        .reconcileStop(item.id, environmentId)
        .pipe(
          Effect.catch((error) =>
            Effect.logWarning("SLP terminal readback awaits cleanup", item.id, error),
          ),
        );
    // The Mission gate serialized preparation with Stop. An unbound allocation has no dispatch or native owner.
    const unbound = yield* sql<
      Scope & { leaseJson: string }
    >`SELECT r.project_id AS projectId,r.mission_id AS missionId,
      r.mission_generation AS generation,r.lease_json AS leaseJson FROM slp_resource_reservations r
      JOIN slp_missions m USING(project_id,mission_id) WHERE r.environment_id=${environmentId}
        AND m.status='STOPPING' AND m.generation=r.mission_generation+1 AND r.state IN ('DRAINING','QUARANTINED')
        AND r.binding_id IS NULL AND r.assignment_id IS NULL AND r.role_actor_id IS NULL
        AND NOT EXISTS(SELECT 1 FROM slp_runtime_bindings b WHERE b.resource_lease_ref=r.lease_id
          OR b.account_use_grant_ref=json_extract(r.lease_json,'$.request.accountGrantRef.grantId'))`;
    for (const { leaseJson, ...scope } of unbound) {
      const lease = JSON.parse(leaseJson) as ResourceLease;
      const authority = { ...scope, environmentId };
      const ref = lease.request.accountGrantRef;
      if (ref)
        yield* sql.withTransaction(
          Effect.gen(function* () {
            if (yield* reservations.abandonAssignmentPreparation(authority, lease))
              yield* grants.revoke(
                { ...authority, principal: lease.principal },
                ref.grantId,
                ref.policyRevision,
              );
          }),
        );
    }
    const stopping =
      yield* sql<Scope>`SELECT m.project_id AS projectId,m.mission_id AS missionId,m.generation FROM slp_missions m
      JOIN slp_mission_start_plans p USING(project_id,mission_id) WHERE m.status='STOPPING' AND p.environment_id=${environmentId}`;
    for (const mission of stopping) yield* finishSlpMissionDrain(sql, mission);
  });

  const held = (scope: Scope) => sql<{
    id: string;
    current: string;
    leaseJson: string;
    environmentId: string;
    state: Observation | "unsent" | null;
    epoch: string | null;
    runId: string | null;
    observedAt: number | null;
    resumable: number;
  }>`SELECT r.lease_id AS id,r.server_epoch AS current,r.lease_json AS leaseJson,r.environment_id AS environmentId,
    json_extract(r.lease_json,'$.recovery.state') AS state,json_extract(r.lease_json,'$.recovery.epoch') AS epoch,
    json_extract(r.lease_json,'$.recovery.runId') AS runId,json_extract(r.lease_json,'$.recovery.at') AS observedAt,
    (r.state='QUARANTINED' AND b.revoked=0 AND (a.active=1 OR (r.role_actor_id=b.role_actor_id AND b.assignment_id IS NULL))
      AND b.native_run_id=json_extract(r.lease_json,'$.recovery.runId')
      AND json_extract(r.lease_json,'$.recovery.bindingId')=b.binding_id
      AND json_extract(r.lease_json,'$.recovery.workspaceRef') IS a.workspace_ref
      AND EXISTS(SELECT 1 FROM slp_turn_slots s WHERE s.binding_id=b.binding_id AND s.run_id=b.native_run_id AND s.state='RELEASED')
      AND NOT EXISTS(SELECT 1 FROM slp_runtime_bindings other WHERE other.binding_id<>b.binding_id
        AND (other.resource_lease_ref=r.lease_id OR other.account_use_grant_ref=b.account_use_grant_ref))
      AND EXISTS(SELECT 1 FROM orchestration_v2_projection_runs n WHERE n.thread_id=b.thread_id AND n.run_id=b.native_run_id
        AND n.completed_at IS NOT NULL AND n.status IN ('completed','interrupted','failed','cancelled'))
      AND NOT EXISTS(SELECT 1 FROM slp_dispatch_intents i WHERE i.binding_id=b.binding_id AND i.state IN ('FORWARDED','PREPARED','UNCERTAIN'))
      AND NOT EXISTS(SELECT 1 FROM slp_turn_slots s WHERE s.binding_id=b.binding_id AND s.state<>'RELEASED')
      AND NOT EXISTS(SELECT 1 FROM slp_message_permits p WHERE p.binding_id=b.binding_id AND p.enqueue_state='ENQUEUING')
      AND NOT EXISTS(SELECT 1 FROM slp_runtime_response_permits permit JOIN slp_turn_slots slot USING(run_id)
        WHERE slot.binding_id=b.binding_id AND permit.state='ENQUEUING')) AS resumable
    FROM slp_resource_reservations r LEFT JOIN slp_runtime_bindings b ON b.binding_id=r.binding_id AND b.resource_lease_ref=r.lease_id
    LEFT JOIN slp_assignments a ON a.assignment_id=b.assignment_id AND a.generation=b.generation AND a.engineer_id=r.principal
    WHERE r.project_id=${scope.projectId} AND r.mission_id=${scope.missionId} AND r.mission_generation=${scope.generation}
      AND r.state IN ('QUARANTINED','DRAINING') ORDER BY r.lease_id`;

  const read = Effect.fn("SlpLifecycle.readRestart")(function* (
    scope: Scope & { version: number },
  ) {
    const rows = yield* held(scope);
    if (!rows.length || !rows.some((row) => row.epoch || row.current !== serverEpoch)) return null;
    const now = yield* Clock.currentTimeMillis;
    let ready = true;
    for (const row of rows) {
      const lease: ResourceLease = JSON.parse(row.leaseJson);
      const grant = lease.request.accountGrantRef;
      if (
        !row.resumable ||
        row.current !== serverEpoch ||
        row.epoch !== serverEpoch ||
        row.state !== "idle" ||
        row.observedAt === null ||
        row.observedAt > now ||
        now - row.observedAt > 60_000 ||
        !grant ||
        !(yield* grants.reservationGrant(
          {
            ...scope,
            environmentId: row.environmentId,
            principal: lease.principal,
          },
          grant,
        ))
      )
        ready = false;
    }
    const ref = NodeCrypto.createHash("sha256")
      .update(
        JSON.stringify([
          scope.projectId,
          scope.missionId,
          scope.generation,
          scope.version,
          rows.map((r) => [r.id, r.epoch, r.state, r.runId, r.resumable]),
          ready,
        ]),
      )
      .digest("hex");
    return {
      recoveryRef: "recovery:" + ref,
      allowedActions: ready ? ["resume", "stop"] : ["stop"],
      reason: ready
        ? "The original native turn is idle and its worktree is verified."
        : "Recovered work is fenced. Stop can interrupt or recheck the exact native run.",
    } satisfies SlpMissionRecovery;
  });

  const resume = Effect.fn("SlpLifecycle.resume")(function* (
    scope: Scope & { version: number },
    recoveryRef: string,
  ) {
    const decision = yield* read(scope);
    if (!decision?.allowedActions.includes("resume") || decision.recoveryRef !== recoveryRef)
      return yield* new SlpCommandError({ code: "STALE_EVIDENCE" });
    for (const row of yield* held(scope)) {
      const lease: ResourceLease = JSON.parse(row.leaseJson);
      const ref = lease.request.accountGrantRef;
      const grant =
        ref &&
        (yield* grants.reservationGrant(
          { ...scope, environmentId: row.environmentId, principal: lease.principal },
          ref,
        ));
      const now = yield* Clock.currentTimeMillis;
      if (!grant || grant.expiresAt <= now || now < lease.lastAuthorityAt)
        return yield* new SlpCommandError({ code: "STALE_EVIDENCE" });
      const expiry = Math.min(grant.expiresAt, now + lease.leaseDurationMs);
      const updated =
        yield* sql`UPDATE slp_resource_reservations SET state='ACTIVE',expiry=${expiry},
        lease_json=json_set(lease_json,'$.state','ACTIVE','$.recovery.state','resumed','$.expiry',${expiry},
          '$.lastAuthorityAt',${now},'$.heartbeatAt',${now})
        WHERE lease_id=${row.id} AND server_epoch=${serverEpoch} AND lease_json=${row.leaseJson} AND state='QUARANTINED'
        AND EXISTS(SELECT 1 FROM slp_missions WHERE project_id=${scope.projectId} AND mission_id=${scope.missionId}
          AND generation=${scope.generation} AND version=${scope.version} AND status='RUNNING') RETURNING lease_id`;
      if (!updated.length) return yield* new SlpCommandError({ code: "STALE_EVIDENCE" });
    }
  });
  return { startup, maintain, read, refresh, resume };
}
