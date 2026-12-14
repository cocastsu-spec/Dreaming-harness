-- Dreaming Harness archive test only. Copyright (c) 2026 T3 Tools Inc., MIT (see LICENSE).
-- apps/server/src/persistence/Migrations/122_SlpMissionReview.ts
-- Commit 1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a, Git blob 6aeb148b1a7163bcaa9c019acfd1ff4520c7e81c.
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
  ;
