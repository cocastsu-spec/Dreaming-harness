import assert from "node:assert/strict";
import { mkdtemp, writeFile } from "node:fs/promises";
import { join } from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSessionId,
  SlpMemoryHit,
  SlpMemoryQueryResult,
  SlpMemoryReceipt,
  WS_METHODS,
  WsRpcGroup,
} from "@t3tools/contracts";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { SqlClient } from "effect/sql/SqlClient";
import { it } from "vite-plus/test";

import type { AuthenticatedSession } from "../../auth/EnvironmentAuth.ts";
import { RPC_REQUIRED_SCOPES } from "../../auth/RpcAuthorization.ts";
import migration from "../../persistence/Migrations/125_SlpMemory.ts";
import recoveryMigration from "../../persistence/Migrations/126_SlpMemoryAbandonments.ts";
import grantMigration from "../../persistence/Migrations/127_SlpMemoryStaleGrants.ts";
import { slpPrincipalId } from "../SlpAuthenticatedHandler.ts";
import { makeMemoryHandler, makeMemoryHost, type MemoryHost } from "./MemoryHandler.ts";
import { digest, type MemoryBackend } from "./MemoryTypes.ts";

const environmentId = "memory-fixture";
const session: AuthenticatedSession = {
  sessionId: AuthSessionId.make("alice-session"),
  method: "dpop-access-token",
  proofKeyThumbprint: "alice-key",
  subject: "one-time-token",
  scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
};
const principalId = slpPrincipalId(session, environmentId);
const target = { projectId: "demo", scopeId: "private-a" };
const source = {
  artifactId: "a",
  sourceDigest: digest("fixture"),
  locator: "artifact:a",
  capturedAt: 1,
  grantRevision: 1,
};
const scope = {
  id: target.scopeId,
  projectId: target.projectId,
  revision: 1,
  audience: "private",
  ownerPrincipalId: principalId,
  sources: [source],
  grants: [{ principalId, access: "write", sourceIds: ["a"] }],
};
const policy = JSON.stringify({ environmentId, scopes: [scope] });
const ingest = {
  ...target,
  operationKey: "create",
  kind: "observation",
  content: "café π",
  sourceIds: ["a"],
  observedAt: 1,
  effectiveFrom: 1,
};
const migrate = Effect.gen(function* () {
  yield* migration;
  yield* recoveryMigration;
  yield* grantMigration;
});

it("registers every memory method behind the required RPC middleware", () => {
  for (const method of [WS_METHODS.slpMemoryIngest, WS_METHODS.slpMemoryCorrect]) {
    assert.ok(WsRpcGroup.requests.has(method));
    assert.equal(RPC_REQUIRED_SCOPES[method], AuthOrchestrationOperateScope);
  }
  for (const method of [WS_METHODS.slpMemoryRead, WS_METHODS.slpMemoryQuery]) {
    assert.ok(WsRpcGroup.requests.has(method));
    assert.equal(RPC_REQUIRED_SCOPES[method], AuthOrchestrationReadScope);
  }
});

