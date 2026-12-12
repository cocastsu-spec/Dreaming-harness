import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_skill_packages (
      scope_key TEXT NOT NULL,
      project_id TEXT NOT NULL,
      environment_id TEXT NOT NULL,
      principal TEXT NOT NULL,
      package_digest TEXT NOT NULL,
      manifest_digest TEXT NOT NULL,
      manifest_json TEXT NOT NULL CHECK (json_valid(manifest_json)),
      source_ref TEXT NOT NULL,
      source_commit TEXT NOT NULL,
      license_ref TEXT NOT NULL,
      created_at INTEGER NOT NULL,
      PRIMARY KEY (scope_key, package_digest)
    )
  `;
});
