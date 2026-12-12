import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`CREATE TABLE slp_contributions (
    contribution_id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('DISABLED','BLOCKED','READY','DRAINING','DEGRADED','REMOVED')),
    reason TEXT,
    active_version INTEGER,
    data_generation TEXT,
    previous_version INTEGER,
    previous_generation TEXT,
    cutover_record_count INTEGER,
    grant_fence INTEGER NOT NULL DEFAULT 0,
    migration TEXT NOT NULL DEFAULT 'IDLE' CHECK (migration IN ('IDLE','PREPARING','INTERRUPTED')),
    CHECK ((previous_version IS NULL) = (previous_generation IS NULL))
  )`;
  yield* sql`CREATE TABLE slp_contribution_operations (
    principal TEXT NOT NULL,
    operation_key TEXT NOT NULL,
    contribution_id TEXT NOT NULL,
    action TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    staged_generation TEXT,
    receipt_json TEXT CHECK (receipt_json IS NULL OR json_valid(receipt_json)),
    PRIMARY KEY (principal, operation_key)
  )`;
  yield* sql`CREATE TABLE slp_contribution_handbacks (
    peer TEXT NOT NULL, remote_task_id TEXT NOT NULL, project_id TEXT NOT NULL,
    mission_id TEXT NOT NULL, task_id TEXT NOT NULL, attempt_id TEXT NOT NULL,
    generation INTEGER NOT NULL, artifact_digest TEXT NOT NULL,
    UNIQUE (peer, remote_task_id),
    FOREIGN KEY (project_id, mission_id, task_id, attempt_id)
      REFERENCES slp_attempts (project_id, mission_id, task_id, attempt_id)
  )`;
});
