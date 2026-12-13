// @effect-diagnostics-next-line nodeBuiltinImport:off -- stored packet digest validation is synchronous.
import * as NodeCrypto from "node:crypto";
import { currentSlpPause } from "./SlpPause.ts";

import {
  CommandId,
  MessageId,
  ProjectId,
  RunId,
  ThreadId,
  type SlpDispatchState,
  type SlpGrantRevision,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import type { WorkflowAgents } from "../../workflows/WorkflowAgents.ts";
import { Digest } from "../memory/MemoryTypes.ts";
import type { SlpRuntimeBindings } from "./SlpRuntimeBindings.ts";

const FrozenSkillSelection = Schema.Struct({
  alias: Schema.String.check(Schema.isPattern(/^[a-z0-9]+(?:-[a-z0-9]+)*$/u), Schema.isMaxLength(64)),
  revision: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1), Schema.isLessThanOrEqualTo(Number.MAX_SAFE_INTEGER)),
  packageDigest: Digest,
  manifestDigest: Digest,
  sourceUseDigest: Digest,
});

export type SlpFrozenSkillSelection = typeof FrozenSkillSelection.Type;
export const isFrozenSkillSelection = Schema.is(FrozenSkillSelection);

export const frozenSkillSelectionKey = (selection: SlpFrozenSkillSelection | undefined) =>
  selection === undefined ? null : JSON.stringify([
    selection.alias, selection.revision, selection.packageDigest,
    selection.manifestDigest, selection.sourceUseDigest,
  ]);

export interface SlpForwardPlan extends SlpGrantRevision {
  readonly bindingId: string;
  readonly environmentId: string;
  readonly requestedProfileRef: string;
  readonly effectiveProfileRef: string;
  /** Selected Git ref on creation input, full commit ID on stored plans and continuations. */
  readonly workspaceBase: string;
  readonly revision?: {
    readonly sourceIntentId: string;
    readonly assignmentId: string;
    readonly taskId: string;
    readonly engineerId: string;
    readonly workspaceRef: string;
    readonly commit: string;
    readonly nativeThreadId: string;
  };
  readonly skillSelection?: SlpFrozenSkillSelection;
  readonly input: Omit<Parameters<WorkflowAgents["Service"]["start"]>[0], "key">;
}

export interface SlpAdmissionTarget {
  readonly action: "start" | "continue" | "stop";
  readonly environmentId?: string | undefined;
  readonly projectId: ProjectId;
  readonly commandId: CommandId;
  readonly threadId: ThreadId;
  readonly messageId: MessageId | null;
  readonly relatedCommandId: CommandId | null;
  readonly runId: RunId | null;
  readonly input?: Parameters<WorkflowAgents["Service"]["start"]>[0] | undefined;
  readonly plan?: Omit<SlpForwardPlan, "input"> | undefined;
  readonly stopReason?: string | undefined;
  readonly pauseIncidentId?: string | undefined;
}

export interface SlpIntentIdentity extends SlpAdmissionTarget {
  readonly intentId: string;
  readonly operationId: string;
  readonly missionId: string;
  readonly bindingId: string;
  readonly generation: number;
  readonly sourceIntentId: string | null;
}

export interface SlpDispatchIntent extends SlpIntentIdentity {
  readonly reconcileOnly: boolean;
  readonly state: SlpDispatchState;
  readonly nativeReceiptRef: string | null;
  readonly nativeRunId: RunId | null;
}

export interface SlpClaim {
  readonly intent: SlpDispatchIntent;
  readonly workerId: string;
  readonly serverEpoch: string;
  readonly attempt: number;
}

export type SlpSettlement =
  | { readonly state: "ACCEPTED"; readonly receiptRef: string; readonly runId: RunId }
  | { readonly state: "REJECTED" | "UNCERTAIN"; readonly reason: string }
  | { readonly state: "CANCELLED" };

