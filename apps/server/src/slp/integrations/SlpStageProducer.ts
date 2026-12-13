import { SLP_MAX_REVIEW_ROUNDS, SlpCommandError, type SlpCommand, type SlpIntegrationResult } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { SqlClient } from "effect/sql/SqlClient";

import { slpProofDigest } from "../domain/missions/MissionProof.ts";
import type { makeSlpCommandUow } from "../persistence/SlpCommandUow.ts";
import type { SlpIntentStore } from "../persistence/SlpIntentStore.ts";
import { makeSlpMissionCommunication, slpCommunicationError, type SlpIntegrationProducer } from "../persistence/SlpMissionCommunication.ts";
import { makeSlpMissionReviewStore } from "../persistence/SlpMissionReviewStore.ts";
import type { SlpRuntimeBindings } from "../persistence/SlpRuntimeBindings.ts";
import { makeSlpWorkspaceProjection } from "../persistence/SlpWorkspaceProjection.ts";
import type { SlpNativeSendGate } from "./SlpNativeSendGate.ts";

interface Submission {
  operationId: string;
  projectId: string;
  missionId: string;
  generation: number;
  taskId: string;
  attemptId: string;
  assignmentId: string;
  engineerId: string;
  workspaceRef: string;
  repository: string;
  baseCommit: string;
  commit: string;
  handback: string;
  patch: Uint8Array;
}

