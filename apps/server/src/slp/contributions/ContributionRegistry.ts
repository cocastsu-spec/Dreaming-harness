// @effect-diagnostics-next-line nodeBuiltinImport:off -- Generation file names are internal identifiers.
import { randomUUID } from "node:crypto";
import * as KeyedLock from "@t3tools/shared/KeyedLock";
import { resolveSelfInvocation, type SelfInvocation } from "@t3tools/shared/nodeRuntime";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import { SqlClient } from "effect/sql/SqlClient";
import {
  SlpContributionReceipt,
  type SlpContributionOutcome,
  type SlpContributionRequest,
  type SlpContributionSnapshot,
} from "@t3tools/contracts";

import { ServerConfig } from "../../config.ts";
import { SlpToolRegistry, type ToolRef } from "../domain/tools/ToolRegistry.ts";
import { packagedRelease, sourceDigest, toolServer, validatePackagedRelease } from "./packagedRelease.ts";
import { prepareRecords, recordCount } from "./recordData.ts";

type Manifest = (typeof packagedRelease)[number];

interface Row {
  readonly id: string;
  readonly state: SlpContributionSnapshot["state"];
  readonly reason: SlpContributionOutcome | null;
  readonly activeVersion: number | null;
  readonly dataGeneration: string | null;
  readonly previousVersion: number | null;
  readonly previousGeneration: string | null;
  readonly cutoverRecords: number | null;
  readonly grantFence: number;
  readonly migration: SlpContributionSnapshot["migration"];
}

export class SlpContributionStoreError extends Schema.TaggedError<SlpContributionStoreError>()(
  "SlpContributionStoreError",
  {},
) {}

const storeError = Effect.mapError(() => new SlpContributionStoreError());
const decodeReceipt = Schema.decodeUnknownEffect(Schema.fromJsonString(SlpContributionReceipt));
const encodeReceipt = Schema.encodeEffect(Schema.fromJsonString(SlpContributionReceipt));
const packagedById = new Map(packagedRelease.map((entry) => [entry.id, entry]));
const generationName = /^[0-9a-f-]{36}$/;

