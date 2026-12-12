import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_memory_scopes (
      scope_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      audience TEXT NOT NULL CHECK (audience IN ('private', 'project')),
      principal_id TEXT,
      CHECK ((audience = 'private') = (principal_id IS NOT NULL))
    )
  `;
  yield* sql`
    CREATE TABLE slp_memory_mutations (
      operation_id TEXT PRIMARY KEY NOT NULL,
      scope_id TEXT NOT NULL REFERENCES slp_memory_scopes (scope_id),
      record_id TEXT NOT NULL,
      expected_version INTEGER NOT NULL CHECK (expected_version >= 0),
      request_digest TEXT NOT NULL,
      revision_json TEXT NOT NULL CHECK (json_valid(revision_json)),
      phase TEXT NOT NULL CHECK (phase IN ('PENDING', 'COMMITTED'))
    )
  `;
  yield* sql`
    CREATE UNIQUE INDEX slp_memory_pending_revision
    ON slp_memory_mutations (scope_id, record_id) WHERE phase = 'PENDING'
  `;
  yield* sql`
    CREATE TABLE slp_memory_revisions (
      manifest_revision INTEGER PRIMARY KEY AUTOINCREMENT,
      scope_id TEXT NOT NULL REFERENCES slp_memory_scopes (scope_id),
      record_id TEXT NOT NULL,
      version INTEGER NOT NULL CHECK (version > 0),
      operation_id TEXT NOT NULL UNIQUE REFERENCES slp_memory_mutations (operation_id),
      revision_json TEXT NOT NULL CHECK (json_valid(revision_json)),
      accepted_digest TEXT NOT NULL,
      recorded_at INTEGER NOT NULL,
      UNIQUE (scope_id, record_id, version)
    )
  `;
  yield* sql`
    CREATE TABLE slp_memory_adjudications (
      operation_id TEXT PRIMARY KEY NOT NULL,
      scope_id TEXT NOT NULL REFERENCES slp_memory_scopes (scope_id),
      conflict_key TEXT NOT NULL,
      actor_principal TEXT NOT NULL,
      scope_revision INTEGER NOT NULL,
      candidate_digest TEXT NOT NULL,
      winner_id TEXT NOT NULL,
      winner_version INTEGER NOT NULL,
      recorded_at INTEGER NOT NULL,
      FOREIGN KEY (scope_id, winner_id, winner_version)
        REFERENCES slp_memory_revisions (scope_id, record_id, version)
    )
  `;
  yield* sql`
    CREATE INDEX slp_memory_adjudication_scope
    ON slp_memory_adjudications (scope_id, conflict_key, recorded_at)
  `;
});
