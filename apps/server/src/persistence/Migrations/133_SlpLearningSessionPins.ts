import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`
    CREATE TABLE slp_skill_alias_revisions (
      scope_key TEXT NOT NULL,
      alias TEXT NOT NULL,
      revision INTEGER NOT NULL CHECK (revision > 0),
      package_digest TEXT NOT NULL,
      manifest_digest TEXT NOT NULL,
      source_use_digest TEXT NOT NULL,
      parent_digest TEXT,
      kind TEXT NOT NULL CHECK (kind IN ('seed', 'promote', 'rollback')),
      proposal_id TEXT,
      evaluation_id TEXT,
      plan_digest TEXT,
      evidence_digest TEXT,
      rollback_revision INTEGER,
      created_at INTEGER NOT NULL,
      PRIMARY KEY (scope_key, alias, revision),
      FOREIGN KEY (scope_key, package_digest)
        REFERENCES slp_skill_packages (scope_key, package_digest),
      FOREIGN KEY (scope_key, alias, rollback_revision)
        REFERENCES slp_skill_alias_revisions (scope_key, alias, revision)
    ) WITHOUT ROWID
  `;
  yield* sql`
    CREATE TABLE slp_skill_alias_operations (
      project_id TEXT NOT NULL,
      environment_id TEXT NOT NULL,
      stable_owner_id TEXT NOT NULL,
      operation_key TEXT NOT NULL,
      request_digest TEXT NOT NULL,
      scope_key TEXT NOT NULL,
      alias TEXT NOT NULL,
      revision INTEGER NOT NULL,
      PRIMARY KEY (project_id, stable_owner_id, operation_key),
      FOREIGN KEY (scope_key, alias, revision)
        REFERENCES slp_skill_alias_revisions (scope_key, alias, revision)
    ) WITHOUT ROWID
  `;
  yield* sql`
    CREATE TABLE slp_skill_binding_pins (
      binding_id TEXT PRIMARY KEY REFERENCES slp_runtime_bindings (binding_id),
      generation INTEGER NOT NULL,
      scope_key TEXT NOT NULL,
      alias TEXT NOT NULL,
      revision INTEGER NOT NULL,
      resolved_at INTEGER NOT NULL,
      FOREIGN KEY (scope_key, alias, revision)
        REFERENCES slp_skill_alias_revisions (scope_key, alias, revision)
    ) WITHOUT ROWID
  `;
});
