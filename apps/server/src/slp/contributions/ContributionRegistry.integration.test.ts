import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import { EnvironmentId, ProviderInstanceId, ThreadId, type SlpContributionRequest } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schedule from "effect/Schedule";
import { SqlClient } from "effect/sql/SqlClient";
import { it } from "vite-plus/test";

import { McpInvocationContext } from "../../mcp/McpInvocationContext.ts";
import migrateTools from "../../persistence/Migrations/124_SlpTools.ts";
import migrateContributions from "../../persistence/Migrations/132_SlpContributions.ts";
import { makeToolRegistry, type ToolRef } from "../domain/tools/ToolRegistry.ts";
import { makeContributionRegistry } from "./ContributionRegistry.ts";
import { packagedRelease, validatePackagedRelease } from "./packagedRelease.ts";
import { prepareRecords } from "./recordData.ts";

const invocation = {
  command: process.execPath,
  entrypoint: fileURLToPath(new URL("../../bin.ts", import.meta.url)),
};
const principal = {
  projectId: "project",
  missionId: "mission",
  ownerId: "assignment",
  bindingId: "binding",
  generation: 0,
};
const asCaller = Effect.provideService(McpInvocationContext, {
  environmentId: EnvironmentId.make("environment"),
  thread: {
    threadId: ThreadId.make("bound"),
    providerInstanceId: ProviderInstanceId.make("provider"),
    providerSessionId: "session",
  },
  client: undefined,
  capabilities: new Set(),
  requestNamespace: "owned",
  issuedAt: 0,
});
const runtime = Layer.mergeAll(NodeServices.layer, NodeSqliteClient.layer({ filename: ":memory:" }));
const workspace = Effect.gen(function* () {
  const sql = yield* SqlClient;
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const root = yield* fs.makeTempDirectoryScoped({ prefix: "slp-contributions-" });
  yield* migrateTools;
  yield* migrateContributions;
  const open = Effect.gen(function* () {
    const tools = yield* makeToolRegistry(sql, () => Effect.succeed(principal));
    const modules = yield* makeContributionRegistry(sql, tools, root, invocation);
    const command = (id: string, key: string, action: SlpContributionRequest["action"] = "enable") =>
      modules.command("environment-owner", { id, key, action });
    const grant = (toolId: string) => tools.setGrant(principal, toolId, true, Date.now() + 60_000);
    const active = Effect.gen(function* () {
      const records = (yield* modules.list()).find((row) => row.id === "records");
      assert.ok(records);
      const read = records.tools.find((tool) => tool.name === "read_record");
      const write = records.tools.find((tool) => tool.name === "write_record");
      assert.ok(read);
      assert.ok(write);
      yield* grant(read.id);
      yield* grant(write.id);
      return { read: read.id, write: write.id };
    });
    const enable = Effect.gen(function* () {
      yield* command("record-storage", "enable-storage");
      yield* command("records", "enable-records");
      return yield* active;
    });
    const queue = (toolId: string, id: string, key: string, text?: string) =>
      tools.admit(toolId, id, { key, ...(text === undefined ? {} : { text }) }).pipe(asCaller);
    const invoke = (invocationId: string) => tools.dispatch(invocationId).pipe(asCaller);
    const record = (toolId: string, key: string, text: string) =>
      queue(toolId, "write-" + key, key, text).pipe(Effect.flatMap((row) => invoke(row.id)));
    const read = (toolId: string, key: string, operation: string) =>
      queue(toolId, operation, key).pipe(Effect.flatMap((row) => invoke(row.id)));
    return { tools, modules, command, active, enable, queue, invoke, record, read };
  });
  const activeFile = Effect.gen(function* () {
    const [row] = yield* sql<{ generation: string }>`
      SELECT data_generation AS generation FROM slp_contributions WHERE contribution_id='records'`;
    assert.ok(row);
    return path.join(root, row.generation + ".sqlite");
  });
  return { open, sql, root, path, activeFile };
});

