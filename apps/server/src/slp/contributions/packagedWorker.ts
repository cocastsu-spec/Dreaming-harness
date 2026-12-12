// @effect-diagnostics nodeBuiltinImport:off -- The packaged stdio worker is its own Node process.
import { existsSync } from "node:fs";
import { isAbsolute } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";

export function runPackagedWorker(input: {
  readonly kind: "storage" | "records";
  readonly file: string;
  readonly version: number;
  readonly schemas: Readonly<Record<string, unknown>>;
}) {
  const { kind, file, version, schemas } = input;
  if (kind === "records" && (!isAbsolute(file) || !/[\\/][a-f0-9-]{36}\.sqlite$/.test(file) || !existsSync(file))) {
    throw new Error("The packaged record store generation is missing");
  }
  const database = new DatabaseSync(kind === "storage" ? ":memory:" : file);
  database.exec("PRAGMA busy_timeout = 3500");
  const valid = database.prepare("PRAGMA quick_check").get()?.quick_check === "ok";
  if (!valid || (kind === "records" &&
    (database.prepare("PRAGMA user_version").get()?.user_version !== version ||
      !database.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='records'").get())
  )) {
    database.close();
    throw new Error("The packaged record store failed its integrity or schema probe");
  }

  const descriptions: Readonly<Record<string, string>> = {
    read: "Read the service identity, readiness and database schema version.",
    storage_status: "Read built-in record storage readiness.",
    read_record: "Read an immutable record by key from the built-in record store.",
    write_record: "Create an immutable record. Repeating the same key and text returns the stored record.",
  };
  const send = (id: unknown, value: object) =>
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...value }) + "\n");
  const reply = (id: unknown, result: unknown) => send(id, { result });
  const result = (id: unknown, value: unknown, isError = false) =>
    reply(id, { content: [{ type: "text", text: JSON.stringify(value) }], isError });
  const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
  lines.on("close", () => database.close());
  lines.on("line", (line) => {
    const { id, method, params } = JSON.parse(line) as {
      id?: string | number;
      method?: string;
      params?: { name?: string; arguments?: { key?: unknown; text?: unknown } };
    };
    if (id === undefined) return;
    if (method === "initialize") {
      reply(id, {
        protocolVersion: "2025-11-25",
        capabilities: { tools: {} },
        serverInfo: { name: "dreaming-" + kind, version: String(version) },
      });
    } else if (method === "tools/list") {
      reply(id, {
        tools: Object.entries(schemas).map(([name, inputSchema]) => ({
          name, description: descriptions[name], inputSchema,
        })),
      });
    } else if (method === "tools/call" && params?.name !== undefined && Object.hasOwn(schemas, params.name)) {
      const { name, arguments: args } = params;
      try {
        if (name === "read") {
          if (args !== undefined && (args === null || typeof args !== "object" ||
            Array.isArray(args) || Object.keys(args).length !== 0)) {
            result(id, { code: "INVALID_INPUT" }, true);
            return;
          }
          const schemaVersion = database.prepare("PRAGMA user_version").get()?.user_version;
          result(id, {
            serverId: kind === "storage" ? "record-storage" : "records",
            schemaVersion,
            ready: schemaVersion === (kind === "storage" ? 0 : version),
          });
          return;
        }
        if (name === "storage_status") {
          result(id, { ready: database.prepare("SELECT 1 AS ready").get()?.ready === 1 });
          return;
        }
        if (typeof args?.key !== "string" || !/^[a-f0-9]{64}$/.test(args.key)) {
          result(id, { code: "INVALID_INPUT" }, true);
          return;
        }
        if (name === "write_record") {
          if (typeof args.text !== "string" || args.text.length === 0 || args.text.length > 6000) {
            result(id, { code: "INVALID_INPUT" }, true);
            return;
          }
          database.prepare(version === 1
            ? "INSERT INTO records(record_key, text) VALUES (?, ?) ON CONFLICT DO NOTHING"
            : "INSERT INTO records(record_key, text, created_schema) VALUES (?, ?, 2) ON CONFLICT DO NOTHING"
          ).run(args.key, args.text);
        }
        const row = database.prepare("SELECT text FROM records WHERE record_key = ?").get(args.key);
        if (name === "write_record" && row?.text !== args.text)
          result(id, { code: "RECORD_KEY_ALREADY_USED" }, true);
        else result(id, row ?? null);
      } catch {
        result(id, { code: "RECORD_STORE_UNAVAILABLE" }, true);
      }
    } else {
      send(id, { error: { code: -32601, message: "Unsupported request" } });
    }
  });
}
