import assert from "node:assert/strict";

import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import { SqlClient } from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";

import migrate from "../../persistence/Migrations/128_SlpBotsAndSchedules.ts";
import * as Scheduler from "../../scheduling/Scheduler.ts";
import { ServerActivation } from "../../serverActivation.ts";
import * as BotInbox from "../bots/BotInbox.ts";
import * as SlpAutomation from "./SlpAutomation.ts";

const owner = { projectId: "project-a", principalId: "owner-a", stableOperationOwnerId: "owner-a" };
const profile = {
  displayName: "Schedule Bot",
  missionTemplateRef: "template-a",
  policyRevision: 1,
  memoryScopeRefs: [],
  skillBindings: [],
  runtimeProfileRef: "runtime-a",
  budgetPolicyRef: "budget-a",
};

it.effect(
  "delivers through the native scheduler after activation and reopens one paired inbox receipt",
  () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const directory = yield* fs.makeTempDirectoryScoped({ prefix: "t3-slp-automation-" });
      const filename = path.join(directory, "statev2.sqlite");
      const databases = () => NodeSqliteClient.layer({ filename });
      const service = () =>
        SlpAutomation.layer.pipe(
          Layer.provideMerge(BotInbox.layer),
          Layer.provideMerge(databases()),
        );
      yield* TestClock.setTime(60_000);
      const inserted = yield* Effect.scoped(
        Effect.gen(function* () {
          const sql = yield* SqlClient;
          yield* sql.withTransaction(migrate);
          const bots = yield* BotInbox.BotInbox;
          const automation = yield* SlpAutomation.SlpAutomation;
          const bot = yield* bots.create(owner, "create", profile);
          const trigger = yield* automation.create(owner, "office-check", {
            botId: bot.id,
            schedule: { kind: "once", at: 65_000 },
            payload: "ordinary scheduled input",
          });
          assert.equal((yield* automation.preview(owner, trigger.id))[0]?.scheduledAt, 65_000);
          return { bot, trigger };
        }).pipe(Effect.provide(service())),
      );

      const activation = yield* Deferred.make<void>();
      const ran = yield* Deferred.make<void>();
      const observedScheduler = Layer.effect(
        Scheduler.Scheduler,
        Effect.map(Scheduler.Scheduler, (scheduler) =>
          Scheduler.Scheduler.of({
            register: (name, dueWork) =>
              scheduler.register(
                name,
                dueWork.pipe(Effect.tap(() => Deferred.succeed(ran, undefined))),
              ),
          }),
        ),
      ).pipe(Layer.provide(Scheduler.layer));
      const scheduled = SlpAutomation.layerScheduled.pipe(
        Layer.provide(observedScheduler),
        Layer.provideMerge(service()),
      );
      const delivery = yield* Effect.scoped(
        Effect.gen(function* () {
          const automation = yield* SlpAutomation.SlpAutomation;
          const bots = yield* BotInbox.BotInbox;
          yield* TestClock.setTime(70_000);
          assert.deepEqual(yield* bots.list(owner, inserted.bot.id), []);
          yield* Deferred.succeed(activation, undefined);
          yield* Deferred.await(ran);
          yield* Effect.all([automation.sweep(), automation.sweep()], { concurrency: 2 });
          const [item] = yield* bots.list(owner, inserted.bot.id);
          const [occurrence] = yield* automation.list(owner, inserted.trigger.id);
          assert.ok(item && occurrence);
          assert.equal(occurrence.state, "DELIVERED");
          assert.equal(occurrence.scheduledAt, 65_000);
          assert.equal(item.receivedAt, 70_000);
          assert.equal(occurrence.inboxId, item.id);
          assert.equal(occurrence.operationKey, item.eventKey);
          return { item, occurrence };
        }).pipe(
          Effect.provide(scheduled),
          Effect.provideService(ServerActivation, Deferred.await(activation)),
        ),
      );
      yield* Effect.scoped(
        Effect.gen(function* () {
          const sql = yield* SqlClient;
          const bots = yield* BotInbox.BotInbox;
          const automation = yield* SlpAutomation.SlpAutomation;
          yield* TestClock.setTime(64_000);
          yield* automation.sweep();
          yield* TestClock.setTime(80_000);
          yield* automation.sweep();
          assert.deepEqual(yield* bots.list(owner, inserted.bot.id), [delivery.item]);
          assert.deepEqual(yield* automation.list(owner, inserted.trigger.id), [
            delivery.occurrence,
          ]);
          const [occurrences] = yield* sql<{
            readonly count: number;
          }>`SELECT count(*) AS count FROM slp_automation_occurrences`;
          const [inbox] = yield* sql<{
            readonly count: number;
          }>`SELECT count(*) AS count FROM slp_bot_inbox`;
          assert.equal(occurrences?.count, 1);
          assert.equal(inbox?.count, 1);
          yield* Effect.logInfo("W04A native scheduler readback", {
            occurrenceRows: occurrences?.count,
            inboxRows: inbox?.count,
            scheduledAt: delivery.occurrence.scheduledAt,
            receivedAt: delivery.item.receivedAt,
            paired: delivery.occurrence.inboxId === delivery.item.id,
          });
        }).pipe(Effect.provide(service())),
      );
    }).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("holds enumerated work across a Bot pause and resume before final delivery", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    yield* sql.withTransaction(migrate);
    const bots = yield* BotInbox.BotInbox;
    const automation = yield* SlpAutomation.SlpAutomation;
    yield* TestClock.setTime(60_000);
    const bot = yield* bots.create(owner, "create", profile);
    const trigger = yield* automation.create(owner, "pause-case", {
      botId: bot.id,
      schedule: { kind: "interval", anchorAt: 120_000, intervalMs: 60_000 },
      payload: "ordinary interval input",
    });
    yield* TestClock.setTime(120_000);
    yield* Effect.all([automation.enumerate(), automation.enumerate()], { concurrency: 2 });
    assert.equal((yield* automation.list(owner, trigger.id))[0]?.state, "DUE");
    assert.equal((yield* automation.list(owner, trigger.id)).length, 1);
    yield* TestClock.setTime(119_000);
    yield* automation.sweep();
    assert.equal((yield* automation.list(owner, trigger.id))[0]?.state, "DUE");
    assert.deepEqual(yield* bots.list(owner, bot.id), []);
    yield* TestClock.setTime(120_000);
    const paused = yield* bots.setEnabled(owner, "pause", bot.id, 1, false);
    assert.equal(paused.generation, 2);
    assert.equal(paused.version, 2);
    assert.equal(paused.state, "PAUSED");
    assert.deepEqual(yield* bots.setEnabled(owner, "pause", bot.id, 1, false), paused);
    yield* TestClock.setTime(121_000);
    const resumed = yield* bots.setEnabled(owner, "resume", bot.id, 2, true);
    assert.equal(resumed.generation, 3);
    yield* automation.sweep();
    assert.deepEqual(yield* bots.list(owner, bot.id), []);
    assert.equal((yield* automation.list(owner, trigger.id))[0]?.state, "CANCELLED");
    yield* TestClock.setTime(180_000);
    yield* Effect.all([automation.sweep(), automation.sweep()], { concurrency: 2 });
    const inbox = yield* bots.list(owner, bot.id);
    assert.equal(inbox.length, 1);
    yield* Effect.logInfo("W04A pause fence readback", {
      pausedGeneration: paused.generation,
      resumedGeneration: resumed.generation,
      finalInboxCount: inbox.length,
    });
  }).pipe(
    Effect.provide(SlpAutomation.layer.pipe(Layer.provideMerge(BotInbox.layer))),
    Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" })),
  ),
);
