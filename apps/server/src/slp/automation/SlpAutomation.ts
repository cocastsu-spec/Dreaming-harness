// @effect-diagnostics-next-line nodeBuiltinImport:off -- Stable schedule fingerprints are synchronous.
import { createHash, randomUUID } from "node:crypto";

import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { SqlClient } from "effect/sql/SqlClient";

import * as Scheduler from "../../scheduling/Scheduler.ts";
import * as BotInbox from "../bots/BotInbox.ts";
import {
  defaultMisfirePolicy,
  normalizeSchedule,
  planScheduleEnumeration,
  previewSchedule,
  validMisfirePolicy,
  type MisfirePolicy,
  type ScheduleSlot,
  type SlpSchedule,
} from "./SlpSchedule.ts";

export class SlpAutomationError extends Schema.TaggedError<SlpAutomationError>()(
  "SlpAutomationError",
  {
    code: Schema.Literals([
      "INVALID",
      "SCOPE_DENIED",
      "VERSION_CONFLICT",
      "IDEMPOTENCY_CONFLICT",
      "STORE_ERROR",
    ]),
  },
) {}

interface TriggerInput {
  readonly botId: string;
  readonly schedule: SlpSchedule;
  readonly payload: string;
  readonly policy?: MisfirePolicy;
}

interface Trigger {
  readonly id: string;
  readonly projectId: string;
  readonly botId: string;
  readonly version: number;
  readonly generation: number;
  readonly scheduleRevision: number;
  readonly policyRevision: number;
  readonly state: "ENABLED" | "PAUSED";
  readonly schedule: SlpSchedule;
  readonly policy: MisfirePolicy;
}

interface Occurrence extends ScheduleSlot {
  readonly id: string;
  readonly operationKey: string;
  readonly triggerId: string;
  readonly scheduleRevision: number;
  readonly triggerGeneration: number;
  readonly botGeneration: number;
  readonly receivedAt: number;
  readonly expiresAt: number;
  readonly state: "DUE" | "DELIVERED" | "SKIPPED" | "EXPIRED" | "CANCELLED";
  readonly firstAt: number | null;
  readonly throughAt: number | null;
  readonly coalescedCount: number | null;
  readonly inboxId: string | null;
}

export class SlpAutomation extends Context.Service<
  SlpAutomation,
  {
    readonly create: (
      owner: BotInbox.BotOwner,
      operationKey: string,
      input: TriggerInput,
    ) => Effect.Effect<Trigger, SlpAutomationError>;
    readonly read: (
      owner: BotInbox.BotOwner,
      triggerId: string,
    ) => Effect.Effect<Trigger, SlpAutomationError>;
    readonly preview: (
      owner: BotInbox.BotOwner,
      triggerId: string,
    ) => Effect.Effect<ReadonlyArray<ScheduleSlot>, SlpAutomationError>;
    readonly list: (
      owner: BotInbox.BotOwner,
      triggerId: string,
    ) => Effect.Effect<ReadonlyArray<Occurrence>, SlpAutomationError>;
    readonly setEnabled: (
      owner: BotInbox.BotOwner,
      triggerId: string,
      expectedVersion: number,
      enabled: boolean,
    ) => Effect.Effect<Trigger, SlpAutomationError>;
    readonly enumerate: () => Effect.Effect<void, SlpAutomationError>;
    readonly sweep: () => Effect.Effect<void, SlpAutomationError>;
  }
>()("t3/slp/automation/SlpAutomation") {}

const fail = (code: SlpAutomationError["code"]) => new SlpAutomationError({ code });
const mapStore = Effect.mapError((error: unknown) =>
  error instanceof SlpAutomationError ? error : fail("STORE_ERROR"),
);
const mapBot = Effect.mapError((error: BotInbox.BotInboxError) =>
  fail(error.code === "SCOPE_DENIED" ? "SCOPE_DENIED" : "STORE_ERROR"),
);
const digest = (input: string) => createHash("sha256").update(input, "utf8").digest("hex");
const validKey = (value: string) =>
  typeof value === "string" && value.length > 0 && value.length <= 256 && value.trim() === value;

const StoredSchedule = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("once"), at: Schema.Number }),
  Schema.Struct({
    kind: Schema.Literal("interval"),
    anchorAt: Schema.Number,
    intervalMs: Schema.Number,
  }),
  Schema.Struct({
    kind: Schema.Literal("wall_clock"),
    timezone: Schema.String,
    timeOfDay: Schema.String,
    weekdays: Schema.optional(Schema.Array(Schema.Number)),
  }),
]);
const StoredPolicy = Schema.Struct({
  mode: Schema.Literals(["skip", "coalesce", "catch_up"]),
  maxEventAgeMs: Schema.Number,
  lateWindowMs: Schema.Number,
  catchUpLimit: Schema.Number,
});
const decodeSchedule = Schema.decodeUnknownEffect(Schema.fromJsonString(StoredSchedule));
const decodePolicy = Schema.decodeUnknownEffect(Schema.fromJsonString(StoredPolicy));

