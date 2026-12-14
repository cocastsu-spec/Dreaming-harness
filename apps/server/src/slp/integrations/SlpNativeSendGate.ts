import * as KeyedLock from "@t3tools/shared/KeyedLock";
import type { MessageId, ThreadId } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Option from "effect/Option";
import { SqlClient } from "effect/sql/SqlClient";

import type { ProviderRoleLaunch } from "@t3tools/provider-core/server/ProviderAdapter";
import { makeSlpRuntimeResponses } from "../persistence/SlpRuntimeResponses.ts";
import { makeSlpTurnSlots } from "../persistence/SlpTurnSlots.ts";
import { makeSlpRoleAuthority } from "../persistence/SlpRoleAuthority.ts";
import type { AccountLaunchSelection } from "../persistence/SlpAccountGrants.ts";
import {
  makeSlpRuntimeBindings,
  type SlpRuntimeBindings,
  type SlpSendPermit,
} from "../persistence/SlpRuntimeBindings.ts";

export class SlpSendDenied extends Schema.TaggedError<SlpSendDenied>()("SlpSendDenied", {
  reason: Schema.String,
}) {}

type SlpSendTarget =
  | { readonly ownership: "native"; readonly threadId?: ThreadId }
  | {
      readonly ownership: "slp";
      readonly launch?:
        | (ProviderRoleLaunch & { readonly runId: string; readonly nativeSessionId?: string })
        | undefined;
      readonly threadId: ThreadId;
      readonly messageId: MessageId;
      readonly selection?: AccountLaunchSelection | undefined;
      readonly origin?: "approval" | "nudge" | "recovery" | "timer";
    };

export const makeSlpNativeSendGate = Effect.fn("SlpNativeSendGate.make")(function* (
  bindings: SlpRuntimeBindings,
  authorize: (
    permit: SlpSendPermit,
    selection?: AccountLaunchSelection,
  ) => Effect.Effect<boolean> = () => Effect.succeed(false),
  withPolicy: <A, E, R>(
    permit: SlpSendPermit,
    action: Effect.Effect<A, E, R>,
  ) => Effect.Effect<A, E, R> = (_permit, action) => action,
) {
  const slots = makeSlpTurnSlots(bindings.sql);
  const roles = makeSlpRoleAuthority(bindings.sql);
  const instruction = (threadId: ThreadId) =>
    roles
      .instruction(threadId)
      .pipe(
        Effect.mapError(
          () => new SlpSendDenied({ reason: "Could not resolve the role instruction." }),
        ),
      );
  const lock = yield* KeyedLock.make<string>();
  const withMission = <A, E, R>(
    projectId: string,
    missionId: string,
    action: Effect.Effect<A, E, R>,
  ) => lock.withLock(JSON.stringify([projectId, missionId]), action);

  const readPermit = (threadId: ThreadId, messageId: MessageId) =>
    bindings
      .permit(threadId, messageId)
      .pipe(
        Effect.mapError(() => new SlpSendDenied({ reason: "SLP authority data is unavailable" })),
      );

  const ownsThread = (threadId: ThreadId) =>
    bindings
      .ownsThread(threadId)
      .pipe(Effect.mapError(() => new SlpSendDenied({ reason: "SLP ownership is unavailable" })));

  const currentPermit = Effect.fn("SlpNativeSendGate.currentPermit")(function* (
    threadId: ThreadId,
    messageId: MessageId,
    selection?: AccountLaunchSelection,
  ) {
    const current = yield* readPermit(threadId, messageId);
    if (
      current === undefined ||
      current.revoked !== 0 ||
      current.expectedGeneration !== current.currentGeneration ||
      (current.intentState !== "FORWARDED" && current.intentState !== "ACCEPTED") ||
      current.enqueueState !== null ||
      !(yield* authorize(current, selection))
    ) {
      return yield* new SlpSendDenied({
        reason: "SLP send authority is missing, revoked, or consumed",
      });
    }
    if (current.skillSelection !== undefined) {
      return yield* new SlpSendDenied({
        reason:
          "The frozen SLP skill requires verified source authority and a qualified private native profile",
      });
    }
    return current;
  });

  const prepare = Effect.fn("SlpNativeSendGate.prepare")(function* (
    threadId: ThreadId,
    messageId: MessageId,
    selection: AccountLaunchSelection,
  ) {
    if (!(yield* ownsThread(threadId))) return false;
    yield* currentPermit(threadId, messageId, selection);
    return true;
  });

  const send = Effect.fn("SlpNativeSendGate.send")(function* <A, E, R>(
    target: SlpSendTarget,
    enqueue: Effect.Effect<A, E, R>,
  ) {
    if (target.ownership === "native") {
      if (target.threadId !== undefined && (yield* ownsThread(target.threadId))) {
        return yield* new SlpSendDenied({
          reason: "A planned SLP thread requires an exact message permit",
        });
      }
      return yield* enqueue;
    }

    const { threadId, messageId } = target;
    const planned = yield* readPermit(threadId, messageId);
    if (planned === undefined) {
      return yield* new SlpSendDenied({ reason: "There is no exact planned SLP message permit" });
    }

    return yield* withMission(
      planned.projectId,
      planned.missionId,
      withPolicy(
        planned,
        Effect.gen(function* () {
          const permit = yield* currentPermit(threadId, messageId, target.selection);
          const pin = yield* instruction(threadId);
          const launch = target.launch;
          if (
            pin &&
            (!launch ||
              launch.instruction !== pin.instruction ||
              !launch.providerSessionId ||
              launch.providerInstanceId !== pin.providerInstanceId)
          ) {
            return yield* new SlpSendDenied({
              reason: "The native adapter did not present the exact pinned role instruction.",
            });
          }
          if (
            !pin &&
            (yield* roles
              .exists(permit)
              .pipe(
                Effect.mapError(
                  () => new SlpSendDenied({ reason: "Could not verify Mission prompt pins." }),
                ),
              ))
          ) {
            return yield* new SlpSendDenied({ reason: "No role is bound to this R1 thread." });
          }
          const record = (state: "ENQUEUING" | "ENQUEUED") =>
            bindings
              .recordEnqueue(threadId, messageId, state)
              .pipe(
                Effect.mapError(
                  () =>
                    new SlpSendDenied({ reason: "Could not durably update the SLP send permit" }),
                ),
              );
          if (pin && launch)
            yield* roles
              .checkLaunch({
                threadId,
                providerInstanceId: launch.providerInstanceId,
                providerSessionId: launch.providerSessionId,
              })
              .pipe(
                Effect.mapError(
                  () =>
                    new SlpSendDenied({
                      reason: "The native credential is no longer valid for this role binding.",
                    }),
                ),
              );
          const turn =
            pin && launch && launch.nativeSessionId
              ? {
                  actorId: pin.actorId,
                  threadId,
                  messageId,
                  runId: launch.runId,
                  providerInstanceId: launch.providerInstanceId,
                  mcpSessionId: launch.providerSessionId,
                  providerSessionId: launch.nativeSessionId,
                }
              : undefined;
          if (pin && !turn)
            return yield* new SlpSendDenied({
              reason: "Missing T3 provider session at the native boundary",
            });
          yield* bindings.sql
            .withTransaction(
              Effect.gen(function* () {
                if (turn && !(yield* slots.claim(permit, turn))) {
                  return yield* new SlpSendDenied({ reason: "Native turn capacity unavailable" });
                }
                if (!(yield* record("ENQUEUING"))) {
                  return yield* new SlpSendDenied({
                    reason: "SLP send permit is already consumed",
                  });
                }
              }),
            )
            .pipe(
              Effect.mapError((cause) =>
                cause instanceof SlpSendDenied
                  ? cause
                  : new SlpSendDenied({ reason: "Could not durably acquire native turn capacity" }),
              ),
            );
          const result = yield* enqueue;
          yield* bindings.sql
            .withTransaction(
              Effect.gen(function* () {
                if (pin && launch) {
                  yield* roles.bindLaunch(
                    {
                      threadId,
                      providerInstanceId: launch.providerInstanceId,
                      providerSessionId: launch.providerSessionId,
                    },
                    launch.runId,
                    pin.digest,
                    launch.injectionMode,
                  );
                }
                if ((turn && !(yield* slots.enqueued(turn))) || !(yield* record("ENQUEUED")))
                  return yield* new SlpSendDenied({
                    reason: "The SLP send outcome needs reconciliation",
                  });
              }),
            )
            .pipe(
              Effect.mapError(
                () => new SlpSendDenied({ reason: "Could not durably update the SLP send permit" }),
              ),
            );
          return result;
        }),
      ),
    );
  });

  const responses = makeSlpRuntimeResponses(bindings, authorize, withMission, withPolicy);
  return {
    sql: bindings.sql,
    withMission,
    ownsThread,
    prepare,
    send,
    instruction,
    slots,
    responses,
  };
});

