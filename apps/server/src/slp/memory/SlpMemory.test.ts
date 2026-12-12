import assert from "node:assert/strict";
import { mkdtemp } from "node:fs/promises";
import { join } from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Migrator from "effect/sql/Migrator";
import { SqlClient } from "effect/sql/SqlClient";
import { it } from "vite-plus/test";

import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";

const alice: SlpAuthenticatedContext = {
  projectId: "test-project",
  principalId: "alice",
  stableOperationOwnerId: "alice-owner",
  role: "Lead",
};
const bob: SlpAuthenticatedContext = {
  ...alice,
  principalId: "bob",
  stableOperationOwnerId: "bob-owner",
  role: "Engineer",
};
const start = Date.UTC(2026, 0, 1);
const day = (d: number) => start + (d - 1) * 86_400_000;
const content = (key: string) => `Approved observation ${key}`;
const ids = (hits: readonly { readonly recordId: string; readonly version: number }[]) =>
  hits.map((hit) => [hit.recordId, hit.version]);

it("keeps scoped revision intents, accepted bytes and as-of conflicts consistent", async () => {
  const { makeSlpMemory } = await import("./SlpMemory.ts");
  const { MemoryError, digest, encodeNote } = await import("./MemoryTypes.ts");
  const { default: migration } = await import("../../persistence/Migrations/125_SlpMemory.ts");
  const { default: recoveryMigration } =
    await import("../../persistence/Migrations/126_SlpMemoryAbandonments.ts");
  const notes = new Map<string, string>();
  const deniedArtifacts = new Set<string>();
  const grantRevisions = new Map<string, number>();
  const digestFor = (artifact: string) => digest(`trusted immutable artifact ${artifact}`);
  let now = day(1);
  let scopeRevision = 1;
  let failReadOnce = false;
  let deferWriteOnce = false;
  let deferred: { ref: string; note: string } | undefined;
  let loseWriteAcknowledgement = false;
  let revokeDuringRead: string | undefined;
  let writes = 0;
  const authority = {
    scope: (
      actor: SlpAuthenticatedContext,
      scopeId: string,
      purpose: "read" | "write" | "adjudicate",
    ) =>
      Effect.succeed(
        actor.projectId !== "test-project" ||
          (purpose === "adjudicate" && actor.role !== "Lead") ||
          !["alice-private", "project"].includes(scopeId) ||
          (scopeId === "alice-private" && actor.principalId !== "alice")
          ? undefined
          : {
              id: scopeId,
              projectId: actor.projectId,
              audience: scopeId === "project" ? ("project" as const) : ("private" as const),
              ownerPrincipalId: scopeId === "project" ? null : actor.principalId,
              revision: scopeRevision,
            },
      ),
    source: (_actor: SlpAuthenticatedContext, artifactId: string) =>
      Effect.succeed(
        deniedArtifacts.has(artifactId)
          ? undefined
          : {
              artifactId,
              sourceDigest: digestFor(artifactId),
              locator: `artifact:${artifactId}`,
              capturedAt: day(1),
              grantRevision: grantRevisions.get(artifactId) ?? 1,
            },
      ),
  };
  const backend = {
    read: (ref: string) =>
      Effect.suspend(() => {
        if (failReadOnce) {
          failReadOnce = false;
          return Effect.fail(new MemoryError({ code: "BACKEND_UNAVAILABLE" }));
        }
        const note = notes.get(ref);
        if (revokeDuringRead !== undefined) deniedArtifacts.add(revokeDuringRead);
        return Effect.succeed(
          note === undefined ? undefined : { note, acceptedDigest: digest(note) },
        );
      }),
    write: (ref: string, note: string) =>
      Effect.suspend(() => {
        writes++;
        if (deferWriteOnce) {
          deferWriteOnce = false;
          deferred = { ref, note };
          return Effect.fail(new MemoryError({ code: "BACKEND_UNAVAILABLE" }));
        }
        if (!notes.has(ref)) notes.set(ref, note);
        if (loseWriteAcknowledgement) {
          loseWriteAcknowledgement = false;
          return Effect.fail(new MemoryError({ code: "BACKEND_UNAVAILABLE" }));
        }
        return Effect.void;
      }),
  };
  const grant = (key: string, scopeId = "project") => ({
    scopeId,
    operationKey: key,
    kind: "observation" as const,
    content: content(key),
    sourceIds: [key],
    observedAt: day(1),
  });
  const activeClock = Effect.runSync(Clock.clockWith(Effect.succeed));
  const clock = Object.assign(Object.create(activeClock), {
    currentTimeMillisUnsafe: () => now,
    currentTimeMillis: Effect.sync(() => now),
  });
  await Effect.runPromise(
    Effect.gen(function* () {
      const sql = yield* SqlClient;
      yield* sql`PRAGMA foreign_keys=ON`;
      const migrate = Migrator.make({});
      const originalMigrations = { "125_SlpMemory": migration };
      yield* migrate({ loader: Migrator.fromRecord(originalMigrations) });
      const legacyKey = "pre-upgrade-pending";
      const legacyOperationId = digest(
        JSON.stringify([
          "slp-memory-operation-v1",
          alice.projectId,
          alice.stableOperationOwnerId,
          "alice-private",
          legacyKey,
        ]),
      );
      const legacyRecordId = digest(JSON.stringify(["slp-memory-record-v1", legacyOperationId]));
      const legacyRef = `slp-notes/${digest("alice-private").slice(7)}/${legacyRecordId.slice(7)}-1.md`;
      const legacyNote = encodeNote("Accepted before migration 126");
      notes.set(legacyRef, legacyNote);
      const legacyJson = JSON.stringify({
        recordId: legacyRecordId,
        version: 1,
        scopeId: "alice-private",
        kind: "observation",
        sourceRefs: [
          {
            artifactId: legacyKey,
            sourceDigest: digestFor(legacyKey),
            locator: `artifact:${legacyKey}`,
            capturedAt: day(1),
            grantRevision: 1,
          },
        ],
        observedAt: day(1),
        effectiveFrom: day(20),
        effectiveTo: null,
        conflictKey: null,
        scopeRevision: 1,
        supersedesVersion: null,
        contentRef: legacyRef,
        contentDigest: digest(legacyNote),
      });
      yield* sql`
        INSERT INTO slp_memory_scopes (scope_id, project_id, audience, principal_id)
        VALUES ('alice-private', ${alice.projectId}, 'private', ${alice.principalId})
      `;
      yield* sql`
        INSERT INTO slp_memory_mutations
          (operation_id, scope_id, record_id, expected_version, request_digest, revision_json, phase)
        VALUES (${legacyOperationId}, 'alice-private', ${legacyRecordId}, 0,
          ${digest("legacy request")}, ${legacyJson}, 'PENDING')
      `;
      assert.deepEqual(
        yield* migrate({
          loader: Migrator.fromRecord({
            ...originalMigrations,
            "126_SlpMemoryAbandonments": recoveryMigration,
          }),
        }),
        [[126, "SlpMemoryAbandonments"]],
      );
      const [legacy] = yield* sql<{ revisionJson: string; phase: string }>`
        SELECT revision_json AS revisionJson, phase FROM slp_memory_mutations
        WHERE operation_id = ${legacyOperationId}
      `;
      assert.equal(legacy?.revisionJson, legacyJson);
      assert.equal(legacy?.phase, "PENDING");
      const gateway = makeSlpMemory(sql, backend, authority);
      const privateRecord = yield* gateway.ingest(alice, {
        ...grant("private", "alice-private"),
        effectiveFrom: day(1),
        effectiveTo: day(3),
      });
      assert.equal(
        (yield* gateway.read(alice, "alice-private", privateRecord.recordId)).content,
        content("private"),
      );
      const denied = yield* Effect.flip(gateway.read(bob, "alice-private", privateRecord.recordId));
      assert.equal(denied.code, "SCOPE_DENIED");
      assert.equal(
        (yield* gateway.query(alice, { scopeId: "alice-private", asOf: day(3) - 1 })).hits.length,
        1,
      );
      assert.equal(
        (yield* gateway.query(alice, { scopeId: "alice-private", asOf: day(3) })).hits.length,
        0,
      );

      loseWriteAcknowledgement = true;
      const f1 = yield* gateway.ingest(alice, {
        ...grant("f1"),
        effectiveFrom: day(1),
        conflictKey: "policy",
      });
      assert.deepEqual(
        yield* gateway.ingest(alice, {
          ...grant("f1"),
          effectiveFrom: day(1),
          conflictKey: "policy",
        }),
        f1,
      );
      assert.equal(writes, 2);
      const changed = yield* Effect.flip(
        gateway.ingest(alice, { ...grant("f1"), content: "changed" }),
      );
      assert.equal(changed.code, "IDEMPOTENCY_CONFLICT");
      assert.equal(
        (yield* gateway.read(bob, "project", f1.recordId)).sourceRefs[0]?.sourceDigest,
        digestFor("f1"),
      );

      now = day(11);
      const correction = {
        scopeId: "project",
        operationKey: "f2",
        recordId: f1.recordId,
        expectedVersion: 1,
        content: content("f2"),
        sourceIds: ["f2"],
        observedAt: day(10),
        effectiveFrom: day(10),
      };
      const outcomes = yield* Effect.all(
        [
          gateway.correct(alice, correction).pipe(Effect.result),
          gateway.correct(alice, { ...correction, operationKey: "loser" }).pipe(Effect.result),
        ],
        { concurrency: 2 },
      );
      assert.equal(outcomes.filter((r) => r._tag === "Success").length, 1);
      const loser = outcomes.find((r) => r._tag === "Failure");
      assert.equal(loser?.failure.code, "VERSION_CONFLICT");
      assert.deepEqual(
        ids((yield* gateway.query(bob, { scopeId: "project", asOf: day(5) })).hits),
        [[f1.recordId, 1]],
      );
      assert.deepEqual(
        ids((yield* gateway.query(bob, { scopeId: "project", asOf: day(10) })).hits),
        [[f1.recordId, 2]],
      );
      assert.deepEqual(
        ids(
          (yield* gateway.query(bob, { scopeId: "project", asOf: day(15), knownAt: day(2) })).hits,
        ),
        [[f1.recordId, 1]],
      );

      now = day(13);
      const f3 = yield* gateway.ingest(alice, {
        ...grant("f3"),
        effectiveFrom: day(12),
        conflictKey: "policy",
      });
      const overlap = yield* gateway.query(bob, {
        scopeId: "project",
        asOf: day(15),
        conflictKey: "policy",
      });
      assert.equal(overlap.conflicts.length, 1);
      assert.equal(overlap.hits.length, 2);
      const competitors = overlap.hits.map(({ recordId, version }) => ({ recordId, version }));
      const decision = {
        scopeId: "project",
        operationKey: "policy-decision",
        conflictKey: "policy",
        asOf: day(15),
        candidates: competitors,
        winner: { recordId: f3.recordId, version: 1 },
      };
      assert.equal((yield* Effect.flip(gateway.adjudicate(bob, decision))).code, "SCOPE_DENIED");
      yield* gateway.adjudicate(alice, decision);
      assert.deepEqual(
        ids(
          (yield* gateway.query(bob, { scopeId: "project", asOf: day(15), conflictKey: "policy" }))
            .hits,
        ),
        [[f3.recordId, 1]],
      );
      assert.equal(
        (yield* gateway.query(bob, {
          scopeId: "project",
          asOf: day(15),
          knownAt: day(12),
          conflictKey: "policy",
        })).hits.length,
        1,
      );

      failReadOnce = true;
      const pending = yield* Effect.flip(gateway.ingest(alice, grant("orphan")));
      assert.equal(pending.code, "OUTCOME_UNCERTAIN");
      assert.equal(
        (yield* gateway.query(bob, { scopeId: "project" })).hits.some(
          (hit) => hit.content === content("orphan"),
        ),
        false,
      );
      const recovered = yield* gateway.reconcile(alice, "project", "orphan");
      assert.equal(
        (yield* gateway.read(alice, "project", recovered.recordId)).temporalStatus,
        "UNSPECIFIED",
      );
      assert.equal((yield* gateway.ingest(alice, grant("orphan"))).recordId, recovered.recordId);
      revokeDuringRead = "f3";
      assert.equal(
        (yield* Effect.flip(gateway.read(bob, "project", f3.recordId))).code,
        "SCOPE_DENIED",
      );
      revokeDuringRead = undefined;
      assert.equal(
        (yield* gateway.query(bob, { scopeId: "project", asOf: day(15) })).hits.some(
          (hit) => hit.recordId === f3.recordId,
        ),
        false,
      );
      assert.equal(
        (yield* gateway.query(bob, {
          scopeId: "project",
          asOf: day(15),
          knownAt: day(13),
        })).hits.some((hit) => hit.recordId === f3.recordId),
        false,
      );
      notes.set(recovered.contentRef, "wrong bytes");
      assert.equal(
        (yield* Effect.flip(gateway.read(alice, "project", recovered.recordId))).code,
        "DIGEST_MISMATCH",
      );

      const correctionAfterPolicyChange = {
        scopeId: "alice-private",
        operationKey: "private-correction",
        recordId: privateRecord.recordId,
        expectedVersion: 1,
        content: "Recovered correction",
        sourceIds: ["private-correction"],
        observedAt: day(3),
        effectiveFrom: day(3),
      };
      failReadOnce = true;
      assert.equal(
        (yield* Effect.flip(gateway.correct(alice, correctionAfterPolicyChange))).code,
        "OUTCOME_UNCERTAIN",
      );
      const writesBeforeRecovery = writes;
      scopeRevision = 2;
      assert.equal(
        (yield* Effect.flip(gateway.correct(bob, correctionAfterPolicyChange))).code,
        "SCOPE_DENIED",
      );
      deniedArtifacts.add("private-correction");
      assert.equal(
        (yield* Effect.flip(gateway.reconcile(alice, "alice-private", "private-correction"))).code,
        "SCOPE_DENIED",
      );
      deniedArtifacts.delete("private-correction");
      assert.equal(
        (yield* gateway.read(alice, "alice-private", privateRecord.recordId)).version,
        1,
      );
      const adopted = yield* gateway.correct(alice, correctionAfterPolicyChange);
      assert.equal(adopted.version, 2);
      assert.equal(adopted.scopeRevision, 2);
      assert.deepEqual(
        yield* gateway.reconcile(alice, "alice-private", "private-correction"),
        adopted,
      );
      assert.equal(writes, writesBeforeRecovery);
      const [prepared] = yield* sql<{ scopeRevision: number; phase: string }>`
        SELECT json_extract(revision_json, '$.scopeRevision') AS scopeRevision, phase
        FROM slp_memory_mutations WHERE operation_id = ${adopted.operationId}
      `;
      assert.deepEqual({ ...prepared }, { scopeRevision: 1, phase: "COMMITTED" });

      const lost = {
        ...correctionAfterPolicyChange,
        operationKey: "private-correction-lost",
        expectedVersion: 2,
        effectiveFrom: day(4),
        content: "Late orphan",
      };
      deferWriteOnce = true;
      assert.equal((yield* Effect.flip(gateway.correct(alice, lost))).code, "OUTCOME_UNCERTAIN");
      assert.ok(deferred);
      scopeRevision = 3;
      failReadOnce = true;
      assert.equal(
        (yield* Effect.flip(gateway.reconcile(alice, "alice-private", lost.operationKey))).code,
        "OUTCOME_UNCERTAIN",
      );
      assert.equal(
        (yield* Effect.flip(gateway.reconcile(alice, "alice-private", lost.operationKey))).code,
        "OPERATION_ABANDONED",
      );
      notes.set(deferred.ref, deferred.note);
      assert.equal((yield* Effect.flip(gateway.correct(alice, lost))).code, "OPERATION_ABANDONED");
      const replaced = yield* gateway.correct(alice, {
        ...lost,
        operationKey: "private-correction-replacement",
        content: "Replacement correction",
      });
      assert.equal(replaced.version, 3);
      assert.notEqual(replaced.contentRef, deferred.ref);
      assert.equal(notes.get(deferred.ref), deferred.note);
      assert.equal(writes, writesBeforeRecovery + 2);
      assert.equal(
        (yield* gateway.read(alice, "alice-private", privateRecord.recordId)).content,
        "Replacement correction",
      );
      const [archive] = yield* sql<{
        decisionRevision: number;
        preparationRevision: number;
        ref: string;
        reason: string;
      }>`
        SELECT scope_revision AS decisionRevision, reason,
          json_extract(revision_json, '$.scopeRevision') AS preparationRevision,
          json_extract(revision_json, '$.contentRef') AS ref
        FROM slp_memory_abandonments WHERE record_id = ${privateRecord.recordId}
      `;
      assert.deepEqual(
        { ...archive },
        {
          decisionRevision: 3,
          preparationRevision: 2,
          ref: deferred.ref,
          reason: "NOT_FOUND",
        },
      );

      const damaged = {
        ...lost,
        operationKey: "private-correction-damaged",
        expectedVersion: 3,
        effectiveFrom: day(5),
      };
      deferWriteOnce = true;
      assert.equal((yield* Effect.flip(gateway.correct(alice, damaged))).code, "OUTCOME_UNCERTAIN");
      assert.ok(deferred);
      notes.set(deferred.ref, encodeNote("Different immutable content"));
      scopeRevision = 4;
      assert.equal(
        (yield* Effect.flip(gateway.reconcile(alice, "alice-private", damaged.operationKey))).code,
        "OPERATION_ABANDONED",
      );
      assert.equal(
        (yield* gateway.read(alice, "alice-private", privateRecord.recordId)).version,
        3,
      );
      const upgraded = yield* gateway.reconcile(alice, "alice-private", legacyKey);
      assert.equal(upgraded.contentRef, legacyRef);
      assert.equal(upgraded.scopeRevision, 4);
      assert.equal(writes, writesBeforeRecovery + 3);

      const renewed = {
        ...damaged,
        operationKey: "private-correction-renewed",
        sourceIds: ["renewed-source"],
        content: "Retained under the old grant",
      };
      failReadOnce = true;
      assert.equal((yield* Effect.flip(gateway.correct(alice, renewed))).code, "OUTCOME_UNCERTAIN");
      const [pendingRenewal] = yield* sql<{
        operationId: string;
        revisionJson: string;
        ref: string;
      }>`
        SELECT operation_id AS operationId, revision_json AS revisionJson,
          json_extract(revision_json, '$.contentRef') AS ref
        FROM slp_memory_mutations WHERE record_id = ${privateRecord.recordId} AND phase = 'PENDING'
      `;
      assert.ok(pendingRenewal);
      const retained = notes.get(pendingRenewal.ref);
      assert.equal(retained, encodeNote(renewed.content));
      const beforeAbandon = writes;
      grantRevisions.set("renewed-source", 2);
      assert.equal((yield* Effect.flip(gateway.correct(alice, renewed))).code, "SCOPE_DENIED");
      assert.equal(
        (yield* Effect.flip(gateway.reconcile(alice, "alice-private", renewed.operationKey))).code,
        "SCOPE_DENIED",
      );
      const newCorrection = {
        ...renewed,
        operationKey: "private-correction-after-renewal",
        sourceIds: ["replacement-source"],
        content: "Approved replacement",
      };
      assert.equal(
        (yield* Effect.flip(gateway.correct(alice, newCorrection))).code,
        "VERSION_CONFLICT",
      );
      const { default: renewedGrantMigration } = yield* Effect.promise(
        () => import("../../persistence/Migrations/127_SlpMemoryStaleGrants.ts"),
      );
      const archiveBefore = yield* sql`SELECT * FROM slp_memory_abandonments ORDER BY operation_id`;
      assert.deepEqual(
        yield* migrate({
          loader: Migrator.fromRecord({
            ...originalMigrations,
            "126_SlpMemoryAbandonments": recoveryMigration,
            "127_SlpMemoryStaleGrants": renewedGrantMigration,
          }),
        }),
        [[127, "SlpMemoryStaleGrants"]],
      );
      assert.deepEqual(
        yield* sql`SELECT * FROM slp_memory_abandonments ORDER BY operation_id`,
        archiveBefore,
      );
      assert.equal(
        (yield* Effect.flip(gateway.abandon(bob, "alice-private", renewed.operationKey))).code,
        "SCOPE_DENIED",
      );
      deniedArtifacts.add("private-correction");
      assert.equal(
        (yield* Effect.flip(gateway.abandon(alice, "alice-private", renewed.operationKey))).code,
        "SCOPE_DENIED",
      );
      deniedArtifacts.delete("private-correction");
      grantRevisions.set("renewed-source", 1);
      assert.equal(
        (yield* Effect.flip(gateway.abandon(alice, "alice-private", renewed.operationKey))).code,
        "VALIDATION_ERROR",
      );
      grantRevisions.set("renewed-source", 2);
      const abandoned = yield* gateway.abandon(alice, "alice-private", renewed.operationKey);
      assert.equal(abandoned.operationId, pendingRenewal.operationId);
      assert.equal(abandoned.reason, "STALE_SOURCE_GRANT");
      assert.equal(abandoned.scopeRevision, 4);
      assert.deepEqual(
        yield* gateway.abandon(alice, "alice-private", renewed.operationKey),
        abandoned,
      );
      const [savedAbandonment] = yield* sql<{ revisionJson: string; actor: string }>`
        SELECT revision_json AS revisionJson, actor_principal AS actor
        FROM slp_memory_abandonments WHERE operation_id = ${pendingRenewal.operationId}
      `;
      assert.equal(savedAbandonment?.revisionJson, pendingRenewal.revisionJson);
      assert.equal(savedAbandonment?.actor, "alice");
      assert.equal(
        (yield* Effect.flip(gateway.correct(alice, renewed))).code,
        "OPERATION_ABANDONED",
      );
      assert.equal(
        (yield* gateway.read(alice, "alice-private", privateRecord.recordId)).version,
        3,
      );
      const afterRenewal = yield* gateway.correct(alice, newCorrection);
      assert.equal(afterRenewal.version, 4);
      assert.notEqual(afterRenewal.contentRef, pendingRenewal.ref);
      assert.equal(notes.get(pendingRenewal.ref), retained);
      assert.equal(writes, beforeAbandon + 1);
    }).pipe(
      Effect.provideService(Clock.Clock, clock),
      Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" })),
    ),
  );
});

