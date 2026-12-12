import { NonNegativeInt, SlpId } from "@t3tools/contracts";
import * as KeyedLock from "@t3tools/shared/KeyedLock";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import type * as Redacted from "effect/Redacted";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

const handbackTarget = {
  projectId: SlpId,
  missionId: SlpId,
  taskId: SlpId,
  attemptId: SlpId,
  remoteTaskId: SlpId,
  generation: NonNegativeInt,
};
const boundedHandback = Schema.Union([
  Schema.Struct({
    action: Schema.Literal("handback"),
    ...handbackTarget,
    artifactDigest: Schema.String.check(Schema.isPattern(/^sha256:[a-f0-9]{64}$/)),
  }),
  Schema.Struct({ action: Schema.Literal("accept"), ...handbackTarget }),
]);
const decodeHandback = Schema.decodeUnknownEffect(boundedHandback, { onExcessProperty: "error" });

/** The caller's binding is resolved by the host before a remote message is decoded. */
export const receiveHandback = (
  sql: SqlClient,
  binding: Omit<Extract<typeof boundedHandback.Type, { action: "accept" }>, "action"> & { readonly peer: string },
  input: unknown,
) => Effect.gen(function* () {
  const request = yield* decodeHandback(input).pipe(Effect.option);
  if (request._tag === "None") return "INVALID" as const;
  const message = request.value;
  if (message.action === "accept") return "ROLE_DENIED" as const;
  if (message.projectId !== binding.projectId || message.missionId !== binding.missionId ||
    message.taskId !== binding.taskId || message.attemptId !== binding.attemptId ||
    message.remoteTaskId !== binding.remoteTaskId || message.generation !== binding.generation)
    return "SCOPE_DENIED" as const;
  return yield* sql.withTransaction(Effect.gen(function* () {
    const [current] = yield* sql`SELECT task.task_id FROM slp_tasks AS task
      JOIN slp_missions AS mission ON mission.project_id=task.project_id AND mission.mission_id=task.mission_id
      WHERE task.project_id=${binding.projectId} AND task.mission_id=${binding.missionId}
        AND task.task_id=${binding.taskId} AND task.current_attempt_id=${binding.attemptId}
        AND mission.generation=${binding.generation} AND mission.status='RUNNING'`;
    if (current === undefined) return "SCOPE_DENIED" as const;
    const inserted = yield* sql`INSERT INTO slp_contribution_handbacks
      (peer,remote_task_id,project_id,mission_id,task_id,attempt_id,generation,artifact_digest)
      VALUES(${binding.peer},${binding.remoteTaskId},${binding.projectId},${binding.missionId},
        ${binding.taskId},${binding.attemptId},${binding.generation},${message.artifactDigest})
      ON CONFLICT DO NOTHING RETURNING remote_task_id`;
    if (inserted.length > 0) return "RECORDED" as const;
    const [other] = yield* sql<{ artifactDigest: string }>`SELECT artifact_digest AS artifactDigest
      FROM slp_contribution_handbacks WHERE peer=${binding.peer} AND remote_task_id=${binding.remoteTaskId}
        AND project_id=${binding.projectId} AND mission_id=${binding.missionId}
        AND task_id=${binding.taskId} AND attempt_id=${binding.attemptId} AND generation=${binding.generation}`;
    return other?.artifactDigest === message.artifactDigest ? "REPLAYED" as const : "CONFLICT" as const;
  }));
});

interface ConnectorGrant {
  readonly revision: number;
  readonly enabled: boolean;
  readonly credentialRef: string;
  readonly scopes: readonly string[];
}
interface ConnectorCredential {
  readonly token: Redacted.Redacted<string>;
  readonly expiresAt: number;
}

/** The MCP grant owner provides the durable grant. The connector owns only the credential reference. */
export const makeConnectorBoundary = Effect.fn("SlpConnectorBoundary.make")(function* (input: {
  readonly readGrant: (grantId: string) => Effect.Effect<ConnectorGrant | undefined>;
  readonly readCredential: (ref: string) => Effect.Effect<ConnectorCredential | undefined>;
  readonly refresh: (ref: string) => Effect.Effect<ConnectorCredential | undefined>;
  readonly persistCredential: (ref: string, credential: ConnectorCredential) => Effect.Effect<void>;
}) {
  const lock = yield* KeyedLock.make<string>();
  const dispatch = Effect.fn("SlpConnectorBoundary.dispatch")(function* (
    queued: { readonly id: string; readonly revision: number; readonly scope: string },
    enqueue: (token: Redacted.Redacted<string>) => Effect.Effect<void>,
  ) {
    const allowed = (grant: ConnectorGrant | undefined) => grant !== undefined &&
      grant.enabled && grant.revision === queued.revision && grant.scopes.includes(queued.scope);
    const initial = yield* input.readGrant(queued.id);
    if (!allowed(initial)) return "GRANT_DENIED" as const;
    const current = yield* input.readCredential(initial.credentialRef);
    const now = yield* Clock.currentTimeMillis;
    const refreshed = current === undefined || current.expiresAt <= now
      ? yield* input.refresh(initial.credentialRef)
      : undefined;
    return yield* lock.withLock(queued.id, Effect.gen(function* () {
      const grant = yield* input.readGrant(queued.id);
      if (!allowed(grant) || grant.credentialRef !== initial.credentialRef) return "GRANT_DENIED" as const;
      const candidate = refreshed ?? current;
      if (candidate === undefined || candidate.expiresAt <= (yield* Clock.currentTimeMillis))
        return "CREDENTIAL_UNAVAILABLE" as const;
      if (refreshed !== undefined) yield* input.persistCredential(grant.credentialRef, refreshed);
      yield* enqueue(candidate.token);
      return "SENT" as const;
    }));
  });
  return { dispatch, withGrantChange: lock.withLock };
});
