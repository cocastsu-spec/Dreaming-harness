-- Dreaming Harness archive test only. Copyright (c) 2026 T3 Tools Inc., MIT (see LICENSE).
-- apps/server/src/persistence/Migrations/122_SlpMissionReview.ts
-- Commit 1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a, Git blob 6aeb148b1a7163bcaa9c019acfd1ff4520c7e81c.
CREATE TABLE slp_mission_completions (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      operation_id TEXT NOT NULL UNIQUE REFERENCES slp_operations (operation_id) DEFERRABLE INITIALLY DEFERRED,
      completion_json TEXT NOT NULL CHECK (json_valid(completion_json)),
      manifest_json TEXT NOT NULL CHECK (json_valid(manifest_json)),
      PRIMARY KEY (project_id, mission_id),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  ;
