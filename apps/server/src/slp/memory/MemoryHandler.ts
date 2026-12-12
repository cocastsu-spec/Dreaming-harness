import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  SlpId,
  SlpMemoryCorrect,
  SlpMemoryDigest,
  SlpMemoryIngest,
  SlpMemoryQuery,
  SlpMemoryRead,
  SlpMemorySourceRef,
} from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import type { ChildProcessSpawner } from "effect/process";
import type { SqlClient } from "effect/sql/SqlClient";

import type { AuthenticatedSession } from "../../auth/EnvironmentAuth.ts";
import { slpPrincipalId } from "../SlpAuthenticatedHandler.ts";
import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";
import { BasicMemorySidecar, layerBasicMemorySidecar } from "./BasicMemorySidecar.ts";
import { failure, type MemoryBackend, type MemoryError } from "./MemoryTypes.ts";
import { makeSlpMemory } from "./SlpMemory.ts";

const strict = { onExcessProperty: "error" } as const;
const principal = Schema.String.check(Schema.isPattern(/^slp:principal:[0-9a-f]{64}$/));
const decodeProfile = Schema.decodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({
      environmentId: SlpId,
      executable: Schema.String,
      binaryDigest: SlpMemoryDigest,
      root: Schema.String,
    }),
  ),
  strict,
);
const decodePolicy = Schema.decodeUnknownEffect(
  Schema.fromJsonString(
    Schema.Struct({
      environmentId: SlpId,
      scopes: Schema.Array(
        Schema.Struct({
          id: SlpId,
          projectId: SlpId,
          revision: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
          audience: Schema.Literals(["private", "project"]),
          ownerPrincipalId: Schema.NullOr(principal),
          sources: Schema.Array(SlpMemorySourceRef),
          grants: Schema.Array(
            Schema.Struct({
              principalId: principal,
              access: Schema.Literals(["read", "write"]),
              sourceIds: Schema.Array(SlpId),
            }),
          ),
        }),
      ),
    }),
  ),
  strict,
);

const denied = () => failure("SCOPE_DENIED");
const unavailable = () => failure("BACKEND_UNAVAILABLE");

export interface MemoryHost {
  readonly environmentId: string;
  readonly policy: Effect.Effect<string, MemoryError>;
  readonly backend: Effect.Effect<MemoryBackend, MemoryError>;
}

// Server lifetime, one private stdio sidecar. No filesystem access or launch at startup.
export const makeMemoryHost = Effect.fn("SlpMemory.host")(function* (config: string | undefined) {
  const profile = Option.getOrUndefined(decodeProfile(config));
  if (!profile) return undefined;
  const path = yield* Path.Path;
  if (
    [profile.root, profile.executable].some(
      (name) => !path.isAbsolute(name) || /^[\\/]{2}/.test(name),
    )
  )
    return undefined;
  const fs = yield* FileSystem.FileSystem;
  const services = yield* Effect.context<
    FileSystem.FileSystem | Path.Path | ChildProcessSpawner.ChildProcessSpawner
  >();
  const lifetime = yield* Effect.scope;
  const backend = yield* Effect.cached(
    Layer.buildWithScope(layerBasicMemorySidecar(profile), lifetime).pipe(
      Effect.provide(services),
      Effect.map((context) => Context.get(context, BasicMemorySidecar)),
      Effect.mapError(unavailable),
    ),
  );
  const file = path.join(profile.root, "grants.json");
  const policy = Effect.gen(function* () {
    const info = yield* fs.lstat(file);
    if (
      info.type !== "File" ||
      Number(info.size) > 1024 * 1024 ||
      path.relative(file, yield* fs.realPath(file)) !== ""
    )
      return yield* denied();
    return yield* fs.readFileString(file);
  }).pipe(Effect.mapError(denied));
  return { environmentId: profile.environmentId, backend, policy } satisfies MemoryHost;
});

type Gateway = ReturnType<typeof makeSlpMemory>;
type Target = {
  readonly projectId: string;
  readonly scopeId: string;
  readonly sourceIds?: readonly string[];
};