it("P01 projects missing dependencies and reports ready after the packaged MCP worker probes", () =>
  Effect.runPromise(Effect.gen(function* () {
    const env = yield* workspace;
    const service = yield* env.open;
    const blocked = yield* service.command("records", "missing-storage");
    assert.equal(blocked.outcome, "MISSING_DEPENDENCY");
    assert.equal(blocked.module?.state, "BLOCKED");
    assert.deepEqual(blocked.module?.dependencies, ["record-storage"]);
    assert.equal((yield* service.command("record-storage", "enable-storage")).module?.state, "READY");
    const ready = yield* service.command("records", "enable-records");
    assert.equal(ready.module?.state, "READY");
    assert.equal(ready.module?.activeVersion, 1);
    assert.match(ready.module?.sourceDigest ?? "", /^sha256:[a-f0-9]{64}$/);
    assert.deepEqual(ready.module?.tools.map((tool) => tool.name).sort(), ["read", "read_record", "write_record"]);
    assert.equal((yield* service.command("records", "missing-storage")).outcome, "MISSING_DEPENDENCY");
    const { write } = yield* service.active;
    const result = yield* service.record(write, "receipt", "durable data");
    assert.equal(result.status, "SUCCEEDED");
    assert.match(result.preview ?? "", /durable data/);
  }).pipe(Effect.scoped, Effect.provide(runtime))),
);

it("M07-T01 routes the same native read name to independently granted packaged workers", () =>
  Effect.runPromise(Effect.gen(function* () {
    const env = yield* workspace;
    const first = yield* Effect.gen(function* () {
      const { tools, command, invoke } = yield* env.open;
      yield* command("record-storage", "enable-storage");
      yield* command("records", "enable-records");
      const storage = (yield* tools.probe("record-storage"))?.find((ref) => ref.nativeName === "read");
      const records = (yield* tools.probe("records"))?.find((ref) => ref.nativeName === "read");
      assert.ok(storage && records);
      assert.notEqual(storage.id, records.id);
      assert.equal(storage.schemaDigest, records.schemaDigest);
      assert.deepEqual([storage.effect, records.effect], ["READ_ONLY", "READ_ONLY"]);
      const discover = tools.discover().pipe(asCaller);
      const queue = (id: string, key: string) => tools.admit(id, key, {}).pipe(asCaller);
      assert.deepEqual(yield* discover, []);
      assert.equal((yield* Effect.flip(queue(records.id, "no-grant"))).code, "DENIED");
      const expiry = Date.now() + 60_000;
      yield* tools.setGrant(principal, records.id, true, expiry);
      assert.deepEqual(yield* discover, [records]);
      assert.equal((yield* Effect.flip(queue(storage.id, "wrong-server"))).code, "DENIED");
      assert.equal((yield* Effect.flip(tools.admit(records.id, "spoof", {
        serverId: "record-storage",
      }).pipe(asCaller))).code, "INVALID");
      yield* tools.setGrant(principal, storage.id, true, expiry);
      assert.deepEqual((yield* discover).map((ref) => ref.id).sort(), [storage.id, records.id].sort());
      const read = Effect.fnUntraced(function* (ref: ToolRef, schemaVersion: number) {
        const queued = yield* queue(ref.id, "read-" + ref.serverId);
        const result = yield* invoke(queued.id);
        assert.equal(result.status, "SUCCEEDED");
        assert.equal(result.toolId, ref.id);
        assert.ok(result.preview && result.connectionId && Number.isInteger(result.wireId));
        const reply = JSON.parse(result.preview);
        assert.deepEqual(JSON.parse(reply.content[0].text), { serverId: ref.serverId, schemaVersion, ready: true });
        const [row] = yield* env.sql`SELECT tool_id, wire_id, connection_id FROM slp_tool_invocations
          WHERE invocation_id=${result.id}`;
        assert.ok(row);
        assert.deepEqual([row.tool_id, row.wire_id, row.connection_id],
          [ref.id, result.wireId, result.connectionId]);
        return result;
      });
      const right = yield* read(records, 1);
      assert.equal((yield* env.sql`SELECT invocation_id FROM slp_tool_invocations WHERE tool_id=${storage.id}`).length, 0);
      const left = yield* read(storage, 0);
      assert.notEqual(left.connectionId, right.connectionId);
      yield* tools.setGrant(principal, records.id, false, expiry);
      assert.deepEqual(yield* discover, [storage]);
      assert.equal((yield* Effect.flip(queue(records.id, "revoked"))).code, "DENIED");
      return { storage, records };
    }).pipe(Effect.scoped);
    const restarted = yield* env.open;
    assert.deepEqual(yield* restarted.tools.discover().pipe(asCaller), [first.storage]);
    assert.equal((yield* Effect.flip(
      restarted.tools.admit(first.records.id, "still-revoked", {}).pipe(asCaller),
    )).code, "DENIED");
  }).pipe(Effect.scoped, Effect.provide(runtime))),
);

