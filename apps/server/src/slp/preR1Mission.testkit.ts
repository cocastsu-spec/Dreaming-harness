import type { SlpOperationReceipt } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";

// A database upgraded from before migration 134 has no actor or prompt rows for an existing Mission.
export const seedPreR1Mission = Effect.fn("test.seedPreR1Mission")(function* (
  sql: SqlClient,
  projectId: string,
  missionId: string,
  owner: string,
) {
  const operationId = "historical:" + missionId;
  yield* sql`INSERT INTO slp_missions VALUES (${projectId},${missionId},${owner},'Historical fixture','test',1,0,'DRAFT')`;
  const [event] = yield* sql<{ sequence: number }>`INSERT INTO slp_events(
    project_id,mission_id,operation_id,correlation_id,action,generation,occurred_at)
    VALUES (${projectId},${missionId},${operationId},'fixture','slp.mission.create',0,'2026-01-01') RETURNING sequence`;
  const receipt = {
    schemaVersion: 1,
    operationId,
    projectId,
    missionId,
    action: "slp.mission.create",
    version: 1,
    generation: 0,
    eventSequence: event!.sequence,
    intentIds: [],
  } satisfies SlpOperationReceipt;
  yield* sql`INSERT INTO slp_operations(operation_id,project_id,mission_id,stable_owner_id,action,operation_key,business_payload_hash,receipt_json)
    VALUES (${operationId},${projectId},${missionId},${owner},'slp.mission.create',${missionId},'fixture',${JSON.stringify(receipt)})`;
});
