// @effect-diagnostics-next-line nodeBuiltinImport:off -- Content and stable operation IDs use synchronous SHA-256.
import { createHash, randomUUID } from "node:crypto";
import * as KeyedLock from "@t3tools/shared/KeyedLock";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import { SqlClient } from "effect/sql/SqlClient";
import { McpSchema } from "effect/ai";

import {
  McpInvocationContext,
  type McpInvocationScope,
} from "../../../mcp/McpInvocationContext.ts";
import { makeScopedToolClient } from "./ToolTransport.ts";
import { SlpNativeSendGate } from "../../integrations/SlpNativeSendGate.ts";

type EffectClass = "READ_ONLY" | "IDEMPOTENT" | "REVERSIBLE" | "QUERYABLE" | "OPAQUE_IRREVERSIBLE";
type Status =
  | "QUEUED"
  | "SENT"
  | "REJECTED"
  | "SUCCEEDED"
  | "FAILED"
  | "CANCEL_REQUESTED"
  | "UNCERTAIN";

export interface ToolPrincipal {
  readonly projectId: string;
  readonly missionId: string;
  readonly ownerId: string;
  readonly bindingId: string;
  readonly generation: number;
}

export interface ToolRef {
  readonly id: string;
  readonly serverId: string;
  readonly nativeName: string;
  readonly version: string;
  readonly schemaDigest: string;
  readonly effect: EffectClass;
}

interface ToolPolicy {
  readonly effect: EffectClass;
  readonly inputSchema: Schema.Json;
  readonly decoder: Schema.Decoder<unknown>;
  readonly bindInput?: (owner: ToolPrincipal, input: Readonly<Record<string, Schema.Json>>) => Readonly<Record<string, Schema.Json>>;
}

interface ToolServer {
  readonly id: string;
  readonly version: string;
  readonly sourceRef: string;
  readonly command: ChildProcess.Command;
  readonly policies: Readonly<Record<string, ToolPolicy>>;
}

interface MountedTool {
  readonly ref: ToolRef;
  readonly tool: McpSchema.Tool;
  readonly policy: ToolPolicy;
}

type Client = Effect.Success<ReturnType<typeof makeScopedToolClient>>;

interface MountedServer {
  readonly scope: Scope.Closeable;
  readonly connectionId: string;
  readonly client: Client;
  readonly tools: ReadonlyMap<string, MountedTool>;
}

interface InvocationRow extends ToolPrincipal {
  readonly id: string;
  readonly toolId: string;
  readonly inputJson: string;
  readonly inputDigest: string;
  readonly grantRevision: number;
  readonly status: Status;
  readonly wireId: number | null;
  readonly connectionId: string | null;
  readonly preview: string | null;
  readonly resultDigest: string | null;
  readonly artifactJson: string | null;
}

export interface ToolOutcome {
  readonly id: string;
  readonly toolId: string;
  readonly status: Status;
  readonly wireId?: number;
  readonly connectionId?: string;
  readonly preview?: string;
  readonly resultDigest?: string;
  readonly artifactRef?: string;
}

export class SlpToolFailure extends Schema.TaggedError<SlpToolFailure>()("SlpToolFailure", {
  code: Schema.Literals(["DENIED", "INVALID", "CONFLICT", "NOT_READY", "STORE_ERROR"]),
}) {}

const fail = (code: SlpToolFailure["code"]) => new SlpToolFailure({ code });
const storeError = Effect.mapError(() => fail("STORE_ERROR"));
const sha256 = (text: string) =>
  "sha256:" + createHash("sha256").update(text, "utf8").digest("hex");
