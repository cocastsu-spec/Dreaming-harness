// @effect-diagnostics-next-line nodeBuiltinImport:off -- Stable request fingerprints are synchronous.
import { createHash, randomUUID } from "node:crypto";

import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { SqlClient } from "effect/sql/SqlClient";

export class BotInboxError extends Schema.TaggedError<BotInboxError>()("BotInboxError", {
  code: Schema.Literals([
    "INVALID",
    "SCOPE_DENIED",
    "IDEMPOTENCY_CONFLICT",
    "VERSION_CONFLICT",
    "STALE_GENERATION",
    "EXPIRED",
    "LOOP_DENIED",
    "STORE_ERROR",
  ]),
}) {}

/** The transport or internal policy resolver supplies this identity after authorization. */
export interface BotOwner {
  readonly projectId: string;
  readonly principalId: string;
  readonly stableOperationOwnerId: string;
}

type OwnerScope = Pick<BotOwner, "projectId" | "stableOperationOwnerId">;

/** An already-authorized grant for one stable source principal and one recipient. */
export interface BotDeliveryGrant {
  readonly projectId: string;
  readonly botId: string;
  readonly sourcePrincipal: string;
}

export interface BotProfileInput {
  readonly displayName: string;
  readonly missionTemplateRef: string;
  readonly policyRevision: number;
  readonly memoryScopeRefs: ReadonlyArray<string>;
  readonly skillBindings: ReadonlyArray<string>;
  readonly runtimeProfileRef: string;
  readonly budgetPolicyRef: string;
}

export interface BotProfile extends BotProfileInput {
  readonly id: string;
  readonly projectId: string;
  readonly ownerPrincipalId: string;
  readonly version: number;
  readonly generation: number;
  readonly state: "ENABLED" | "PAUSED";
  readonly enabledSince: number;
}

export interface BotDelivery {
  readonly eventKey: string;
  readonly payload: string;
  readonly expiresAt: number;
  readonly ancestors: ReadonlyArray<string>;
}

export interface InboxReceipt {
  readonly id: string;
  readonly botId: string;
  readonly sourcePrincipal: string;
  readonly eventKey: string;
  readonly payloadDigest: string;
  readonly receivedAt: number;
  readonly expiresAt: number;
  readonly generation: number;
}

interface InboxItem extends InboxReceipt {
  readonly state: "PENDING" | "HELD" | "EXPIRED";
}

export class BotInbox extends Context.Service<
  BotInbox,
  {
    readonly create: (
      owner: BotOwner,
      operationKey: string,
      input: BotProfileInput,
    ) => Effect.Effect<BotProfile, BotInboxError>;
    readonly setEnabled: (
      owner: BotOwner,
      operationKey: string,
      botId: string,
      expectedVersion: number,
      enabled: boolean,
    ) => Effect.Effect<BotProfile, BotInboxError>;
    readonly read: (owner: OwnerScope, botId: string) => Effect.Effect<BotProfile, BotInboxError>;
    readonly list: (
      owner: OwnerScope,
      botId: string,
    ) => Effect.Effect<ReadonlyArray<InboxItem>, BotInboxError>;
    readonly enqueue: (
      grant: BotDeliveryGrant,
      delivery: BotDelivery,
    ) => Effect.Effect<InboxReceipt, BotInboxError>;
    readonly acceptScheduleInTransaction: (
      grant: BotDeliveryGrant,
      delivery: BotDelivery,
      generation: number,
      scheduledAt: number,
    ) => Effect.Effect<InboxReceipt, BotInboxError>;
  }
>()("t3/slp/bots/BotInbox") {}

const fail = (code: BotInboxError["code"]) => new BotInboxError({ code });
const mapStore = Effect.mapError((error: unknown) =>
  error instanceof BotInboxError ? error : fail("STORE_ERROR"),
);
const digest = (value: string) => createHash("sha256").update(value, "utf8").digest("hex");
const validKey = (value: string) =>
  typeof value === "string" && value.length > 0 && value.length <= 256 && value.trim() === value;
