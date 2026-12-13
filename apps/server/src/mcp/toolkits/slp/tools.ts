import {
  SlpCommand,
  SlpMissionReadTarget,
  SlpMissionReadback,
  SlpOperationReceipt,
  SlpPrepareAssignmentInput,
  SlpPrepareAssignmentResult,
  OrchestratorMcpFailure,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { McpSchema, Tool, Toolkit } from "effect/ai";

import { ThreadManagementService } from "../../../orchestration-v2/ThreadManagementService.ts";
import { SlpCriterionInput, SlpCriterionOutcome, SlpStageMergeInput, SlpStageMergeOutcome } from "../../../slp/evidence/SlpCriterionRunner.ts";
import { SlpCommandUow } from "../../../slp/persistence/SlpCommandUow.ts";
import { McpSessionRegistry } from "../../McpSessionRegistry.ts";
import { SlpToolRegistry } from "../../../slp/domain/tools/ToolRegistry.ts";
import { McpInvocationContext, hiddenFromOutsideClients } from "../../McpInvocationContext.ts";

const ToolOutcome = Schema.Struct({
  id: Schema.String,
  toolId: Schema.String,
  status: Schema.Literals([
    "QUEUED",
    "SENT",
    "REJECTED",
    "SUCCEEDED",
    "FAILED",
    "CANCEL_REQUESTED",
    "UNCERTAIN",
  ]),
  wireId: Schema.optional(Schema.Number),
  connectionId: Schema.optional(Schema.String),
  preview: Schema.optional(Schema.String),
  resultDigest: Schema.optional(Schema.String),
  artifactRef: Schema.optional(Schema.String),
});
const ToolRef = Schema.Struct({
  id: Schema.String,
  serverId: Schema.String,
  nativeName: Schema.String,
  version: Schema.String,
  schemaDigest: Schema.String,
  effect: Schema.Literals([
    "READ_ONLY",
    "IDEMPOTENT",
    "REVERSIBLE",
    "QUERYABLE",
    "OPAQUE_IRREVERSIBLE",
  ]),
});
const id = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(256));
const outcomeTarget = Schema.Struct({ invocationId: id });
const common = {
  failure: OrchestratorMcpFailure,
  failureMode: "return" as const,
  dependencies: [McpInvocationContext, SlpToolRegistry],
};
const writeDependencies = [...common.dependencies, ThreadManagementService];

const domainDependencies = [McpInvocationContext, McpSessionRegistry, SlpCommandUow];

export const SlpDomainToolkit = Toolkit.make(
  Tool.make("t3_slp_read", {
    ...common,
    dependencies: domainDependencies,
    description:
      "Read the current Mission or assigned task. Use its version, task pins and server-issued actor IDs for commands.",
    parameters: SlpMissionReadTarget,
    success: SlpMissionReadback,
  })
    .annotate(Tool.Readonly, true)
    .annotate(Tool.Destructive, false)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
  Tool.make("t3_slp_commit", {
    ...common,
    dependencies: [...domainDependencies, ThreadManagementService],
    description:
      "Apply one Mission command as your bound role. Supply the current version and generation. Reuse the operation key on retries.",
    parameters: Schema.Struct({
      command: SlpCommand.annotate({ parseOptions: { onExcessProperty: "error" } }),
    }),
    success: SlpOperationReceipt,
  })
    .annotate(Tool.Readonly, false)
    .annotate(Tool.Destructive, true)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
  Tool.make("t3_slp_run_criterion", {
    ...common,
    dependencies: [...domainDependencies, ThreadManagementService],
    description: "Run a pinned criterion as the assigned Reviewer or staging Engineer. Execute the returned shellCommand verbatim in the specified cwd through your native shell, then call this tool again to collect the observed receipt. Stage handback requires candidateCommit. A Lead can publish current accepted stage interaction evidence with kind mission-integration.",
    parameters: SlpCriterionInput.annotate({ parseOptions: { onExcessProperty: "error" } }),
    success: SlpCriterionOutcome,
  }).annotate(Tool.Readonly, false).annotate(Tool.Destructive, false)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
  Tool.make("t3_slp_stage_merge", {
    ...common,
    dependencies: domainDependencies,
    description: "Get the staging Engineer's next authorized local Git merge. Execute the returned command verbatim in the staging checkout, resolve conflicts and retry this tool to advance the frozen order. No remote is used.",
    parameters: SlpStageMergeInput.annotate({ parseOptions: { onExcessProperty: "error" } }),
    success: SlpStageMergeOutcome,
  }).annotate(Tool.Readonly, true).annotate(Tool.Destructive, false)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
  Tool.make("t3_slp_prepare_assignment", {
    ...common,
    dependencies: [...domainDependencies, ThreadManagementService],
    description:
      "Prepare the selected Engineer's assignment before committing slp.task.assign. Use the returned workspace and operation key.",
    parameters: SlpPrepareAssignmentInput.annotate({ parseOptions: { onExcessProperty: "error" } }),
    success: SlpPrepareAssignmentResult,
  })
    .annotate(Tool.Readonly, false)
    .annotate(Tool.Destructive, true)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
);

export const SlpToolToolkit = Toolkit.make(
  Tool.make("t3_slp_tool_discover", {
    ...common,
    description: "List the scoped SLP tool references this assignment can use.",
    success: Schema.Struct({ tools: Schema.Array(ToolRef) }),
  })
    .annotate(Tool.Readonly, true)
    .annotate(Tool.Destructive, false)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
  Tool.make("t3_slp_tool_invoke", {
    ...common,
    dependencies: writeDependencies,
    description:
      "Invoke an allowed SLP tool by its current reference. Use the same operation key for a retry of the same intended action. Check the existing invocation if its outcome is uncertain.",
    parameters: Schema.Struct({
      toolId: id,
      operationKey: id,
      arguments: Schema.Record(Schema.String, Schema.Json),
    }),
    success: ToolOutcome,
  })
    .annotate(Tool.Readonly, false)
    .annotate(Tool.Idempotent, false)
    .annotate(Tool.Destructive, true)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
  Tool.make("t3_slp_tool_outcome", {
    ...common,
    description: "Get the recorded outcome for an invocation owned by this assignment.",
    parameters: outcomeTarget,
    success: ToolOutcome,
  })
    .annotate(Tool.Readonly, true)
    .annotate(Tool.Destructive, false)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
  Tool.make("t3_slp_tool_cancel", {
    ...common,
    dependencies: writeDependencies,
    description:
      "Ask the tool server to cancel an invocation. A cancellation request does not confirm that an effect stopped.",
    parameters: outcomeTarget,
    success: ToolOutcome,
  })
    .annotate(Tool.Readonly, false)
    .annotate(Tool.Destructive, false)
    .annotate(McpSchema.EnabledWhen, hiddenFromOutsideClients),
);