interface TriggerRow extends Omit<Trigger, "schedule" | "policy"> {
  readonly scheduleJson: string;
  readonly policyJson: string;
  readonly stableOwnerId: string;
  readonly definitionDigest: string;
  readonly payload: string;
  readonly enumeratedThrough: number;
  readonly nextDueAt: number | null;
}

const decodeTrigger = Effect.fn("SlpAutomation.decodeTrigger")(function* (row: TriggerRow) {
  const {
    scheduleJson,
    policyJson,
    stableOwnerId: _owner,
    definitionDigest: _digest,
    payload: _payload,
    enumeratedThrough: _cursor,
    nextDueAt: _next,
    ...identity
  } = row;
  return {
    ...identity,
    schedule: yield* decodeSchedule(scheduleJson),
    policy: yield* decodePolicy(policyJson),
  };
});

const make = Effect.gen(function* () {
  const sql = yield* SqlClient;
  const bots = yield* BotInbox.BotInbox;
  const triggerColumns = sql`t.trigger_id AS id, t.project_id AS projectId, t.bot_id AS botId,
    t.version, t.generation, t.schedule_revision AS scheduleRevision, t.policy_revision AS policyRevision,
    t.state, t.schedule_json AS scheduleJson, t.policy_json AS policyJson, t.payload,
    t.stable_owner_id AS stableOwnerId, t.definition_digest AS definitionDigest,
    c.enumerated_through AS enumeratedThrough, c.next_due_at AS nextDueAt`;
  const triggerRows = sql`FROM slp_automation_triggers t
    JOIN slp_automation_cursors c ON t.trigger_id = c.trigger_id AND t.schedule_revision = c.schedule_revision`;
  const occurrenceColumns = sql`occurrence_id AS id, occurrence_id AS operationKey, trigger_id AS triggerId,
    schedule_revision AS scheduleRevision, trigger_generation AS triggerGeneration,
    bot_generation AS botGeneration, due_at AS dueAt, scheduled_at AS scheduledAt,
    local_label AS localLabel, utc_offset AS offset, disposition, received_at AS receivedAt,
    expires_at AS expiresAt, state, first_at AS firstAt, through_at AS throughAt,
    coalesced_count AS coalescedCount, inbox_id AS inboxId`;

  const raw = Effect.fn("SlpAutomation.raw")(function* (triggerId: string) {
    return (yield* sql<TriggerRow>`SELECT ${triggerColumns} ${triggerRows}
      WHERE t.trigger_id = ${triggerId}`)[0];
  });

  const owned = Effect.fn("SlpAutomation.owned")(function* (
    owner: BotInbox.BotOwner,
    triggerId: string,
  ) {
    const row = yield* raw(triggerId).pipe(mapStore);
    if (
      !row ||
      row.projectId !== owner.projectId ||
      row.stableOwnerId !== owner.stableOperationOwnerId
    ) {
      return yield* fail("SCOPE_DENIED");
    }
    return row;
  });

  const read = Effect.fn("SlpAutomation.read")(function* (
    owner: BotInbox.BotOwner,
    triggerId: string,
  ) {
    return yield* decodeTrigger(yield* owned(owner, triggerId)).pipe(mapStore);
  });

  const create = Effect.fn("SlpAutomation.create")(function* (
    owner: BotInbox.BotOwner,
    operationKey: string,
    input: TriggerInput,
  ) {
    const schedule = normalizeSchedule(input.schedule);
    const candidate = input.policy ?? defaultMisfirePolicy;
    if (
      !schedule ||
      !validMisfirePolicy(candidate) ||
      !validKey(operationKey) ||
      !BotInbox.validInboxPayload(input.payload)
    )
      return yield* fail("INVALID");
    const policy = {
      mode: candidate.mode,
      maxEventAgeMs: candidate.maxEventAgeMs,
      lateWindowMs: candidate.lateWindowMs,
      catchUpLimit: candidate.catchUpLimit,
    };
    const fingerprint = digest(JSON.stringify([input.botId, schedule, policy, input.payload]));
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          const bot = yield* bots.read(owner, input.botId).pipe(mapBot);
          const [prior] = yield* sql<TriggerRow>`SELECT ${triggerColumns} ${triggerRows}
        WHERE t.project_id = ${owner.projectId} AND t.stable_owner_id = ${owner.stableOperationOwnerId}
        AND t.operation_key = ${operationKey}`;
          if (prior) {
            if (prior.definitionDigest !== fingerprint) return yield* fail("IDEMPOTENCY_CONFLICT");
            return yield* decodeTrigger(prior);
          }
          const now = yield* Clock.currentTimeMillis;
          const nextDueAt = previewSchedule(schedule, now)[0]?.dueAt;
          if (nextDueAt === undefined) return yield* fail("INVALID");
          const id = "trigger:" + randomUUID();
          yield* sql`INSERT INTO slp_automation_triggers
        (trigger_id, project_id, bot_id, stable_owner_id, operation_key, definition_digest, schedule_json,
          policy_json, policy_revision, payload, version, generation, schedule_revision, state)
        VALUES (${id}, ${owner.projectId}, ${bot.id}, ${owner.stableOperationOwnerId}, ${operationKey},
          ${fingerprint}, ${JSON.stringify(schedule)}, ${JSON.stringify(policy)}, ${bot.policyRevision},
          ${input.payload}, 1, 1, 1, 'ENABLED')`;
          yield* sql`INSERT INTO slp_automation_cursors
        (trigger_id, schedule_revision, enumerated_through, next_due_at)
        VALUES (${id}, 1, ${now}, ${nextDueAt})`;
          return {
            id,
            projectId: owner.projectId,
            botId: bot.id,
            version: 1,
            generation: 1,
            scheduleRevision: 1,
            policyRevision: bot.policyRevision,
            state: "ENABLED",
            schedule,
            policy,
          } as const;
        }),
      )
      .pipe(mapStore);
  });

  const setEnabled = Effect.fn("SlpAutomation.setEnabled")(function* (
    owner: BotInbox.BotOwner,
    triggerId: string,
    expectedVersion: number,
    enabled: boolean,
  ) {
    if (
      !Number.isSafeInteger(expectedVersion) ||
      expectedVersion < 1 ||
      typeof enabled !== "boolean"
    ) {
      return yield* fail("INVALID");
    }
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          const row = yield* owned(owner, triggerId);
          if (row.version !== expectedVersion) return yield* fail("VERSION_CONFLICT");
          const trigger = yield* decodeTrigger(row);
          const state = enabled ? "ENABLED" : "PAUSED";
          if (state === row.state) return trigger;
          yield* sql`UPDATE slp_automation_triggers SET state = ${state}, version = version + 1,
        generation = generation + 1 WHERE trigger_id = ${triggerId}`;
          const now = yield* Clock.currentTimeMillis;
          const through = Math.max(now, row.enumeratedThrough);
          const next = enabled
            ? (previewSchedule(trigger.schedule, through)[0]?.dueAt ?? null)
            : null;
          yield* sql`UPDATE slp_automation_cursors SET enumerated_through = ${through}, next_due_at = ${next}
        WHERE trigger_id = ${triggerId}`;
          return {
            ...trigger,
            state,
            version: trigger.version + 1,
            generation: trigger.generation + 1,
          };
        }),
      )
      .pipe(mapStore);
  });

  const preview = Effect.fn("SlpAutomation.preview")(function* (
    owner: BotInbox.BotOwner,
    triggerId: string,
  ) {
    const trigger = yield* read(owner, triggerId);
    return previewSchedule(trigger.schedule, yield* Clock.currentTimeMillis);
  });

  const list = Effect.fn("SlpAutomation.list")(function* (
    owner: BotInbox.BotOwner,
    triggerId: string,
  ) {
    yield* owned(owner, triggerId);
    return yield* sql<Occurrence>`SELECT ${occurrenceColumns} FROM slp_automation_occurrences
      WHERE trigger_id = ${triggerId} ORDER BY due_at, occurrence_id`.pipe(mapStore);
  });

  const enumerate = Effect.fn("SlpAutomation.enumerate")(function* () {
    const now = yield* Clock.currentTimeMillis;
    const due = yield* sql<{ readonly id: string }>`SELECT t.trigger_id AS id ${triggerRows}
      WHERE t.state = 'ENABLED' AND c.next_due_at <= ${now} ORDER BY c.next_due_at, t.trigger_id LIMIT 64`.pipe(
      mapStore,
    );
    for (const { id } of due) {
      yield* sql
        .withTransaction(
          Effect.gen(function* () {
            const row = yield* raw(id);
            if (!row || row.state !== "ENABLED" || row.nextDueAt === null || row.nextDueAt > now)
              return;
            const trigger = yield* decodeTrigger(row);
            const bot = yield* bots
              .read(
                { projectId: row.projectId, stableOperationOwnerId: row.stableOwnerId },
                row.botId,
              )
              .pipe(mapBot);
            const planned = planScheduleEnumeration(
              trigger.schedule,
              row.enumeratedThrough,
              now,
              trigger.policy,
            );
            for (const occurrence of planned.occurrences) {
              const { slot, state, firstAt, throughAt, coalescedCount } = occurrence;
              const slotKey =
                slot.scheduledAt === null ? "gap:" + slot.localLabel : "utc:" + slot.scheduledAt;
              const occurrenceId =
                "occurrence:" + digest(JSON.stringify([id, row.scheduleRevision, slotKey]));
              yield* sql`INSERT INTO slp_automation_occurrences
            (occurrence_id, trigger_id, schedule_revision, trigger_generation, bot_generation, slot_key,
              due_at, scheduled_at, local_label, utc_offset, disposition, received_at, expires_at,
              state, first_at, through_at, coalesced_count)
            VALUES (${occurrenceId}, ${id}, ${row.scheduleRevision}, ${row.generation}, ${bot.generation},
              ${slotKey}, ${slot.dueAt}, ${slot.scheduledAt}, ${slot.localLabel}, ${slot.offset},
              ${slot.disposition}, ${now}, ${slot.dueAt + trigger.policy.maxEventAgeMs},
              ${state}, ${firstAt}, ${throughAt}, ${coalescedCount})`;
            }
            const next = previewSchedule(trigger.schedule, planned.through)[0]?.dueAt ?? null;
            yield* sql`UPDATE slp_automation_cursors SET enumerated_through = ${planned.through}, next_due_at = ${next}
          WHERE trigger_id = ${id}`;
          }),
        )
        .pipe(mapStore);
    }
  });

  const settle = Effect.fn("SlpAutomation.settle")(function* (id: string) {
    yield* sql
      .withTransaction(
        Effect.gen(function* () {
          const [occurrence] =
            yield* sql<Occurrence>`SELECT ${occurrenceColumns} FROM slp_automation_occurrences
        WHERE occurrence_id = ${id} AND state = 'DUE'`;
          if (!occurrence || occurrence.scheduledAt === null) return;
          const trigger = yield* raw(occurrence.triggerId);
          const now = yield* Clock.currentTimeMillis;
          if (occurrence.dueAt > now) return;
          const mark = (
            state: "CANCELLED" | "EXPIRED",
          ) => sql`UPDATE slp_automation_occurrences SET state = ${state}
        WHERE occurrence_id = ${id} AND state = 'DUE'`;
          if (
            !trigger ||
            trigger.state !== "ENABLED" ||
            trigger.generation !== occurrence.triggerGeneration ||
            trigger.scheduleRevision !== occurrence.scheduleRevision
          ) {
            yield* mark("CANCELLED");
            return;
          }
          if (occurrence.expiresAt <= now) {
            yield* mark("EXPIRED");
            return;
          }
          const bot = yield* bots
            .read(
              { projectId: trigger.projectId, stableOperationOwnerId: trigger.stableOwnerId },
              trigger.botId,
            )
            .pipe(mapBot);
          if (bot.policyRevision !== trigger.policyRevision) {
            yield* mark("CANCELLED");
            return;
          }
          const admitted = yield* Effect.result(
            bots.acceptScheduleInTransaction(
              {
                projectId: trigger.projectId,
                botId: trigger.botId,
                sourcePrincipal: "schedule:" + trigger.id,
              },
              {
                eventKey: occurrence.operationKey,
                payload: trigger.payload,
                expiresAt: occurrence.expiresAt,
                ancestors: [],
              },
              occurrence.botGeneration,
              occurrence.scheduledAt,
            ),
          );
          if (admitted._tag === "Failure") {
            if (admitted.failure.code === "STALE_GENERATION") yield* mark("CANCELLED");
            else if (admitted.failure.code === "EXPIRED") yield* mark("EXPIRED");
            else return yield* fail("STORE_ERROR");
            return;
          }
          yield* sql`UPDATE slp_automation_occurrences SET state = 'DELIVERED', inbox_id = ${admitted.success.id}
        WHERE occurrence_id = ${id} AND state = 'DUE'`;
        }),
      )
      .pipe(mapStore);
  });

  const sweep = Effect.fn("SlpAutomation.sweep")(function* () {
    yield* enumerate();
    const now = yield* Clock.currentTimeMillis;
    const pending = yield* sql<{
      readonly id: string;
    }>`SELECT occurrence_id AS id FROM slp_automation_occurrences
      WHERE state = 'DUE' AND due_at <= ${now} ORDER BY due_at, occurrence_id LIMIT 64`.pipe(
      mapStore,
    );
    for (const { id } of pending) yield* settle(id);
  });

  return SlpAutomation.of({ create, read, preview, list, setEnabled, enumerate, sweep });
});

export const layer = Layer.effect(SlpAutomation, make);

export const layerScheduled = Layer.effectDiscard(
  Effect.gen(function* () {
    const scheduler = yield* Scheduler.Scheduler;
    const automation = yield* SlpAutomation;
    yield* scheduler.register("slp-automation", automation.sweep());
  }),
);
