import { OrchestratorMcpFailure } from "@t3tools/contracts";
import * as Effect from "effect/Effect";

import { SlpToolRegistry, type SlpToolFailure } from "../../../slp/domain/tools/ToolRegistry.ts";
import * as McpToolAccess from "../../McpToolAccess.ts";
import { SlpToolToolkit } from "./tools.ts";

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
