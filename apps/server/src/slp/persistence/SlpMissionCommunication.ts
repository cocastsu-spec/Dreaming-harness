import {
  SlpCommandError,
  type SlpCommand,
  type SlpMissionReadback,
  type SlpRoleCommand,
  type SlpIntegrationResult,
  type SlpMissionReadTarget,
} from "@t3tools/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { SqlClient } from "effect/sql/SqlClient";

import type { SlpAuthenticatedContext } from "./SlpCommandUow.ts";
import { slpInstructionDigest } from "./SlpRoleAuthority.ts";

export type SlpRoleTarget = SlpCommand["target"];
type ReadTarget = Pick<SlpRoleTarget, "projectId" | "missionId" | "generation" | "taskId">;
type Scope = Pick<ReadTarget, "projectId" | "missionId" | "generation">;
type Incident = NonNullable<SlpMissionReadback["incidents"]>[number];
type Message = NonNullable<SlpMissionReadback["messages"]>[number];
type WorkKind = "lead" | "message" | "supervisor" | "review" | "handback" | "decision";
export const slpCommunicationError = (error: unknown) =>
  error instanceof SlpCommandError ? error : new SlpCommandError({ code: "STORE_ERROR" });
const denied = () => new SlpCommandError({ code: "SCOPE_DENIED" });

export interface SlpStageAdmission {
  /** Admit the already prepared, caller-scoped stage after its task graph has been persisted. */
  admitStage(): Effect.Effect<string, SlpCommandError>;
}

export interface SlpIntegrationProducer {
  assignInTransaction(
    command: Extract<SlpRoleCommand, { action: "slp.integration.assign" }>,
    actor: SlpAuthenticatedContext,
    operationId: string,
    admission?: SlpStageAdmission,
  ): Effect.Effect<readonly string[], SlpCommandError>;
  completionResult(
    target: SlpMissionReadTarget & { generation: number },
    operationId: string,
  ): Effect.Effect<SlpIntegrationResult, SlpCommandError>;
  afterTerminal?(
    scope: { projectId: string; missionId: string },
    released: readonly { runId: string }[],
  ): Effect.Effect<void, SlpCommandError>;
  scanPending?(): Effect.Effect<void, SlpCommandError>;
}