const executable = process.env.SLP_TEST_BASIC_MEMORY;
const binaryDigest = process.env.SLP_TEST_BASIC_MEMORY_SHA256;
it.skipIf(executable === undefined || binaryDigest === undefined)(
  "reads back the accepted revision from pinned Basic Memory over private stdio",
  async () => {
    assert.ok(executable && binaryDigest);
    const { BasicMemorySidecar, layerBasicMemorySidecar } = await import("./BasicMemorySidecar.ts");
    const { makeSlpMemory } = await import("./SlpMemory.ts");
    const { digest, encodeNote } = await import("./MemoryTypes.ts");
    const { default: migration } = await import("../../persistence/Migrations/125_SlpMemory.ts");
    const { default: recoveryMigration } =
      await import("../../persistence/Migrations/126_SlpMemoryAbandonments.ts");
    const { default: renewedGrantMigration } =
      await import("../../persistence/Migrations/127_SlpMemoryStaleGrants.ts");
    const root = await mkdtemp(join(process.env.TEMP ?? process.cwd(), "slp-bm-"));
    const layer = Layer.merge(
      layerBasicMemorySidecar({ executable, binaryDigest, root }).pipe(
        Layer.provide(NodeServices.layer),
      ),
      NodeSqliteClient.layer({ filename: join(root, "control.sqlite") }),
    );
    const body = "source-backed content with Unicode π and exact trailing space ";
    await Effect.runPromise(
      Effect.gen(function* () {
        const sidecar = yield* BasicMemorySidecar;
        const sql = yield* SqlClient;
        yield* sql`PRAGMA foreign_keys=ON`;
        yield* migration;
        yield* recoveryMigration;
        yield* renewedGrantMigration;
        const gateway = makeSlpMemory(sql, sidecar, {
          scope: (actor, id) =>
            Effect.succeed({
              id,
              projectId: actor.projectId,
              audience: id === "private-a" ? "private" : "project",
              ownerPrincipalId: id === "private-a" ? "alice" : null,
              revision: 1,
            }),
          source: (_actor, artifactId) =>
            Effect.succeed({
              artifactId,
              sourceDigest: digest("real test artifact " + artifactId),
              locator: "artifact:" + artifactId,
              capturedAt: day(1),
              grantRevision: 1,
            }),
        });
        const adapterRef = "slp-notes/probe/immutable.md";
        const adapterNote = encodeNote(body);
        assert.equal(yield* sidecar.read("slp-notes/probe/absent.md"), undefined);
        yield* sidecar.write(adapterRef, adapterNote).pipe(Effect.ignore);
        const accepted = yield* sidecar.read(adapterRef);
        assert.equal(accepted?.note, adapterNote);
        assert.match(accepted?.acceptedDigest ?? "", /^sha256:[0-9a-f]{64}$/);
        console.info(
          JSON.stringify({
            probe: "Basic Memory MCP",
            version: "1.0.0",
            acceptedDigest: accepted?.acceptedDigest,
          }),
        );

        const privateInput = {
          scopeId: "private-a",
          operationKey: "first",
          kind: "observation" as const,
          content: body,
          sourceIds: ["first"],
          observedAt: day(1),
        };
        const original = yield* gateway.ingest(alice, privateInput);
        assert.equal(
          (yield* gateway.read(alice, privateInput.scopeId, original.recordId)).content,
          body,
        );
        assert.equal(
          (yield* Effect.flip(gateway.read(bob, privateInput.scopeId, original.recordId))).code,
          "SCOPE_DENIED",
        );
        assert.deepEqual(yield* gateway.ingest(alice, privateInput), original);
        const shared = yield* gateway.ingest(alice, {
          ...privateInput,
          scopeId: "project",
          operationKey: "shared",
        });
        assert.equal(
          (yield* gateway.query(bob, { scopeId: "project" })).hits[0]?.recordId,
          shared.recordId,
        );
        assert.equal(
          (yield* gateway.reconcile(alice, "project", "shared")).acceptedDigest,
          shared.acceptedDigest,
        );
        const corrected = yield* gateway.correct(alice, {
          scopeId: "project",
          operationKey: "shared-correction",
          recordId: shared.recordId,
          expectedVersion: 1,
          content: body + "corrected",
          sourceIds: ["corrected"],
          observedAt: day(2),
          effectiveFrom: day(2),
        });
        assert.equal(corrected.version, 2);
        assert.equal(corrected.supersedesVersion, 1);
        const found = (yield* gateway.query(bob, { scopeId: "project", asOf: day(2) })).hits[0];
        assert.equal(found?.content, body + "corrected");
        assert.equal(found?.contentDigest, digest(encodeNote(body + "corrected")));
        assert.equal(
          (yield* sidecar.read(corrected.contentRef))?.acceptedDigest,
          corrected.acceptedDigest,
        );
        const [persisted] = yield* sql<{ version: number; acceptedDigest: string }>`
          SELECT version, accepted_digest AS acceptedDigest FROM slp_memory_revisions
          WHERE record_id = ${shared.recordId} AND version = 2
        `;
        assert.equal(persisted?.acceptedDigest, corrected.acceptedDigest);
        assert.equal(persisted?.version, 2);
        console.info(
          JSON.stringify({
            probe: "gateway with real sidecar and SQLite",
            privateDenied: true,
            replayed: true,
            correctionVersion: corrected.version,
            queryContentDigest: found?.contentDigest,
            acceptedDigest: corrected.acceptedDigest,
            authority: "fixture",
          }),
        );
      }).pipe(Effect.provide(layer)),
    );
  },
  210_000,
);
