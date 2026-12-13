// @effect-diagnostics-next-line nodeBuiltinImport:off -- recovery references identify a scoped version of durable owner evidence.
import { createHash } from "node:crypto";
import type { SlpMissionRecovery } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";

import { makeSlpRoleAuthority } from "./SlpRoleAuthority.ts";

type MissionFence = { readonly projectId: string; readonly missionId: string; readonly generation: number };

export const readSlpStopRecovery = Effect.fn("SlpLifecycle.readStopRecovery")(function* (
  sql: SqlClient,
  scope: MissionFence & { readonly version: number },
) {
  const { projectId, missionId, version, generation } = scope;
  const [fence] = yield* sql<{ operationId: string }>`SELECT o.operation_id AS operationId
    FROM slp_missions m JOIN slp_events e USING(project_id,mission_id,generation)
    JOIN slp_operations o ON o.operation_id=e.operation_id AND o.project_id=e.project_id AND o.mission_id=e.mission_id
    WHERE m.project_id=${projectId} AND m.mission_id=${missionId}
      AND m.version=${version} AND m.generation=${generation} AND m.status='STOPPING'
      AND o.action='slp.mission.stop' AND e.action=o.action
      AND json_extract(o.receipt_json,'$.generation')=m.generation ORDER BY e.sequence LIMIT 1`;
  if (!fence) return null;
  const scopeFilter = sql`project_id=${projectId} AND mission_id=${missionId}`;
  const [native] = yield* sql`SELECT 1 FROM slp_dispatch_intents WHERE ${scopeFilter} AND state='UNCERTAIN'
    UNION ALL SELECT 1 FROM slp_turn_slots WHERE ${scopeFilter} AND state='ENQUEUING' LIMIT 1`;
  const reason = native
    ? "A native operation is awaiting confirmation. Stop checks its existing receipt again."
    : "Stop is waiting for native work and its resources to finish. Stop checks the existing fence again.";
  const ref = createHash("sha256").update(JSON.stringify([projectId, missionId, generation, version, fence.operationId])).digest("hex");
  return { recoveryRef: "recovery:" + ref, allowedActions: ["stop"], reason } satisfies SlpMissionRecovery;
});

// Stop receipts can precede both native terminal evidence and physical allocation cleanup.
export const finishSlpMissionDrain = Effect.fn("SlpLifecycle.finishMissionDrain")(function* (
  sql: SqlClient,
  scope: MissionFence,
  duringCommand = false,
) {
  const mission = sql`project_id=${scope.projectId} AND mission_id=${scope.missionId}`;
  return yield* sql.withTransaction(Effect.gen(function* () {
    const [changed] = yield* sql`UPDATE slp_missions SET status='STOPPED'
      WHERE ${mission} AND generation=${scope.generation} AND status='STOPPING'
        AND NOT EXISTS(SELECT 1 FROM slp_resource_reservations WHERE ${mission} AND state<>'RELEASED')
        AND NOT EXISTS(SELECT 1 FROM slp_turn_slots WHERE ${mission} AND state<>'RELEASED')
        AND NOT EXISTS(SELECT 1 FROM slp_runtime_response_permits p JOIN slp_turn_slots s USING(run_id)
          WHERE s.project_id=${scope.projectId} AND s.mission_id=${scope.missionId} AND p.state='ENQUEUING')
        AND NOT EXISTS(SELECT 1 FROM slp_message_permits p JOIN slp_runtime_bindings b USING(binding_id)
          WHERE b.project_id=${scope.projectId} AND b.mission_id=${scope.missionId} AND p.enqueue_state='ENQUEUING')
        AND NOT EXISTS(SELECT 1 FROM slp_dispatch_intents WHERE ${mission}
AND (state IN ('PREPARED','FORWARDED','UNCERTAIN') OR (action='stop' AND state<>'ACCEPTED' AND NOT (
              state='CANCELLED' AND source_intent_id IS NULL AND native_receipt_ref IS NULL AND reconcile_only=0
              AND NOT EXISTS(SELECT 1 FROM slp_dispatch_attempts past WHERE past.intent_id=slp_dispatch_intents.intent_id AND past.state IN ('ACCEPTED','UNCERTAIN'))
              AND EXISTS(SELECT 1 FROM slp_operations pause WHERE pause.operation_id=slp_dispatch_intents.operation_id AND pause.action='slp.worker.pause')))))
        AND NOT EXISTS(SELECT 1 FROM slp_dispatch_intents i
          LEFT JOIN orchestration_v2_projection_runs r ON r.thread_id=i.thread_id AND r.run_id=i.native_run_id
          WHERE i.project_id=${scope.projectId} AND i.mission_id=${scope.missionId}
            AND i.action<>'stop' AND i.state='ACCEPTED' AND
            (r.completed_at IS NULL OR r.status NOT IN ('completed','interrupted','failed','cancelled','rolled_back')))
      RETURNING mission_id`;
    if (!changed) return false;
    const [held] = yield* sql`SELECT 1 FROM slp_mission_start_plans WHERE ${mission} AND execution_owner=1`;
    if (held && !(yield* makeSlpRoleAuthority(sql).releaseExecution(scope, scope.generation))) {
      yield* sql`UPDATE slp_missions SET status='STOPPING' WHERE ${mission}`;
      return false;
    }
    if (!duringCommand) {
      yield* sql`UPDATE slp_missions SET version=version+1 WHERE ${mission}`;
      const now = DateTime.formatIso(yield* DateTime.now);
      yield* sql`INSERT INTO slp_events(project_id,mission_id,operation_id,correlation_id,action,generation,occurred_at)
        SELECT project_id,mission_id,operation_id,correlation_id,'slp.mission.stopped',generation,${now}
        FROM slp_events WHERE ${mission} AND generation=${scope.generation}
          AND action IN ('slp.mission.stop','slp.mission.complete') ORDER BY sequence LIMIT 1`;
    }
    return true;
  }));
});