export function makeSlpMissionCommunication(sql: SqlClient, integration?: SlpIntegrationProducer) {
  const inMission = (scope: Scope) =>
    sql`project_id=${scope.projectId} AND mission_id=${scope.missionId} AND generation=${scope.generation}`;
  const transactionRequired = Effect.gen(function* () {
    if (Option.isNone(yield* Effect.serviceOption(sql.transactionService)))
      return yield* new SlpCommandError({ code: "TRANSACTION_SCOPE" });
  });
  const queue = (
    t: SlpRoleTarget,
    operationId: string,
    kind: WorkKind,
    actorId: string,
    assignmentId: string | null,
    now: number,
  ) =>
    sql`INSERT INTO slp_role_work(operation_id,project_id,mission_id,generation,actor_id,task_id,attempt_id,
      assignment_id,kind,created_at,due_at,updated_at) VALUES(${operationId},${t.projectId},${t.missionId},
      ${t.generation},${actorId},${t.taskId},${t.attemptId},${assignmentId},${kind},${now},${now},${now})`;
  const queueRole = Effect.fn("SlpMissionCommunication.queueRole")(function* (
    target: SlpRoleTarget,
    operationId: string,
    kind: WorkKind,
    role: "Lead" | "Reviewer" | "Supervisor",
    now: number,
    expectedActor?: string,
    assignmentId: string | null = null,
  ) {
    const [actor] = yield* sql<{ id: string }>`SELECT actor_id AS id FROM slp_role_actors
      WHERE ${inMission(target)} AND role=${role} AND revoked=0`;
    if (!actor || (expectedActor !== undefined && actor.id !== expectedActor))
      return yield* denied();
    yield* queue(target, operationId, kind, actor.id, assignmentId, now);
  });

  // Called only inside the UoW after its authoritative domain writes, before publishing the receipt.
  const afterOperation = Effect.fn("SlpMissionCommunication.afterOperation")(function* (
    command: SlpCommand,
    operationId: string,
  ) {
    yield* transactionRequired;
    const { action, target } = command;
    const now = yield* Clock.currentTimeMillis;
    if (action === "slp.mission.create") yield* queueRole(target, operationId, "lead", "Lead", now);
    if (action === "slp.review.request") {
      const [r] = yield* sql<{
        assignmentId: string;
        reviewerId: string;
      }>`SELECT assignment_id AS assignmentId,
        reviewer_id AS reviewerId FROM slp_mission_review_attempts WHERE project_id=${target.projectId}
        AND mission_id=${target.missionId} AND task_id=${target.taskId} AND attempt_id=${target.attemptId}
        AND review_id=${operationId} AND review_decision_json IS NULL`;
      if (!r) return yield* denied();
      yield* queueRole(
        target,
        operationId,
        "review",
        "Reviewer",
        now,
        r.reviewerId,
        r.assignmentId,
      );
    }
    if (action === "slp.task.handback" || action === "slp.review.record") {
      if (action === "slp.task.handback") {
        const [submitted] = yield* sql`SELECT 1 FROM slp_mission_review_attempts
          WHERE project_id=${target.projectId} AND mission_id=${target.missionId} AND task_id=${target.taskId}
            AND attempt_id=${target.attemptId} AND json_extract(handback_json,'$.handbackId')=${operationId}`;
        if (!submitted) return;
      }
      yield* queueRole(
        target,
        operationId,
        action === "slp.task.handback" ? "handback" : "decision",
        "Lead",
        now,
      );
    }
    if (
      action === "slp.mission.stop" ||
      action === "slp.mission.complete" ||
      action === "slp.task.stop" ||
      action === "slp.task.accept" ||
      action === "slp.task.revise"
    ) {
      yield* sql`UPDATE slp_supervisor_incidents SET state='RESOLVED',updated_at=${now},decision_id=${operationId}
        WHERE ${inMission(target)} AND state<>'RESOLVED' AND (${target.taskId} IS NULL OR
          (task_id=${target.taskId} AND attempt_id=${target.attemptId}))`;
    }
  }, Effect.mapError(slpCommunicationError));

  const openIncident = Effect.fn("SlpMissionCommunication.openIncident")(function* (
    target: SlpRoleTarget,
    operationId: string,
    occurrenceKey: string,
    reason: string,
    evidence: readonly string[],
    automatic: boolean,
    now: number,
  ) {
    yield* transactionRequired;
    const [added] =
      yield* sql`INSERT INTO slp_supervisor_incidents(operation_id,project_id,mission_id,generation,
      task_id,attempt_id,occurrence_key,reason,evidence_json,automatic,state,created_at,updated_at)
      VALUES(${operationId},${target.projectId},${target.missionId},${target.generation},${target.taskId},${target.attemptId},
        ${occurrenceKey},${reason},${JSON.stringify(evidence)},${automatic ? 1 : 0},'OPEN',${now},${now})
      ON CONFLICT DO NOTHING RETURNING operation_id`;
    if (added) yield* queueRole(target, operationId, "supervisor", "Supervisor", now);
    return added !== undefined;
  });

  const execute = Effect.fn("SlpMissionCommunication.execute")(function* (
    command: SlpRoleCommand,
    actor: SlpAuthenticatedContext,
    operationId: string,
    admission?: SlpStageAdmission,
  ) {
    yield* transactionRequired;
    const t = command.target;
    // The UoW inserted a new staging plan in this transaction. Its task is created by this producer.
    if (command.action === "slp.integration.assign") {
      if (!integration) return yield* new SlpCommandError({ code: "RESOURCE_UNAVAILABLE" });
      const ids = yield* integration.assignInTransaction(command, actor, operationId, admission);
      const owned = yield* sql<{ id: string }>`SELECT i.intent_id AS id FROM slp_integration_plans p
        JOIN slp_assignments a ON a.project_id=p.project_id AND a.mission_id=p.mission_id AND a.task_id=p.task_id
          AND a.attempt_id=p.attempt_id AND a.generation=p.generation AND a.engineer_id=p.engineer_id AND a.active=1
        JOIN slp_runtime_bindings b ON b.assignment_id=a.assignment_id AND b.project_id=p.project_id AND b.mission_id=p.mission_id
          AND b.generation=p.generation AND b.revoked=0
        JOIN slp_dispatch_intents i ON i.binding_id=b.binding_id AND i.project_id=p.project_id AND i.mission_id=p.mission_id
          AND i.operation_id=p.operation_id AND i.generation=p.generation AND i.thread_id=b.thread_id AND i.action='start' AND i.state='PREPARED'
        JOIN slp_message_permits permit ON permit.intent_id=i.intent_id AND permit.binding_id=b.binding_id
          AND permit.thread_id=i.thread_id AND permit.message_id=i.message_id AND permit.enqueue_state IS NULL
        WHERE p.operation_id=${operationId} AND p.project_id=${t.projectId} AND p.mission_id=${t.missionId}
          AND p.generation=${t.generation} AND p.task_id=${t.taskId} AND p.attempt_id=${t.attemptId}
          AND p.engineer_id=${command.payload.engineerId}`;
      if (ids.length !== 1 || owned.length !== 1 || owned[0]?.id !== ids[0])
        return yield* new SlpCommandError({ code: "PROOF_REQUIRED" });
      return ids;
    }
    const now = yield* Clock.currentTimeMillis;
    if (t.taskId !== null) {
      const [task] =
        yield* sql`SELECT 1 FROM slp_tasks WHERE project_id=${t.projectId} AND mission_id=${t.missionId}
        AND task_id=${t.taskId} AND current_attempt_id=${t.attemptId} AND status<>'STOPPED'`;
      if (!task) return yield* denied();
    }
    if (command.action === "slp.supervisor.request") {
      const { reason, evidenceRefs } = command.payload;
      for (const ref of new Set(evidenceRefs)) {
        const [known] =
          yield* sql`SELECT 1 FROM slp_operations WHERE project_id=${t.projectId} AND mission_id=${t.missionId}
          AND operation_id=${ref} AND json_extract(receipt_json,'$.generation')=${t.generation}
          AND (${t.taskId} IS NULL OR (json_extract(receipt_json,'$.actor.taskId')=${t.taskId}
            AND json_extract(receipt_json,'$.actor.attemptId')=${t.attemptId}))
          UNION ALL SELECT 1 FROM slp_mission_proofs WHERE ${inMission(t)} AND proof_id=${ref}
            AND (${t.taskId} IS NULL OR (json_extract(subject_json,'$.taskId')=${t.taskId}
              AND json_extract(subject_json,'$.attemptId')=${t.attemptId})) LIMIT 1`;
        if (!known) return yield* denied();
      }
      if (actor.role === "Supervisor")
        return yield* new SlpCommandError({
          code: "ROLE_DENIED",
          detail: "Send escalation or recommendations to the Lead.",
        });
      const key = JSON.stringify([
        t.taskId,
        t.attemptId,
        reason.trim().toLowerCase().replace(/\s+/gu, " "),
      ]);
      yield* openIncident(t, operationId, key, reason, evidenceRefs, false, now);
      return [];
    }
    if (command.action !== "slp.message.send")
      return yield* new SlpCommandError({ code: "RESOURCE_UNAVAILABLE" });
    const { recipientId, text } = command.payload;
    const [recipient] = yield* sql<{
      role: string;
      taskId: string | null;
      attemptId: string | null;
      assignmentId: string | null;
      planned: string | null;
    }>`SELECT role,task_id AS taskId,attempt_id AS attemptId,assignment_id AS assignmentId,planned_operation_id AS planned FROM slp_role_actors
      WHERE ${inMission(t)} AND actor_id=${recipientId} AND revoked=0`;
    if (!recipient) {
      const [human] =
        yield* sql`SELECT 1 FROM slp_missions WHERE ${inMission(t)} AND stable_owner_id=${recipientId}`;
      if (!human) return yield* denied();
    }
    yield* sql`INSERT INTO slp_role_inbox(message_id,project_id,mission_id,generation,task_id,attempt_id,sender_id,
      recipient_id,text,digest,created_at) VALUES(${operationId},${t.projectId},${t.missionId},${t.generation},
      ${t.taskId},${t.attemptId},${actor.principalId},${recipientId},${text},${slpInstructionDigest(text)},${now})`;
    if (recipient) {
      const receiptTarget: SlpRoleTarget =
        recipient.taskId !== null && recipient.attemptId !== null
          ? { ...t, taskId: recipient.taskId, attemptId: recipient.attemptId }
          : { ...t, taskId: null, attemptId: null };
      yield* queue(receiptTarget, operationId, "message", recipientId, recipient.assignmentId, now);
      yield* sql`UPDATE slp_role_work SET recipient_operation_id=${recipient.planned} WHERE operation_id=${operationId}`;
      if (actor.role === "Supervisor" && recipient.role === "Lead") {
        const [captured] =
          yield* sql`UPDATE slp_supervisor_incidents SET recommendation_id=${operationId},updated_at=${now}
          WHERE ${inMission(t)} AND task_id IS ${t.taskId} AND attempt_id IS ${t.attemptId}
          AND operation_id=(SELECT planned_operation_id FROM slp_role_actors WHERE ${inMission(t)}
            AND actor_id=${actor.principalId} AND thread_id=${actor.native?.credential.threadId ?? null} AND revoked=0)
          AND state IN ('OPEN','WAITING_FOR_CAPACITY') RETURNING operation_id`;
        if (!captured) return yield* denied();
      }
    }
    return [];
  }, Effect.mapError(slpCommunicationError));

  const read = Effect.fn("SlpMissionCommunication.read")(function* (
    t: ReadTarget,
    actor: SlpAuthenticatedContext,
  ) {
    const broad = actor.role === "Human" || actor.role === "Lead";
    const occurrenceBound = actor.role === "Reviewer" || actor.role === "Supervisor";
    const messages =
      yield* sql<Message>`SELECT m.message_id AS messageId,m.sender_id AS senderId,m.recipient_id AS recipientId,
      m.generation,m.task_id AS taskId,m.text,m.digest,CASE WHEN d.receipt IS NULL THEN 'SENT' ELSE 'DELIVERED' END AS state,
      d.receipt AS deliveryReceipt FROM slp_role_inbox m LEFT JOIN slp_role_message_delivery d ON d.message_id=m.message_id
      WHERE m.project_id=${t.projectId} AND m.mission_id=${t.missionId}
      AND (m.generation=${t.generation} OR (${actor.role === "Human" ? 1 : 0} AND m.generation<${t.generation}))
      AND (${broad ? 1 : 0} OR m.sender_id=${actor.principalId} OR m.recipient_id=${actor.principalId})
      AND (${occurrenceBound ? 0 : 1} OR EXISTS(
        SELECT 1 FROM slp_role_actors a WHERE a.actor_id=${actor.principalId} AND a.revoked=0
          AND a.project_id=m.project_id AND a.mission_id=m.mission_id AND a.generation=m.generation
          AND a.thread_id=${actor.native?.credential.threadId ?? null} AND a.provider_session_id=${actor.native?.credential.providerSessionId ?? null}
          AND ((m.sender_id=a.actor_id AND EXISTS(SELECT 1 FROM slp_operations o WHERE o.operation_id=m.message_id
                AND json_extract(o.receipt_json,'$.actor.threadId')=a.thread_id
                AND json_extract(o.receipt_json,'$.actor.providerSessionId')=a.provider_session_id))
            OR (m.recipient_id=a.actor_id AND EXISTS(SELECT 1 FROM slp_role_work w WHERE w.operation_id=m.message_id
                AND w.recipient_operation_id=a.planned_operation_id)))))
      AND (${t.taskId} IS NULL OR m.task_id=${t.taskId} OR (m.recipient_id=${actor.principalId}
        AND EXISTS(SELECT 1 FROM slp_role_work w WHERE w.operation_id=m.message_id AND w.task_id=${t.taskId})))
      ORDER BY m.created_at,m.rowid`;
    const rows = yield* sql<
      Omit<Incident, "evidenceRefs"> & { evidenceJson: string }
    >`SELECT i.operation_id AS incidentId,
      i.generation,i.task_id AS taskId,i.reason,i.state,i.evidence_json AS evidenceJson,m.text AS recommendation
      FROM slp_supervisor_incidents i LEFT JOIN slp_role_inbox m ON m.message_id=i.recommendation_id
      WHERE i.project_id=${t.projectId} AND i.mission_id=${t.missionId} AND i.generation=${t.generation}
      AND (${t.taskId} IS NULL OR i.task_id=${t.taskId})
      AND (${broad ? 1 : 0} OR EXISTS(SELECT 1 FROM slp_role_actors a WHERE a.actor_id=${actor.principalId}
        AND a.project_id=i.project_id AND a.mission_id=i.mission_id AND a.generation=i.generation AND a.revoked=0
        AND (a.planned_operation_id=i.operation_id OR (a.role<>'Supervisor' AND a.task_id=i.task_id AND a.attempt_id=i.attempt_id))))
      ORDER BY i.created_at,i.rowid`;
    const incidents = rows.map(({ evidenceJson, ...row }) => ({
      ...row,
      evidenceRefs: JSON.parse(evidenceJson) as string[],
    }));
    const waits = yield* sql<{
      actorId: string;
      status: string;
      waitingReason: string;
      updatedAt: string;
    }>`
      SELECT w.actor_id AS actorId,'WAITING' AS status,w.waiting AS waitingReason,
        strftime('%Y-%m-%dT%H:%M:%fZ',w.updated_at/1000.0,'unixepoch') AS updatedAt
      FROM slp_role_work w WHERE w.project_id=${t.projectId} AND w.mission_id=${t.missionId} AND w.generation=${t.generation}
        AND w.waiting IS NOT NULL AND w.cancelled=0 AND w.intent_id IS NULL
        AND (${broad ? 1 : 0} OR w.actor_id=${actor.principalId}) AND (${t.taskId} IS NULL OR w.task_id=${t.taskId})
      ORDER BY w.updated_at DESC,w.rowid`;
    return { messages, incidents, runtimeUpdates: { participants: waits, tasks: [] } };
  }, Effect.mapError(slpCommunicationError));
  return {
    afterOperation,
    execute,
    read,
    openIncident,
    ...(integration ? { completionResult: integration.completionResult } : {}),
  };
}
