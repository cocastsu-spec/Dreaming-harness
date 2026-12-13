import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`CREATE TABLE slp_pending_handbacks (
    operation_id TEXT PRIMARY KEY NOT NULL REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    project_id TEXT NOT NULL, mission_id TEXT NOT NULL, generation INTEGER NOT NULL,
    task_id TEXT NOT NULL, attempt_id TEXT NOT NULL, assignment_id TEXT NOT NULL REFERENCES slp_assignments(assignment_id),
    engineer_id TEXT NOT NULL, revision_intent_id TEXT NOT NULL REFERENCES slp_dispatch_intents(intent_id),
    binding_id TEXT NOT NULL REFERENCES slp_runtime_bindings(binding_id), thread_id TEXT NOT NULL,
    mcp_session_id TEXT NOT NULL, run_id TEXT NOT NULL, message_id TEXT NOT NULL,
    handback_json TEXT NOT NULL CHECK(json_valid(handback_json)), submitted_at TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'PENDING' CHECK(state IN ('PENDING','PROMOTED','STALE')),
    FOREIGN KEY(project_id,mission_id,task_id,attempt_id) REFERENCES slp_attempts,
    FOREIGN KEY(engineer_id,project_id,mission_id) REFERENCES slp_role_actors(actor_id,project_id,mission_id),
    UNIQUE(project_id,mission_id,generation,task_id,attempt_id)
  )`;
  yield* sql`CREATE INDEX slp_pending_handbacks_state ON slp_pending_handbacks(state,submitted_at)`;
});

