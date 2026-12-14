-- Dreaming Harness archive test only. Copyright (c) 2026 T3 Tools Inc., MIT (see LICENSE).
-- apps/server/src/persistence/Migrations/134_SlpRoleAuthority.ts
-- Commit 1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a, Git blob f9f24bfb610b84809009adea1726c6476d41d9d4.
CREATE TABLE slp_role_actors (
    actor_id TEXT PRIMARY KEY NOT NULL, project_id TEXT NOT NULL, mission_id TEXT NOT NULL,
    role TEXT NOT NULL, ordinal INTEGER NOT NULL CHECK (ordinal > 0), generation INTEGER NOT NULL,
    planned_operation_id TEXT REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    task_id TEXT, attempt_id TEXT, assignment_id TEXT, thread_id TEXT UNIQUE,
    provider_instance_id TEXT, provider_session_id TEXT, revoked INTEGER NOT NULL DEFAULT 0,
    UNIQUE(project_id, mission_id, role, ordinal),
    FOREIGN KEY (project_id, mission_id, role) REFERENCES slp_mission_prompt_pins
  );
