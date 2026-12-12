import assert from "node:assert/strict";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Redacted from "effect/Redacted";
import * as Ref from "effect/Ref";
import { SqlClient } from "effect/sql/SqlClient";
import { it } from "vite-plus/test";

import migrateSlp from "../../persistence/Migrations/120_SlpCore.ts";
import migrateContributions from "../../persistence/Migrations/132_SlpContributions.ts";
import { makeConnectorBoundary, receiveHandback } from "./protocolContracts.ts";

it("G02 deduplicates remote handback against the current attempt and denies remote acceptance", () =>
  Effect.runPromise(Effect.gen(function* () {
    const sql = yield* SqlClient;
    yield* migrateSlp;
    yield* migrateContributions;
    yield* sql`INSERT INTO slp_missions VALUES('project','mission','local-lead','objective','scope',1,0,'RUNNING')`;
    yield* sql`INSERT INTO slp_tasks VALUES('project','mission','task','attempt','REVIEWING')`;
    yield* sql`INSERT INTO slp_attempts VALUES('project','mission','task','attempt')`;
    const target = {
      projectId: "project", missionId: "mission", taskId: "task", attemptId: "attempt",
      remoteTaskId: "remote-task", generation: 0,
    };
    const actor = { ...target, peer: "remote-environment" };
    const message = { ...target, action: "handback", artifactDigest: "sha256:" + "a".repeat(64) };
    assert.equal(yield* receiveHandback(sql, actor, { ...target, action: "accept" }), "ROLE_DENIED");
    assert.equal(yield* receiveHandback(sql, actor, message), "RECORDED");
    assert.equal(yield* receiveHandback(sql, actor, message), "REPLAYED");
    assert.equal(yield* receiveHandback(sql, actor, { ...message, artifactDigest: "sha256:" + "b".repeat(64) }), "CONFLICT");
    assert.equal(yield* receiveHandback(sql, actor, { ...message, attemptId: "foreign" }), "SCOPE_DENIED");
    assert.equal(yield* receiveHandback(sql, actor, { ...message, role: "Lead" }), "INVALID");
    const [task] = yield* sql<{ status: string }>`SELECT status FROM slp_tasks`;
    const [receipts] = yield* sql<{ count: number }>`SELECT count(*) AS count FROM slp_contribution_handbacks`;
    assert.equal(task?.status, "REVIEWING");
    assert.equal(receipts?.count, 1);
  }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" })))),
);

it("G03 refresh discards a credential when revocation wins before the wire queue", () =>
  Effect.runPromise(Effect.gen(function* () {
    const grant = yield* Ref.make({ revision: 1, enabled: true, credentialRef: "connector-ref", scopes: ["records:read"] });
    const refreshStarted = yield* Deferred.make<void>();
    const allowRefresh = yield* Deferred.make<void>();
    const writes = yield* Ref.make(0);
    const effects = yield* Ref.make(0);
    const boundary = yield* makeConnectorBoundary({
      readGrant: () => Ref.get(grant),
      readCredential: () => Effect.succeed({ token: Redacted.make("expired fixture credential"), expiresAt: 0 }),
      refresh: () => Deferred.succeed(refreshStarted, undefined).pipe(
        Effect.andThen(Deferred.await(allowRefresh)),
        Effect.as({ token: Redacted.make("fresh fixture credential"), expiresAt: Number.MAX_SAFE_INTEGER }),
      ),
      persistCredential: () => Ref.update(writes, (value) => value + 1),
    });
    const send = (token: Redacted.Redacted<string>) => Effect.sync(() => {
      assert.doesNotMatch(JSON.stringify(token), /fixture credential/);
      assert.equal(Redacted.value(token), "fresh fixture credential");
    }).pipe(Effect.andThen(Ref.update(effects, (value) => value + 1)));
    const queue = { id: "grant", revision: 1, scope: "records:read" };
    const pending = yield* Effect.forkChild(boundary.dispatch(queue, send));
    yield* Deferred.await(refreshStarted);
    yield* boundary.withGrantChange(queue.id, Ref.update(grant, (value) => ({
      ...value, revision: 2, enabled: false,
    })));
    yield* Deferred.succeed(allowRefresh, undefined);
    const denied = yield* Fiber.join(pending);
    assert.equal(denied, "GRANT_DENIED");
    assert.equal(yield* boundary.dispatch(queue, send), "GRANT_DENIED");
    assert.equal(yield* Ref.get(writes), 0);
    assert.equal(yield* Ref.get(effects), 0);

    yield* boundary.withGrantChange(queue.id, Ref.update(grant, (value) => ({ ...value, revision: 3, enabled: true })));
    assert.equal(yield* boundary.dispatch({ ...queue, revision: 3, scope: "records:write" }, send), "GRANT_DENIED");
    assert.equal(yield* boundary.dispatch({ ...queue, revision: 3 }, send), "SENT");
    assert.equal(yield* Ref.get(writes), 1);
    assert.equal(yield* Ref.get(effects), 1);
  })),
);