const validRefs = (values: ReadonlyArray<string>) =>
  Array.isArray(values) && values.length <= 64 && values.every(validKey);
const validOwner = (owner: OwnerScope) =>
  validKey(owner.projectId) && validKey(owner.stableOperationOwnerId);
export const validInboxPayload = (value: string) =>
  typeof value === "string" && Buffer.byteLength(value, "utf8") <= 16 * 1024;

const ProfileInput = Schema.Struct({
  displayName: Schema.String,
  missionTemplateRef: Schema.String,
  policyRevision: Schema.Number,
  memoryScopeRefs: Schema.Array(Schema.String),
  skillBindings: Schema.Array(Schema.String),
  runtimeProfileRef: Schema.String,
  budgetPolicyRef: Schema.String,
});
const Profile = ProfileInput.mapFields((fields) => ({
  ...fields,
  id: Schema.String,
  projectId: Schema.String,
  ownerPrincipalId: Schema.String,
  version: Schema.Number,
  generation: Schema.Number,
  state: Schema.Literals(["ENABLED", "PAUSED"]),
  enabledSince: Schema.Number,
}));
const decodeInput = Schema.decodeUnknownEffect(Schema.fromJsonString(ProfileInput));
const decodeProfile = Schema.decodeUnknownEffect(Schema.fromJsonString(Profile));
const normalizeProfile = (input: BotProfileInput): BotProfileInput => ({
  displayName: input.displayName,
  missionTemplateRef: input.missionTemplateRef,
  policyRevision: input.policyRevision,
  memoryScopeRefs: input.memoryScopeRefs,
  skillBindings: input.skillBindings,
  runtimeProfileRef: input.runtimeProfileRef,
  budgetPolicyRef: input.budgetPolicyRef,
});

interface ProfileRow extends Omit<BotProfile, keyof BotProfileInput> {
  readonly profileJson: string;
}

