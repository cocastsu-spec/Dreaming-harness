import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { EnvironmentId, ProviderInstanceId, ThreadId } from "@t3tools/contracts";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schedule from "effect/Schedule";
import * as Schema from "effect/Schema";
import { ChildProcess } from "effect/process";
import { SqlClient } from "effect/sql/SqlClient";
import { HttpServer } from "effect/http";
import * as NetAddress from "effect/net/NetAddress";
import { it } from "vite-plus/test";

import { McpInvocationContext } from "../../../mcp/McpInvocationContext.ts";
import { __testing as mcpSessionTesting } from "../../../mcp/McpSessionRegistry.ts";
import { ServerEnvironment } from "../../../environment/ServerEnvironment.ts";
import migrateTools from "../../../persistence/Migrations/124_SlpTools.ts";
import { makeToolRegistry, type ToolPrincipal } from "./ToolRegistry.ts";

const runtime = Layer.mergeAll(
  NodeServices.layer,
  NodeCrypto.layer,
  NodeSqliteClient.layer({ filename: ":memory:" }),
);

it("routes two real MCP children and preserves grant, pairing and outcome boundaries", async () => {
  await Effect.runPromise(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const sql = yield* SqlClient;
      yield* migrateTools;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "slp-tools-" });
      const schemaPath = path.join(root, "schema.json");
      const inputSchema = {
        type: "object",
        properties: { value: { type: "string" } },
        required: ["value"],
        additionalProperties: false,
      };
      yield* fs.writeFileString(schemaPath, JSON.stringify(inputSchema));
      const auth = yield* mcpSessionTesting.make().pipe(
        Effect.provideService(
          HttpServer.HttpServer,
          HttpServer.HttpServer.of({
            address: NetAddress.inetAddressFromIpStringUnsafe("127.0.0.1", 43123),
            serve: (() => Effect.void) as HttpServer.HttpServer["Service"]["serve"],
          }),
        ),
        Effect.provideService(
          ServerEnvironment,
          ServerEnvironment.of({
            getEnvironmentId: Effect.succeed(EnvironmentId.make("environment")),
            getDescriptor: Effect.die("unused"),
          }),
        ),
      );
      const labels = new Map<string, string>();
      const invocations = new Map<
        string,
        NonNullable<Effect.Success<ReturnType<typeof auth.resolve>>>
      >();
      for (const name of ["valid", "successor", "foreign", "forged"]) {
        const { config } = yield* auth.issue({
          threadId: ThreadId.make("thread:" + name),
          providerInstanceId: ProviderInstanceId.make("provider"),
        });
        const context = yield* auth.resolve(config.authorizationHeader.replace(/^Bearer\s+/, ""));
        assert.ok(context);
        labels.set(context.thread.providerSessionId, name);
        invocations.set(name, context);
      }
      assert.equal(yield* auth.resolve("not-issued-by-t3"), undefined);
      const logical: ToolPrincipal = {
        projectId: "project",
        missionId: "mission",
        ownerId: "assignment-lineage",
        bindingId: "binding-1",
        generation: 0,
      };
      let resolutionsBeforeFence: number | undefined;
      const registry = yield* makeToolRegistry(sql, (context) =>
        Effect.sync(() => {
          switch (labels.get(context.thread?.providerSessionId ?? "")) {
            case "valid": {
              if (resolutionsBeforeFence === undefined) return logical;
              return resolutionsBeforeFence-- > 0 ? logical : undefined;
            }
            case "successor":
              return { ...logical, bindingId: "binding-2" };
            case "foreign":
              return { ...logical, ownerId: "other-assignment" };
            default:
              return undefined;
          }
        }),
      );
      const asCaller = (session = "valid") =>
        Effect.provideService(McpInvocationContext, invocations.get(session)!);
      const fixture = fileURLToPath(new URL("./fixture.mjs", import.meta.url));
      const decoder = Schema.Struct({ value: Schema.String });
      const logs = { left: path.join(root, "left.log"), right: path.join(root, "right.log") };
      const boot = (id: keyof typeof logs) =>
        registry.register({
          id,
          version: "1",
          sourceRef: "controlled-fixture",
          command: ChildProcess.make(process.execPath, [fixture, id, logs[id], schemaPath]),
          policies: {
            read: { effect: "READ_ONLY", inputSchema, decoder },
            record: { effect: "OPAQUE_IRREVERSIBLE", inputSchema, decoder },
          },
        });
      const left = yield* boot("left");
      const right = yield* boot("right");
      assert.deepEqual(left.map((entry) => entry.nativeName).sort(), ["read", "record"]);
      assert.deepEqual(right.map((entry) => entry.nativeName).sort(), ["read", "record"]);
      const read = right.find((tool) => tool.nativeName === "read")!;
      const record = right.find((tool) => tool.nativeName === "record")!;
      const grant = (ref: string) => registry.setGrant(logical, ref, true, Date.now() + 120_000);
      yield* grant(read.id);
      yield* grant(record.id);
      assert.deepEqual(
        (yield* registry.discover().pipe(asCaller())).map((tool) => tool.id).sort(),
        [read.id, record.id].sort(),
      );
      assert.deepEqual(yield* registry.discover().pipe(asCaller("forged")), []);
      const admit = (ref: string, key: string, value: string) =>
        registry.admit(ref, key, { value }).pipe(asCaller());
      const logsAt = (id: keyof typeof logs) =>
        fs.readFileString(logs[id]).pipe(Effect.orElseSucceed(() => ""));
      const denied = yield* admit(read.id, "queued-and-revoked", "revoke");
      yield* registry.setGrant(logical, read.id, false, Date.now() + 120_000);
      assert.equal((yield* registry.dispatch(denied.id).pipe(asCaller())).status, "REJECTED");
      assert.equal(yield* logsAt("right"), "");
      yield* grant(read.id);
      const fencedAtWrite = yield* admit(read.id, "fenced-at-write", "old-generation");
      resolutionsBeforeFence = 1;
      assert.equal(
        (yield* registry.dispatch(fencedAtWrite.id).pipe(asCaller())).status,
        "REJECTED",
      );
      resolutionsBeforeFence = undefined;
      assert.equal(yield* logsAt("right"), "");
      const routed = yield* admit(read.id, "ordinary", "scoped");
      const happy = yield* registry.dispatch(routed.id).pipe(asCaller());
      assert.equal(happy.status, "SUCCEEDED");
      assert.ok(happy.preview?.includes("right:scoped"));
      assert.equal(yield* logsAt("left"), "");
      assert.ok((yield* logsAt("right")).includes('"id":' + happy.wireId));

      const big = yield* admit(read.id, "large", "large");
      const bounded = yield* registry.dispatch(big.id).pipe(asCaller());
      assert.ok(bounded.preview !== undefined && Buffer.byteLength(bounded.preview) <= 2048);
      assert.ok(bounded.artifactRef);
      assert.ok(
        (yield* registry.readArtifact(bounded.artifactRef).pipe(asCaller())).length > 20_000,
      );
      assert.equal(
        (yield* Effect.exit(registry.readArtifact(bounded.artifactRef).pipe(asCaller("foreign"))))
          ._tag,
        "Failure",
      );
      assert.deepEqual(
        (yield* registry.discover().pipe(asCaller())).map((tool) => tool.id).sort(),
        [read.id, record.id].sort(),
      );

      const slow = yield* admit(record.id, "slow", "slow");
      const inFlight = yield* Effect.forkChild(registry.dispatch(slow.id).pipe(asCaller()));
      yield* logsAt("right").pipe(
        Effect.filterOrFail(
          (log) => log.includes('"key":"slow"'),
          () => "pending",
        ),
        Effect.retry({ times: 100, schedule: Schedule.spaced("20 millis") }),
      );
      assert.equal((yield* registry.cancel(slow.id).pipe(asCaller())).status, "CANCEL_REQUESTED");
      const finished = yield* Fiber.await(inFlight);
      assert.equal(finished._tag, "Success");
      assert.equal(finished.value.status, "UNCERTAIN");
      yield* logsAt("right").pipe(
        Effect.filterOrFail(
          (log) => log.includes('"cancel":true'),
          () => "pending",
        ),
        Effect.retry({ times: 100, schedule: Schedule.spaced("20 millis") }),
      );

      const lost = yield* admit(record.id, "effect-once", "lose-ack");
      const unknown = yield* registry.dispatch(lost.id).pipe(asCaller());
      assert.equal(unknown.status, "UNCERTAIN");
      const reconnected = yield* boot("right");
      assert.deepEqual(
        reconnected.map((tool) => tool.id).sort(),
        right.map((tool) => tool.id).sort(),
      );
      const replay = yield* registry
        .admit(record.id, "effect-once", { value: "lose-ack" })
        .pipe(asCaller("successor"));
      assert.equal(replay.id, lost.id);
      assert.equal(
        (yield* registry.dispatch(replay.id).pipe(asCaller("successor"))).status,
        "UNCERTAIN",
      );
      assert.equal(
        (yield* Effect.exit(registry.outcome(lost.id).pipe(asCaller("foreign"))))._tag,
        "Failure",
      );
      assert.equal((yield* logsAt("right")).split('"key":"lose-ack"').length - 1, 1);
      assert.equal(
        (yield* Effect.exit(registry.admit(record.id, "wrong-type", { value: 7 }).pipe(asCaller())))
          ._tag,
        "Failure",
      );
      assert.equal(
        (yield* Effect.exit(
          registry.admit(record.id, "effect-once", { value: "different" }).pipe(asCaller()),
        ))._tag,
        "Failure",
      );

      const disabling = yield* admit(record.id, "disable-in-flight", "slow-disable");
      const pendingDisable = yield* Effect.forkChild(
        registry.dispatch(disabling.id).pipe(asCaller()),
      );
      yield* logsAt("right").pipe(
        Effect.filterOrFail(
          (log) => log.includes('"key":"slow-disable"'),
          () => "pending",
        ),
        Effect.retry({ times: 100, schedule: Schedule.spaced("20 millis") }),
      );
      yield* registry.disable("right");
      const disableResult = yield* Fiber.await(pendingDisable);
      assert.equal(disableResult._tag, "Success");
      assert.equal(disableResult.value.status, "UNCERTAIN");
      assert.deepEqual(yield* registry.discover().pipe(asCaller()), []);
      assert.equal((yield* Effect.exit(admit(read.id, "old-ui", "forbidden")))._tag, "Failure");
      yield* fs.writeFileString(schemaPath, JSON.stringify({ ...inputSchema, required: [] }));
      assert.deepEqual(yield* boot("right"), []);
      const rightLog = yield* logsAt("right");
      console.log("M07 fixture counts", {
        requestsToLeft: (yield* logsAt("left")).split('"tool":').length - 1,
        requestsToRight: rightLog.split('"tool":').length - 1,
        revokedRequests: rightLog.split('"key":"revoke"').length - 1,
        staleRequests: rightLog.split('"key":"old-generation"').length - 1,
        opaqueLostAckEffects: rightLog.split('"key":"lose-ack"').length - 1,
        cancelNotifications: rightLog.split('"cancel":true').length - 1,
        pairedWireId: happy.wireId,
        reconnectStable: reconnected.length === right.length,
        cancelStatus: finished.value.status,
        disableStatus: disableResult.value.status,
      });
    }).pipe(Effect.scoped, Effect.provide(runtime)),
  );
}, 90_000);