export function makeSlpStageProducer(
  sql: SqlClient,
  gate: SlpNativeSendGate["Service"],
  verifyHead: NonNullable<Parameters<typeof makeSlpCommandUow>[11]>,
  intents: SlpIntentStore,
  bindings: SlpRuntimeBindings,
): SlpIntegrationProducer {
  const reviews = makeSlpMissionReviewStore(sql, intents, bindings);
  const projection = makeSlpWorkspaceProjection(sql);
  const communication = makeSlpMissionCommunication(sql);
  const stale = () => new SlpCommandError({ code: "STALE_EVIDENCE" });

  const eligible = (id: string) => sql<Submission>`
    SELECT h.operation_id AS operationId,h.project_id AS projectId,h.mission_id AS missionId,
      h.generation,h.task_id AS taskId,h.attempt_id AS attemptId,h.assignment_id AS assignmentId,
      h.engineer_id AS engineerId,w.workspace_ref AS workspaceRef,project.workspace_root AS repository,
      r.base_commit AS baseCommit,json_extract(h.handback_json,'$.commit') AS "commit",
      h.handback_json AS handback,r.artifact_patch AS patch
    FROM slp_pending_handbacks h JOIN slp_missions m USING(project_id,mission_id,generation)
    JOIN projection_projects project ON project.project_id=m.project_id AND project.archived_at IS NULL AND project.deleted_at IS NULL
    JOIN slp_tasks t USING(project_id,mission_id,task_id)
    JOIN slp_mission_review_attempts r ON r.project_id=h.project_id AND r.mission_id=h.mission_id
      AND r.task_id=h.task_id AND r.attempt_id=h.attempt_id AND r.attempt_id=t.current_attempt_id
    JOIN slp_assignments w ON w.assignment_id=h.assignment_id AND w.engineer_id=h.engineer_id AND w.active=1
      AND w.attempt_id=h.attempt_id AND r.assignment_id=w.assignment_id AND r.workspace_ref=w.workspace_ref
    JOIN slp_completed_native_intents i ON i.intent_id=h.revision_intent_id AND i.operation_id=json_extract(r.revision_json,'$.operationId')
      AND i.project_id=h.project_id AND i.mission_id=h.mission_id AND i.generation=h.generation AND i.actor_id=h.engineer_id
      AND i.binding_id=h.binding_id AND i.native_run_id=h.run_id AND i.message_id=h.message_id AND i.thread_id=h.thread_id
      AND i.action='continue' AND i.current_session=i.slot_session
    JOIN slp_turn_slots s ON s.binding_id=i.binding_id AND s.run_id=i.native_run_id AND s.thread_id=i.thread_id
      AND s.mcp_session_id=h.mcp_session_id AND s.state='RELEASED'
    JOIN slp_runtime_bindings b ON b.binding_id=i.binding_id AND b.assignment_id=w.assignment_id
      AND b.revoked=0 AND b.native_run_id=i.native_run_id AND b.generation=h.generation
    JOIN slp_operations op ON op.operation_id=h.operation_id AND op.action='slp.task.handback'
      AND json_extract(op.receipt_json,'$.actor.providerSessionId')=h.mcp_session_id
      AND json_extract(op.receipt_json,'$.actor.threadId')=h.thread_id
      AND json_extract(op.receipt_json,'$.actor.actorId')=h.engineer_id
    WHERE h.operation_id=${id} AND h.state='PENDING' AND m.status='RUNNING' AND t.status='WAITING_FOR_TERMINAL'
      AND r.handback_json IS NULL AND r.artifact_patch IS NOT NULL
      AND NOT EXISTS(SELECT 1 FROM orchestration_v2_projection_runs newer WHERE newer.thread_id=h.thread_id AND newer.ordinal>i.run_ordinal)
      AND NOT EXISTS(SELECT 1 FROM slp_turn_slots held WHERE held.thread_id=h.thread_id AND held.state<>'RELEASED')`;

  const promote = Effect.fn("SlpStageProducer.promote")(function* (id: string) {
    const [submission] = yield* eligible(id);
    if (!submission) return;
    yield* gate.withMission(submission.projectId, submission.missionId, Effect.gen(function* () {
      const rows = yield* eligible(id);
      const row = rows[0];
      if (!row || rows.length !== 1) return;
      const { operationId, handback, patch, ...identity } = row;
      const record: NonNullable<import("@t3tools/contracts").SlpMissionReadback["attempts"][number]["handback"]> =
        JSON.parse(handback);
      if (record.handbackId !== operationId || record.artifact.patchDigest !== slpProofDigest(patch) ||
          record.artifactDigest !== slpProofDigest(JSON.stringify(record.artifact)) ||
          !(yield* verifyHead(identity))) {
        yield* sql.withTransaction(Effect.gen(function* () {
          const [current] = yield* eligible(id);
          if (!current) return;
          yield* sql`UPDATE slp_tasks SET status='RECOVERY_REQUIRED' WHERE project_id=${row.projectId}
            AND mission_id=${row.missionId} AND task_id=${row.taskId} AND current_attempt_id=${row.attemptId}`;
          yield* sql`UPDATE slp_pending_handbacks SET state='STALE' WHERE operation_id=${id} AND state='PENDING'`;
          yield* sql`UPDATE slp_missions SET version=version+1 WHERE project_id=${row.projectId} AND mission_id=${row.missionId}`;
        }));
        return;
      }
      yield* sql.withTransaction(Effect.gen(function* () {
        const [current] = yield* eligible(id);
        if (!current || current.handback !== handback || slpProofDigest(current.patch) !== record.artifact.patchDigest)
          return yield* stale();
        const { projectId, missionId, generation, taskId, attemptId } = row;
        const target = { projectId, missionId, generation, taskId, attemptId };
        yield* sql`UPDATE slp_mission_review_attempts SET handback_json=${handback}
          WHERE project_id=${projectId} AND mission_id=${missionId} AND task_id=${taskId} AND attempt_id=${attemptId}`;
        yield* sql`UPDATE slp_tasks SET status='HANDBACK' WHERE project_id=${projectId}
          AND mission_id=${missionId} AND task_id=${taskId} AND current_attempt_id=${attemptId}`;
        yield* sql`UPDATE slp_pending_handbacks SET state='PROMOTED' WHERE operation_id=${operationId}`;
        yield* sql`UPDATE slp_missions SET version=version+1 WHERE project_id=${projectId} AND mission_id=${missionId}`;
        const command: Extract<SlpCommand, {action: "slp.task.handback"}> = {
          schemaVersion: 1, commandId: operationId, operationKey: operationId, correlationId: operationId,
          action: "slp.task.handback", target, expectedVersion: 0, payload: record,
        };
        yield* communication.afterOperation(command, operationId);
      }));
    }));
  }, Effect.mapError(slpCommunicationError));

  return {
    assignInTransaction: (command, actor, operationId, admission) => Effect.gen(function* () {
      if (Option.isNone(yield* Effect.serviceOption(sql.transactionService)) || !actor.native ||
          actor.role !== "Lead" || !admission) return yield* new SlpCommandError({ code: "SCOPE_DENIED" });
      const graph = yield* reviews.stageGraph(command);
      const inserted = yield* sql`INSERT INTO slp_mission_graphs(project_id,mission_id,graph_version,operation_id,graph_json)
        SELECT p.project_id,p.mission_id,p.source_graph_version+1,p.operation_id,${JSON.stringify(graph)}
        FROM slp_integration_plans p WHERE p.operation_id=${operationId} AND p.task_id=${command.target.taskId}
        AND p.attempt_id=${command.target.attemptId} AND p.generation=${command.target.generation}
        AND p.engineer_id=${command.payload.engineerId} AND p.source_graph_version+1=${graph.graphVersion}
        RETURNING graph_version`;
      if (inserted.length !== 1) return yield* stale();
      return [yield* admission.admitStage()];
    }).pipe(Effect.mapError(slpCommunicationError)),
    completionResult: (target, operationId) => Effect.gen(function* () {
      const stage = yield* projection.integrationTarget(target, operationId);
      const [row] = yield* sql<{ instructions: string | null }>`SELECT json_extract(r.handback_json,'$.runInstructions') AS instructions
        FROM slp_mission_review_attempts r JOIN slp_mission_completions c USING(project_id,mission_id)
        WHERE c.operation_id=${operationId} AND r.project_id=${target.projectId} AND r.mission_id=${target.missionId}
          AND r.task_id=${stage.taskId} AND r.attempt_id=${stage.attemptId}`;
      if (!row?.instructions?.trim()) return yield* new SlpCommandError({ code: "PROOF_REQUIRED" });
      const { taskId, attemptId, baseCommit, commit, artifactDigest, acceptedHeads, branch } = stage;
      return { taskId, attemptId, baseCommit, commit, artifactDigest, acceptedHeads, branch,
        runInstructions: row.instructions } satisfies SlpIntegrationResult;
    }).pipe(Effect.mapError(slpCommunicationError)),
    afterTerminal: (scope, released) => Effect.gen(function* () {
      for (const { runId } of released) {
        const rows = yield* sql<{ id: string }>`SELECT operation_id AS id FROM slp_pending_handbacks
          WHERE state='PENDING' AND project_id=${scope.projectId} AND mission_id=${scope.missionId} AND run_id=${runId}`;
        for (const { id } of rows) yield* promote(id);
      }
    }).pipe(Effect.mapError(slpCommunicationError)),
    scanPending: () => Effect.gen(function* () {
      const scopes = yield* sql<{ projectId: string; missionId: string }>`
        SELECT DISTINCT project_id AS projectId,mission_id AS missionId FROM slp_pending_handbacks WHERE state='PENDING'
        UNION SELECT t.project_id,t.mission_id FROM slp_tasks t JOIN slp_task_lineages l USING(project_id,mission_id,task_id)
        JOIN slp_missions m USING(project_id,mission_id)
        WHERE m.status='RUNNING' AND t.status='REVIEWING' AND l.review_rounds=${SLP_MAX_REVIEW_ROUNDS}`;
      for (const { projectId, missionId } of scopes) {
        yield* gate.withMission(projectId, missionId, sql.withTransaction(Effect.gen(function* () {
          // An exhausted Reviewer can end without a verdict. Project the existing operator
          // incident without manufacturing a finding or launching a seventh review.
          const blocked = yield* sql`UPDATE slp_tasks AS t SET status='BLOCKED'
            WHERE t.project_id=${projectId} AND t.mission_id=${missionId} AND t.status='REVIEWING' AND EXISTS(
              SELECT 1 FROM slp_task_lineages line JOIN slp_mission_review_attempts r USING(project_id,mission_id,task_id)
              JOIN slp_missions m USING(project_id,mission_id)
              JOIN slp_completed_native_intents i ON i.project_id=r.project_id AND i.mission_id=r.mission_id
                AND i.generation=m.generation AND i.operation_id=r.review_id AND i.actor_id=r.reviewer_id AND i.action='start'
              WHERE line.project_id=t.project_id AND line.mission_id=t.mission_id AND line.task_id=t.task_id
                AND line.review_rounds=${SLP_MAX_REVIEW_ROUNDS} AND r.attempt_id=t.current_attempt_id AND r.review_decision_json IS NULL
                AND m.status='RUNNING' AND NOT EXISTS(SELECT 1 FROM slp_turn_slots s
                  WHERE s.thread_id=i.thread_id AND s.state<>'RELEASED')) RETURNING task_id`;
          const failed = yield* sql`UPDATE slp_tasks AS t SET status='RECOVERY_REQUIRED'
            WHERE t.project_id=${projectId} AND t.mission_id=${missionId} AND t.status='WAITING_FOR_TERMINAL'
            AND EXISTS(SELECT 1 FROM slp_pending_handbacks h JOIN orchestration_v2_projection_runs n
              ON n.run_id=h.run_id AND n.thread_id=h.thread_id
              WHERE h.project_id=t.project_id AND h.mission_id=t.mission_id AND h.task_id=t.task_id AND h.attempt_id=t.current_attempt_id
                AND h.state='PENDING' AND n.completed_at IS NOT NULL AND n.status IN ('failed','cancelled','interrupted','rolled_back'))
            RETURNING task_id`;
          yield* sql`UPDATE slp_pending_handbacks AS h SET state='STALE' WHERE h.state='PENDING'
            AND h.project_id=${projectId} AND h.mission_id=${missionId}
            AND NOT EXISTS(SELECT 1 FROM slp_missions m JOIN slp_tasks t USING(project_id,mission_id)
              WHERE m.project_id=h.project_id AND m.mission_id=h.mission_id AND m.generation=h.generation
              AND m.status='RUNNING' AND t.task_id=h.task_id AND t.current_attempt_id=h.attempt_id AND t.status='WAITING_FOR_TERMINAL')`;
          if (blocked.length || failed.length)
            yield* sql`UPDATE slp_missions SET version=version+1 WHERE project_id=${projectId} AND mission_id=${missionId}`;
        })));
      }
      const rows = yield* sql<{ id: string }>`SELECT h.operation_id AS id FROM slp_pending_handbacks h
        JOIN slp_completed_native_intents i ON i.intent_id=h.revision_intent_id AND i.native_run_id=h.run_id
        WHERE h.state='PENDING' ORDER BY h.submitted_at`;
      for (const { id } of rows) yield* promote(id);
    }).pipe(Effect.mapError(slpCommunicationError)),
  };
}
