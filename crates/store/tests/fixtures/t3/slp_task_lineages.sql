-- Dreaming Harness archive test only. Copyright (c) 2026 T3 Tools Inc., MIT (see LICENSE).
-- apps/server/src/persistence/Migrations/134_SlpRoleAuthority.ts
-- Commit 1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a, Git blob f9f24bfb610b84809009adea1726c6476d41d9d4.
CREATE TABLE slp_task_lineages (
    task_lineage_id TEXT PRIMARY KEY NOT NULL, project_id TEXT NOT NULL, mission_id TEXT NOT NULL, task_id TEXT NOT NULL,
    review_rounds INTEGER NOT NULL DEFAULT 0 CHECK (review_rounds BETWEEN 0 AND 6),
    UNIQUE(project_id, mission_id, task_id), FOREIGN KEY(project_id, mission_id) REFERENCES slp_missions
  );