interface StoredIntent {
  readonly intentId: string;
  readonly operationId: string;
  readonly projectId: string;
  readonly missionId: string;
  readonly bindingId: string;
  readonly generation: number;
  readonly action: SlpAdmissionTarget["action"];
  readonly state: SlpDispatchState;
  readonly threadId: string;
  readonly commandId: string;
  readonly messageId: string | null;
  readonly relatedCommandId: string | null;
  readonly sourceIntentId: string | null;
  readonly frozenJson: string;
  readonly digest: string;
  readonly nativeReceiptRef: string | null;
  readonly nativeRunId: string | null;
  readonly attempt: number;
  readonly reconcileOnly: number;
}

const claimDeadlineMs = 30_000;
const encodeFrozenPacket = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
const digest = (value: string) =>
  `sha256:${NodeCrypto.createHash("sha256").update(value, "utf8").digest("hex")}`;

export function readFrozenSlpPacket(frozenJson: string, expectedDigest: string) {
  if (digest(frozenJson) !== expectedDigest)
    throw new Error("SLP frozen dispatch packet failed its digest check");
  const packet = JSON.parse(frozenJson) as Pick<
    SlpIntentIdentity,
    "input" | "plan" | "runId" | "stopReason" | "environmentId" | "pauseIncidentId"
  >;
  if (packet.plan?.skillSelection !== undefined && !isFrozenSkillSelection(packet.plan.skillSelection))
    throw new Error("SLP frozen skill selection is invalid");
  return packet;
}

function hydrate(row: StoredIntent): SlpDispatchIntent {
  const frozen = readFrozenSlpPacket(row.frozenJson, row.digest);
  return {
    ...frozen,
    intentId: row.intentId,
    operationId: row.operationId,
    projectId: ProjectId.make(row.projectId),
    missionId: row.missionId,
    bindingId: row.bindingId,
    generation: row.generation,
    action: row.action,
    state: row.state,
    threadId: ThreadId.make(row.threadId),
    commandId: CommandId.make(row.commandId),
    messageId: row.messageId === null ? null : MessageId.make(row.messageId),
    relatedCommandId: row.relatedCommandId === null ? null : CommandId.make(row.relatedCommandId),
    sourceIntentId: row.sourceIntentId,
    reconcileOnly: row.reconcileOnly === 1,
    nativeReceiptRef: row.nativeReceiptRef,
    nativeRunId: row.nativeRunId === null ? null : RunId.make(row.nativeRunId),
  };
}

