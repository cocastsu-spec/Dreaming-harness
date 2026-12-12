// @effect-diagnostics-next-line nodeBuiltinImport:off -- Copy the owned SQLite file after draining its writer.
import { backup, DatabaseSync } from "node:sqlite";
import * as Effect from "effect/Effect";

export const recordCount = (file: string) =>
  Effect.try({
    try: () => {
      const database = new DatabaseSync(file, { readOnly: true });
      try {
        const count = database.prepare("SELECT COUNT(*) AS count FROM records").get()?.count;
        if (typeof count !== "number") throw new Error("Invalid contribution record count");
        return count;
      } finally {
        database.close();
      }
    },
    catch: () => "BACKEND_UNAVAILABLE" as const,
  });

export const prepareRecords = (destination: string, version: number, source?: string) =>
  Effect.tryPromise({
    try: async () => {
      if (source !== undefined) {
        const original = new DatabaseSync(source, { readOnly: true });
        try {
          await backup(original, destination);
        } finally {
          original.close();
        }
      }

      const candidate = new DatabaseSync(destination);
      try {
        candidate.exec("PRAGMA synchronous = FULL; BEGIN IMMEDIATE");
        if (source === undefined) {
          candidate.exec("CREATE TABLE records (record_key TEXT PRIMARY KEY, text TEXT NOT NULL) STRICT");
        }
        if (version === 2) {
          candidate.exec("ALTER TABLE records ADD COLUMN created_schema INTEGER NOT NULL DEFAULT 1");
        }
        candidate.exec(version === 1 ? "PRAGMA user_version = 1" : "PRAGMA user_version = 2");
        candidate.exec("COMMIT");
      } finally {
        candidate.close();
      }
    },
    catch: () => "BACKEND_UNAVAILABLE" as const,
  });
