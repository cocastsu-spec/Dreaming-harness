import assert from "node:assert/strict";

import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import { SqlClient } from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";

import migrate from "../../persistence/Migrations/128_SlpBotsAndSchedules.ts";
import * as BotInbox from "./BotInbox.ts";

const owner = { projectId: "project-a", principalId: "owner-a", stableOperationOwnerId: "owner-a" };
const profile = {
  displayName: "Research Bot",
  missionTemplateRef: "template-a",
  policyRevision: 1,
  memoryScopeRefs: ["memory-a"],
  skillBindings: ["skill-a@1"],
  runtimeProfileRef: "runtime-a",
  budgetPolicyRef: "budget-a",
};

it.effect(
  "upgrades a database and preserves exact scoped create and inbox receipts across reopen",
  () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const dir = yield* fs.makeTempDirectoryScoped({ prefix: "t3-slp-bot-inbox-" });
      const filename = path.join(dir, "statev2.sqlite");
      const database = () => NodeSqliteClient.layer({ filename });
      const open = () => BotInbox.layer.pipe(Layer.provideMerge(database()));
      yield* Effect.scoped(
        Effect.gen(function* () {
          const sql = yield* SqlClient;
          yield* sql`CREATE TABLE prior_data (value TEXT NOT NULL)`;
          yield* sql`INSERT INTO prior_data VALUES ('existing')`;
        }).pipe(Effect.provide(database())),
      );
      yield* TestClock.setTime(10_000);
      const written = yield* Effect.scoped(
        Effect.gen(function* () {
          const sql = yield* SqlClient;
          yield* sql.withTransaction(migrate);
          const inbox = yield* BotInbox.BotInbox;
          const saved = yield* inbox.create(owner, "create-key", profile);
          assert.equal(saved.version, 1);
          assert.equal(saved.generation, 1);
          const grant = {
            projectId: owner.projectId,
            botId: saved.id,
            sourcePrincipal: "sender-a",
          };
          const event = {
            eventKey: "event-1",
            payload: "ordinary input",
            expiresAt: 20_000,
            ancestors: [],
          };
          const copies = yield* Effect.forEach(
            Array.from({ length: 20 }),
            () => inbox.enqueue(grant, event),
            { concurrency: 20 },
          );
          const first = copies[0];
          assert.ok(first);
          assert.deepEqual(
            copies,
            Array.from({ length: 20 }, () => first),
          );
          const refreshed = yield* inbox.enqueue(grant, { ...event, expiresAt: 25_000 });
          assert.deepEqual(refreshed, first);
          const [stored] = yield* sql<{ readonly expiresAt: number }>`
            SELECT expires_at AS expiresAt FROM slp_bot_inbox WHERE item_id = ${first.id}`;
          assert.equal(stored?.expiresAt, 20_000);
          assert.equal(
            (yield* Effect.flip(inbox.enqueue(grant, { ...event, payload: "changed" }))).code,
            "IDEMPOTENCY_CONFLICT",
          );
          const second = yield* inbox.enqueue(grant, { ...event, eventKey: "event-2" });
          assert.notEqual(second.id, first.id);
          const denied = yield* Effect.all([
            Effect.flip(
              inbox.enqueue({ ...grant, projectId: "project-b" }, { ...event, eventKey: "cross" }),
            ),
            Effect.flip(inbox.enqueue(grant, { ...event, eventKey: "expired", expiresAt: 9_999 })),
            Effect.flip(
              inbox.enqueue(grant, { ...event, eventKey: "loop", ancestors: [saved.id] }),
            ),
          ]);
          assert.deepEqual(
            denied.map(({ code }) => code),
            ["SCOPE_DENIED", "EXPIRED", "LOOP_DENIED"],
          );
          return {
            saved,
            first,
            second,
            duplicateReplies: copies.length,
            deniedCodes: denied.map(({ code }) => code),
          };
        }).pipe(Effect.provide(open())),
      );
      yield* Effect.scoped(
        Effect.gen(function* () {
          const sql = yield* SqlClient;
          const inbox = yield* BotInbox.BotInbox;
          const [prior] = yield* sql<{ readonly value: string }>`SELECT value FROM prior_data`;
          assert.equal(prior?.value, "existing");
          assert.deepEqual(yield* inbox.create(owner, "create-key", profile), written.saved);
          assert.equal(
            (yield* Effect.flip(
              inbox.create(owner, "create-key", { ...profile, displayName: "Changed" }),
            )).code,
            "IDEMPOTENCY_CONFLICT",
          );
          assert.deepEqual(yield* inbox.read(owner, written.saved.id), written.saved);
          assert.equal(
            (yield* Effect.flip(
              inbox.read({ ...owner, stableOperationOwnerId: "other-owner" }, written.saved.id),
            )).code,
            "SCOPE_DENIED",
          );
          const items = yield* inbox.list(owner, written.saved.id);
          assert.deepEqual(
            new Set(items.map(({ id }) => id)),
            new Set([written.first.id, written.second.id]),
          );
          const [target] = yield* sql<{
            readonly count: number;
          }>`SELECT count(*) AS count FROM slp_bot_inbox`;
          assert.equal(target?.count, 2);
          yield* Effect.logInfo("W04A scoped inbox readback", {
            profileVersion: written.saved.version,
            duplicateReplies: written.duplicateReplies,
            inboxRows: target?.count,
            priorValue: prior?.value,
            deniedCodes: written.deniedCodes,
          });
        }).pipe(Effect.provide(open())),
      );
    }).pipe(Effect.provide(NodeServices.layer)),
);