export function makeSlpIntentStore(
  sql: SqlClient,
  options: { readonly serverEpoch: string; readonly bindings?: SlpRuntimeBindings },
) {
  const { serverEpoch, bindings } = options;
  if (bindings !== undefined && bindings.sql !== sql) {
    throw new Error("SLP binding settlement requires the intent store's SqlClient");
  }
  const columns = sql`
    intent_id AS intentId, operation_id AS operationId, project_id AS projectId,
    mission_id AS missionId, binding_id AS bindingId, generation, action, state,
    thread_id AS threadId, command_id AS commandId, message_id AS messageId,
    related_command_id AS relatedCommandId, source_intent_id AS sourceIntentId,
    frozen_json AS frozenJson, forward_payload_digest AS digest,
    native_receipt_ref AS nativeReceiptRef, native_run_id AS nativeRunId, claim_attempt AS attempt,
    reconcile_only AS reconcileOnly
  `;

  const add = Effect.fn("SlpIntentStore.add")(function* (intent: SlpIntentIdentity, now: string) {
    const frozen = yield* encodeFrozenPacket({
      input: intent.input,
      plan: intent.plan,
      runId: intent.runId,
      stopReason: intent.stopReason,
      pauseIncidentId: intent.pauseIncidentId,
      environmentId: intent.environmentId,
    });
    yield* sql`
      INSERT INTO slp_dispatch_intents (
        intent_id, operation_id, binding_id, project_id, mission_id, generation, action, state,
        thread_id, command_id, message_id, related_command_id, source_intent_id, frozen_json,
        forward_payload_digest, available_at, native_run_id
      ) VALUES (
        ${intent.intentId}, ${intent.operationId}, ${intent.bindingId}, ${intent.projectId},
        ${intent.missionId}, ${intent.generation}, ${intent.action}, 'PREPARED', ${intent.threadId},
        ${intent.commandId}, ${intent.messageId}, ${intent.relatedCommandId},
        ${intent.sourceIntentId}, ${frozen}, ${digest(frozen)}, ${now}, ${intent.runId}
      )
    `;
  });

  const get = Effect.fn("SlpIntentStore.get")(function* (intentId: string) {
    const [row] = yield* sql<StoredIntent>`
      SELECT ${columns} FROM slp_dispatch_intents WHERE intent_id = ${intentId}
    `;
    return row === undefined ? undefined : hydrate(row);
  });

  const getInitialAssignmentPlan = Effect.fn("SlpIntentStore.getInitialAssignmentPlan")(
    function* (input: {
      readonly projectId: string;
      readonly missionId: string;
      readonly bindingId: string;
      readonly threadId: string;
    }) {
      const [row] = yield* sql<StoredIntent>`
      SELECT ${columns} FROM slp_dispatch_intents
      WHERE project_id = ${input.projectId} AND mission_id = ${input.missionId}
        AND binding_id = ${input.bindingId} AND thread_id = ${input.threadId}
        AND action = 'start' AND state = 'ACCEPTED'
    `;
      if (row === undefined) return undefined;
      const intent = hydrate(row);
      const workspace = intent.input?.launch?.workspace;
      const commit = intent.plan?.workspaceBase;
      return workspace?.type === "worktree" &&
        workspace.baseRef === commit &&
        workspace.frozenBaseCommit === commit
        ? intent.plan
        : undefined;
    },
  );

  // Only the latest completed run of an idle, still-affiliated native thread can continue.
  // All earlier sends must have consumed their permits; a cancelled or uncertain send is not proof.
  const revisionSource = Effect.fn("SlpIntentStore.revisionSource")(function* (
    target: { projectId: string; missionId: string; generation: number; assignmentId: string },
    forwarding?: string,
  ) {
    const rows = yield* sql<{
      initialId: string; previousId: string; nativeThreadId: string; branch: string;
      worktree: string; model: string; runtimeMode: string; interactionMode: string;
    }>`
      SELECT first.intent_id AS initialId, i.intent_id AS previousId,
        json_extract(pt.payload_json, '$.nativeThreadRef.nativeId') AS nativeThreadId,
        json_extract(t.payload_json, '$.branch') AS branch,
        json_extract(t.payload_json, '$.worktreePath') AS worktree,
        json_extract(t.payload_json, '$.modelSelection') AS model,
        t.runtime_mode AS runtimeMode, t.interaction_mode AS interactionMode
      FROM slp_runtime_bindings b
      JOIN slp_dispatch_intents first ON first.binding_id = b.binding_id AND first.action = 'start'
      JOIN slp_dispatch_intents i ON i.binding_id = b.binding_id AND i.native_run_id = b.native_run_id
        AND i.action IN ('start', 'continue') AND i.state = 'ACCEPTED'
        AND i.generation = b.generation AND i.project_id = b.project_id AND i.mission_id = b.mission_id
        AND (i.server_epoch = ${serverEpoch} OR EXISTS (
          SELECT 1 FROM slp_resource_reservations res JOIN slp_dispatch_attempts d ON d.intent_id=i.intent_id
          WHERE res.binding_id=b.binding_id AND res.lease_id=b.resource_lease_ref AND res.server_epoch=${serverEpoch}
            AND d.server_epoch=i.server_epoch AND d.state='ACCEPTED' AND res.state='ACTIVE'
            AND json_extract(res.lease_json,'$.recovery.state')='resumed'
            AND json_extract(res.lease_json,'$.recovery.bindingId')=b.binding_id
        )) AND i.thread_id = b.thread_id
      JOIN orchestration_command_receipts cr ON cr.command_id = i.native_receipt_ref
        AND cr.aggregate_id = b.thread_id AND cr.aggregate_kind = 'thread' AND cr.status = 'accepted'
        AND ((i.action = 'start' AND cr.command_type = 'thread.create' AND cr.command_id = i.command_id)
          OR (cr.command_type = 'message.dispatch' AND cr.command_id = COALESCE(i.related_command_id,i.command_id)))
      JOIN orchestration_v2_projection_threads t ON t.thread_id = b.thread_id AND t.project_id = b.project_id
        AND t.deleted_at IS NULL AND t.archived_at IS NULL
      JOIN orchestration_v2_projection_runs r ON r.run_id = i.native_run_id AND r.thread_id = b.thread_id
        AND r.status = 'completed' AND r.completed_at IS NOT NULL AND r.provider_instance_id = t.provider_instance_id
        AND json_extract(r.payload_json,'$.userMessageId') = i.message_id
        AND json_extract(r.payload_json,'$.threadId') = b.thread_id
        AND json_extract(r.payload_json,'$.id') = r.run_id
        AND json_extract(r.payload_json,'$.status') = r.status
        AND json_extract(r.payload_json,'$.completedAt') = r.completed_at
        AND json_extract(r.payload_json,'$.modelSelection') = json_extract(t.payload_json,'$.modelSelection')
      JOIN orchestration_v2_projection_messages m ON m.thread_id = b.thread_id AND m.run_id = r.run_id
        AND m.message_id = i.message_id AND m.role = 'user' AND m.streaming = 0
      JOIN orchestration_v2_projection_run_attempts a ON a.run_id = r.run_id AND a.thread_id = b.thread_id
        AND a.attempt_id = json_extract(r.payload_json,'$.activeAttemptId') AND a.status = 'completed'
        AND a.provider_instance_id = t.provider_instance_id AND a.provider_thread_id = r.provider_thread_id
      JOIN orchestration_v2_projection_provider_turns turn ON turn.thread_id = b.thread_id
        AND turn.run_attempt_id = a.attempt_id AND (a.provider_turn_id IS NULL OR turn.provider_turn_id = a.provider_turn_id)
        AND json_extract(turn.payload_json,'$.nativeTurnRef.strength') = 'strong'
        AND json_extract(turn.payload_json,'$.runAttemptId') = a.attempt_id
        AND turn.provider_thread_id = a.provider_thread_id AND turn.status = 'completed' AND turn.completed_at IS NOT NULL
      JOIN orchestration_v2_projection_provider_threads pt ON pt.thread_id = b.thread_id
        AND pt.provider_thread_id = turn.provider_thread_id AND pt.provider_thread_id = t.active_provider_thread_id
        AND pt.provider_instance_id = t.provider_instance_id AND pt.status = 'idle'
        AND json_extract(pt.payload_json, '$.nativeThreadRef.strength') = 'strong'
        AND json_extract(pt.payload_json, '$.nativeThreadRef.driver') = pt.driver
        AND json_array_length(pt.payload_json, '$.pendingBackgroundTasks') = 0
      WHERE b.project_id = ${target.projectId} AND b.mission_id = ${target.missionId}
        AND b.generation = ${target.generation} AND b.assignment_id = ${target.assignmentId} AND b.revoked = 0
        AND (${forwarding ?? null} IS NULL OR EXISTS (
          SELECT 1 FROM slp_dispatch_intents next
          JOIN slp_assignments a ON a.assignment_id = b.assignment_id AND a.active = 1
            AND a.project_id = b.project_id AND a.mission_id = b.mission_id AND a.generation = b.generation
          JOIN slp_tasks task ON task.project_id = a.project_id AND task.mission_id = a.mission_id
            AND task.task_id = a.task_id AND task.current_attempt_id = a.attempt_id
            AND task.status IN ('ASSIGNED', 'IN_PROGRESS')
          JOIN slp_mission_review_attempts review ON review.project_id = a.project_id
            AND review.mission_id = a.mission_id AND review.task_id = a.task_id
            AND review.attempt_id = a.attempt_id AND review.assignment_id = a.assignment_id
            AND review.handback_json IS NULL
          WHERE next.intent_id = ${forwarding ?? ""} AND next.binding_id = b.binding_id
            AND next.action = 'continue' AND next.state = 'FORWARDED'
            AND next.operation_id = json_extract(review.revision_json, '$.operationId')
        ))
        AND first.thread_id = b.thread_id AND first.project_id = b.project_id AND first.mission_id = b.mission_id
        AND first.generation = b.generation AND first.state = 'ACCEPTED'
        AND NOT EXISTS (SELECT 1 FROM slp_dispatch_intents other
          LEFT JOIN slp_message_permits permit ON permit.intent_id = other.intent_id
          WHERE other.binding_id = b.binding_id AND other.intent_id <> ${forwarding ?? ""}
            AND NOT (other.action='stop' AND other.source_intent_id IS NULL AND other.state IN ('ACCEPTED','CANCELLED')
              AND EXISTS(SELECT 1 FROM slp_operations o WHERE o.operation_id=other.operation_id AND o.action='slp.worker.pause'))
            AND (other.action = 'stop' OR other.state <> 'ACCEPTED' OR permit.enqueue_state IS NOT 'ENQUEUED'))
        AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_runs x WHERE x.thread_id = b.thread_id
          AND (x.ordinal > r.ordinal OR x.completed_at IS NULL OR x.status NOT IN ('completed','failed','cancelled','interrupted','rolled_back')))
        AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_run_attempts x WHERE x.thread_id = b.thread_id
          AND x.status NOT IN ('completed','failed','cancelled','interrupted','rolled_back'))
        AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_provider_turns x WHERE x.thread_id = b.thread_id
          AND (x.completed_at IS NULL OR x.status NOT IN ('completed','failed','cancelled','interrupted')))
    `;
    const row = rows[0];
    if (!row || rows.length !== 1 || !row.nativeThreadId) return undefined;
    const original = yield* get(row.initialId);
    const workspace = original?.input?.launch?.workspace;
    if (!original?.plan || original.plan.bindingId !== original.bindingId ||
        workspace?.type !== "existing_worktree" || workspace.worktreePath !== row.worktree ||
        workspace.branch !== row.branch || original.input?.launch?.runtimeMode !== row.runtimeMode ||
        original.input?.launch?.interactionMode !== row.interactionMode ||
        JSON.stringify(original.input?.model) !== row.model) return undefined;
    return { original, previousId: row.previousId, nativeThreadId: row.nativeThreadId };
  });

  const pendingStopTargets = Effect.fn("SlpIntentStore.pendingStopTargets")(function* (
    projectId: string,
    missionId: string,
    generation: number,
    assignmentId?: string,
  ) {
    const rows = yield* sql<StoredIntent>`
      SELECT ${columns} FROM slp_dispatch_intents AS source
      WHERE project_id = ${projectId} AND mission_id = ${missionId} AND generation = ${generation}
        AND state IN ('FORWARDED', 'ACCEPTED', 'UNCERTAIN') AND action <> 'stop'
        AND (${assignmentId ?? null} IS NULL OR binding_id IN (
          SELECT binding_id FROM slp_runtime_bindings WHERE assignment_id = ${assignmentId ?? null}
            AND project_id = ${projectId} AND mission_id = ${missionId} AND generation = ${generation}
            AND revoked = 0
        ))
        AND NOT EXISTS (SELECT 1 FROM slp_dispatch_intents s
          WHERE s.action = 'stop' AND s.source_intent_id = source.intent_id)
      ORDER BY intent_id
    `;
    return rows.map(hydrate);
  });

  const cancelPrepared = Effect.fn("SlpIntentStore.cancelPrepared")(function* (
    projectId: string,
    missionId: string,
    generation: number,
    assignmentId?: string,
  ) {
    return yield* sql<{ intentId: string }>`
      UPDATE slp_dispatch_intents SET state = 'CANCELLED'
      WHERE project_id = ${projectId} AND mission_id = ${missionId}
        AND generation = ${generation} AND state = 'PREPARED' AND action <> 'stop'
        AND (${assignmentId ?? null} IS NULL OR binding_id IN (
          SELECT binding_id FROM slp_runtime_bindings WHERE assignment_id = ${assignmentId ?? null}
            AND project_id = ${projectId} AND mission_id = ${missionId} AND generation = ${generation}
            AND revoked = 0
        ))
      RETURNING intent_id AS intentId
    `;
  });

  const fenceAssignmentForRevision = Effect.fn("SlpIntentStore.fenceAssignmentForRevision")(
    function* (projectId: string, missionId: string, generation: number, assignmentId: string) {
      if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
      const assignmentBindings = sql`
        SELECT binding_id FROM slp_runtime_bindings
        WHERE project_id = ${projectId} AND mission_id = ${missionId}
          AND generation = ${generation} AND assignment_id = ${assignmentId} AND revoked = 0
      `;
      const [unresolved] = yield* sql`
        SELECT 1 FROM slp_dispatch_intents i
        LEFT JOIN slp_message_permits p ON p.intent_id = i.intent_id
        WHERE i.binding_id IN (${assignmentBindings}) AND i.action <> 'stop'
          AND (i.state IN ('FORWARDED', 'UNCERTAIN') OR p.enqueue_state = 'ENQUEUING')
        LIMIT 1
      `;
      if (unresolved) return false;
      yield* sql`
        UPDATE slp_dispatch_intents SET state = 'CANCELLED'
        WHERE binding_id IN (${assignmentBindings}) AND state = 'PREPARED' AND action <> 'stop'
      `;
      return true;
    },
  );

  const claim = Effect.fn("SlpIntentStore.claim")(function* (
    workerId: string,
    mode: "normal" | "recovery",
  ) {
    const nowUtc = yield* DateTime.now;
    const now = DateTime.formatIso(nowUtc);
    const deadline = DateTime.formatIso(DateTime.add(nowUtc, { milliseconds: claimDeadlineMs }));
    const recoverable = sql`state = 'FORWARDED' AND (server_epoch <> ${serverEpoch} OR available_at <= ${now})`;
    const eligible =
      mode === "recovery"
        ? recoverable
        : sql`(state = 'PREPARED' AND available_at <= ${now}) OR (${recoverable})`;
    return yield* sql.withTransaction(
      Effect.gen(function* () {
        const [row] = yield* sql<StoredIntent>`
        UPDATE slp_dispatch_intents
        SET state = 'FORWARDED', claim_owner = ${workerId}, server_epoch = ${serverEpoch},
          claim_attempt = claim_attempt + 1, available_at = ${deadline}
        WHERE intent_id = (
          SELECT intent_id FROM slp_dispatch_intents WHERE ${eligible}
          ORDER BY action = 'stop' DESC, state = 'FORWARDED' DESC, available_at, intent_id LIMIT 1
        )
        RETURNING ${columns}
      `;
        if (row === undefined) return undefined;
        if (row.attempt > 1) {
          yield* sql`
          UPDATE slp_dispatch_attempts SET state = 'UNCERTAIN'
          WHERE intent_id = ${row.intentId} AND claim_attempt = ${row.attempt - 1} AND state = 'FORWARDED'
        `;
        }
        yield* sql`
        INSERT INTO slp_dispatch_attempts (
          intent_id, claim_attempt, server_epoch, claim_owner, claimed_at, state
        ) VALUES (${row.intentId}, ${row.attempt}, ${serverEpoch}, ${workerId}, ${now}, 'FORWARDED')
      `;
        return { intent: hydrate(row), workerId, serverEpoch, attempt: row.attempt };
      }),
    );
  });

  const claimIsCurrent = Effect.fn("SlpIntentStore.claimIsCurrent")(function* (claim: SlpClaim) {
    if (claim.serverEpoch !== serverEpoch) return false;
    const rows = yield* sql`
      SELECT 1 FROM slp_dispatch_intents
      WHERE intent_id = ${claim.intent.intentId} AND claim_owner = ${claim.workerId}
        AND server_epoch = ${serverEpoch} AND claim_attempt = ${claim.attempt} AND state = 'FORWARDED'
    `;
    return rows.length === 1;
  });

  const canForward = Effect.fn("SlpIntentStore.canForward")(function* (claim: SlpClaim) {
    if (claim.serverEpoch !== serverEpoch) return false;
    if (claim.intent.action === "stop" && claim.intent.sourceIntentId === null)
      return yield* currentSlpPause(sql, claim);
    const rows = yield* sql`
      SELECT 1 FROM slp_dispatch_intents AS intent
      JOIN slp_missions AS mission
        ON mission.project_id = intent.project_id AND mission.mission_id = intent.mission_id
      JOIN slp_runtime_bindings AS binding ON binding.binding_id = intent.binding_id
      WHERE intent.intent_id = ${claim.intent.intentId} AND intent.claim_owner = ${claim.workerId}
        AND intent.server_epoch = ${serverEpoch} AND intent.claim_attempt = ${claim.attempt}
        AND intent.state = 'FORWARDED'
        AND (
          (intent.action = 'stop' AND binding.revoked = 1 AND (
            intent.generation = mission.generation OR (
              intent.generation = binding.generation AND mission.generation = binding.generation + 1
              AND mission.status IN ('STOPPING', 'STOPPED')
              AND EXISTS (SELECT 1 FROM slp_operations o
                WHERE o.operation_id = intent.operation_id AND o.action = 'slp.task.stop')
            )
          )) OR
          (intent.action <> 'stop' AND binding.revoked = 0 AND (mission.status = 'RUNNING' OR
            (mission.status='DRAFT' AND binding.assignment_id IS NULL AND EXISTS(
              SELECT 1 FROM slp_mission_start_plans p JOIN slp_role_actors a USING(project_id,mission_id)
              WHERE p.project_id=intent.project_id AND p.mission_id=intent.mission_id AND p.execution_owner=1
                AND ((a.role='Lead' AND a.planned_operation_id=p.operation_id) OR
                  (a.role='Supervisor' AND a.planned_operation_id=intent.operation_id AND intent.action='start'
                    AND EXISTS(SELECT 1 FROM slp_supervisor_incidents incident
                      JOIN slp_role_work w ON w.operation_id=incident.operation_id
                      WHERE incident.operation_id=intent.operation_id AND incident.project_id=p.project_id
                        AND incident.mission_id=p.mission_id AND incident.generation=intent.generation
                        AND incident.state='OPEN' AND incident.recommendation_id IS NULL
                        AND w.kind='supervisor' AND w.cancelled=0 AND w.intent_id=intent.intent_id
                        AND w.actor_id=a.actor_id)))
                AND a.actor_id=binding.role_actor_id AND a.thread_id=intent.thread_id AND a.generation=intent.generation AND a.revoked=0)))
            AND intent.generation = mission.generation)
        )
    `;
    return rows.length === 1;
  });

  const deferForCapacity = Effect.fn("SlpIntentStore.deferForCapacity")(function* (claim:SlpClaim) {
    const now=yield* DateTime.now;
    return yield* sql.withTransaction(Effect.gen(function* () {
      if (claim.intent.action==="stop" || claim.intent.reconcileOnly || !(yield* canForward(claim))) return false;
      const rows=yield* sql`UPDATE slp_dispatch_intents SET state='PREPARED',claim_owner=NULL,server_epoch=NULL,
        last_error='WAITING_FOR_CAPACITY',available_at=${DateTime.formatIso(DateTime.add(now,{milliseconds:claimDeadlineMs}))}
        WHERE intent_id=${claim.intent.intentId} AND state='FORWARDED' AND claim_owner=${claim.workerId}
          AND server_epoch=${serverEpoch} AND claim_attempt=${claim.attempt} AND native_receipt_ref IS NULL
          AND EXISTS (SELECT 1 FROM slp_message_permits p WHERE p.intent_id=slp_dispatch_intents.intent_id AND p.enqueue_state IS NULL)
        RETURNING intent_id`;
      if (!rows.length) return false;
      yield* sql`UPDATE slp_dispatch_attempts SET state='WAITING_FOR_CAPACITY' WHERE intent_id=${claim.intent.intentId}
        AND claim_attempt=${claim.attempt}`;
      return true;
    }));
  });

  const settle = Effect.fn("SlpIntentStore.settle")(function* (
    claim: SlpClaim,
    settlement: SlpSettlement,
  ) {
    if (claim.serverEpoch !== serverEpoch) return false;
    const accepted = settlement.state === "ACCEPTED" ? settlement : undefined;
    return yield* sql.withTransaction(
      Effect.gen(function* () {
        const rows = yield* sql`
        UPDATE slp_dispatch_intents
        SET state = ${settlement.state}, native_receipt_ref = ${accepted?.receiptRef ?? null},
          native_run_id = COALESCE(${accepted?.runId ?? null}, native_run_id),
          last_error = ${"reason" in settlement ? settlement.reason : null}
        WHERE intent_id = ${claim.intent.intentId} AND claim_owner = ${claim.workerId}
          AND server_epoch = ${serverEpoch} AND claim_attempt = ${claim.attempt} AND state = 'FORWARDED'
        RETURNING intent_id
      `;
        if (rows.length === 0) return false;
        yield* sql`
        UPDATE slp_dispatch_attempts SET state = ${settlement.state}
        WHERE intent_id = ${claim.intent.intentId} AND claim_attempt = ${claim.attempt}
      `;
        if (accepted !== undefined && bindings !== undefined && claim.intent.action !== "stop") {
          yield* bindings.admitted(claim.intent.bindingId, accepted.runId);
        }
        return true;
      }),
    );
  });

  const requestReconciliation = Effect.fn("SlpIntentStore.requestReconciliation")(function* (
    intentId: string,
  ) {
    const now = DateTime.formatIso(yield* DateTime.now);
    const rows = yield* sql`
      UPDATE slp_dispatch_intents
      SET state = 'FORWARDED', reconcile_only = 1, available_at = ${now}
      WHERE intent_id = ${intentId} AND state = 'UNCERTAIN'
      RETURNING intent_id
    `;
    return rows.length === 1;
  });

  const nextClaimableAt = Effect.fn("SlpIntentStore.nextClaimableAt")(function* () {
    const [row] = yield* sql<{ readonly availableAt: string | null }>`
      SELECT MIN(CASE WHEN state = 'FORWARDED' AND server_epoch <> ${serverEpoch}
        THEN '1970-01-01T00:00:00.000Z' ELSE available_at END) AS availableAt
      FROM slp_dispatch_intents WHERE state IN ('PREPARED', 'FORWARDED')
    `;
    return row?.availableAt == null
      ? Option.none<DateTime.Utc>()
      : Option.some(DateTime.makeUnsafe(row.availableAt));
  });

  return {
    sql,
    add,
    get,
    getInitialAssignmentPlan,
    revisionSource,
    pendingStopTargets,
    cancelPrepared,
    fenceAssignmentForRevision,
    claim,
    claimIsCurrent,
    canForward,
    deferForCapacity,
    settle,
    requestReconciliation,
    nextClaimableAt,
  };
}

export type SlpIntentStore = ReturnType<typeof makeSlpIntentStore>;