export function makeMemoryHandler(
  session: AuthenticatedSession,
  environmentId: string,
  sql: SqlClient,
  host: MemoryHost | undefined,
  isActiveProject: (projectId: string) => Effect.Effect<boolean, MemoryError>,
) {
  const principalId = slpPrincipalId(session, environmentId);
  function route<Input extends Target, Encoded, Result>(
    schema: Schema.Codec<Input, Encoded>,
    action: "read" | "write",
    run: (
      gateway: Gateway,
      actor: SlpAuthenticatedContext,
      input: Input,
    ) => Effect.Effect<Result, MemoryError>,
  ) {
    const decode = Schema.decodeUnknownEffect(schema, strict);
    return (raw: unknown) =>
      Effect.gen(function* () {
        if (
          !session.scopes.includes(AuthOrchestrationReadScope) ||
          (action === "write" && !session.scopes.includes(AuthOrchestrationOperateScope))
        ) {
          return yield* denied();
        }
        const input = yield* decode(raw).pipe(Effect.mapError(() => failure("VALIDATION_ERROR")));
        if (!host) return yield* unavailable();
        const { projectId, scopeId } = input;
        if (host.environmentId !== environmentId || !(yield* isActiveProject(projectId))) {
          return yield* denied();
        }
        const snapshot = yield* host.policy;
        const policy = yield* decodePolicy(snapshot).pipe(Effect.mapError(denied));
        const matches = policy.scopes.filter((item) => item.id === scopeId);
        const scope = matches[0];
        if (
          policy.environmentId !== environmentId ||
          !scope ||
          matches.length !== 1 ||
          scope.projectId !== projectId ||
          scope.ownerPrincipalId !== (scope.audience === "private" ? principalId : null)
        ) {
          return yield* denied();
        }
        const grants = scope.grants.filter((item) => item.principalId === principalId);
        const grant = grants[0];
        const sources = new Map(scope.sources.map((source) => [source.artifactId, source]));
        if (
          !grant ||
          grants.length !== 1 ||
          (action === "write" && grant.access !== "write") ||
          sources.size !== scope.sources.length ||
          grant.sourceIds.some((id) => !sources.has(id)) ||
          input.sourceIds?.some((id) => !grant.sourceIds.includes(id))
        ) {
          return yield* denied();
        }
        // A policy replacement, including revocation, invalidates the entire in-flight request.
        const recheck = Effect.gen(function* () {
          if (!(yield* isActiveProject(projectId)) || (yield* host.policy) !== snapshot)
            return yield* denied();
        });
        const actor: SlpAuthenticatedContext = {
          projectId,
          principalId,
          stableOperationOwnerId: principalId,
          role: "Human",
          requireActiveProject: true,
        };
        const backend = yield* host.backend;
        yield* recheck;
        const gateway = makeSlpMemory(sql, backend, {
          scope: (candidate, id, operation) =>
            candidate === actor && id === scope.id && action === operation
              ? recheck.pipe(Effect.as(scope))
              : Effect.fail(denied()),
          source: (candidate, id, target, operation) =>
            candidate === actor &&
            target === scope &&
            action === operation &&
            grant.sourceIds.includes(id)
              ? Effect.succeed(sources.get(id))
              : Effect.fail(denied()),
        });
        const result = yield* run(gateway, actor, input);
        yield* recheck;
        return result;
      });
  }

  return {
    ingest: route(SlpMemoryIngest, "write", (gateway, actor, input) =>
      gateway.ingest(actor, input),
    ),
    correct: route(SlpMemoryCorrect, "write", (gateway, actor, input) =>
      gateway.correct(actor, input),
    ),
    query: route(SlpMemoryQuery, "read", (gateway, actor, input) => gateway.query(actor, input)),
    read: route(SlpMemoryRead, "read", (gateway, actor, input) =>
      gateway.read(actor, input.scopeId, input.recordId),
    ),
  };
}
