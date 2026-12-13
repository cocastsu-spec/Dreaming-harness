import { SlpCommandError, type SlpRoleCommand } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";
import { workflowAgentIds } from "../../workflows/WorkflowAgentThreads.ts";
import type { SlpClaim, SlpIntentStore } from "./SlpIntentStore.ts";

export const planSlpPause = Effect.fn("SlpLifecycle.planPause")(function* (
  intents: SlpIntentStore,
  command: Extract<SlpRoleCommand, { action: "slp.worker.pause" }>,
  operationId: string,
  now: string,
  incidentId: string,
) {
  const { sql } = intents;
  const { projectId, missionId, generation, taskId, attemptId } = command.target;
  const { assignmentId, runId, reason } = command.payload;
  const [owner] = yield* sql<{ intentId: string }>`SELECT i.intent_id AS intentId
    FROM slp_turn_slots s JOIN slp_runtime_bindings b USING(binding_id,project_id,mission_id,thread_id,generation)
    JOIN slp_assignments a ON a.assignment_id=b.assignment_id AND a.engineer_id=s.actor_id
    JOIN slp_dispatch_intents i ON i.binding_id=b.binding_id AND i.message_id=s.message_id AND i.thread_id=s.thread_id
    WHERE s.project_id=${projectId} AND s.mission_id=${missionId} AND s.generation=${generation}
      AND s.state='ENQUEUED' AND s.run_id=${runId} AND b.native_run_id=s.run_id AND b.revoked=0
      AND a.project_id=s.project_id AND a.mission_id=s.mission_id AND a.generation=s.generation
      AND a.assignment_id=${assignmentId} AND a.task_id=${taskId} AND a.attempt_id=${attemptId} AND a.active=1
      AND i.state='ACCEPTED' AND i.action IN ('start','continue') AND i.native_run_id=s.run_id`;
  const source = owner && (yield* intents.get(owner.intentId));
  if (!source) return yield* new SlpCommandError({ code: "STALE_EVIDENCE" });
  const [pending] = yield* sql`SELECT 1 FROM slp_dispatch_intents p JOIN slp_operations o USING(operation_id)
    WHERE p.binding_id=${source.bindingId} AND p.native_run_id=${runId} AND p.action='stop'
      AND o.action='slp.worker.pause' AND p.state NOT IN ('REJECTED','CANCELLED')`;
  if (pending) return yield* new SlpCommandError({ code: "ATTEMPT_ADMISSION_PENDING" });
  const intentId = operationId + ":0";
  yield* intents.add({
    intentId, operationId, generation, projectId: source.projectId, missionId, bindingId: source.bindingId,
    environmentId: source.environmentId, action: "stop", threadId: source.threadId,
    commandId: workflowAgentIds("slp-forward-v1:" + operationId + ":0").commandId,
    runId, messageId: null, relatedCommandId: null, stopReason: reason, pauseIncidentId: incidentId,
    // Teardown has its own intent for each admitted source, including a previously paused run.
    sourceIntentId: null,
  }, now);
  return intentId;
});

export const currentSlpPause = Effect.fn("SlpLifecycle.currentPause")(function* (sql: SqlClient, claim: SlpClaim) {
  const { intent } = claim;
  if (intent.action !== "stop" || intent.sourceIntentId !== null || !intent.pauseIncidentId) return false;
  const [current] = yield* sql`SELECT 1 FROM slp_dispatch_intents p JOIN slp_operations o USING(operation_id,project_id,mission_id)
    JOIN slp_missions m USING(project_id,mission_id,generation)
    JOIN slp_mission_start_plans start USING(project_id,mission_id)
    JOIN slp_turn_slots s ON s.binding_id=p.binding_id AND s.thread_id=p.thread_id AND s.run_id=p.native_run_id
      AND s.generation=p.generation AND s.state='ENQUEUED'
    JOIN slp_runtime_bindings b ON b.binding_id=s.binding_id AND b.revoked=0 AND b.native_run_id=s.run_id
    JOIN slp_assignments a ON a.assignment_id=b.assignment_id AND a.engineer_id=s.actor_id
      AND a.active=1 AND a.project_id=p.project_id AND a.mission_id=p.mission_id AND a.generation=p.generation
    JOIN slp_tasks t ON t.project_id=a.project_id AND t.mission_id=a.mission_id AND t.task_id=a.task_id AND t.current_attempt_id=a.attempt_id
    JOIN orchestration_v2_projection_runs r ON r.thread_id=p.thread_id AND r.run_id=s.run_id AND r.status='running' AND r.completed_at IS NULL
    WHERE p.intent_id=${intent.intentId} AND p.claim_owner=${claim.workerId} AND p.claim_attempt=${claim.attempt}
      AND p.server_epoch=${claim.serverEpoch} AND p.state='FORWARDED' AND m.status='RUNNING'
      AND start.execution_owner=1 AND o.action='slp.worker.pause' AND json_extract(o.receipt_json,'$.actor.role')='Human'
      AND EXISTS (SELECT 1 FROM slp_supervisor_incidents incident WHERE incident.operation_id=${intent.pauseIncidentId}
        AND incident.project_id=p.project_id AND incident.mission_id=p.mission_id AND incident.generation=p.generation
        AND incident.state='WAITING_FOR_CAPACITY' AND incident.recommendation_id IS NULL)
      AND a.task_id=json_extract(o.receipt_json,'$.actor.taskId') AND a.attempt_id=json_extract(o.receipt_json,'$.actor.attemptId')`;
  return Boolean(current);
});