const encode = Schema.encodeEffect(Schema.fromJsonString(Schema.Json));
const encodeResult = Schema.encodeEffect(
  Schema.fromJsonString(Schema.toCodecJson(McpSchema.CallToolResult)),
);
const decodeObject = Schema.decodeUnknownEffect(
  Schema.fromJsonString(Schema.Record(Schema.String, Schema.Json)),
);
const validateInput = Schema.decodeUnknownEffect(Schema.Record(Schema.String, Schema.Json));
const safeId = /^[a-z][a-z0-9_-]{0,63}$/;
const nativeName = /^[a-zA-Z0-9_.-]{1,64}$/;
const forbiddenName = /^(?:t3|slp)(?:[_./-]|$)/i;
const maxInput = 8192;
const maxPreview = 2048;
const maxJsonDepth = 32;
const admissibleShape = (value: unknown): boolean => {
  const pending = [{ value, depth: 0 }];
  let seen = 0;
  while (pending.length > 0) {
    const next = pending.pop()!;
    if (++seen > maxInput || next.depth > maxJsonDepth) return false;
    if (next.value !== null && typeof next.value === "object") {
      for (const child of Object.values(next.value)) {
        if (pending.length >= maxInput) return false;
        pending.push({ value: child, depth: next.depth + 1 });
      }
    }
  }
  return true;
};
const normalized = (value: Schema.Json): Schema.Json => {
  if (Array.isArray(value)) return value.map(normalized);
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value)
        .sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0))
        .map(([key, nested]) => [key, normalized(nested)]),
    );
  }
  return value;
};
const matchesBinding = (row: ToolPrincipal, owner: ToolPrincipal) =>
  row.projectId === owner.projectId &&
  row.missionId === owner.missionId &&
  row.ownerId === owner.ownerId &&
  row.bindingId === owner.bindingId &&
  row.generation === owner.generation;
const outcomeOf = (row: InvocationRow): ToolOutcome => ({
  id: row.id,
  toolId: row.toolId,
  status: row.status,
  ...(row.wireId === null ? {} : { wireId: row.wireId }),
  ...(row.connectionId === null ? {} : { connectionId: row.connectionId }),
  ...(row.preview === null ? {} : { preview: row.preview }),
  ...(row.resultDigest === null ? {} : { resultDigest: row.resultDigest }),
  ...(row.artifactJson === null ? {} : { artifactRef: row.id }),
});

type ResolvePrincipal = (
  context: McpInvocationScope,
  operation: "inspect" | "dispatch",
) => Effect.Effect<ToolPrincipal | undefined>;
type DispatchPolicy = <A, E, R>(
  context: McpInvocationScope,
  owner: ToolPrincipal,
  action: Effect.Effect<A, E, R>,
) => Effect.Effect<A, E, R>;
type MissionGate = <A, E, R>(
  projectId: string,
  missionId: string,
  action: Effect.Effect<A, E, R>,
) => Effect.Effect<A, E, R>;

