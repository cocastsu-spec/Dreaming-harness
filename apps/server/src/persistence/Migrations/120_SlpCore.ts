import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;

  yield* sql`
    CREATE TABLE slp_missions (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      stable_owner_id TEXT NOT NULL,
      objective TEXT NOT NULL,
      scope TEXT NOT NULL,
      version INTEGER NOT NULL,
      generation INTEGER NOT NULL,
      status TEXT NOT NULL CHECK (status IN ('DRAFT', 'RUNNING', 'STOPPING', 'STOPPED')),
      PRIMARY KEY (project_id, mission_id)
    )
  `;

  yield* sql`
    CREATE TABLE slp_tasks (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      task_id TEXT NOT NULL,
      current_attempt_id TEXT NOT NULL,
      status TEXT NOT NULL,
      PRIMARY KEY (project_id, mission_id, task_id),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  `;

  yield* sql`
    CREATE TABLE slp_attempts (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      task_id TEXT NOT NULL,
      attempt_id TEXT NOT NULL,
      PRIMARY KEY (project_id, mission_id, task_id, attempt_id),
      FOREIGN KEY (project_id, mission_id, task_id) REFERENCES slp_tasks (project_id, mission_id, task_id)
    )
  `;

  yield* sql`
    CREATE TABLE slp_assignments (
      assignment_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      task_id TEXT NOT NULL,
      attempt_id TEXT NOT NULL,
      engineer_id TEXT NOT NULL,
      workspace_ref TEXT NOT NULL,
      generation INTEGER NOT NULL,
      active INTEGER NOT NULL CHECK (active IN (0, 1)),
      FOREIGN KEY (project_id, mission_id, task_id, attempt_id)
        REFERENCES slp_attempts (project_id, mission_id, task_id, attempt_id)
    )
  `;

  yield* sql`
    CREATE UNIQUE INDEX slp_active_assignment
      ON slp_assignments (project_id, mission_id, task_id, attempt_id)
      WHERE active = 1
  `;

  yield* sql`
    CREATE TABLE slp_operations (
      operation_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      stable_owner_id TEXT NOT NULL,
      action TEXT NOT NULL,
      operation_key TEXT NOT NULL,
      business_payload_hash TEXT NOT NULL,
      receipt_json TEXT NOT NULL CHECK (json_valid(receipt_json)),
      UNIQUE (project_id, stable_owner_id, action, operation_key),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  `;

  yield* sql`
    CREATE TABLE slp_runtime_bindings (
      binding_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      assignment_id TEXT NOT NULL,
      environment_id TEXT NOT NULL,
      thread_id TEXT NOT NULL UNIQUE,
      generation INTEGER NOT NULL,
      grant_revision INTEGER NOT NULL,
      account_use_grant_ref TEXT NOT NULL,
      resource_lease_ref TEXT NOT NULL,
      native_run_id TEXT,
      revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id),
      FOREIGN KEY (assignment_id) REFERENCES slp_assignments (assignment_id)
    )
  `;

  yield* sql`
    CREATE TABLE slp_dispatch_intents (
      intent_id TEXT PRIMARY KEY NOT NULL,
      operation_id TEXT NOT NULL,
      binding_id TEXT NOT NULL,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      generation INTEGER NOT NULL,
      action TEXT NOT NULL CHECK (action IN ('start', 'continue', 'stop')),
      state TEXT NOT NULL CHECK (state IN ('PREPARED', 'FORWARDED', 'ACCEPTED', 'REJECTED', 'UNCERTAIN', 'CANCELLED')),
      thread_id TEXT NOT NULL,
      command_id TEXT NOT NULL UNIQUE,
      message_id TEXT,
      related_command_id TEXT,
      source_intent_id TEXT,
      frozen_json TEXT NOT NULL CHECK (json_valid(frozen_json)),
      forward_payload_digest TEXT NOT NULL,
      available_at TEXT NOT NULL,
      claim_owner TEXT,
      server_epoch TEXT,
      claim_attempt INTEGER NOT NULL DEFAULT 0,
      reconcile_only INTEGER NOT NULL DEFAULT 0 CHECK (reconcile_only IN (0, 1)),
      native_receipt_ref TEXT,
      native_run_id TEXT,
      last_error TEXT,
      FOREIGN KEY (operation_id) REFERENCES slp_operations (operation_id) DEFERRABLE INITIALLY DEFERRED,
      FOREIGN KEY (binding_id) REFERENCES slp_runtime_bindings (binding_id),
      FOREIGN KEY (source_intent_id) REFERENCES slp_dispatch_intents (intent_id),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  `;

  yield* sql`
    CREATE INDEX slp_dispatch_due ON slp_dispatch_intents (state, available_at, intent_id)
      WHERE state IN ('PREPARED', 'FORWARDED')
  `;

  yield* sql`
    CREATE INDEX slp_dispatch_thread ON slp_dispatch_intents (thread_id, state)
  `;

  yield* sql`
    CREATE INDEX slp_dispatch_mission ON slp_dispatch_intents (project_id, mission_id, state)
  `;

  yield* sql`
    CREATE TABLE slp_dispatch_attempts (
      intent_id TEXT NOT NULL REFERENCES slp_dispatch_intents (intent_id),
      claim_attempt INTEGER NOT NULL,
      server_epoch TEXT NOT NULL,
      claim_owner TEXT NOT NULL,
      claimed_at TEXT NOT NULL,
      state TEXT NOT NULL,
      PRIMARY KEY (intent_id, claim_attempt)
    )
  `;

  yield* sql`
    CREATE TABLE slp_message_permits (
      thread_id TEXT NOT NULL,
      message_id TEXT NOT NULL,
      intent_id TEXT NOT NULL UNIQUE REFERENCES slp_dispatch_intents (intent_id) DEFERRABLE INITIALLY DEFERRED,
      binding_id TEXT NOT NULL REFERENCES slp_runtime_bindings (binding_id),
      enqueue_state TEXT CHECK (enqueue_state IN ('ENQUEUING', 'ENQUEUED')),
      PRIMARY KEY (thread_id, message_id)
    )
  `;

  yield* sql`
    CREATE TABLE slp_events (
      sequence INTEGER PRIMARY KEY AUTOINCREMENT,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      operation_id TEXT NOT NULL REFERENCES slp_operations (operation_id) DEFERRABLE INITIALLY DEFERRED,
      correlation_id TEXT NOT NULL,
      action TEXT NOT NULL,
      generation INTEGER NOT NULL,
      occurred_at TEXT NOT NULL,
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  `;
});
