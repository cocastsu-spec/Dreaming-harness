import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`
    CREATE TABLE slp_mission_graphs (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      graph_version INTEGER NOT NULL CHECK (graph_version > 0),
      operation_id TEXT NOT NULL UNIQUE REFERENCES slp_operations (operation_id) DEFERRABLE INITIALLY DEFERRED,
      graph_json TEXT NOT NULL CHECK (json_valid(graph_json)),
      PRIMARY KEY (project_id, mission_id, graph_version),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  `;
  yield* sql`
    CREATE TABLE slp_mission_review_attempts (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      task_id TEXT NOT NULL,
      attempt_id TEXT NOT NULL,
      previous_attempt_id TEXT,
      graph_version INTEGER NOT NULL,
      base_commit TEXT NOT NULL,
      contract_version INTEGER NOT NULL,
      criterion_version INTEGER NOT NULL,
      assignment_id TEXT NOT NULL REFERENCES slp_assignments (assignment_id),
      engineer_id TEXT NOT NULL,
      workspace_ref TEXT NOT NULL,
      dependencies_json TEXT NOT NULL CHECK (json_valid(dependencies_json)),
      revision_json TEXT CHECK (json_valid(revision_json)),
      handback_json TEXT CHECK (json_valid(handback_json)),
      artifact_patch BLOB,
      review_id TEXT UNIQUE REFERENCES slp_operations (operation_id) DEFERRABLE INITIALLY DEFERRED,
      reviewer_id TEXT,
      review_request_json TEXT CHECK (json_valid(review_request_json)),
      review_decision_json TEXT CHECK (json_valid(review_decision_json)),
      acceptance_json TEXT CHECK (json_valid(acceptance_json)),
      PRIMARY KEY (project_id, mission_id, task_id, attempt_id),
      FOREIGN KEY (project_id, mission_id, task_id, attempt_id)
        REFERENCES slp_attempts (project_id, mission_id, task_id, attempt_id),
      FOREIGN KEY (project_id, mission_id, task_id, previous_attempt_id)
        REFERENCES slp_mission_review_attempts (project_id, mission_id, task_id, attempt_id),
      FOREIGN KEY (project_id, mission_id, graph_version)
        REFERENCES slp_mission_graphs (project_id, mission_id, graph_version)
    )
  `;
  yield* sql`
    CREATE TABLE slp_mission_completions (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      operation_id TEXT NOT NULL UNIQUE REFERENCES slp_operations (operation_id) DEFERRABLE INITIALLY DEFERRED,
      completion_json TEXT NOT NULL CHECK (json_valid(completion_json)),
      manifest_json TEXT NOT NULL CHECK (json_valid(manifest_json)),
      PRIMARY KEY (project_id, mission_id),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  `;
  yield* sql`
    CREATE TABLE slp_mission_proofs (
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      generation INTEGER NOT NULL,
      proof_id TEXT NOT NULL,
      publisher_id TEXT NOT NULL,
      bundle_digest TEXT NOT NULL,
      subject_json TEXT NOT NULL CHECK (json_valid(subject_json)),
      bundle_bytes BLOB NOT NULL,
      PRIMARY KEY (project_id, mission_id, proof_id),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id)
    )
  `;
});
