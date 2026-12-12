import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    ALTER TABLE slp_memory_abandonments RENAME TO slp_memory_abandonments_v126
  `;
  yield* sql`
    CREATE TABLE slp_memory_abandonments (
      operation_id TEXT PRIMARY KEY NOT NULL,
      scope_id TEXT NOT NULL REFERENCES slp_memory_scopes (scope_id),
      record_id TEXT NOT NULL,
      expected_version INTEGER NOT NULL CHECK (expected_version >= 0),
      request_digest TEXT NOT NULL,
      revision_json TEXT NOT NULL CHECK (json_valid(revision_json)),
      reason TEXT NOT NULL CHECK (reason IN ('NOT_FOUND', 'DIGEST_MISMATCH', 'STALE_SOURCE_GRANT')),
      actor_principal TEXT NOT NULL,
      scope_revision INTEGER NOT NULL CHECK (scope_revision > 0),
      recorded_at INTEGER NOT NULL
    )
  `;
  yield* sql`
    INSERT INTO slp_memory_abandonments
      (operation_id, scope_id, record_id, expected_version, request_digest, revision_json,
        reason, actor_principal, scope_revision, recorded_at)
    SELECT operation_id, scope_id, record_id, expected_version, request_digest, revision_json,
      reason, actor_principal, scope_revision, recorded_at
    FROM slp_memory_abandonments_v126
  `;
  yield* sql`DROP TABLE slp_memory_abandonments_v126`;
});
