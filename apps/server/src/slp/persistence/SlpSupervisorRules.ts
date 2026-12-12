import { type SlpOperationReceipt } from "@t3tools/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";

import type { makeSlpMissionCommunication } from "./SlpMissionCommunication.ts";
import { slpInstructionDigest } from "./SlpRoleAuthority.ts";
import type { SlpNativeSendGate } from "../integrations/SlpNativeSendGate.ts";

type RuleFact = {
  projectId: string;
  missionId: string;
  generation: number;
  taskId: string;
  attemptId: string;
  source: string;
  baseline: number;
  rule: "NO_AUTHORITATIVE_PROGRESS" | "STALE_DEPENDENCY" | "CONFLICTING_ASSIGNMENT";
};

export function makeSlpSupervisorRules(
  sql: SqlClient,
  communication: ReturnType<typeof makeSlpMissionCommunication>,
  withMission: SlpNativeSendGate["Service"]["withMission"],
  noProgressMs = 300_000,
) {
  // Only active native executions have a progress deadline. Reviewer, human and resource waits have none.
  const facts = sql`WITH assigned AS (
    SELECT w.*,a.thread_id FROM slp_assignments w JOIN slp_role_actors a ON a.actor_id=w.engineer_id
      AND a.project_id=w.project_id AND a.mission_id=w.mission_id AND a.generation=w.generation AND a.revoked=0
    JOIN slp_mission_start_plans p USING(project_id,mission_id)
    JOIN slp_missions m ON m.project_id=w.project_id AND m.mission_id=w.mission_id AND m.generation=w.generation
    JOIN slp_tasks t ON t.project_id=w.project_id AND t.mission_id=w.mission_id AND t.task_id=w.task_id
      AND t.current_attempt_id=w.attempt_id AND t.status IN ('ASSIGNED','IN_PROGRESS')
    WHERE w.active=1 AND p.execution_owner=1 AND m.status='RUNNING'
  ), candidates AS (
    SELECT w.project_id AS projectId,w.mission_id AS missionId,w.generation,w.task_id AS taskId,w.attempt_id AS attemptId,
      s.run_id AS source,MAX(s.updated_at,
        COALESCE((SELECT CAST(ROUND((julianday(MAX(item.updated_at))-2440587.5)*86400000) AS INTEGER)
          FROM orchestration_v2_projection_turn_items item WHERE item.run_id=s.run_id AND item.thread_id=s.thread_id),0),
        COALESCE((SELECT CAST(ROUND((julianday(MAX(e.occurred_at))-2440587.5)*86400000) AS INTEGER)
          FROM slp_events e JOIN slp_operations o USING(operation_id) WHERE e.project_id=w.project_id AND e.mission_id=w.mission_id
            AND e.generation=w.generation AND json_extract(o.receipt_json,'$.actor.actorId')=w.engineer_id
            AND json_extract(o.receipt_json,'$.actor.attemptId')=w.attempt_id
            AND e.action IN ('slp.task.handback','slp.message.send')),0)) AS baseline,
      'NO_AUTHORITATIVE_PROGRESS' AS rule
    FROM assigned w JOIN slp_turn_slots s ON s.thread_id=w.thread_id AND s.actor_id=w.engineer_id AND s.generation=w.generation
      AND s.project_id=w.project_id AND s.mission_id=w.mission_id AND s.state='ENQUEUED'
    JOIN orchestration_v2_projection_runs n ON n.run_id=s.run_id AND n.thread_id=s.thread_id AND n.status='running'
      AND n.completed_at IS NULL
    WHERE NOT EXISTS(SELECT 1 FROM orchestration_v2_projection_runtime_requests q WHERE q.thread_id=s.thread_id AND q.status='pending')
    UNION ALL
    SELECT w.project_id,w.mission_id,w.generation,w.task_id,w.attempt_id,w.assignment_id,0,'CONFLICTING_ASSIGNMENT'
    FROM assigned w WHERE EXISTS(SELECT 1 FROM assigned other WHERE other.engineer_id=w.engineer_id
      AND other.project_id=w.project_id AND other.mission_id=w.mission_id AND other.generation=w.generation
      AND other.assignment_id<>w.assignment_id AND other.task_id<>w.task_id)
    UNION ALL
    SELECT w.project_id,w.mission_id,w.generation,w.task_id,w.attempt_id,w.assignment_id,0,'STALE_DEPENDENCY'
    FROM assigned w JOIN slp_mission_review_attempts r ON r.assignment_id=w.assignment_id AND r.task_id=w.task_id AND r.attempt_id=w.attempt_id
    WHERE EXISTS(SELECT 1 FROM json_each(r.dependencies_json) dependency WHERE NOT EXISTS(
      SELECT 1 FROM slp_tasks d JOIN slp_mission_review_attempts pin ON pin.project_id=d.project_id
        AND pin.mission_id=d.mission_id AND pin.task_id=d.task_id AND pin.attempt_id=d.current_attempt_id
      WHERE d.project_id=w.project_id AND d.mission_id=w.mission_id AND d.task_id=json_extract(dependency.value,'$.taskId')
        AND d.current_attempt_id=json_extract(dependency.value,'$.attemptId') AND d.status='ACCEPTED'
        AND pin.contract_version=json_extract(dependency.value,'$.contractVersion')
        AND json_extract(pin.handback_json,'$.commit')=json_extract(dependency.value,'$.acceptedCommit')
        AND json_extract(pin.handback_json,'$.artifactDigest')=json_extract(dependency.value,'$.artifactDigest'))))
  SELECT * FROM candidates c WHERE NOT EXISTS(SELECT 1 FROM slp_supervisor_incidents i
    WHERE i.project_id=c.projectId AND i.mission_id=c.missionId AND i.generation=c.generation
      AND i.occurrence_key=json_array(c.taskId,c.attemptId,c.rule,c.source)
      AND (i.state<>'RESOLVED' OR i.created_at>=c.baseline))
    ORDER BY CASE WHEN rule='NO_AUTHORITATIVE_PROGRESS' THEN baseline+${noProgressMs} ELSE 0 END,taskId LIMIT 1`;
  const first = () => sql<RuleFact>`${facts}`.pipe(Effect.map(([row]) => row));
  const deadline = (row: RuleFact) =>
    row.rule === "NO_AUTHORITATIVE_PROGRESS" ? row.baseline + noProgressMs : 0;
  const nextAt = first().pipe(Effect.map((row) => (row ? deadline(row) : undefined)));

  // Private producer. The worker re-reads a real scoped fact under SQLite's writer transaction.
  const admitOne = Effect.fn("SlpSupervisorRules.admitOne")(function* () {
    const candidate = yield* first();
    if (!candidate || deadline(candidate) > (yield* Clock.currentTimeMillis)) return false;
    return yield* withMission(
      candidate.projectId,
      candidate.missionId,
      sql.withTransaction(
        Effect.gen(function* () {
          const now = yield* Clock.currentTimeMillis;
          const row = yield* first();
          if (
            !row ||
            row.projectId !== candidate.projectId ||
            row.missionId !== candidate.missionId ||
            row.generation !== candidate.generation ||
            deadline(row) > now
          )
            return false;
          const key = JSON.stringify([row.taskId, row.attemptId, row.rule, row.source]);
          const operationKey = slpInstructionDigest(
            JSON.stringify([row.projectId, row.missionId, row.generation, key, row.baseline]),
          );
          const operationId = "slp:rule:" + operationKey.slice(7);
          const reason =
            row.rule === "NO_AUTHORITATIVE_PROGRESS"
              ? "No authoritative progress on the current native turn."
              : row.rule === "STALE_DEPENDENCY"
                ? "An active task's accepted dependency pin changed."
                : "The Engineer has two conflicting active assignments.";
          if (
            !(yield* communication.openIncident(
              row,
              operationId,
              key,
              reason,
              [row.source],
              true,
              now,
            ))
          )
            return false;
          const [mission] = yield* sql<{
            version: number;
          }>`UPDATE slp_missions SET version=version+1 WHERE project_id=${row.projectId}
        AND mission_id=${row.missionId} AND generation=${row.generation} AND status='RUNNING' RETURNING version`;
          if (!mission)
            return yield* Effect.die("Supervisor rule lost its Mission within its transaction");
          const occurredAt = new Date(now).toISOString();
          const [event] = yield* sql<{
            sequence: number;
          }>`INSERT INTO slp_events(project_id,mission_id,operation_id,correlation_id,action,generation,occurred_at)
        VALUES(${row.projectId},${row.missionId},${operationId},${operationId},'slp.supervisor.request',${row.generation},${occurredAt}) RETURNING sequence`;
          const owner = "slp:supervisor-rule";
          const receipt: SlpOperationReceipt = {
            schemaVersion: 1,
            operationId,
            projectId: row.projectId,
            missionId: row.missionId,
            action: "slp.supervisor.request",
            version: mission.version,
            generation: row.generation,
            eventSequence: event!.sequence,
            intentIds: [],
            actor: {
              actorId: owner,
              role: "Adapter",
              taskId: row.taskId,
              attemptId: row.attemptId,
              threadId: null,
              providerInstanceId: null,
              providerSessionId: null,
            },
          };
          yield* sql`INSERT INTO slp_operations(operation_id,project_id,mission_id,stable_owner_id,action,operation_key,business_payload_hash,receipt_json)
        VALUES(${operationId},${row.projectId},${row.missionId},${owner},'slp.supervisor.request',${operationKey},${operationKey},${JSON.stringify(receipt)})`;
          return true;
        }),
      ),
    );
  });
  return { nextAt, admitOne };
}
