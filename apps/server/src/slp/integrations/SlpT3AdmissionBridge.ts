import { FrozenWorkspaceCommit, type RunId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import type { CommandReceiptStoreV2 } from "../../orchestration-v2/CommandReceiptStore.ts";
import type { ProjectionStoreV2 } from "../../orchestration-v2/ProjectionStore.ts";
import {
  isTerminalRunStatus,
  type ThreadManagementService,
} from "../../orchestration-v2/ThreadManagementService.ts";
import type { WorkflowAgents } from "../../workflows/WorkflowAgents.ts";
import type { SlpAdmissionTarget } from "../persistence/SlpIntentStore.ts";

export type { SlpAdmissionTarget } from "../persistence/SlpIntentStore.ts";

export type SlpAdmissionEvidence =
  | { readonly kind: "absent" }
  | { readonly kind: "accepted"; readonly receiptRef: string; readonly runId: RunId }
  | { readonly kind: "rejected" | "uncertain"; readonly reason: string };

export class SlpAdmissionError extends Schema.TaggedError<SlpAdmissionError>()(
  "SlpAdmissionError",
  {
    reason: Schema.String,
  },
) {}

export interface SlpAdmissionBridge {
  readonly lookup: (target: SlpAdmissionTarget) => Effect.Effect<SlpAdmissionEvidence>;
  readonly forward: (target: SlpAdmissionTarget) => Effect.Effect<void, SlpAdmissionError>;
}

const uncertain = (reason: string): SlpAdmissionEvidence => ({ kind: "uncertain", reason });
const isFrozenWorkspaceCommit = Schema.is(FrozenWorkspaceCommit);

type PreparedWorkspace = Extract<
  NonNullable<NonNullable<NonNullable<SlpAdmissionTarget["input"]>["launch"]>["workspace"]>,
  { type: "existing_worktree" }
>;

export function makeSlpT3AdmissionBridge(
  agents: WorkflowAgents["Service"],
  threads: ThreadManagementService["Service"],
  receipts: CommandReceiptStoreV2["Service"],
  projection: ProjectionStoreV2["Service"],
  localEnvironmentId?: string,
  verifyPreparedWorkspace?: (
    projectId: string,
    plan: NonNullable<SlpAdmissionTarget["plan"]>,
    workspace: PreparedWorkspace,
  ) => Effect.Effect<boolean>,
): SlpAdmissionBridge {
  const knownScope = (target: SlpAdmissionTarget) => {
    const environmentId = target.environmentId ?? target.input?.environment;
    return environmentId === undefined || environmentId === localEnvironmentId;
  };

  const lookup = Effect.fn("SlpT3AdmissionBridge.lookup")(
    function* (target: SlpAdmissionTarget): Effect.fn.Return<SlpAdmissionEvidence, unknown> {
      if (!knownScope(target))
        return uncertain("The native receipt owner is outside this environment");
      const [main, related, shell] = yield* Effect.all([
        receipts.getByCommandId(target.commandId),
        target.relatedCommandId === null
          ? Effect.succeedNone
          : receipts.getByCommandId(target.relatedCommandId),
        projection.getThreadShell(target.threadId),
      ]);

      if (shell !== null && shell.projectId !== target.projectId) {
        return uncertain("Native thread project does not match the planned project");
      }
      const mainTypes =
        target.action === "stop"
          ? ["run.interrupt", "queued-run.cancel"]
          : target.action === "continue"
            ? ["message.dispatch"]
            : ["thread.create"];
      if (
        Option.isSome(main) &&
        (main.value.threadId !== target.threadId || !mainTypes.includes(main.value.commandType))
      ) {
        return uncertain("Native command identity does not match the planned operation");
      }
      if (
        Option.isSome(related) &&
        (related.value.threadId !== target.threadId ||
          related.value.commandType !== "message.dispatch")
      ) {
        return uncertain("Native initial-message receipt does not match the planned thread");
      }
      if (Option.isSome(main) && main.value.status === "rejected") {
        return { kind: "rejected", reason: "The native owner rejected this command" };
      }

      if (target.action === "stop") {
        if (target.runId === null || shell === null)
          return uncertain("No exact interrupt target is available");
        const run = yield* projection.getRun(target.threadId, target.runId);
        if (run === undefined) return uncertain("The exact interrupt target is missing");
        if (Option.isSome(main)) {
          return { kind: "accepted", receiptRef: main.value.commandId, runId: run.id };
        }
        if (isTerminalRunStatus(run.status)) {
          return { kind: "accepted", receiptRef: `native-terminal:${run.id}`, runId: run.id };
        }
        return { kind: "absent" };
      }

      if (Option.isNone(main) && Option.isNone(related)) {
        const projectReceipt = yield* receipts.getProjectByCommandId(target.commandId);
        if (Option.isSome(projectReceipt))
          return uncertain("Native command ID is held by a project operation");
        if (target.action === "start" && shell !== null) {
          return { kind: "rejected", reason: "The planned new thread ID is already reserved" };
        }
        if (target.action === "continue" && (shell === null || shell.deletedAt !== null)) {
          return uncertain("The planned continuation thread is unavailable");
        }
        return { kind: "absent" };
      }

      if (shell === null || target.messageId === null || Option.isNone(main)) {
        return uncertain("Native receipt lacks an exact thread or initial-message binding");
      }
      const messages = yield* projection.getMessagesById(target.threadId, [target.messageId]);
      const runId = messages.get(target.messageId)?.runId;
      if (runId == null) return uncertain("The native receipt does not prove the planned message");
      const run = yield* projection.getRun(target.threadId, runId);
      if (run?.userMessageId !== target.messageId) {
        return uncertain("The native receipt does not prove its exact run");
      }
      return {
        kind: "accepted",
        receiptRef:
          Option.isSome(related) && related.value.status === "accepted"
            ? related.value.commandId
            : main.value.commandId,
        runId: run.id,
      };
    },
    Effect.orElseSucceed(() => uncertain("Native receipt or projection is unavailable")),
  );

  const forward = Effect.fn("SlpT3AdmissionBridge.forward")(function* (target: SlpAdmissionTarget) {
    if (!knownScope(target))
      return yield* new SlpAdmissionError({ reason: "Native owner is outside this environment" });
    const failed = () =>
      new SlpAdmissionError({ reason: "The native admission response could not be confirmed" });
    if (target.action === "stop") {
      if (target.runId === null)
        return yield* new SlpAdmissionError({ reason: "No exact native run for interruption" });
      yield* threads
        .interruptThread({
          projectId: target.projectId,
          threadId: target.threadId,
          runId: target.runId,
          commandId: target.commandId,
          ...(target.stopReason === undefined ? {} : { reason: target.stopReason }),
        })
        .pipe(Effect.mapError(failed));
    } else {
      const { input, plan } = target;
      if (input === undefined)
        return yield* new SlpAdmissionError({ reason: "Missing frozen WorkflowAgents input" });
      const workspace = input.launch?.workspace;
      if (
        plan === undefined ||
        !isFrozenWorkspaceCommit(plan.workspaceBase) ||
        (target.action === "continue" &&
          (input.thread !== target.threadId || input.launch !== undefined))
      ) {
        return yield* new SlpAdmissionError({ reason: "Missing frozen assignment workspace base" });
      }
      if (target.action === "start") {
        if (workspace?.type === "existing_worktree") {
          if (
            input.thread !== undefined ||
            input.project !== target.projectId ||
            verifyPreparedWorkspace === undefined ||
            !(yield* verifyPreparedWorkspace(target.projectId, plan, workspace))
          ) {
            return yield* new SlpAdmissionError({
              reason: "The prepared assignment workspace is unavailable",
            });
          }
        } else if (
          workspace?.type !== "worktree" ||
          workspace.baseRef !== plan.workspaceBase ||
          workspace.frozenBaseCommit !== plan.workspaceBase
        ) {
          return yield* new SlpAdmissionError({
            reason: "Missing frozen assignment workspace base",
          });
        }
      }
      yield* agents.start(input).pipe(Effect.mapError(failed));
    }
  });

  return { lookup, forward };
}
