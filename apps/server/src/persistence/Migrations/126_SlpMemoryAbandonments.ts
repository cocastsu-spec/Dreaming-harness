import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_memory_abandonments (
      operation_id TEXT PRIMARY KEY NOT NULL,
      scope_id TEXT NOT NULL REFERENCES slp_memory_scopes (scope_id),
      record_id TEXT NOT NULL,
      expected_version INTEGER NOT NULL CHECK (expected_version >= 0),
      request_digest TEXT NOT NULL,
      revision_json TEXT NOT NULL CHECK (json_valid(revision_json)),
      reason TEXT NOT NULL CHECK (reason IN ('NOT_FOUND', 'DIGEST_MISMATCH')),
      actor_principal TEXT NOT NULL,
      scope_revision INTEGER NOT NULL CHECK (scope_revision > 0),
      recorded_at INTEGER NOT NULL
    )
  `;
});
