import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { EnvironmentHttpApi } from "@t3tools/contracts";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import * as Etag from "effect/http/Etag";
import * as HttpPlatform from "effect/http/HttpPlatform";
import * as HttpRouter from "effect/http/HttpRouter";
import * as HttpApi from "effect/http-api/HttpApi";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";
import { SqlClient } from "effect/sql/SqlClient";
import { it } from "vite-plus/test";

import * as EnvironmentAuth from "../../auth/EnvironmentAuth.ts";
import * as AuthHttp from "../../auth/http.ts";
import * as ServerSecretStore from "../../auth/ServerSecretStore.ts";
import * as Config from "../../config.ts";
import * as ServerEnvironment from "../../environment/ServerEnvironment.ts";
import migrateAccounts from "../../persistence/Migrations/123_SlpAccountGrants.ts";
import migrateTools from "../../persistence/Migrations/124_SlpTools.ts";
import migrateContributions from "../../persistence/Migrations/132_SlpContributions.ts";
import * as SqlitePersistence from "../../persistence/Sqlite.ts";
import * as ManagedPolicy from "../../policy/ManagedPolicy.ts";
import { makeToolRegistry } from "../domain/tools/ToolRegistry.ts";
import { SlpContributionGrants } from "./authority.ts";
import { SlpContributionRegistry, makeContributionRegistry } from "./ContributionRegistry.ts";
import { layer } from "./http.ts";

const DEV_TOKEN = "contribution-route-local-fixture-owner";
const services = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
const partialApi = HttpApi.make("environment")
  .add(EnvironmentHttpApi.groups.auth)
  .add(EnvironmentHttpApi.groups.slpContributions);

const config = Layer.effect(Config.ServerConfig, Effect.gen(function* () {
  return {
    ...yield* Config.ServerConfig,
    mode: "web" as const,
    devUrl: new URL("http://127.0.0.1:5173"),
    devAuthToken: Redacted.make(DEV_TOKEN),
  };
})).pipe(Layer.provide(Config.layerTest(process.cwd(), { prefix: "slp-contribution-http-" })));

const auth = EnvironmentAuth.layer.pipe(
  Layer.provide(ManagedPolicy.layerTest()),
  Layer.provide(SqlitePersistence.layerMemory),
  Layer.provide(ServerSecretStore.layer),
  Layer.provide(ServerEnvironment.layerIdentity),
  Layer.provide(config),
);

it("projects real lifecycle readiness over the workspace route and rejects unscoped sessions", () =>
  Effect.runPromise(Effect.gen(function* () {
    const sql = yield* SqlClient;
    const fs = yield* FileSystem.FileSystem;
    yield* migrateAccounts;
    yield* migrateTools;
    yield* migrateContributions;
    const root = yield* fs.makeTempDirectoryScoped({ prefix: "slp-contribution-route-" });
    const registry = yield* makeToolRegistry(sql, () => Effect.succeed(undefined));
    const contribution = yield* makeContributionRegistry(sql, registry, root, {
      command: process.execPath,
      entrypoint: fileURLToPath(new URL("../../bin.ts", import.meta.url)),
    });
    const { handler, dispose } = HttpRouter.toWebHandler(
      HttpApiBuilder.layer(partialApi).pipe(
        Layer.provide(AuthHttp.layer),
        Layer.provide(layer),
        Layer.provide(AuthHttp.layerAuthenticatedAuth),
        Layer.provide(Layer.succeed(SlpContributionRegistry, contribution)),
        Layer.provide(Layer.succeed(SlpContributionGrants, {
          setGrant: () => Effect.succeed({ status: "DENIED" as const }),
        })),
        Layer.provide(auth),
        Layer.provide(config),
        Layer.provideMerge(HttpPlatform.layer.pipe(Layer.provideMerge(Etag.layerWeak))),
        Layer.provide(services),
      ),
      { disableLogger: true },
    );
    yield* Effect.addFinalizer(() => Effect.promise(dispose));
    const context = yield* Layer.build(services);
    yield* Effect.promise(async () => {
      const call = (path: string, cookie?: string, json?: unknown) =>
        handler(new Request("http://127.0.0.1" + path, {
          ...(json === undefined ? {} : { method: "POST", body: JSON.stringify(json) }),
          headers: {
            ...(cookie === undefined ? {} : { cookie }),
            ...(json === undefined ? {} : { "content-type": "application/json" }),
          },
        }), context);
      const browser = async (credential: string) => {
        const response = await call("/api/auth/browser-session", undefined, { credential });
        assert.equal(response.status, 200);
        return response.headers.getSetCookie().map((entry) => entry.split(";", 1)[0]).join("; ");
      };
      assert.equal((await call("/api/slp/contributions")).status, 401);
      const owner = await browser(DEV_TOKEN);
      const pairing = await call("/api/auth/pairing-token", owner, { scopes: ["orchestration:read"] });
      assert.equal(pairing.status, 200);
      const restricted = await browser((await pairing.json() as { credential: string }).credential);
      const state = "/api/slp/contributions";
      const change = state + "/command";
      assert.equal((await call(state, restricted)).status, 403);
      assert.equal((await call(change, restricted, { id: "records", key: "invalid", action: "enable" })).status, 403);
      const blocked = await call(change, owner, { id: "records", key: "blocked", action: "enable" });
      assert.equal(blocked.status, 200);
      assert.equal((await blocked.json() as { outcome: string }).outcome, "MISSING_DEPENDENCY");
      assert.equal((await call(change, owner, { id: "record-storage", key: "storage", action: "enable" })).status, 200);
      const enabled = await call(change, owner, { id: "records", key: "enable", action: "enable" });
      assert.equal(enabled.status, 200);
      const rows = await (await call(state, owner)).json() as Array<{
        id: string; state: string; tools: ReadonlyArray<{ id: string; name: string }>;
      }>;
      assert.equal(rows.find((item) => item.id === "records")?.state, "READY");
      const reads = rows.flatMap((row) => row.tools.filter((tool) => tool.name === "read"));
      assert.equal(reads.length, 2);
      assert.notEqual(reads[0]?.id, reads[1]?.id);
      assert.deepEqual(rows.find((row) => row.id === "records")?.tools.map((tool) => tool.name).sort(),
        ["read", "read_record", "write_record"]);
    });
  }).pipe(
    Effect.scoped,
    Effect.provide(Layer.mergeAll(services, NodeSqliteClient.layer({ filename: ":memory:" }))),
  )),
);
