-- Dreaming Harness archive test only. Copyright (c) 2026 T3 Tools Inc., MIT (see LICENSE).
-- apps/server/src/persistence/Migrations/120_SlpCore.ts
-- Commit 1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a, Git blob e47c717f526c893dd0ff3ede6d69be6caa7411af.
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
  ;