const make = Effect.gen(function* () {
  const sql = yield* SqlClient;
  const columns = sql`bot_id AS id, project_id AS projectId, owner_principal_id AS ownerPrincipalId,
    version, generation, state, enabled_since AS enabledSince, profile_json AS profileJson`;
  const inboxColumns = sql`item_id AS id, bot_id AS botId, source_principal AS sourcePrincipal,
    event_key AS eventKey, payload_digest AS payloadDigest, received_at AS receivedAt,
    expires_at AS expiresAt, generation`;

  const read = Effect.fn("BotInbox.read")(function* (owner: OwnerScope, botId: string) {
    if (!validOwner(owner) || !validKey(botId)) return yield* fail("INVALID");
    const [row] = yield* sql<ProfileRow>`SELECT ${columns} FROM slp_bot_profiles
      WHERE project_id = ${owner.projectId} AND stable_owner_id = ${owner.stableOperationOwnerId}
      AND bot_id = ${botId}`.pipe(mapStore);
    if (!row) return yield* fail("SCOPE_DENIED");
    const { profileJson, ...identity } = row;
    return { ...(yield* decodeInput(profileJson).pipe(mapStore)), ...identity };
  });

  const mutate = Effect.fn("BotInbox.mutate")(function* (
    owner: BotOwner,
    action: "create" | "enablement",
    key: string,
    fingerprint: string,
    change: Effect.Effect<BotProfile, BotInboxError>,
  ) {
    if (!validOwner(owner) || !validKey(owner.principalId) || !validKey(key)) {
      return yield* fail("INVALID");
    }
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          const [existing] = yield* sql<{
            readonly requestDigest: string;
            readonly receipt: string;
          }>`
        SELECT request_digest AS requestDigest, receipt_json AS receipt FROM slp_bot_operations
        WHERE project_id = ${owner.projectId} AND stable_owner_id = ${owner.stableOperationOwnerId}
        AND action = ${action} AND operation_key = ${key}`;
          if (existing) {
            if (existing.requestDigest !== fingerprint) return yield* fail("IDEMPOTENCY_CONFLICT");
            return yield* decodeProfile(existing.receipt);
          }
          const receipt = yield* change;
          yield* sql`INSERT INTO slp_bot_operations
        (project_id, stable_owner_id, action, operation_key, request_digest, receipt_json)
        VALUES (${owner.projectId}, ${owner.stableOperationOwnerId}, ${action}, ${key},
          ${fingerprint}, ${JSON.stringify(receipt)})`;
          return receipt;
        }),
      )
      .pipe(mapStore);
  });

  const create = Effect.fn("BotInbox.create")(function* (
    owner: BotOwner,
    operationKey: string,
    input: BotProfileInput,
  ) {
    if (
      !validKey(input.displayName) ||
      !validKey(input.missionTemplateRef) ||
      !Number.isSafeInteger(input.policyRevision) ||
      input.policyRevision < 1 ||
      !validRefs(input.memoryScopeRefs) ||
      !validRefs(input.skillBindings) ||
      !validKey(input.runtimeProfileRef) ||
      !validKey(input.budgetPolicyRef)
    ) {
      return yield* fail("INVALID");
    }
    const config = normalizeProfile(input);
    const json = JSON.stringify(config);
    return yield* mutate(
      owner,
      "create",
      operationKey,
      digest(json),
      Effect.gen(function* () {
        const enabledSince = yield* Clock.currentTimeMillis;
        const id = "bot:" + randomUUID();
        yield* sql`INSERT INTO slp_bot_profiles
        (bot_id, project_id, owner_principal_id, stable_owner_id, profile_json,
          version, generation, state, enabled_since)
        VALUES (${id}, ${owner.projectId}, ${owner.principalId}, ${owner.stableOperationOwnerId},
          ${json}, 1, 1, 'ENABLED', ${enabledSince})`.pipe(mapStore);
        return {
          ...config,
          id,
          projectId: owner.projectId,
          ownerPrincipalId: owner.principalId,
          version: 1,
          generation: 1,
          state: "ENABLED",
          enabledSince,
        };
      }),
    );
  });

  const setEnabled = Effect.fn("BotInbox.setEnabled")(function* (
    owner: BotOwner,
    operationKey: string,
    botId: string,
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
    const fingerprint = digest(JSON.stringify([botId, expectedVersion, enabled]));
    return yield* mutate(
      owner,
      "enablement",
      operationKey,
      fingerprint,
      Effect.gen(function* () {
        const current = yield* read(owner, botId);
        if (current.version !== expectedVersion) return yield* fail("VERSION_CONFLICT");
        const state = enabled ? "ENABLED" : "PAUSED";
        if (state === current.state) return current;
        const now = yield* Clock.currentTimeMillis;
        const enabledSince = Math.max(now, current.enabledSince);
        yield* sql`UPDATE slp_bot_profiles SET version = version + 1, generation = generation + 1,
        state = ${state}, enabled_since = ${enabledSince} WHERE bot_id = ${botId}`.pipe(mapStore);
        if (!enabled) {
          yield* sql`UPDATE slp_bot_inbox SET state = CASE
          WHEN expires_at <= ${now} THEN 'EXPIRED' ELSE 'HELD' END
          WHERE bot_id = ${botId} AND state = 'PENDING'`.pipe(mapStore);
        }
        return {
          ...current,
          state,
          enabledSince,
          version: current.version + 1,
          generation: current.generation + 1,
        };
      }),
    );
  });

  const accept = Effect.fn("BotInbox.accept")(function* (
    grant: BotDeliveryGrant,
    delivery: BotDelivery,
    scheduled?: { readonly generation: number; readonly at: number },
  ) {
    if (
      !validKey(grant.projectId) ||
      !validKey(grant.botId) ||
      !validKey(grant.sourcePrincipal) ||
      !validKey(delivery.eventKey) ||
      !validInboxPayload(delivery.payload) ||
      !Number.isSafeInteger(delivery.expiresAt) ||
      !Array.isArray(delivery.ancestors)
    ) {
      return yield* fail("INVALID");
    }
    const [bot] = yield* sql<Pick<BotProfile, "generation" | "state" | "enabledSince">>`
      SELECT generation, state, enabled_since AS enabledSince FROM slp_bot_profiles
      WHERE project_id = ${grant.projectId} AND bot_id = ${grant.botId}`;
    if (!bot) return yield* fail("SCOPE_DENIED");
    if (delivery.ancestors.length > 8) return yield* fail("LOOP_DENIED");
    if (!delivery.ancestors.every(validKey)) return yield* fail("INVALID");
    if (
      new Set(delivery.ancestors).size !== delivery.ancestors.length ||
      delivery.ancestors.includes(grant.botId)
    )
      return yield* fail("LOOP_DENIED");
    if (
      scheduled &&
      (bot.state !== "ENABLED" ||
        bot.generation !== scheduled.generation ||
        scheduled.at < bot.enabledSince)
    )
      return yield* fail("STALE_GENERATION");
    const payloadDigest = "sha256:" + digest(delivery.payload);
    const [prior] = yield* sql<InboxReceipt>`
      SELECT ${inboxColumns} FROM slp_bot_inbox
      WHERE bot_id = ${grant.botId} AND source_principal = ${grant.sourcePrincipal}
      AND event_key = ${delivery.eventKey}`;
    if (prior) {
      if (prior.payloadDigest !== payloadDigest) return yield* fail("IDEMPOTENCY_CONFLICT");
      return { ...prior };
    }
    const receivedAt = yield* Clock.currentTimeMillis;
    if (delivery.expiresAt <= receivedAt) return yield* fail("EXPIRED");
    const ancestorJson = JSON.stringify(delivery.ancestors);
    const fingerprint = digest(JSON.stringify([payloadDigest, delivery.expiresAt, ancestorJson]));
    const id = "inbox:" + randomUUID();
    yield* sql`INSERT INTO slp_bot_inbox
      (item_id, bot_id, source_principal, event_key, request_digest, payload_digest, payload,
        ancestors_json, received_at, expires_at, generation, state)
      VALUES (${id}, ${grant.botId}, ${grant.sourcePrincipal}, ${delivery.eventKey}, ${fingerprint},
        ${payloadDigest}, ${delivery.payload}, ${ancestorJson}, ${receivedAt}, ${delivery.expiresAt},
        ${bot.generation}, ${bot.state === "ENABLED" ? "PENDING" : "HELD"})`;
    return {
      id,
      botId: grant.botId,
      sourcePrincipal: grant.sourcePrincipal,
      eventKey: delivery.eventKey,
      payloadDigest,
      receivedAt,
      expiresAt: delivery.expiresAt,
      generation: bot.generation,
    } satisfies InboxReceipt;
  });

  const acceptScheduleInTransaction = Effect.fn("BotInbox.acceptScheduleInTransaction")(function* (
    grant: BotDeliveryGrant,
    delivery: BotDelivery,
    generation: number,
    scheduledAt: number,
  ) {
    if (Option.isNone(yield* Effect.serviceOption(sql.transactionService)))
      return yield* fail("STORE_ERROR");
    return yield* accept(grant, delivery, { generation, at: scheduledAt }).pipe(mapStore);
  });

  const enqueue = Effect.fn("BotInbox.enqueue")((grant: BotDeliveryGrant, delivery: BotDelivery) =>
    sql.withTransaction(accept(grant, delivery)).pipe(mapStore),
  );

  const list = Effect.fn("BotInbox.list")(function* (owner: OwnerScope, botId: string) {
    yield* read(owner, botId);
    const now = yield* Clock.currentTimeMillis;
    return yield* sql<InboxItem>`SELECT ${inboxColumns}, CASE WHEN expires_at <= ${now}
      THEN 'EXPIRED' ELSE state END AS state FROM slp_bot_inbox WHERE bot_id = ${botId}
      ORDER BY received_at, item_id`.pipe(mapStore);
  });

  return BotInbox.of({ create, setEnabled, read, list, enqueue, acceptScheduleInTransaction });
});

export const layer = Layer.effect(BotInbox, make);