it("P02 drains a pending write against its original worker and fences new calls", () =>
  Effect.runPromise(Effect.gen(function* () {
    const env = yield* workspace;
    const service = yield* env.open;
    const { write } = yield* service.enable;
    const dataPath = yield* env.activeFile;
    const lock = new DatabaseSync(dataPath);
    yield* Effect.addFinalizer(() => Effect.sync(() => lock.close()));
    const call = yield* service.queue(write, "pending", "pending", "write before disable");
    lock.exec("BEGIN IMMEDIATE");
    const lockedAt = performance.now();
    const sent = yield* Effect.forkChild(service.invoke(call.id));
    const waitFor = (check: Effect.Effect<boolean, unknown>) => check.pipe(
      Effect.filterOrFail((value) => value, () => "waiting"),
      Effect.retry({ times: 150, schedule: Schedule.spaced("10 millis") }),
    );
    yield* waitFor(service.tools.outcome(call.id).pipe(asCaller, Effect.map((row) => row.status === "SENT")));
    const disabled = yield* Effect.forkChild(service.command("records", "disable-records", "disable"));
    yield* waitFor(env.sql<{state: string}>`SELECT state FROM slp_contributions WHERE contribution_id='records'`.pipe(
      Effect.map(([row]) => row?.state === "DRAINING"),
    ));
    const projected = (yield* service.modules.list()).find((row) => row.id === "records");
    assert.equal(projected?.state, "DRAINING");
    assert.equal((yield* Effect.result(service.queue(write, "new", "new", "denied effect")))._tag, "Failure");
    lock.exec("ROLLBACK");
    const lockedMs = Math.round(performance.now() - lockedAt);
    const original = yield* Fiber.join(sent);
    const [readback] = yield* env.sql<{ preview: string | null }>`SELECT preview FROM slp_tool_invocations
      WHERE invocation_id=${call.id}`;
    const targetWrites = lock.prepare("SELECT text FROM records").all().map((row) => row.text);
    assert.equal(original.status, "SUCCEEDED", JSON.stringify({ lockedMs, readback, targetWrites }));
    console.log("P02 target readback", { lockedMs, settled: original.status, applied: targetWrites.length });
    assert.equal(original.preview, undefined);
    const stopped = yield* Fiber.join(disabled);
    assert.equal(stopped.module?.state, "DISABLED");
    assert.equal(stopped.module?.grantFence, 1);
    assert.equal((yield* service.tools.outcome(call.id).pipe(asCaller)).status, "SUCCEEDED");
    assert.deepEqual(targetWrites, ["write before disable"]);
  }).pipe(Effect.scoped, Effect.provide(runtime))),
);

