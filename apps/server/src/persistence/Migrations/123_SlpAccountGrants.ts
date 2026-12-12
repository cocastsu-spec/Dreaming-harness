import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_account_policies (
      project_id TEXT NOT NULL,
      environment_id TEXT NOT NULL,
      revision INTEGER NOT NULL CHECK (revision > 0),
      policy_json TEXT NOT NULL CHECK (json_valid(policy_json)),
      PRIMARY KEY (project_id, environment_id)
    )
  `;
  yield* sql`
    CREATE TABLE slp_account_grants (
      grant_id TEXT PRIMARY KEY NOT NULL,
      project_id TEXT NOT NULL,
      mission_id TEXT NOT NULL,
      environment_id TEXT NOT NULL,
      generation INTEGER NOT NULL CHECK (generation >= 0),
      principal TEXT NOT NULL,
      account_id TEXT NOT NULL,
      policy_revision INTEGER NOT NULL CHECK (policy_revision > 0),
      expires_at INTEGER NOT NULL,
      revoked_at INTEGER,
      grant_json TEXT NOT NULL CHECK (json_valid(grant_json)),
      FOREIGN KEY (project_id, mission_id) REFERENCES slp_missions (project_id, mission_id),
      FOREIGN KEY (project_id, environment_id) REFERENCES slp_account_policies (project_id, environment_id)
    )
  `;
});
