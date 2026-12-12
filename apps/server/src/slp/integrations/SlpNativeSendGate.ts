import * as KeyedLock from "@t3tools/shared/KeyedLock";
import type { MessageId, ThreadId } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Option from "effect/Option";
import { SqlClient } from "effect/sql/SqlClient";

import type { AccountLaunchSelection } from "../persistence/SlpAccountGrants.ts";
import { makeSlpRuntimeBindings, type SlpRuntimeBindings, type SlpSendPermit } from "../persistence/SlpRuntimeBindings.ts";

export class SlpSendDenied extends Schema.TaggedError<SlpSendDenied>()("SlpSendDenied", {
  reason: Schema.String,
}) {}

type SlpSendTarget =
  | { readonly ownership: "native"; readonly threadId?: ThreadId }
  | {
      readonly ownership: "slp";
      readonly threadId: ThreadId;
      readonly messageId: MessageId;
      readonly selection?: AccountLaunchSelection | undefined;
      readonly origin?: "approval" | "nudge" | "recovery" | "timer";
    };

export const makeSlpNativeSendGate = Effect.fn("SlpNativeSendGate.make")(function* (
  bindings: SlpRuntimeBindings,
  authorize: (permit: SlpSendPermit, selection?: AccountLaunchSelection) => Effect.Effect<boolean> = () => Effect.succeed(false),
  withPolicy: <A, E, R>(permit: SlpSendPermit, action: Effect.Effect<A, E, R>) => Effect.Effect<A, E, R> = (_permit, action) => action,
) {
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
    bindings.ownsThread(threadId).pipe(
      Effect.mapError(() => new SlpSendDenied({ reason: "SLP ownership is unavailable" })),
    );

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
      return yield* new SlpSendDenied({ reason: "SLP send authority is missing, revoked, or consumed" });
    }
    if (current.skillSelection !== undefined) {
      return yield* new SlpSendDenied({
        reason: "The frozen SLP skill requires verified source authority and a qualified private native profile",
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
      withPolicy(planned, Effect.gen(function* () {
        yield* currentPermit(threadId, messageId, target.selection);
        const record = (state: "ENQUEUING" | "ENQUEUED") =>
          bindings
            .recordEnqueue(threadId, messageId, state)
            .pipe(
              Effect.mapError(
                () => new SlpSendDenied({ reason: "Could not durably update the SLP send permit" }),
              ),
            );
        if (!(yield* record("ENQUEUING"))) {
          return yield* new SlpSendDenied({ reason: "SLP send permit is already consumed" });
        }
        const result = yield* enqueue;
        if (!(yield* record("ENQUEUED"))) {
          return yield* new SlpSendDenied({ reason: "The SLP send outcome needs reconciliation" });
        }
        return result;
      })),
    );
  });

  return { sql: bindings.sql, withMission, ownsThread, prepare, send };
});

export class SlpNativeSendGate extends Context.Service<
  SlpNativeSendGate,
  Effect.Success<ReturnType<typeof makeSlpNativeSendGate>>
>()("t3/slp/integrations/SlpNativeSendGate") {}

export const makeSlpThreadOwnership = Effect.gen(function* () {
  const gate = yield* Effect.serviceOption(SlpNativeSendGate);
  if (Option.isSome(gate)) return gate.value.ownsThread;
  const sql = yield* Effect.serviceOption(SqlClient);
  if (Option.isNone(sql)) return (_threadId: ThreadId) => Effect.succeed(false);
  const bindings = makeSlpRuntimeBindings(sql.value);
  return (threadId: ThreadId) => bindings.ownsThread(threadId).pipe(
    Effect.mapError(() => new SlpSendDenied({ reason: "SLP ownership is unavailable" })),
  );
});