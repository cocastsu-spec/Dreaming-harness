import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  // Rebuild in the migration transaction under the original names. Children keep their FK targets.
  yield* sql`PRAGMA defer_foreign_keys=ON`;
  yield* sql`CREATE UNIQUE INDEX slp_role_actor_scope ON slp_role_actors(actor_id,project_id,mission_id)`;
  yield* sql`CREATE TABLE slp_runtime_bindings_135 (
    binding_id TEXT PRIMARY KEY NOT NULL,project_id TEXT NOT NULL,mission_id TEXT NOT NULL,
    assignment_id TEXT REFERENCES slp_assignments(assignment_id),environment_id TEXT NOT NULL,
    thread_id TEXT NOT NULL UNIQUE,generation INTEGER NOT NULL,grant_revision INTEGER NOT NULL,
    account_use_grant_ref TEXT NOT NULL,resource_lease_ref TEXT NOT NULL,native_run_id TEXT,
    revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1)),role_actor_id TEXT,
    FOREIGN KEY(role_actor_id,project_id,mission_id) REFERENCES slp_role_actors(actor_id,project_id,mission_id),
    CHECK(assignment_id IS NOT NULL OR role_actor_id IS NOT NULL),
    FOREIGN KEY(project_id,mission_id) REFERENCES slp_missions(project_id,mission_id)
  )`;
  yield* sql`INSERT INTO slp_runtime_bindings_135 SELECT *,NULL FROM slp_runtime_bindings`;
  yield* sql`DROP TABLE slp_runtime_bindings`;
  yield* sql`ALTER TABLE slp_runtime_bindings_135 RENAME TO slp_runtime_bindings`;
  yield* sql`CREATE UNIQUE INDEX slp_runtime_role_owner ON slp_runtime_bindings(binding_id,role_actor_id,project_id,mission_id,generation,environment_id)`;
  yield* sql`CREATE TABLE slp_resource_reservations_135 (
    lease_id TEXT PRIMARY KEY NOT NULL,allocation_id TEXT NOT NULL UNIQUE,project_id TEXT NOT NULL,mission_id TEXT NOT NULL,
    mission_generation INTEGER NOT NULL,environment_id TEXT NOT NULL,principal TEXT NOT NULL,operation_key TEXT NOT NULL,
    host_id TEXT NOT NULL REFERENCES slp_resource_hosts(host_id),host_epoch INTEGER NOT NULL,server_epoch TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('RESERVED','PROVISIONING','ACTIVE','DRAINING','QUARANTINED','RELEASED')),
    expiry INTEGER NOT NULL,lease_json TEXT NOT NULL CHECK(json_valid(lease_json)),binding_id TEXT UNIQUE,assignment_id TEXT,
    role_actor_id TEXT,
    FOREIGN KEY(role_actor_id,project_id,mission_id) REFERENCES slp_role_actors(actor_id,project_id,mission_id),
    CHECK((binding_id IS NULL)=(assignment_id IS NULL AND role_actor_id IS NULL)),
    CHECK(role_actor_id IS NULL OR principal=role_actor_id),
    FOREIGN KEY(binding_id,role_actor_id,project_id,mission_id,mission_generation,environment_id)
      REFERENCES slp_runtime_bindings(binding_id,role_actor_id,project_id,mission_id,generation,environment_id) DEFERRABLE INITIALLY DEFERRED,
    UNIQUE(principal,operation_key)
  )`;
  yield* sql`INSERT INTO slp_resource_reservations_135 SELECT *,NULL FROM slp_resource_reservations`;
  yield* sql`DROP TABLE slp_resource_reservations`;
  yield* sql`ALTER TABLE slp_resource_reservations_135 RENAME TO slp_resource_reservations`;
  yield* sql`CREATE INDEX slp_resource_held_mission ON slp_resource_reservations(project_id,mission_id,mission_generation)
    WHERE state<>'RELEASED'`;
  if ((yield* sql`PRAGMA foreign_key_check`).length)
    return yield* Effect.die("SLP binding migration did not preserve foreign keys");
  yield* sql`PRAGMA defer_foreign_keys=OFF`;

  yield* sql`CREATE UNIQUE INDEX slp_runtime_binding_scope ON slp_runtime_bindings(binding_id,project_id,mission_id,generation,thread_id)`;
  yield* sql`CREATE TABLE slp_turn_slots (
    project_id TEXT NOT NULL,mission_id TEXT NOT NULL,generation INTEGER NOT NULL,actor_id TEXT NOT NULL REFERENCES slp_role_actors(actor_id),
    thread_id TEXT NOT NULL,message_id TEXT NOT NULL,run_id TEXT NOT NULL UNIQUE,mcp_session_id TEXT NOT NULL,
    provider_session_id TEXT NOT NULL,provider_instance_id TEXT NOT NULL,binding_id TEXT NOT NULL REFERENCES slp_runtime_bindings(binding_id),
    state TEXT NOT NULL CHECK(state IN ('ENQUEUING','ENQUEUED','RELEASED')),updated_at INTEGER NOT NULL,
    PRIMARY KEY(thread_id,message_id),FOREIGN KEY(project_id,mission_id) REFERENCES slp_missions,
    FOREIGN KEY(actor_id,project_id,mission_id) REFERENCES slp_role_actors(actor_id,project_id,mission_id),
    FOREIGN KEY(binding_id,project_id,mission_id,generation,thread_id) REFERENCES slp_runtime_bindings(binding_id,project_id,mission_id,generation,thread_id)
  )`;
  yield* sql`CREATE INDEX slp_turns_held ON slp_turn_slots(project_id,mission_id,generation) WHERE state<>'RELEASED'`;
  yield* sql`CREATE UNIQUE INDEX slp_turn_response_target ON slp_turn_slots(run_id,thread_id,provider_session_id,provider_instance_id,generation)`;
  yield* sql`CREATE TABLE slp_runtime_response_permits (
    thread_id TEXT NOT NULL,request_id TEXT NOT NULL,run_id TEXT NOT NULL,
    provider_session_id TEXT NOT NULL,provider_instance_id TEXT NOT NULL,generation INTEGER NOT NULL,
    response_digest TEXT NOT NULL,command_id TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('PLANNED','ENQUEUING','ENQUEUED')),
    updated_at INTEGER NOT NULL,PRIMARY KEY(thread_id,request_id),
    FOREIGN KEY(run_id,thread_id,provider_session_id,provider_instance_id,generation)
      REFERENCES slp_turn_slots(run_id,thread_id,provider_session_id,provider_instance_id,generation)
  )`;
  yield* sql`CREATE TABLE slp_integration_plans(
    project_id TEXT NOT NULL,mission_id TEXT NOT NULL,task_id TEXT NOT NULL,attempt_id TEXT NOT NULL,
    engineer_id TEXT NOT NULL REFERENCES slp_role_actors(actor_id),operation_id TEXT NOT NULL UNIQUE REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    accepted_heads_json TEXT NOT NULL CHECK(json_valid(accepted_heads_json)),PRIMARY KEY(project_id,mission_id),
    FOREIGN KEY(project_id,mission_id) REFERENCES slp_missions
  )`;
  yield* sql`CREATE TABLE slp_integration_results(
    project_id TEXT NOT NULL,mission_id TEXT NOT NULL,result_json TEXT NOT NULL CHECK(json_valid(result_json)),
    PRIMARY KEY(project_id,mission_id),FOREIGN KEY(project_id,mission_id) REFERENCES slp_mission_completions
  )`;
});
