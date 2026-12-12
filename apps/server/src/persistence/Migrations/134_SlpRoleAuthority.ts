import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`CREATE TABLE slp_project_operators (
    project_id TEXT NOT NULL, principal_id TEXT NOT NULL, bootstrapped INTEGER NOT NULL CHECK(bootstrapped IN (0,1)),
    PRIMARY KEY (project_id, principal_id)
  )`;
  yield* sql`CREATE TABLE slp_role_prompts (
    project_id TEXT NOT NULL, role TEXT NOT NULL CHECK (role IN ('Lead','Engineer','Reviewer','Supervisor')),
    version INTEGER NOT NULL CHECK (version > 0), instruction TEXT NOT NULL,
    digest TEXT NOT NULL, editor_id TEXT, operation_key TEXT, expected_version INTEGER,
    PRIMARY KEY (project_id, role, version), UNIQUE (project_id, editor_id, operation_key)
  )`;
  yield* sql`CREATE TABLE slp_mission_prompt_pins (
    project_id TEXT NOT NULL, mission_id TEXT NOT NULL, role TEXT NOT NULL, version INTEGER NOT NULL,
    PRIMARY KEY (project_id, mission_id, role),
    FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions,
    FOREIGN KEY (project_id, role, version) REFERENCES slp_role_prompts
  )`;
  yield* sql`CREATE TABLE slp_mission_start_plans (
    project_id TEXT NOT NULL, mission_id TEXT NOT NULL, operation_id TEXT NOT NULL UNIQUE,
    protocol_version INTEGER NOT NULL DEFAULT 1 CHECK(protocol_version=1),
    environment_id TEXT, requested_profile_id TEXT, policy_revision INTEGER, policy_json TEXT CHECK(json_valid(policy_json)),
    execution_owner INTEGER NOT NULL DEFAULT 0 CHECK(execution_owner IN (0,1)),
    PRIMARY KEY(project_id,mission_id), FOREIGN KEY(project_id,mission_id) REFERENCES slp_missions,
    FOREIGN KEY(operation_id) REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED
  )`;
  yield* sql`CREATE UNIQUE INDEX slp_single_execution_owner ON slp_mission_start_plans(execution_owner)
    WHERE execution_owner=1`;
  yield* sql`CREATE TABLE slp_role_actors (
    actor_id TEXT PRIMARY KEY NOT NULL, project_id TEXT NOT NULL, mission_id TEXT NOT NULL,
    role TEXT NOT NULL, ordinal INTEGER NOT NULL CHECK (ordinal > 0), generation INTEGER NOT NULL,
    planned_operation_id TEXT REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    task_id TEXT, attempt_id TEXT, assignment_id TEXT, thread_id TEXT UNIQUE,
    provider_instance_id TEXT, provider_session_id TEXT, revoked INTEGER NOT NULL DEFAULT 0,
    UNIQUE(project_id, mission_id, role, ordinal),
    FOREIGN KEY (project_id, mission_id, role) REFERENCES slp_mission_prompt_pins
  )`;
  yield* sql`CREATE TABLE slp_role_launches (
    actor_id TEXT NOT NULL REFERENCES slp_role_actors, run_id TEXT NOT NULL, thread_id TEXT NOT NULL,
    generation INTEGER NOT NULL, version INTEGER NOT NULL, digest TEXT NOT NULL, injection_mode TEXT NOT NULL,
    planned_operation_id TEXT NOT NULL REFERENCES slp_operations(operation_id), provider_session_id TEXT NOT NULL,
    PRIMARY KEY(actor_id, run_id)
  )`;
  yield* sql`CREATE INDEX slp_role_launch_thread ON slp_role_launches(thread_id)`;
  yield* sql`CREATE TABLE slp_task_lineages (
    task_lineage_id TEXT PRIMARY KEY NOT NULL, project_id TEXT NOT NULL, mission_id TEXT NOT NULL, task_id TEXT NOT NULL,
    review_rounds INTEGER NOT NULL DEFAULT 0 CHECK (review_rounds BETWEEN 0 AND 6),
    UNIQUE(project_id, mission_id, task_id), FOREIGN KEY(project_id, mission_id) REFERENCES slp_missions
  )`;
});
