import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`CREATE TABLE slp_tool_servers (
    server_id TEXT PRIMARY KEY NOT NULL, version TEXT NOT NULL, source_ref TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
  )`;
  yield* sql`CREATE TABLE slp_tool_catalog (
    tool_id TEXT PRIMARY KEY NOT NULL, server_id TEXT NOT NULL REFERENCES slp_tool_servers(server_id),
    native_name TEXT NOT NULL, schema_digest TEXT NOT NULL, effect_class TEXT NOT NULL,
    listed INTEGER NOT NULL CHECK (listed IN (0, 1))
  )`;
  yield* sql`CREATE TABLE slp_tool_grants (
    project_id TEXT NOT NULL, mission_id TEXT NOT NULL, owner_id TEXT NOT NULL,
    tool_id TEXT NOT NULL REFERENCES slp_tool_catalog(tool_id),
    revision INTEGER NOT NULL, enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, mission_id, owner_id, tool_id)
  )`;
  yield* sql`CREATE TABLE slp_tool_invocations (
    invocation_id TEXT PRIMARY KEY NOT NULL, project_id TEXT NOT NULL, mission_id TEXT NOT NULL,
    owner_id TEXT NOT NULL, binding_id TEXT NOT NULL, generation INTEGER NOT NULL,
    operation_key TEXT NOT NULL, tool_id TEXT NOT NULL REFERENCES slp_tool_catalog(tool_id),
    input_json TEXT NOT NULL CHECK(json_valid(input_json)), input_digest TEXT NOT NULL,
    grant_revision INTEGER NOT NULL, status TEXT NOT NULL CHECK (status IN (
      'QUEUED', 'SENT', 'REJECTED', 'SUCCEEDED', 'FAILED', 'CANCEL_REQUESTED', 'UNCERTAIN'
    )),
    wire_id INTEGER, connection_id TEXT, preview TEXT, result_digest TEXT,
    artifact_json TEXT CHECK(artifact_json IS NULL OR json_valid(artifact_json)),
    UNIQUE(project_id, mission_id, owner_id, operation_key)
  )`;
});
