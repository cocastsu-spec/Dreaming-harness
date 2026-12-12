import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_learning_jobs (
      job_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      packet_json TEXT NOT NULL CHECK (json_valid(packet_json)),
      packet_digest TEXT NOT NULL,
      state TEXT NOT NULL CHECK (state IN (
        'QUEUED', 'CURATING', 'PROPOSED', 'EVALUATING', 'NEEDS_EVIDENCE',
        'AWAITING_DECISION', 'REJECTED', 'STOPPED'
      )),
      curator_principal TEXT,
      curator_claim_json TEXT CHECK (curator_claim_json IS NULL OR json_valid(curator_claim_json)),
      curator_claim_digest TEXT,
      proposal_id TEXT UNIQUE,
      candidate_json TEXT CHECK (candidate_json IS NULL OR json_valid(candidate_json)),
      candidate_metadata_digest TEXT,
      plan_json TEXT CHECK (plan_json IS NULL OR json_valid(plan_json)),
      plan_digest TEXT,
      result_json TEXT CHECK (result_json IS NULL OR json_valid(result_json)),
      result_digest TEXT,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL
    )
  `;
  yield* sql`
    CREATE TABLE slp_learning_operations (
      project_id TEXT NOT NULL,
      stable_owner_id TEXT NOT NULL,
      operation_key TEXT NOT NULL,
      request_digest TEXT NOT NULL,
      job_id TEXT NOT NULL REFERENCES slp_learning_jobs (job_id),
      PRIMARY KEY (project_id, stable_owner_id, operation_key)
    ) WITHOUT ROWID
  `;
  yield* sql`
    CREATE TABLE slp_learning_source_uses (
      project_id TEXT NOT NULL,
      source_id TEXT NOT NULL,
      source_version INTEGER NOT NULL,
      job_id TEXT NOT NULL REFERENCES slp_learning_jobs (job_id),
      PRIMARY KEY (project_id, source_id, source_version, job_id)
    ) WITHOUT ROWID
  `;
});