it("P03 reopens the authoritative v1 worker when the journal contains a prepared v2 copy without cutover", () =>
  Effect.runPromise(Effect.gen(function* () {
    const env = yield* workspace;
    const generation = "f43db5f0-ae40-4975-9f0f-69231c6f792a";
    yield* Effect.gen(function* () {
      const service = yield* env.open;
      const { write } = yield* service.enable;
      assert.equal((yield* service.record(write, "v1", "original version")).status, "SUCCEEDED");
      const oldFile = yield* env.activeFile;
      yield* prepareRecords(env.path.join(env.root, generation + ".sqlite"), 2, oldFile);
      yield* env.sql`UPDATE slp_contributions SET migration='PREPARING' WHERE contribution_id='records'`;
      yield* env.sql`INSERT INTO slp_contribution_operations
        (principal,operation_key,contribution_id,action,started_at,staged_generation)
        VALUES('environment-owner','interrupted-upgrade','records','upgrade',0,${generation})`;
    }).pipe(Effect.scoped);
    const restarted = yield* env.open;
    const replay = yield* restarted.command("records", "interrupted-upgrade", "upgrade");
    assert.equal(replay.outcome, "INTERRUPTED");
    assert.equal(replay.module?.activeVersion, 1);
    assert.equal(replay.module?.migration, "INTERRUPTED");
    assert.notEqual(yield* env.activeFile, env.path.join(env.root, generation + ".sqlite"));
    const { read, write } = yield* restarted.active;
    assert.match((yield* restarted.read(read, "v1", "check-original")).preview ?? "", /original version/);
    assert.equal((yield* restarted.record(write, "after-restart", "v1 still writes")).status, "SUCCEEDED");
    const staged = new DatabaseSync(env.path.join(env.root, generation + ".sqlite"), { readOnly: true });
    try {
      assert.equal(staged.prepare("SELECT COUNT(*) AS total FROM records").get()?.total, 1);
    } finally {
      staged.close();
    }
  }).pipe(Effect.scoped, Effect.provide(runtime))),
);

it("P04 denies Kernel namespaces and retains user data across remove", () =>
  Effect.runPromise(Effect.gen(function* () {
    assert.equal(validatePackagedRelease([{
      ...packagedRelease[0]!, id: "kernel-accept", ownedNamespaces: ["kernel-accept"],
    }]), false);
    const env = yield* workspace;
    const service = yield* env.open;
    const { write } = yield* service.enable;
    const recorded = yield* service.record(write, "persisted", "retained output ".repeat(250));
    assert.equal(recorded.status, "SUCCEEDED");
    assert.ok(recorded.artifactRef);
    const removed = yield* service.command("records", "remove-records", "remove");
    assert.equal(removed.module?.state, "REMOVED");
    assert.equal((yield* service.tools.outcome(recorded.id).pipe(asCaller)).status, "SUCCEEDED");
    const [row] = yield* env.sql<{ artifact: string }>`SELECT artifact_json AS artifact FROM slp_tool_invocations
      WHERE invocation_id=${recorded.id}`;
    assert.match(row?.artifact ?? "", /retained output/);
    yield* service.command("records", "reinstall-records");
    const { read } = yield* service.active;
    assert.match((yield* service.read(read, "persisted", "read-reinstalled")).preview ?? "", /retained output/);
  }).pipe(Effect.scoped, Effect.provide(runtime))),
);

it("P05 refuses rollback after a post-upgrade write and continues serving both records", () =>
  Effect.runPromise(Effect.gen(function* () {
    const env = yield* workspace;
    const service = yield* env.open;
    const original = yield* service.enable;
    assert.equal((yield* service.record(original.write, "before", "v1 record")).status, "SUCCEEDED");
    const upgraded = yield* service.command("records", "upgrade-records", "upgrade");
    assert.equal(upgraded.module?.activeVersion, 2);
    assert.equal(upgraded.module?.rollbackVersion, 1);
    assert.equal((yield* Effect.result(service.queue(original.write, "stale", "stale", "denied")))._tag, "Failure");
    const current = yield* service.active;
    assert.equal((yield* service.record(current.write, "after", "v2 record")).status, "SUCCEEDED");
    const rollback = yield* service.command("records", "rollback-records", "rollback");
    assert.equal(rollback.outcome, "ROLLBACK_DATA_WRITTEN");
    assert.equal(rollback.module?.activeVersion, 2);
    assert.match((yield* service.read(current.read, "before", "v2-read-old")).preview ?? "", /v1 record/);
    assert.match((yield* service.read(current.read, "after", "v2-read-new")).preview ?? "", /v2 record/);
  }).pipe(Effect.scoped, Effect.provide(runtime))),
);