it("rejects authority injection, ambiguous policy, missing grants and revoked reads", async () => {
  await Effect.runPromise(
    Effect.gen(function* () {
      const sql = yield* SqlClient;
      yield* migrate;
      let active = true;
      let current = policy;
      let launches = 0;
      let revokeOnRead = false;
      const notes = new Map<string, string>();
      const host: MemoryHost = {
        environmentId,
        policy: Effect.sync(() => current),
        backend: Effect.sync((): MemoryBackend => {
          launches++;
          return {
            write: (ref, note) =>
              Effect.sync(() => {
                notes.set(ref, note);
              }),
            read: (ref) =>
              Effect.sync(() => {
                if (revokeOnRead) current = JSON.stringify({ environmentId, scopes: [] });
                const note = notes.get(ref);
                return note ? { note, acceptedDigest: digest(note) } : undefined;
              }),
          };
        }),
      };
      const handler = (actor = session, environment = environmentId) =>
        makeMemoryHandler(actor, environment, sql, host, () => Effect.succeed(active));
      const api = handler();
      for (const extra of [
        { principalId },
        { grantRevision: 1 },
        { root: "x" },
        { executable: "x" },
        { sourceRefs: [source] },
        { access: "write" },
        { credentials: "x" },
      ]) {
        assert.equal(
          (yield* Effect.flip(api.ingest({ ...ingest, ...extra }))).code,
          "VALIDATION_ERROR",
        );
      }
      assert.equal(
        (yield* Effect.flip(api.ingest({ ...ingest, sourceIds: ["b"] }))).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(api.query({ ...target, projectId: "other" }))).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(handler(session, "other").query(target))).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(handler({ ...session, proofKeyThumbprint: "bob" }).query(target))).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(
          handler({ ...session, scopes: [AuthOrchestrationReadScope] }).ingest(ingest),
        )).code,
        "SCOPE_DENIED",
      );
      active = false;
      assert.equal((yield* Effect.flip(api.query(target))).code, "SCOPE_DENIED");
      active = true;
      for (const invalid of [
        "{",
        JSON.stringify({ environmentId, scopes: [scope, scope] }),
        JSON.stringify({ environmentId, scopes: [{ ...scope, grants: [] }] }),
      ]) {
        current = invalid;
        assert.equal((yield* Effect.flip(api.query(target))).code, "SCOPE_DENIED");
      }
      assert.equal(launches, 0);
      current = policy;
      const receipt = yield* api.ingest(ingest);
      assert.ok(Schema.is(SlpMemoryReceipt)(receipt));
      assert.deepEqual(yield* api.ingest(ingest), receipt);
      const read = { ...target, recordId: receipt.recordId };
      const item = yield* api.read(read);
      assert.ok(Schema.is(SlpMemoryHit)(item));
      assert.deepEqual(item.sourceRefs, [source]);
      const corrected = yield* api.correct({
        ...read,
        expectedVersion: 1,
        content: "v2",
        sourceIds: ["a"],
        observedAt: 2,
        effectiveFrom: 2,
        operationKey: "correct",
      });
      assert.equal(corrected.version, 2);
      const history = yield* api.query({ ...target, asOf: 1 });
      assert.ok(Schema.is(SlpMemoryQueryResult)(history));
      assert.equal(history.hits[0]?.content, ingest.content);
      revokeOnRead = true;
      assert.equal((yield* Effect.flip(api.read(read))).code, "SCOPE_DENIED");
      revokeOnRead = false;
      current = JSON.stringify({
        environmentId,
        scopes: [{ ...scope, sources: [{ ...source, grantRevision: 2 }] }],
      });
      assert.deepEqual((yield* api.query({ ...target, asOf: 1 })).hits, []);
      assert.equal((yield* Effect.flip(api.read(read))).code, "SCOPE_DENIED");
      assert.equal((yield* Effect.flip(api.ingest(ingest))).code, "SCOPE_DENIED");
      const shared = {
        ...scope,
        audience: "project",
        id: "shared",
        ownerPrincipalId: null,
        grants: [{ principalId, access: "read", sourceIds: ["a"] }],
      };
      current = JSON.stringify({ environmentId, scopes: [shared] });
      assert.deepEqual((yield* api.query({ ...target, scopeId: shared.id })).hits, []);
      assert.equal(
        (yield* Effect.flip(api.ingest({ ...ingest, scopeId: shared.id }))).code,
        "SCOPE_DENIED",
      );
      const offline = makeMemoryHandler(session, environmentId, sql, undefined, () =>
        Effect.succeed(true),
      );
      assert.equal((yield* Effect.flip(offline.query(target))).code, "BACKEND_UNAVAILABLE");
    }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
  );
});

const executable = process.env.SLP_TEST_BASIC_MEMORY;
const binaryDigest = process.env.SLP_TEST_BASIC_MEMORY_SHA256;
it.skipIf(!executable || !binaryDigest)(
  "starts the pinned product sidecar lazily and rechecks live grants",
  async () => {
    const root = await mkdtemp(join(process.env.TEMP ?? process.cwd(), "slp-memory-api-"));
    const file = join(root, "grants.json");
    await writeFile(file, policy);
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const sql = yield* SqlClient;
          yield* migrate;
          const host = yield* makeMemoryHost(
            JSON.stringify({ root, executable, binaryDigest, environmentId }),
          );
          assert.ok(host);
          const api = makeMemoryHandler(session, environmentId, sql, host, () =>
            Effect.succeed(true),
          );
          const receipt = yield* api.ingest(ingest);
          const read = { ...target, recordId: receipt.recordId };
          assert.equal((yield* api.read(read)).content, ingest.content);
          yield* Effect.promise(() =>
            writeFile(file, JSON.stringify({ environmentId, scopes: [] })),
          );
          assert.equal((yield* Effect.flip(api.read(read))).code, "SCOPE_DENIED");
        }),
      ).pipe(
        Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" })),
        Effect.provide(NodeServices.layer),
      ),
    );
  },
  180_000,
);
