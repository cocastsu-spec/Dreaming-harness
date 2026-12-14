-- Dreaming Harness archive test only. Copyright (c) 2026 T3 Tools Inc., MIT (see LICENSE).
-- apps/server/src/persistence/Migrations/120_SlpCore.ts
-- Commit 1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a, Git blob e47c717f526c893dd0ff3ede6d69be6caa7411af.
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
  ;