export class SlpNativeSendGate extends Context.Service<
  SlpNativeSendGate,
  Effect.Success<ReturnType<typeof makeSlpNativeSendGate>>
>()("t3/slp/integrations/SlpNativeSendGate") {}

// This is a lifetime hint only. Every subsequent send still needs its own permit.
export const makeSlpThreadRetention = Effect.gen(function* () {
  const gate = yield* Effect.serviceOption(SlpNativeSendGate);
  const sql = Option.isSome(gate) ? gate.value.sql : Option.getOrUndefined(yield* Effect.serviceOption(SqlClient));
  return (threadIds: ReadonlySet<ThreadId>) => {
    if (!sql || threadIds.size === 0) return Effect.succeed(false);
    return sql`SELECT 1 FROM slp_role_actors a
      JOIN slp_missions m USING(project_id,mission_id,generation)
      JOIN slp_mission_start_plans p USING(project_id,mission_id)
      WHERE a.thread_id IN (SELECT value FROM json_each(${JSON.stringify([...threadIds])}))
        AND a.revoked=0 AND p.execution_owner=1 AND m.status IN ('DRAFT','RUNNING')
      LIMIT 1`.pipe(Effect.map((rows) => rows.length > 0), Effect.catch(() => Effect.succeed(false)));
  };
});

export const makeSlpThreadOwnership = Effect.gen(function* () {
  const gate = yield* Effect.serviceOption(SlpNativeSendGate);
  if (Option.isSome(gate)) return gate.value.ownsThread;
  const sql = yield* Effect.serviceOption(SqlClient);
  if (Option.isNone(sql)) return (_threadId: ThreadId) => Effect.succeed(false);
  const bindings = makeSlpRuntimeBindings(sql.value);
  return (threadId: ThreadId) =>
    bindings
      .ownsThread(threadId)
      .pipe(Effect.mapError(() => new SlpSendDenied({ reason: "SLP ownership is unavailable" })));
});
