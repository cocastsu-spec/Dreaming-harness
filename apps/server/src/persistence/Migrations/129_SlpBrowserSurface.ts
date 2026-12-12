import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`
    CREATE TABLE slp_browser_surfaces (
      allocation_id TEXT PRIMARY KEY NOT NULL REFERENCES slp_resource_reservations (allocation_id),
      binding_id TEXT UNIQUE NOT NULL REFERENCES slp_runtime_bindings (binding_id),
      host_id TEXT NOT NULL,
      storage_root_key TEXT NOT NULL,
      tab_id TEXT UNIQUE,
      target_nonce TEXT UNIQUE,
      web_contents_id INTEGER,
      generation INTEGER NOT NULL CHECK (generation >= 0),
      human_session_id TEXT,
      CHECK ((tab_id IS NULL) = (target_nonce IS NULL)),
      CHECK (target_nonce IS NOT NULL OR web_contents_id IS NULL),
      UNIQUE (host_id, storage_root_key)
    )
  `;
});
