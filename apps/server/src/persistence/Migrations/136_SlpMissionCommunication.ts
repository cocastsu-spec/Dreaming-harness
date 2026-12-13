import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`CREATE TABLE slp_role_inbox (
    message_id TEXT PRIMARY KEY REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    project_id TEXT NOT NULL, mission_id TEXT NOT NULL, generation INTEGER NOT NULL,
    task_id TEXT, attempt_id TEXT, sender_id TEXT NOT NULL, recipient_id TEXT NOT NULL,
    text TEXT NOT NULL, digest TEXT NOT NULL, created_at INTEGER NOT NULL,
    FOREIGN KEY(project_id,mission_id) REFERENCES slp_missions,
    FOREIGN KEY(project_id,mission_id,task_id,attempt_id) REFERENCES slp_attempts,
    CHECK((task_id IS NULL)=(attempt_id IS NULL))
  )`;
  yield* sql`CREATE INDEX slp_inbox_recipient ON slp_role_inbox(project_id,mission_id,generation,recipient_id,created_at)`;
  yield* sql`CREATE TABLE slp_supervisor_incidents (
    operation_id TEXT PRIMARY KEY REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    project_id TEXT NOT NULL, mission_id TEXT NOT NULL, generation INTEGER NOT NULL,
    task_id TEXT, attempt_id TEXT, occurrence_key TEXT NOT NULL, reason TEXT NOT NULL,
    evidence_json TEXT NOT NULL CHECK(json_valid(evidence_json)), automatic INTEGER NOT NULL CHECK(automatic IN (0,1)),
    state TEXT NOT NULL CHECK(state IN ('OPEN','WAITING_FOR_CAPACITY','NEEDS_OPERATOR','RESOLVED')),
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
    recommendation_id TEXT REFERENCES slp_role_inbox(message_id),
    decision_id TEXT REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(project_id,mission_id) REFERENCES slp_missions,
    FOREIGN KEY(project_id,mission_id,task_id,attempt_id) REFERENCES slp_attempts,
    CHECK((task_id IS NULL)=(attempt_id IS NULL))
  )`;
  yield* sql`CREATE UNIQUE INDEX slp_open_incident ON slp_supervisor_incidents(
    project_id,mission_id,generation,occurrence_key) WHERE state<>'RESOLVED'`;
  // An inbox send can commit before the recipient has a native thread or a free turn.
  yield* sql`CREATE TABLE slp_role_work (
    operation_id TEXT PRIMARY KEY REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    project_id TEXT NOT NULL, mission_id TEXT NOT NULL, generation INTEGER NOT NULL,
    actor_id TEXT NOT NULL, task_id TEXT, attempt_id TEXT, assignment_id TEXT,
    recipient_operation_id TEXT REFERENCES slp_operations(operation_id) DEFERRABLE INITIALLY DEFERRED,
    kind TEXT NOT NULL CHECK(kind IN ('lead','message','supervisor','review','handback','decision')),
    created_at INTEGER NOT NULL, due_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
    waiting TEXT, cancelled INTEGER NOT NULL DEFAULT 0 CHECK(cancelled IN (0,1)),
    intent_id TEXT UNIQUE REFERENCES slp_dispatch_intents(intent_id),
    FOREIGN KEY(actor_id,project_id,mission_id) REFERENCES slp_role_actors(actor_id,project_id,mission_id),
    FOREIGN KEY(project_id,mission_id,task_id,attempt_id) REFERENCES slp_attempts,
    CHECK((task_id IS NULL)=(attempt_id IS NULL))
  )`;
  yield* sql`CREATE INDEX slp_role_work_due ON slp_role_work(due_at,created_at) WHERE cancelled=0 AND intent_id IS NULL`;
  yield* sql`CREATE VIEW slp_role_message_delivery AS
    SELECT m.message_id, i.native_receipt_ref AS receipt, i.native_run_id AS run_id
    FROM slp_role_inbox m JOIN slp_role_work w ON w.operation_id=m.message_id
      AND w.project_id=m.project_id AND w.mission_id=m.mission_id AND w.generation=m.generation AND w.actor_id=m.recipient_id
    JOIN slp_dispatch_intents i ON i.intent_id=w.intent_id AND i.operation_id=w.operation_id AND i.action='continue'
      AND i.state='ACCEPTED' AND i.project_id=w.project_id AND i.mission_id=w.mission_id AND i.generation=w.generation
    JOIN slp_message_permits p ON p.intent_id=i.intent_id AND p.binding_id=i.binding_id AND p.thread_id=i.thread_id
      AND p.message_id=i.message_id AND p.enqueue_state='ENQUEUED'
    JOIN slp_turn_slots s ON s.run_id=i.native_run_id AND s.thread_id=i.thread_id AND s.binding_id=i.binding_id
      AND s.message_id=i.message_id AND s.actor_id=w.actor_id AND s.generation=w.generation AND s.state IN ('ENQUEUED','RELEASED')
    JOIN slp_role_launches l ON l.run_id=s.run_id AND l.actor_id=s.actor_id AND l.thread_id=s.thread_id
      AND l.generation=s.generation AND l.provider_session_id=s.mcp_session_id
    JOIN orchestration_command_receipts r ON r.command_id=i.native_receipt_ref AND r.command_id=i.command_id
      AND r.aggregate_kind='thread' AND r.aggregate_id=i.thread_id AND r.command_type='message.dispatch' AND r.status='accepted'
    JOIN orchestration_v2_projection_runs run ON run.run_id=s.run_id AND run.thread_id=i.thread_id
      AND run.provider_instance_id=s.provider_instance_id AND json_extract(run.payload_json,'$.userMessageId')=i.message_id
    JOIN orchestration_v2_projection_messages n ON n.message_id=i.message_id AND n.thread_id=i.thread_id AND n.run_id=s.run_id
      AND n.role='user' AND n.streaming=0 AND json_extract(n.payload_json,'$.text')=json_extract(i.frozen_json,'$.input.prompt')
    WHERE CASE WHEN json_valid(json_extract(n.payload_json,'$.text')) THEN
      json_extract(n.payload_json,'$.text') IS NOT NULL
      AND json_extract(json_extract(n.payload_json,'$.text'),'$.message.messageId')=m.message_id
      AND json_extract(json_extract(n.payload_json,'$.text'),'$.message.text')=m.text
      AND json_extract(json_extract(n.payload_json,'$.text'),'$.message.digest')=m.digest
      AND json_extract(json_extract(n.payload_json,'$.text'),'$.message.recipientId')=m.recipient_id
      AND json_extract(json_extract(n.payload_json,'$.text'),'$.message.senderId')=m.sender_id END`;
});