export const makeContributionRegistry = Effect.fn("SlpContributionRegistry.make")(function* (
  sql: SqlClient,
  tools: SlpToolRegistry["Service"],
  root: string,
  invocation: SelfInvocation,
) {
  if (!validatePackagedRelease(packagedRelease)) return yield* new SlpContributionStoreError();
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const lock = yield* KeyedLock.make<string>();
  const dataPath = (generation: string | null) =>
    generation !== null && generationName.test(generation) ? path.join(root, generation + ".sqlite") : "";
  const lookup = Effect.fn("SlpContributionRegistry.lookup")(function* (id: string) {
    const [row] = yield* sql<Row>`SELECT contribution_id AS id, state, reason,
      active_version AS activeVersion, data_generation AS dataGeneration, previous_version AS previousVersion,
      previous_generation AS previousGeneration, cutover_record_count AS cutoverRecords,
      grant_fence AS grantFence, migration FROM slp_contributions WHERE contribution_id=${id}`.pipe(storeError);
    return row;
  });
  const view = (
    entry: Manifest,
    row: Row | undefined,
    refs?: readonly ToolRef[],
  ): SlpContributionSnapshot => ({
    id: entry.id,
    label: entry.label,
    owner: entry.owner,
    state: row?.state === "READY" && refs === undefined
      ? row.migration === "PREPARING" ? "DRAINING" : "DEGRADED"
      : row?.state ?? "DISABLED",
    reason: row?.state === "READY" && refs === undefined && row.migration !== "PREPARING"
      ? "BACKEND_UNAVAILABLE"
      : row?.reason ?? null,
    dependencies: entry.dependencies,
    activeVersion: row?.activeVersion ?? null,
    packagedVersion: entry.versions.at(-1) ?? entry.versions[0],
    rollbackVersion: row?.previousVersion ?? null,
    migration: row?.migration ?? "IDLE",
    sourceDigest: sourceDigest(entry),
    grantFence: row?.grantFence ?? 0,
    tools: refs?.map((tool) => ({ id: tool.id, name: tool.nativeName })) ?? [],
  });
  const snapshot = Effect.fn("SlpContributionRegistry.snapshot")(function* (entry: Manifest) {
    const row = yield* lookup(entry.id);
    const refs = row?.state === "READY" ? yield* tools.probe(entry.id) : undefined;
    return view(entry, row, refs);
  });
  const list = Effect.fn("SlpContributionRegistry.list")(function* () {
    return yield* Effect.forEach(packagedRelease, snapshot, { concurrency: "unbounded" });
  });
  const dependenciesReady = Effect.fn("SlpContributionRegistry.dependenciesReady")(function* (entry: Manifest) {
    for (const id of entry.dependencies) {
      const dependency = packagedById.get(id);
      if (dependency === undefined || (yield* snapshot(dependency)).state !== "READY") return false;
    }
    return true;
  });
  const persistReceipt = Effect.fn("SlpContributionRegistry.persistReceipt")(function* (
    principal: string,
    receipt: SlpContributionReceipt,
  ) {
    const encoded = yield* encodeReceipt(receipt).pipe(storeError);
    yield* sql`UPDATE slp_contribution_operations SET receipt_json=${encoded}
      WHERE principal=${principal} AND operation_key=${receipt.key} AND receipt_json IS NULL`.pipe(storeError);
    return receipt;
  });
  const startWorker = (
    entry: Manifest,
    version: number,
    generation: string | null,
    commit: (refs: readonly ToolRef[]) => Effect.Effect<unknown, unknown>,
  ) => {
    const file = dataPath(generation);
    if (entry.configSchema.kind === "records" && file.length === 0) {
      return Effect.fail("BACKEND_UNAVAILABLE" as const);
    }
    return tools.register(toolServer(entry, version, invocation, file), commit).pipe(
      Effect.mapError((error) => error.code === "STORE_ERROR"
        ? new SlpContributionStoreError()
        : "BACKEND_UNAVAILABLE" as const),
    );
  };

  // An unfinished copy never has the authority of the durable active pointer.
  yield* sql`UPDATE slp_contributions SET migration='INTERRUPTED' WHERE migration='PREPARING'`.pipe(storeError);
  yield* sql`UPDATE slp_contributions SET state='DISABLED' WHERE state='DRAINING'`.pipe(storeError);
  for (const entry of packagedRelease) {
    const row = yield* lookup(entry.id);
    if (row?.state !== "READY" || row.activeVersion === null ||
      !entry.versions.includes(row.activeVersion) || !(yield* dependenciesReady(entry))) continue;
    yield* startWorker(entry, row.activeVersion, row.dataGeneration, () => Effect.void).pipe(
      Effect.catchIf((error) => error === "BACKEND_UNAVAILABLE", () => Effect.void),
    );
  }
  const interrupted = yield* sql<{ principal: string; key: string; id: string }>`
    SELECT principal, operation_key AS key, contribution_id AS id FROM slp_contribution_operations
    WHERE receipt_json IS NULL`.pipe(storeError);
  for (const row of interrupted) {
    const entry = packagedById.get(row.id);
    yield* persistReceipt(row.principal, {
      key: row.key,
      outcome: "INTERRUPTED",
      module: entry === undefined ? null : yield* snapshot(entry),
    });
  }

  const command = Effect.fn("SlpContributionRegistry.command")(function* (
    principal: string,
    request: SlpContributionRequest,
  ) {
    const { id, key, action } = request;
    return yield* lock.withLock("contributions", Effect.gen(function* () {
      const [prior] = yield* sql<{ id: string; action: string; receipt: string | null }>`
        SELECT contribution_id AS id, action, receipt_json AS receipt FROM slp_contribution_operations
        WHERE principal=${principal} AND operation_key=${key}`.pipe(storeError);
      if (prior !== undefined) {
        if (prior.id !== id || prior.action !== action)
          return { key, outcome: "OPERATION_CONFLICT", module: null } as const;
        return prior.receipt === null
          ? { key, outcome: "INTERRUPTED", module: null } as const
          : yield* decodeReceipt(prior.receipt).pipe(storeError);
      }

      const now = yield* Clock.currentTimeMillis;
      yield* sql`INSERT INTO slp_contribution_operations(principal,operation_key,contribution_id,action,started_at)
        VALUES(${principal},${key},${id},${action},${now})`.pipe(storeError);
      const entry = packagedById.get(id);
      if (entry === undefined) return yield* persistReceipt(principal, {
        key, outcome: "UNKNOWN_CONTRIBUTION", module: null,
      });
      yield* sql`INSERT INTO slp_contributions(contribution_id,state) VALUES(${id},'DISABLED')
        ON CONFLICT DO NOTHING`.pipe(storeError);
      const old = yield* lookup(id);
      if (old === undefined) return yield* new SlpContributionStoreError();
      const finish = (outcome: SlpContributionOutcome) =>
        snapshot(entry).pipe(Effect.flatMap((module) => persistReceipt(principal, { key, outcome, module })));
      const setState = (state: Row["state"], reason: Row["reason"] = null) =>
        sql`UPDATE slp_contributions SET state=${state},reason=${reason} WHERE contribution_id=${id}`.pipe(storeError);

      if (action === "disable" || action === "remove") {
        const next = action === "remove" ? "REMOVED" : "DISABLED";
        if (old.state === next) return yield* finish("NO_CHANGE");
        for (const dependent of packagedRelease) {
          if (dependent.dependencies.includes(id) && (yield* lookup(dependent.id))?.state === "READY")
            return yield* finish("DEPENDENT_ACTIVE");
        }
        yield* tools.pause(id, sql`UPDATE slp_contributions SET state='DRAINING',
          grant_fence=grant_fence+1 WHERE contribution_id=${id}`).pipe(storeError);
        yield* tools.disable(id).pipe(storeError);
        return yield* sql.withTransaction(Effect.gen(function* () {
          yield* setState(next);
          return yield* finish("APPLIED");
        })).pipe(storeError);
      }

      if (!(yield* dependenciesReady(entry))) {
        if (old.state !== "READY") yield* setState("BLOCKED", "MISSING_DEPENDENCY");
        return yield* finish("MISSING_DEPENDENCY");
      }

      const version = action === "rollback" ? old.previousVersion
        : action === "upgrade" ? entry.versions.find((candidate) => candidate > (old.activeVersion ?? 0))
        : old.activeVersion ?? entry.versions[0];
      if (version == null || (action === "upgrade" && old.activeVersion === null) ||
        (action !== "enable" && old.state !== "READY") ||
        (action === "enable" && (yield* snapshot(entry)).state === "READY"))
        return yield* finish("NO_CHANGE");

      const copying = action === "upgrade" && entry.migrationPlan === "copy-records-v1-to-v2";
      const generation = action === "rollback" ? old.previousGeneration
        : entry.configSchema.kind === "records" && (copying || old.dataGeneration === null)
          ? randomUUID()
          : old.dataGeneration;
      const activatesNewFile = generation !== null && generation !== old.dataGeneration && action !== "rollback";
      const change = Effect.gen(function* () {
        if (action !== "enable" && !(yield* tools.pause(id).pipe(storeError)))
          return "INVOCATION_UNCERTAIN" as const;
        if (action === "rollback") {
          const count = yield* recordCount(dataPath(old.dataGeneration));
          if (count !== old.cutoverRecords) return "ROLLBACK_DATA_WRITTEN" as const;
        }
        if (activatesNewFile) {
          yield* sql.withTransaction(Effect.gen(function* () {
            yield* sql`UPDATE slp_contributions SET migration='PREPARING' WHERE contribution_id=${id}`;
            yield* sql`UPDATE slp_contribution_operations SET staged_generation=${generation}
              WHERE principal=${principal} AND operation_key=${key}`;
          })).pipe(storeError);
          yield* fs.makeDirectory(root, { recursive: true, mode: 0o700 }).pipe(
            Effect.mapError(() => "BACKEND_UNAVAILABLE" as const),
          );
          yield* prepareRecords(dataPath(generation), version, copying ? dataPath(old.dataGeneration) : undefined);
        }
        const cutoverRecords = copying ? yield* recordCount(dataPath(generation)) : old.cutoverRecords;
        const previousVersion = copying ? old.activeVersion : action === "rollback" ? null : old.previousVersion;
        const previousGeneration = copying ? old.dataGeneration : action === "rollback" ? null : old.previousGeneration;
        yield* startWorker(entry, version, generation, (refs) =>
          Effect.gen(function* () {
            yield* sql`UPDATE slp_contributions SET state='READY',reason=NULL,migration='IDLE',
              active_version=${version},data_generation=${generation},previous_version=${previousVersion},
              previous_generation=${previousGeneration},cutover_record_count=${cutoverRecords},
              grant_fence=grant_fence+${action === "enable" ? 0 : 1} WHERE contribution_id=${id}`;
            return yield* persistReceipt(principal, {
              key,
              outcome: "APPLIED",
              module: view(entry, yield* lookup(id), refs),
            });
          }),
        );
        return "APPLIED" as const;
      }).pipe(Effect.ensuring(tools.resume(id)));
      const result = yield* change.pipe(
        Effect.catchIf((error) => error === "BACKEND_UNAVAILABLE", () => Effect.succeed("BACKEND_UNAVAILABLE" as const)),
      );
      if (result === "APPLIED") {
        const [receipt] = yield* sql<{ json: string }>`SELECT receipt_json AS json
          FROM slp_contribution_operations WHERE principal=${principal} AND operation_key=${key}`.pipe(storeError);
        return yield* decodeReceipt(receipt?.json).pipe(storeError);
      }
      if (result === "BACKEND_UNAVAILABLE") {
        if (old.state !== "READY") yield* setState("DEGRADED", result);
        if (activatesNewFile) yield* sql`UPDATE slp_contributions SET migration='INTERRUPTED'
          WHERE contribution_id=${id}`.pipe(storeError);
      }
      return yield* finish(result);
    }).pipe(Effect.uninterruptible));
  });

  return { list, command };
});

export class SlpContributionRegistry extends Context.Service<
  SlpContributionRegistry,
  Effect.Success<ReturnType<typeof makeContributionRegistry>>
>()("t3/slp/SlpContributionRegistry") {}

export const layer = Layer.effect(
  SlpContributionRegistry,
  Effect.gen(function* () {
    const config = yield* ServerConfig;
    const path = yield* Path.Path;
    return yield* makeContributionRegistry(
      yield* SqlClient,
      yield* SlpToolRegistry,
      path.join(config.stateDir, "slp-contributions"),
      yield* resolveSelfInvocation(),
    );
  }),
);
