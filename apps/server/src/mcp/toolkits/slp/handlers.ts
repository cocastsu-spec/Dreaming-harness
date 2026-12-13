import {
  type SlpCommandError,
  type SlpMissionReadTarget,
  OrchestratorMcpFailure,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";

import { SlpToolRegistry, type SlpToolFailure } from "../../../slp/domain/tools/ToolRegistry.ts";
import * as McpToolAccess from "../../McpToolAccess.ts";
import { McpInvocationContext } from "../../McpInvocationContext.ts";
import { McpSessionRegistry } from "../../McpSessionRegistry.ts";
import { SlpCommandUow } from "../../../slp/persistence/SlpCommandUow.ts";
import { SlpDomainToolkit, SlpToolToolkit } from "./tools.ts";

const fail = (error: SlpToolFailure) =>
  new OrchestratorMcpFailure({
    code:
      error.code === "DENIED"
        ? "capability_denied"
        : error.code === "INVALID" || error.code === "CONFLICT"
          ? "invalid_request"
          : "orchestration_error",
    message: "SLP tool request failed (" + error.code + ")",
  });

const domainFailure = (error: SlpCommandError) =>
  new OrchestratorMcpFailure({
    code:
      error.code === "ROLE_DENIED" || error.code === "SCOPE_DENIED"
        ? "capability_denied"
        : "invalid_request",
    message: error.message,
  });
const domainNative = Effect.fn("SlpMcp.domainNative")(function* () {
  const scope = yield* McpInvocationContext;
  const session = scope.thread;
  if (!session || session.subagent || !scope.capabilities.has("orchestration"))
    return yield* new OrchestratorMcpFailure({
      code: "capability_denied",
      message: "A bound native role is required.",
    });
  const uow = yield* SlpCommandUow;
  const registry = yield* McpSessionRegistry;
  return { uow, native: { credential: session, live: registry.isLiveThreadCaller(session) } };
});
const domainCaller = Effect.fn("SlpMcp.domainCaller")(function* (
  target: SlpMissionReadTarget & {
    readonly attemptId?: string | null;
    readonly generation?: number;
  },
) {
  const { uow, native } = yield* domainNative();
  const actor = yield* uow.nativeContext(native, target).pipe(Effect.mapError(domainFailure));
  return { uow, actor };
});
export const domainLayer = McpToolAccess.toLayer(SlpDomainToolkit, {
  t3_slp_read: McpToolAccess.readsAsCaller((target) =>
    Effect.gen(function* () {
      const { uow, actor } = yield* domainCaller(target);
      return yield* uow.readMission(target, actor).pipe(Effect.mapError(domainFailure));
    }),
  ),
  t3_slp_commit: McpToolAccess.actsAsCaller(({ command }) =>
    Effect.gen(function* () {
      const { uow, native } = yield* domainNative();
      if (command.action === "slp.mission.complete") {
        const receipt = yield* uow
          .replayCompletion(command, native)
          .pipe(Effect.mapError(domainFailure));
        if (receipt) return receipt;
      }
      const actor = yield* uow
        .nativeContext(native, command.target)
        .pipe(Effect.mapError(domainFailure));
      return yield* uow.commit(command, actor).pipe(Effect.mapError(domainFailure));
    }),
  ),
  t3_slp_run_criterion: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { uow, actor } = yield* domainCaller(input.target);
      return yield* uow.runCriterion(input, actor).pipe(Effect.mapError(domainFailure));
    }),
  ),
  t3_slp_stage_merge: McpToolAccess.readsAsCaller(({ target }) =>
    Effect.gen(function* () {
      const { uow, actor } = yield* domainCaller(target);
      return yield* uow.stageMerge(target, actor).pipe(Effect.mapError(domainFailure));
    }),
  ),
  t3_slp_prepare_assignment: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { uow, actor } = yield* domainCaller(input.target);
      return yield* uow.prepareAssignment(input, actor).pipe(Effect.mapError(domainFailure));
    }),
  ),
});

export const layer = McpToolAccess.toLayer(SlpToolToolkit, {
  t3_slp_tool_discover: McpToolAccess.readsAsCaller(() =>
    Effect.gen(function* () {
      const tools = yield* SlpToolRegistry;
      return { tools: yield* tools.discover() };
    }).pipe(Effect.mapError(fail)),
  ),
  t3_slp_tool_invoke: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const tools = yield* SlpToolRegistry;
      const queued = yield* tools.admit(input.toolId, input.operationKey, input.arguments);
      return yield* tools.dispatch(queued.id);
    }).pipe(Effect.mapError(fail)),
  ),
  t3_slp_tool_outcome: McpToolAccess.readsAsCaller(({ invocationId }) =>
    Effect.gen(function* () {
      const tools = yield* SlpToolRegistry;
      return yield* tools.outcome(invocationId);
    }).pipe(Effect.mapError(fail)),
  ),
  t3_slp_tool_cancel: McpToolAccess.actsAsCaller(({ invocationId }) =>
    Effect.gen(function* () {
      const tools = yield* SlpToolRegistry;
      return yield* tools.cancel(invocationId);
    }).pipe(Effect.mapError(fail)),
  ),
});