export const makeToolRegistry = Effect.fn("SlpToolRegistry.make")(function* (
  sql: SqlClient,
  resolvePrincipal: ResolvePrincipal,
  withMission: MissionGate = (_project, _mission, action) => action,
  withDispatchPolicy: DispatchPolicy = (_context, _owner, action) => action,
) {
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
  const scope = yield* Scope.Scope;
  const lock = yield* KeyedLock.make<string>();
  const servers = new Map<string, MountedServer>();
  const suspended = new Set<string>();
  const running = new Map<string, {
    readonly server: MountedServer;
    readonly cancel: Effect.Effect<void>;
    readonly settled: Deferred.Deferred<void>;
  }>();
  const withRegistry = <A, E, R>(action: Effect.Effect<A, E, R>) =>
    lock.withLock("registry", action);

  // A previously attempted write has no live acknowledgement after restart.
  yield* sql`UPDATE slp_tool_invocations SET status = 'UNCERTAIN'
    WHERE status IN ('SENT', 'CANCEL_REQUESTED')`.pipe(storeError);
  const columns = sql`invocation_id AS id, project_id AS projectId, mission_id AS missionId,
    owner_id AS ownerId, binding_id AS bindingId, generation, tool_id AS toolId,
    input_json AS inputJson, input_digest AS inputDigest, grant_revision AS grantRevision,
    status, wire_id AS wireId, connection_id AS connectionId, preview,
    result_digest AS resultDigest, artifact_json AS artifactJson`;
  const lookup = (id: string) =>
    sql<InvocationRow>`SELECT ${columns} FROM slp_tool_invocations WHERE invocation_id = ${id}`;
  const currentPrincipal = Effect.fn("SlpToolRegistry.currentPrincipal")(function* (
    operation: Parameters<ResolvePrincipal>[1] = "inspect",
  ) {
    const context = yield* McpInvocationContext;
    if (context.thread === undefined) return yield* fail("DENIED");
    const principal = yield* resolvePrincipal(context, operation);
    if (principal === undefined) return yield* fail("DENIED");
    return { context, principal };
  });
  const lookupOwned = Effect.fn("SlpToolRegistry.lookupOwned")(function* (
    id: string,
    owner: ToolPrincipal,
  ) {
    const [row] = yield* lookup(id).pipe(storeError);
    if (row === undefined || !matchesBinding(row, owner)) return yield* fail("DENIED");
    return row;
  });
  const grantRevision = Effect.fn("SlpToolRegistry.grantRevision")(function* (
    owner: ToolPrincipal,
    id: string,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const [row] = yield* sql<{ revision: number }>`SELECT revision FROM slp_tool_grants
      WHERE project_id = ${owner.projectId} AND mission_id = ${owner.missionId} AND owner_id = ${owner.ownerId}
        AND tool_id = ${id} AND enabled = 1 AND expires_at > ${now}`.pipe(storeError);
    return row?.revision;
  });
  const visibleOutcome = Effect.fn("SlpToolRegistry.visibleOutcome")(function* (
    id: string,
    owner: ToolPrincipal,
  ) {
    const row = yield* lookupOwned(id, owner);
    if (
      (row.status === "SUCCEEDED" || row.status === "FAILED") &&
      (yield* grantRevision(owner, row.toolId)) === undefined
    ) {
      const [retained] = yield* sql<{ sourceRef: string }>`SELECT server.source_ref AS sourceRef
        FROM slp_tool_servers AS server
        JOIN slp_tool_catalog AS tool ON tool.server_id=server.server_id
        WHERE tool.tool_id=${row.toolId}`.pipe(storeError);
      if (!retained?.sourceRef.startsWith("dreaming-release/")) return yield* fail("DENIED");
      return {
        id: row.id,
        toolId: row.toolId,
        status: row.status,
        ...(row.wireId === null ? {} : { wireId: row.wireId }),
        ...(row.connectionId === null ? {} : { connectionId: row.connectionId }),
      };
    }
    return outcomeOf(row);
  });
  const findTool = (id: string) => {
    for (const [serverId, server] of servers) {
      if (suspended.has(serverId)) continue;
      const tool = server.tools.get(id);
      if (tool !== undefined) return { server, tool };
    }
  };

  const register = Effect.fn("SlpToolRegistry.register")(function* (
    config: ToolServer,
    commit?: (tools: readonly ToolRef[]) => Effect.Effect<unknown, unknown>,
  ) {
    if (
      !safeId.test(config.id) ||
      forbiddenName.test(config.id) ||
      config.version.length > 64 ||
      config.version.length === 0 ||
      config.sourceRef.length > 256 ||
      config.sourceRef.length === 0
    ) {
      return yield* fail("INVALID");
    }
    const connection = yield* Scope.fork(scope, "sequential");
    return yield* Effect.gen(function* () {
      const client = yield* makeScopedToolClient(config.command).pipe(
        Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner),
        Effect.provideService(Scope.Scope, connection),
        Effect.mapError(() => fail("NOT_READY")),
      );
      const discovered = yield* client.list().pipe(Effect.mapError(() => fail("NOT_READY")));
      const mounted = new Map<string, MountedTool>();
      const names = new Set<string>();
      for (const tool of discovered) {
        if (names.has(tool.name)) return yield* fail("INVALID");
        names.add(tool.name);
        const policy = Object.hasOwn(config.policies, tool.name)
          ? config.policies[tool.name]
          : undefined;
        if (policy === undefined || !nativeName.test(tool.name) || forbiddenName.test(tool.name))
          continue;
        if (!admissibleShape(tool.inputSchema) || !admissibleShape(policy.inputSchema)) continue;
        const observed = yield* encode(normalized(tool.inputSchema as Schema.Json)).pipe(
          Effect.mapError(() => fail("INVALID")),
        );
        const expected = yield* encode(normalized(policy.inputSchema)).pipe(
          Effect.mapError(() => fail("INVALID")),
        );
        if (observed !== expected) continue;
        const schemaDigest = sha256(observed);
        const identity = yield* encode([
          config.id,
          tool.name,
          config.version,
          schemaDigest,
          policy.effect,
        ]).pipe(Effect.mapError(() => fail("INVALID")));
        const ref = {
          id: sha256(identity),
          serverId: config.id,
          nativeName: tool.name,
          version: config.version,
          schemaDigest,
          effect: policy.effect,
        };
        mounted.set(ref.id, { tool, policy, ref });
      }

      const refs = [...mounted.values()].map(({ ref }) => ref);
      if (commit !== undefined && refs.length !== Object.keys(config.policies).length)
        return yield* fail("NOT_READY");
      const previous = yield* withRegistry(
        sql
          .withTransaction(
            Effect.gen(function* () {
              const [old] = yield* sql<{
                sourceRef: string;
              }>`SELECT source_ref AS sourceRef FROM slp_tool_servers
            WHERE server_id = ${config.id}`;
              if (old !== undefined && old.sourceRef !== config.sourceRef)
                return yield* fail("CONFLICT");
              yield* sql`INSERT INTO slp_tool_servers(server_id, version, source_ref, enabled)
            VALUES (${config.id}, ${config.version}, ${config.sourceRef}, 1)
            ON CONFLICT(server_id) DO UPDATE SET version=excluded.version, enabled=1`;
              yield* sql`UPDATE slp_tool_catalog SET listed=0 WHERE server_id = ${config.id}`;
              for (const { ref } of mounted.values()) {
                yield* sql`INSERT INTO slp_tool_catalog(tool_id, server_id, native_name, schema_digest, effect_class, listed)
              VALUES (${ref.id}, ${ref.serverId}, ${ref.nativeName}, ${ref.schemaDigest}, ${ref.effect}, 1)
              ON CONFLICT(tool_id) DO UPDATE SET listed=1`;
              }
              if (commit !== undefined) yield* commit(refs);
            }),
          )
          .pipe(
            Effect.mapError((error) =>
              error instanceof SlpToolFailure ? error : fail("STORE_ERROR"),
            ),
            Effect.andThen(
              Effect.sync(() => {
                const old = servers.get(config.id);
                suspended.delete(config.id);
                servers.set(config.id, {
                  scope: connection,
                  connectionId: randomUUID(),
                  client,
                  tools: mounted,
                });
                return old;
              }),
            ),
          ),
      );
      if (previous !== undefined) yield* Scope.close(previous.scope, Exit.void);
      return refs;
    }).pipe(Effect.onError(() => Scope.close(connection, Exit.void)));
  });

  const probe = Effect.fn("SlpToolRegistry.probe")(function* (serverId: string) {
    const server = servers.get(serverId);
    if (server === undefined || suspended.has(serverId)) return undefined;
    const result = yield* server.client.list().pipe(Effect.option);
    if (result._tag === "None" || servers.get(serverId) !== server || suspended.has(serverId))
      return undefined;
    return [...server.tools.values()].map(({ ref }) => ref);
  });

  const pause = Effect.fn("SlpToolRegistry.pause")(function* (
    serverId: string,
    fence?: Effect.Effect<unknown, unknown>,
  ) {
    const calls = yield* withRegistry(
      Effect.gen(function* () {
        if (fence !== undefined) {
          yield* sql.withTransaction(Effect.gen(function* () {
            yield* sql`UPDATE slp_tool_grants SET revision=revision+1,enabled=0
              WHERE tool_id IN (SELECT tool_id FROM slp_tool_catalog WHERE server_id=${serverId})`;
            yield* sql`UPDATE slp_tool_invocations SET status='REJECTED' WHERE status='QUEUED'
              AND tool_id IN (SELECT tool_id FROM slp_tool_catalog WHERE server_id=${serverId})`;
            yield* fence;
          })).pipe(storeError);
        }
        suspended.add(serverId);
        const server = servers.get(serverId);
        return [...running.values()].filter((call) => call.server === server);
      }),
    );
    // The wire fence is closed while already-sent calls settle against their original connection.
    yield* Effect.forEach(calls, (call) => Deferred.await(call.settled), { discard: true });
    const [unresolved] = yield* sql<{ count: number }>`SELECT COUNT(*) AS count
      FROM slp_tool_invocations AS call
      JOIN slp_tool_catalog AS tool ON tool.tool_id=call.tool_id
      WHERE tool.server_id=${serverId} AND tool.effect_class<>'READ_ONLY'
        AND call.status IN ('SENT','CANCEL_REQUESTED','UNCERTAIN')`.pipe(storeError);
    return (unresolved?.count ?? 0) === 0;
  });

  const resume = (serverId: string) =>
    withRegistry(Effect.sync(() => { suspended.delete(serverId); }));

  const disable = Effect.fn("SlpToolRegistry.disable")(function* (serverId: string) {
    const old = yield* withRegistry(
      sql`UPDATE slp_tool_servers SET enabled=0 WHERE server_id = ${serverId}`.pipe(
        storeError,
        Effect.andThen(
          Effect.sync(() => {
            const current = servers.get(serverId);
            servers.delete(serverId);
            suspended.delete(serverId);
            return current;
          }),
        ),
      ),
    );
    if (old !== undefined) yield* Scope.close(old.scope, Exit.void);
  });

  const setGrant = Effect.fn("SlpToolRegistry.setGrant")(function* (
    owner: ToolPrincipal,
    id: string,
    enabled: boolean,
    expiresAt: number,
  ) {
    if (!Number.isSafeInteger(expiresAt) || expiresAt <= 0) return yield* fail("INVALID");
    yield* withRegistry(
      Effect.gen(function* () {
        if (enabled && findTool(id) === undefined) return yield* fail("DENIED");
        yield* sql`INSERT INTO slp_tool_grants(project_id, mission_id, owner_id, tool_id, revision, enabled, expires_at)
        VALUES (${owner.projectId}, ${owner.missionId}, ${owner.ownerId}, ${id}, 1, ${enabled ? 1 : 0}, ${expiresAt})
        ON CONFLICT(project_id,mission_id,owner_id,tool_id) DO UPDATE SET
          revision=revision+1, enabled=excluded.enabled, expires_at=excluded.expires_at`.pipe(
          storeError,
        );
      }),
    );
  });

  const discover = Effect.fn("SlpToolRegistry.discover")(function* () {
    const caller = yield* currentPrincipal("dispatch").pipe(Effect.option);
    if (caller._tag === "None") return [];
    return yield* withRegistry(
      Effect.gen(function* () {
        const entries: ToolRef[] = [];
        for (const [serverId, server] of servers) {
          if (suspended.has(serverId)) continue;
          for (const { ref } of server.tools.values()) {
            if ((yield* grantRevision(caller.value.principal, ref.id)) !== undefined)
              entries.push(ref);
          }
        }
        return entries;
      }),
    );
  });

  const admit = Effect.fn("SlpToolRegistry.admit")(function* (
    toolId: string,
    key: string,
    input: unknown,
  ) {
    const { context, principal } = yield* currentPrincipal();
    if (key.length === 0 || key.length > 256 || key.trim() !== key) return yield* fail("INVALID");
    if (!admissibleShape(input)) return yield* fail("INVALID");
    const object = yield* validateInput(input).pipe(Effect.mapError(() => fail("INVALID")));
    const json = yield* encode(normalized(object)).pipe(Effect.mapError(() => fail("INVALID")));
    if (Buffer.byteLength(json, "utf8") > maxInput) return yield* fail("INVALID");
    const inputDigest = sha256(json);
    return yield* withRegistry(
      sql
        .withTransaction(
          Effect.gen(function* () {
            const revision = yield* grantRevision(principal, toolId);
            if (revision === undefined) return yield* fail("DENIED");
            const [prior] = yield* sql<InvocationRow>`SELECT ${columns} FROM slp_tool_invocations
        WHERE project_id=${principal.projectId} AND mission_id=${principal.missionId}
          AND owner_id=${principal.ownerId} AND operation_key=${key}`.pipe(storeError);
            if (prior !== undefined) {
              if (!matchesBinding(prior, principal)) return yield* fail("DENIED");
              if (prior.toolId !== toolId || prior.inputDigest !== inputDigest)
                return yield* fail("CONFLICT");
              return outcomeOf(prior);
            }
            const admitted = yield* resolvePrincipal(context, "dispatch");
            if (admitted === undefined || !matchesBinding(admitted, principal)) {
              return yield* fail("DENIED");
            }
            const mount = findTool(toolId);
            if (mount === undefined) return yield* fail("DENIED");
            yield* Schema.decodeUnknownEffect(mount.tool.policy.decoder)(object, {
              onExcessProperty: "error",
            }).pipe(Effect.mapError(() => fail("INVALID")));
            const id = randomUUID();
            yield* sql`INSERT INTO slp_tool_invocations(
          invocation_id,project_id,mission_id,owner_id,binding_id,generation,
          operation_key,tool_id,input_json,input_digest,grant_revision,status
        ) VALUES (${id},${principal.projectId},${principal.missionId},${principal.ownerId},
          ${principal.bindingId},${principal.generation},${key},${toolId},${json},${inputDigest},${revision},'QUEUED')`.pipe(
              storeError,
            );
            return { id, toolId, status: "QUEUED" } as const;
          }),
        )
        .pipe(
          Effect.mapError((error) =>
            error instanceof SlpToolFailure ? error : fail("STORE_ERROR"),
          ),
        ),
    );
  });

  const dispatch = Effect.fn("SlpToolRegistry.dispatch")(function* (id: string) {
    const { principal, context } = yield* currentPrincipal();
    const rejectQueued = sql`UPDATE slp_tool_invocations SET status='REJECTED'
      WHERE invocation_id=${id} AND status='QUEUED'`.pipe(storeError);
    const fiber = yield* withRegistry(
      Effect.gen(function* () {
        const row = yield* lookupOwned(id, principal);
        if (row.status !== "QUEUED" || running.has(id)) return undefined;
        const mount = findTool(row.toolId);
        if (mount === undefined) {
          yield* rejectQueued;
          return undefined;
        }
        const input = yield* decodeObject(row.inputJson).pipe(storeError);
        const args = mount.tool.policy.bindInput?.(principal, input) ?? input;
        const settled = yield* Deferred.make<void>();
        const connectionId = mount.server.connectionId;
        const child = yield* Effect.forkChild(
          mount.server.client.call(mount.tool.tool, args, (wireId, enqueue) =>
            withMission(
              principal.projectId,
              principal.missionId,
              withDispatchPolicy(
                context,
                principal,
                withRegistry(
                  Effect.gen(function* () {
                    const current = yield* resolvePrincipal(context, "dispatch");
                    const latest = yield* lookupOwned(id, principal);
                    if (
                      current === undefined ||
                      !matchesBinding(current, principal) ||
                      latest.status !== "QUEUED" ||
                      findTool(latest.toolId)?.server !== mount.server ||
                      (yield* grantRevision(current, latest.toolId)) !== latest.grantRevision
                    ) {
                      yield* rejectQueued;
                      return false;
                    }
                    // The actual process-writer queue is behind this fence. Lost ACK after SENT is uncertain.
                    const rows = yield* sql`UPDATE slp_tool_invocations
                SET status='SENT', wire_id=${wireId}, connection_id=${connectionId}
                WHERE invocation_id=${id} AND status='QUEUED' RETURNING invocation_id`.pipe(
                      storeError,
                    );
                    return rows.length === 1 && (yield* enqueue);
                  }),
                ).pipe(Effect.orElseSucceed(() => false)),
              ),
            ),
          ),
        );
        running.set(id, { server: mount.server, cancel: Fiber.interrupt(child), settled });
        return child;
      }),
    );
    if (fiber === undefined) return yield* visibleOutcome(id, principal);

    const saveResult = Effect.fn("SlpToolRegistry.saveResult")(function* (
      result: Exit.Exit<McpSchema.CallToolResult, unknown>,
    ) {
      yield* withRegistry(
        Effect.gen(function* () {
          const row = yield* lookupOwned(id, principal);
          if (row.status === "QUEUED") {
            yield* rejectQueued;
          } else if (row.status === "SENT" || row.status === "CANCEL_REQUESTED") {
            if (Exit.isFailure(result)) {
              yield* sql`UPDATE slp_tool_invocations SET status='UNCERTAIN' WHERE invocation_id=${id}`.pipe(
                storeError,
              );
            } else {
              const output = yield* encodeResult(result.value).pipe(storeError);
              const bytes = Buffer.from(output, "utf8");
              const preview = new TextDecoder().decode(bytes.subarray(0, maxPreview - 3));
              const artifact = bytes.byteLength > maxPreview ? output : null;
              yield* sql`UPDATE slp_tool_invocations SET status=${result.value.isError === true ? "FAILED" : "SUCCEEDED"},
              preview=${artifact === null ? output : preview}, result_digest=${sha256(output)}, artifact_json=${artifact} WHERE invocation_id=${id}`.pipe(
                storeError,
              );
            }
          }
        }).pipe(Effect.ensuring(Effect.gen(function* () {
          const call = running.get(id);
          running.delete(id);
          if (call !== undefined) yield* Deferred.succeed(call.settled, undefined);
        }))),
      );
    });
    yield* Fiber.await(fiber).pipe(
      Effect.tap(saveResult),
      Effect.onInterrupt(() =>
        Fiber.interrupt(fiber).pipe(
          Effect.andThen(Fiber.await(fiber)),
          Effect.flatMap(saveResult),
          Effect.ignore,
        ),
      ),
    );
    return yield* visibleOutcome(id, principal);
  });

  const cancel = Effect.fn("SlpToolRegistry.cancel")(function* (id: string) {
    const { principal } = yield* currentPrincipal();
    return yield* withRegistry(
      Effect.gen(function* () {
        yield* lookupOwned(id, principal);
        yield* sql`UPDATE slp_tool_invocations SET status=CASE status
        WHEN 'QUEUED' THEN 'REJECTED' WHEN 'SENT' THEN 'CANCEL_REQUESTED' ELSE status END
        WHERE invocation_id=${id}`.pipe(storeError);
        const call = running.get(id);
        if (call !== undefined) yield* call.cancel;
        return yield* visibleOutcome(id, principal);
      }),
    );
  });

  const outcome = Effect.fn("SlpToolRegistry.outcome")(function* (id: string) {
    const { principal } = yield* currentPrincipal();
    return yield* visibleOutcome(id, principal);
  });
  const readArtifact = Effect.fn("SlpToolRegistry.readArtifact")(function* (id: string) {
    const { principal } = yield* currentPrincipal();
    const row = yield* lookupOwned(id, principal);
    if (
      row.artifactJson === null ||
      row.resultDigest !== sha256(row.artifactJson) ||
      (yield* grantRevision(principal, row.toolId)) === undefined
    )
      return yield* fail("DENIED");
    return row.artifactJson;
  });

  return { register, probe, pause, resume, disable, setGrant, discover, admit, dispatch, cancel, outcome, readArtifact };
});

export class SlpToolRegistry extends Context.Service<
  SlpToolRegistry,
  Effect.Success<ReturnType<typeof makeToolRegistry>>
>()("t3/slp/SlpToolRegistry") {}

export class SlpToolAuthority extends Context.Service<
  SlpToolAuthority,
  { readonly resolve: ResolvePrincipal; readonly withDispatchPolicy: DispatchPolicy }
>()("t3/slp/SlpToolAuthority") {}

export const layer = Layer.effect(
  SlpToolRegistry,
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    const authority = yield* SlpToolAuthority;
    const gate = yield* SlpNativeSendGate;
    return yield* makeToolRegistry(sql, authority.resolve, gate.withMission, authority.withDispatchPolicy);
  }),
);
