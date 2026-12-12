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
  // Legacy bindings name the Engineer through their assignment. New bindings can name the role directly.
  yield* sql`CREATE VIEW slp_binding_slot_owners AS
    SELECT b.binding_id,b.project_id,b.mission_id,b.generation,b.thread_id,b.assignment_id,a.actor_id
    FROM slp_runtime_bindings b
    LEFT JOIN slp_assignments w ON w.assignment_id=b.assignment_id AND w.project_id=b.project_id
      AND w.mission_id=b.mission_id AND w.generation=b.generation
    JOIN slp_role_actors a ON a.actor_id=COALESCE(b.role_actor_id,w.engineer_id)
      AND a.project_id=b.project_id AND a.mission_id=b.mission_id
    WHERE (b.assignment_id IS NULL OR w.assignment_id IS NOT NULL)
      AND (b.role_actor_id IS NOT NULL OR a.role='Engineer')
      AND (a.role<>'Engineer' OR (w.assignment_id IS NOT NULL AND w.engineer_id=a.actor_id))
  `;
  yield* sql`CREATE TRIGGER slp_slot_owner_insert BEFORE INSERT ON slp_turn_slots
    WHEN NOT EXISTS(SELECT 1 FROM slp_binding_slot_owners o WHERE o.binding_id=NEW.binding_id AND o.actor_id=NEW.actor_id
      AND o.project_id=NEW.project_id AND o.mission_id=NEW.mission_id AND o.generation=NEW.generation AND o.thread_id=NEW.thread_id)
    BEGIN SELECT RAISE(ABORT,'Invalid native slot owner'); END`;
  yield* sql`CREATE TRIGGER slp_slot_target_immutable BEFORE UPDATE OF actor_id,binding_id,thread_id,run_id,project_id,mission_id,generation,
    message_id,mcp_session_id,provider_session_id,provider_instance_id ON slp_turn_slots
    WHEN NEW.actor_id<>OLD.actor_id OR NEW.binding_id<>OLD.binding_id OR NEW.thread_id<>OLD.thread_id OR NEW.run_id<>OLD.run_id
      OR NEW.project_id<>OLD.project_id OR NEW.mission_id<>OLD.mission_id OR NEW.generation<>OLD.generation
      OR NEW.message_id<>OLD.message_id OR NEW.mcp_session_id<>OLD.mcp_session_id OR NEW.provider_session_id<>OLD.provider_session_id
      OR NEW.provider_instance_id<>OLD.provider_instance_id
    BEGIN SELECT RAISE(ABORT,'Native slot target is immutable'); END`;
  yield* sql`CREATE TRIGGER slp_slot_binding_immutable BEFORE UPDATE OF assignment_id,role_actor_id ON slp_runtime_bindings
    WHEN (NEW.assignment_id IS NOT OLD.assignment_id OR NEW.role_actor_id IS NOT OLD.role_actor_id)
      AND EXISTS(SELECT 1 FROM slp_turn_slots WHERE binding_id=OLD.binding_id)
    BEGIN SELECT RAISE(ABORT,'Native slot binding owner is immutable'); END`;
  yield* sql`CREATE TRIGGER slp_slot_assignment_immutable BEFORE UPDATE OF engineer_id,project_id,mission_id,generation,task_id ON slp_assignments
    WHEN (NEW.engineer_id<>OLD.engineer_id OR NEW.project_id<>OLD.project_id OR NEW.mission_id<>OLD.mission_id
      OR NEW.generation<>OLD.generation OR NEW.task_id<>OLD.task_id) AND EXISTS(
      SELECT 1 FROM slp_turn_slots s JOIN slp_runtime_bindings b USING(binding_id) WHERE b.assignment_id=OLD.assignment_id)
    BEGIN SELECT RAISE(ABORT,'Native slot assignment owner is immutable'); END`;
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
  yield* sql`CREATE UNIQUE INDEX slp_integration_lineage_scope ON slp_task_lineages(task_lineage_id,project_id,mission_id,task_id)`;
  // Historical admission proof uses immutable intent, T3 receipt, enqueue and native execution identities.
  yield* sql`CREATE VIEW slp_completed_native_intents AS
    SELECT i.*,s.actor_id AS actor_id,n.ordinal AS run_ordinal,s.provider_session_id AS slot_session,pt.provider_session_id AS current_session,
      json_extract(pt.payload_json,'$.nativeThreadRef.nativeId') AS native_thread,
      json_extract(t.payload_json,'$.branch') AS branch,json_extract(t.payload_json,'$.worktreePath') AS worktree
    FROM slp_dispatch_intents i JOIN slp_message_permits permit ON permit.intent_id=i.intent_id AND permit.binding_id=i.binding_id
      AND permit.message_id=i.message_id AND permit.thread_id=i.thread_id AND permit.enqueue_state='ENQUEUED'
    JOIN orchestration_command_receipts cr ON cr.command_id=i.native_receipt_ref AND cr.aggregate_kind='thread'
      AND cr.aggregate_id=i.thread_id AND cr.status='accepted'
      AND ((i.action='start' AND cr.command_type='thread.create' AND cr.command_id=i.command_id)
        OR (cr.command_type='message.dispatch' AND cr.command_id=COALESCE(i.related_command_id,i.command_id)))
    JOIN slp_turn_slots s ON s.run_id=i.native_run_id AND s.thread_id=i.thread_id AND s.binding_id=i.binding_id
      AND s.message_id=i.message_id AND s.generation=i.generation AND s.state='RELEASED'
    JOIN slp_role_launches l ON l.run_id=s.run_id AND l.actor_id=s.actor_id AND l.thread_id=s.thread_id AND l.generation=s.generation
      AND l.provider_session_id=s.mcp_session_id AND l.planned_operation_id=i.operation_id
    JOIN orchestration_v2_projection_threads t ON t.thread_id=i.thread_id AND t.project_id=i.project_id AND t.provider_instance_id=s.provider_instance_id
      AND t.archived_at IS NULL AND t.deleted_at IS NULL
    JOIN orchestration_v2_projection_provider_sessions session ON session.provider_session_id=s.provider_session_id
      AND session.thread_id=i.thread_id AND session.provider_instance_id=s.provider_instance_id
    JOIN orchestration_v2_projection_runs n ON n.run_id=s.run_id AND n.thread_id=s.thread_id AND n.provider_instance_id=s.provider_instance_id
      AND n.status='completed' AND n.completed_at IS NOT NULL AND json_extract(n.payload_json,'$.userMessageId')=i.message_id
    JOIN orchestration_v2_projection_messages msg ON msg.message_id=i.message_id AND msg.run_id=n.run_id AND msg.thread_id=i.thread_id
      AND msg.role='user' AND msg.streaming=0
    JOIN orchestration_v2_projection_run_attempts a ON a.run_id=n.run_id AND a.thread_id=n.thread_id AND a.status='completed'
      AND a.attempt_id=json_extract(n.payload_json,'$.activeAttemptId') AND a.provider_instance_id=n.provider_instance_id AND a.provider_thread_id=n.provider_thread_id
    JOIN orchestration_v2_projection_provider_turns turn ON turn.run_attempt_id=a.attempt_id AND turn.thread_id=i.thread_id
      AND turn.provider_thread_id=a.provider_thread_id AND (a.provider_turn_id IS NULL OR a.provider_turn_id=turn.provider_turn_id)
      AND turn.status='completed' AND turn.completed_at IS NOT NULL AND json_extract(turn.payload_json,'$.runAttemptId')=a.attempt_id
      AND json_extract(turn.payload_json,'$.nativeTurnRef.strength')='strong'
      AND length(json_extract(turn.payload_json,'$.nativeTurnRef.nativeId'))>0
    JOIN orchestration_v2_projection_provider_threads pt ON pt.provider_thread_id=a.provider_thread_id AND pt.thread_id=i.thread_id
      AND pt.provider_instance_id=s.provider_instance_id AND json_extract(pt.payload_json,'$.nativeThreadRef.strength')='strong'
      AND pt.provider_thread_id=t.active_provider_thread_id AND length(json_extract(pt.payload_json,'$.nativeThreadRef.nativeId'))>0
      AND (json_type(turn.payload_json,'$.nativeThreadRef') IS NULL OR (json_extract(turn.payload_json,'$.nativeThreadRef.strength')='strong'
        AND json_extract(turn.payload_json,'$.nativeThreadRef.nativeId')=json_extract(pt.payload_json,'$.nativeThreadRef.nativeId')))
    WHERE i.state='ACCEPTED' AND i.action IN ('start','continue')
  `;
  yield* sql`CREATE TABLE slp_integration_plans(
    project_id TEXT NOT NULL,mission_id TEXT NOT NULL,task_id TEXT NOT NULL,attempt_id TEXT NOT NULL,
    engineer_id TEXT NOT NULL REFERENCES slp_role_actors(actor_id),operation_id TEXT NOT NULL UNIQUE REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    task_lineage_id TEXT NOT NULL,source_graph_version INTEGER NOT NULL,generation INTEGER NOT NULL,
    accepted_heads_json TEXT NOT NULL CHECK(json_valid(accepted_heads_json)),PRIMARY KEY(project_id,mission_id),
    FOREIGN KEY(task_lineage_id,project_id,mission_id,task_id) REFERENCES slp_task_lineages(task_lineage_id,project_id,mission_id,task_id),
    FOREIGN KEY(project_id,mission_id,source_graph_version) REFERENCES slp_mission_graphs(project_id,mission_id,graph_version),
    FOREIGN KEY(project_id,mission_id) REFERENCES slp_missions
  )`;
  yield* sql`CREATE UNIQUE INDEX slp_completion_operation ON slp_mission_completions(project_id,mission_id,operation_id)`;
  yield* sql`CREATE TABLE slp_integration_results(
    project_id TEXT NOT NULL,mission_id TEXT NOT NULL,result_json TEXT NOT NULL CHECK(json_valid(result_json)),
    operation_id TEXT NOT NULL UNIQUE,git_receipt_json TEXT NOT NULL CHECK(json_valid(git_receipt_json)
      AND json_extract(git_receipt_json,'$.operationId') IS operation_id
      AND json_extract(git_receipt_json,'$.projectId') IS project_id AND json_extract(git_receipt_json,'$.missionId') IS mission_id
      AND json_type(git_receipt_json,'$.git.head') IS 'text'
      AND json_extract(git_receipt_json,'$.git.head') IS json_extract(result_json,'$.commit')
      AND json_extract(git_receipt_json,'$.git.branchRef') IS ('refs/heads/'||json_extract(result_json,'$.branch'))
      AND json_extract(git_receipt_json,'$.artifactDigest') IS json_extract(result_json,'$.artifactDigest')
      AND json_extract(git_receipt_json,'$.taskId') IS json_extract(result_json,'$.taskId')
      AND json_extract(git_receipt_json,'$.attemptId') IS json_extract(result_json,'$.attemptId')),
    PRIMARY KEY(project_id,mission_id),
    FOREIGN KEY(project_id,mission_id,operation_id) REFERENCES slp_mission_completions(project_id,mission_id,operation_id)
  )`;
});
