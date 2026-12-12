import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_bot_profiles (
      bot_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      owner_principal_id TEXT NOT NULL,
      stable_owner_id TEXT NOT NULL,
      profile_json TEXT NOT NULL CHECK (json_valid(profile_json)),
      version INTEGER NOT NULL CHECK (version > 0),
      generation INTEGER NOT NULL CHECK (generation > 0),
      state TEXT NOT NULL CHECK (state IN ('ENABLED', 'PAUSED')),
      enabled_since INTEGER NOT NULL,
      UNIQUE (project_id, bot_id)
    )
  `;
  yield* sql`
    CREATE TABLE slp_bot_operations (
      project_id TEXT NOT NULL,
      stable_owner_id TEXT NOT NULL,
      action TEXT NOT NULL CHECK (action IN ('create', 'enablement')),
      operation_key TEXT NOT NULL,
      request_digest TEXT NOT NULL,
      receipt_json TEXT NOT NULL CHECK (json_valid(receipt_json)),
      PRIMARY KEY (project_id, stable_owner_id, action, operation_key)
    )
  `;
  yield* sql`
    CREATE TABLE slp_bot_inbox (
      item_id TEXT PRIMARY KEY NOT NULL,
      bot_id TEXT NOT NULL REFERENCES slp_bot_profiles(bot_id),
      source_principal TEXT NOT NULL,
      event_key TEXT NOT NULL,
      request_digest TEXT NOT NULL,
      payload_digest TEXT NOT NULL,
      payload TEXT NOT NULL,
      ancestors_json TEXT NOT NULL CHECK (json_valid(ancestors_json)),
      received_at INTEGER NOT NULL,
      expires_at INTEGER NOT NULL,
      generation INTEGER NOT NULL CHECK (generation > 0),
      state TEXT NOT NULL CHECK (state IN ('PENDING', 'HELD', 'EXPIRED')),
      UNIQUE (bot_id, source_principal, event_key)
    )
  `;
  yield* sql`
    CREATE INDEX slp_bot_inbox_read ON slp_bot_inbox(bot_id, received_at, item_id)
  `;
  yield* sql`
    CREATE TABLE slp_automation_triggers (
      trigger_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      bot_id TEXT NOT NULL,
      stable_owner_id TEXT NOT NULL,
      operation_key TEXT NOT NULL,
      definition_digest TEXT NOT NULL,
      schedule_json TEXT NOT NULL CHECK (json_valid(schedule_json)),
      policy_json TEXT NOT NULL CHECK (json_valid(policy_json)),
      policy_revision INTEGER NOT NULL CHECK (policy_revision > 0),
      payload TEXT NOT NULL,
      version INTEGER NOT NULL CHECK (version > 0),
      generation INTEGER NOT NULL CHECK (generation > 0),
      schedule_revision INTEGER NOT NULL CHECK (schedule_revision > 0),
      state TEXT NOT NULL CHECK (state IN ('ENABLED', 'PAUSED')),
      UNIQUE (project_id, stable_owner_id, operation_key),
      FOREIGN KEY (project_id, bot_id) REFERENCES slp_bot_profiles(project_id, bot_id)
    )
  `;
  yield* sql`
    CREATE TABLE slp_automation_cursors (
      trigger_id TEXT PRIMARY KEY NOT NULL REFERENCES slp_automation_triggers(trigger_id),
      schedule_revision INTEGER NOT NULL CHECK (schedule_revision > 0),
      enumerated_through INTEGER NOT NULL,
      next_due_at INTEGER
    )
  `;
  yield* sql`
    CREATE INDEX slp_automation_due ON slp_automation_cursors(next_due_at)
  `;
  yield* sql`
    CREATE TABLE slp_automation_occurrences (
      occurrence_id TEXT PRIMARY KEY NOT NULL,
      trigger_id TEXT NOT NULL REFERENCES slp_automation_triggers(trigger_id),
      schedule_revision INTEGER NOT NULL CHECK (schedule_revision > 0),
      trigger_generation INTEGER NOT NULL CHECK (trigger_generation > 0),
      bot_generation INTEGER NOT NULL CHECK (bot_generation > 0),
      slot_key TEXT NOT NULL,
      due_at INTEGER NOT NULL,
      scheduled_at INTEGER,
      local_label TEXT,
      utc_offset TEXT,
      disposition TEXT NOT NULL CHECK (disposition IN ('NORMAL', 'SKIP_GAP', 'FIRST_FOLD_ONLY')),
      received_at INTEGER NOT NULL,
      expires_at INTEGER NOT NULL,
      state TEXT NOT NULL CHECK (state IN ('DUE', 'DELIVERED', 'SKIPPED', 'EXPIRED', 'CANCELLED')),
      first_at INTEGER,
      through_at INTEGER,
      coalesced_count INTEGER,
      inbox_id TEXT UNIQUE REFERENCES slp_bot_inbox(item_id),
      UNIQUE (trigger_id, schedule_revision, slot_key),
      UNIQUE (trigger_id, schedule_revision, scheduled_at),
      CHECK ((state = 'DELIVERED') = (inbox_id IS NOT NULL))
    )
  `;
  yield* sql`
    CREATE INDEX slp_automation_pending ON slp_automation_occurrences(due_at, occurrence_id)
    WHERE state = 'DUE'
  `;
});
