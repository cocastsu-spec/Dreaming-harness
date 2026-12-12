import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_resource_hosts (
      host_id TEXT PRIMARY KEY NOT NULL,
      host_epoch INTEGER NOT NULL,
      last_authority_at INTEGER NOT NULL
    )
  `;
  yield* sql`
    CREATE TABLE slp_resource_reservations (
      lease_id TEXT PRIMARY KEY NOT NULL,
      allocation_id TEXT NOT NULL UNIQUE,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      mission_generation INTEGER NOT NULL,
      environment_id TEXT NOT NULL,
      principal TEXT NOT NULL,
      operation_key TEXT NOT NULL,
      host_id TEXT NOT NULL REFERENCES slp_resource_hosts (host_id),
      host_epoch INTEGER NOT NULL,
      server_epoch TEXT NOT NULL,
      state TEXT NOT NULL CHECK (state IN (
        'RESERVED', 'PROVISIONING', 'ACTIVE', 'DRAINING', 'QUARANTINED', 'RELEASED'
      )),
      expiry INTEGER NOT NULL,
      lease_json TEXT NOT NULL CHECK (json_valid(lease_json)),
      binding_id TEXT UNIQUE,
      assignment_id TEXT,
      CHECK ((binding_id IS NULL) = (assignment_id IS NULL)),
      UNIQUE (principal, operation_key)
    )
  `;
  yield* sql`
    CREATE INDEX slp_resource_held_mission
      ON slp_resource_reservations (project_id, mission_id, mission_generation)
      WHERE state <> 'RELEASED'
  `;
  yield* sql`
    CREATE TABLE slp_resource_queue (
      ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
      principal TEXT NOT NULL,
      operation_key TEXT NOT NULL,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      mission_generation INTEGER NOT NULL,
      environment_id TEXT NOT NULL,
      host_id TEXT NOT NULL REFERENCES slp_resource_hosts (host_id),
      enqueued_at INTEGER NOT NULL,
      request_json TEXT NOT NULL CHECK (json_valid(request_json)),
      UNIQUE (principal, operation_key)
    )
  `;
  yield* sql`CREATE INDEX slp_resource_queue_host ON slp_resource_queue (host_id, ordinal)`;
});
