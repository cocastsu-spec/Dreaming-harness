-- Dreaming Harness archive test only. Copyright (c) 2026 T3 Tools Inc., MIT (see LICENSE).
-- apps/server/src/persistence/Migrations/120_SlpCore.ts
-- Commit 1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a, Git blob e47c717f526c893dd0ff3ede6d69be6caa7411af.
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
  ;
