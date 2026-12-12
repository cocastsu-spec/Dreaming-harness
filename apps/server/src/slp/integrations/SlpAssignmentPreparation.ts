// @effect-diagnostics-next-line nodeBuiltinImport:off -- Preparation and resource keys use stable digests.
import { createHash, randomUUID } from "node:crypto";
import {
  ModelSelection,
  type HostResourcesSnapshot,
  type SlpPrepareAssignmentResult,
} from "@t3tools/contracts";
import * as Clock from "effect/Clock";
import type * as FileSystem from "effect/FileSystem";
import type { ChildProcessSpawner } from "effect/process";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import type { GitVcsDriver } from "../../vcs/GitVcsDriver.ts";
import {
  initialAssignmentPreparationPhase,
  type HostBudget,
} from "../domain/allocations/ResourceAdmission.ts";
import type { SlpAssignmentPreparation } from "../persistence/SlpCommandUow.ts";
import type { SlpResourceReservations } from "../persistence/SlpResourceReservations.ts";
import type { SlpAccountAuthority } from "./accounts/SlpAccountAuthority.ts";
import { SlpRunboxError, type SlpRunbox } from "./runboxes/SlpRunbox.ts";

const decodeSelection = Schema.decodeUnknownEffect(Schema.fromJsonString(ModelSelection));
const leaseDurationMs = 10 * 60_000;
const sampleMaxAgeMs = 10_000;
const bytesPerMiB = 2 ** 20;
const capacityNeeded = { cpuUnits: 1, ramMiB: 256, diskMiB: 256, pids: 4, gpuSlots: 0 };
const digest = (parts: readonly (string | number)[]) =>
  "sha256:" + createHash("sha256").update(JSON.stringify(parts)).digest("hex");
const retry = (reason: Extract<SlpPrepareAssignmentResult, { state: "RETRYABLE" }>["reason"]) =>
  ({ state: "RETRYABLE", reason }) as const;
const prepared = (workspaceRef: string, operationKey: string) =>
  ({ state: "PREPARED", workspaceRef, operationKey }) as const;

export const makeSlpAssignmentPreparation = Effect.fn("SlpAssignmentPreparation.make")(function* (
  accounts: SlpAccountAuthority["Service"],
  reservations: SlpResourceReservations["Service"],
  runbox: SlpRunbox["Service"],
  git: GitVcsDriver["Service"],
  environmentId: string,
  readHost: Effect.Effect<HostResourcesSnapshot>,
  readDiskMiB: Effect.Effect<number>,
) {
  const os = yield* Effect.context<
    FileSystem.FileSystem | ChildProcessSpawner.ChildProcessSpawner
  >();
  return Effect.fn("SlpAssignmentPreparation.prepare")(
    function* (
      { target, assignmentId, engineerId }: Parameters<SlpAssignmentPreparation>[0],
      project: Parameters<SlpAssignmentPreparation>[1],
    ) {
      const { projectId, missionId, generation, taskId, attemptId } = target;
      const repository = project.workspaceRoot;
      const scope = { projectId, missionId, generation, environmentId };
      const accountScope = { ...scope, principal: engineerId };
      const operationKey = digest([
        initialAssignmentPreparationPhase,
        projectId,
        missionId,
        environmentId,
        generation,
        taskId,
        attemptId,
        engineerId,
        assignmentId,
      ]);
      const existing = yield* reservations.readAssignmentPreparation(
        scope,
        engineerId,
        operationKey,
        taskId,
        assignmentId,
      );
      if (existing.kind === "conflict") return retry("RESOURCE_UNAVAILABLE");
      if (existing.kind === "exact") {
        if (existing.bound || existing.lease.request.attemptId !== attemptId)
          return retry("OUTCOME_UNCERTAIN");
        if (existing.lease.state === "ACTIVE") {
          const workspace = yield* runbox.readPreparedAssignmentWorkspace(
            scope,
            existing.lease.id,
            engineerId,
            repository,
          );
          if (workspace !== undefined) return prepared(workspace.workspaceRef, operationKey);
        }
        yield* accounts.abandonAssignmentPreparation(scope, existing.lease);
        return retry("OUTCOME_UNCERTAIN");
      }

      const selection = yield* Effect.option(decodeSelection(project.defaultModelSelection));
      if (Option.isNone(selection)) return retry("ACCOUNT_UNAVAILABLE");
      const policy = yield* accounts.getPolicy(scope);
      const driver = yield* accounts.getNativeDriver(selection.value.instanceId);
      if (policy === undefined || (driver !== "codex" && driver !== "pi"))
        return retry("ACCOUNT_UNAVAILABLE");

      const head = yield* git
        .resolveCommit({ cwd: repository, revision: "HEAD" })
        .pipe(Effect.option);
      if (Option.isNone(head)) return retry("RESOURCE_UNAVAILABLE");
      const [sample, diskMiB, hostEpoch] = yield* Effect.all([
        readHost,
        readDiskMiB,
        reservations.readHostEpoch(runbox.hostId),
      ]);
      const capacity = {
        cpuUnits:
          sample.cpuUtilization === null
            ? 0
            : Math.floor(sample.cpuCount * (1 - sample.cpuUtilization)),
        ramMiB: Math.floor(sample.availableMemoryBytes / bytesPerMiB),
        diskMiB,
        pids: 64,
        gpuSlots: 0,
      };
      const host: HostBudget = {
        hostId: runbox.hostId,
        hostEpoch,
        capacity,
        reservedForUser: { cpuUnits: 0, ramMiB: 0, diskMiB: 0, pids: 0, gpuSlots: 0 },
        maxBackgroundLeases: 0,
        observedAt: sample.sampledAt,
        validUntil: sample.sampledAt + sampleMaxAgeMs,
        leaseDurationMs,
        probes: [],
      };
      const authority = {
        hostEpoch,
        jobGeneration: generation,
        authorityRevision: policy.revision,
      };
      const now = yield* Clock.currentTimeMillis;
      const expiresAt = now + leaseDurationMs;
      // Complete or reconcile the on-disk work after admission, including on client disconnect.
      return yield* Effect.uninterruptible(
        Effect.gen(function* () {
          const admission = yield* accounts.issueAndReserveImmediately({
            ...accountScope,
            grantId: "slp-preparation-grant:" + randomUUID(),
            policyRevision: policy.revision,
            expiresAt,
            driver: driver === "codex" ? "codex" : "pi",
            requested: {
              ...selection.value,
              runtimeMode: "approval-required",
              interactionMode: "default",
            },
            authority,
            host,
            offer: {
              leaseId: "slp-preparation-lease:" + randomUUID(),
              allocationId: "slp-preparation-allocation:" + randomUUID(),
              request: {
                jobId: assignmentId,
                missionId,
                taskId,
                attemptId,
                phase: initialAssignmentPreparationPhase,
                baseCommit: head.value.commitSha,
                candidateDigest: operationKey,
                jobGeneration: generation,
                authorityRevision: policy.revision,
                operationKey,
                deadline: expiresAt,
                priority: "normal",
                requirements: {
                  profile: "WORKTREE",
                  capabilities: [],
                  capacity: capacityNeeded,
                  resourceKeys: [
                    "slp-assignment-task:" +
                      digest([projectId, missionId, environmentId, generation, taskId]),
                    "slp-assignment-id:" + digest([assignmentId]),
                  ],
                },
              },
            },
          });
          if (admission.state === "QUEUED") return retry("RESOURCE_UNAVAILABLE");
          if (admission.state === "BLOCKED") {
            if (admission.reason === "SCOPE_DENIED" || admission.reason === "DEADLINE_EXPIRED")
              return retry("ACCOUNT_UNAVAILABLE");
            if (admission.reason === "IDEMPOTENCY_CONFLICT") return retry("OUTCOME_UNCERTAIN");
            return retry("RESOURCE_UNAVAILABLE");
          }
          if (admission.state === "REPLAYED") return retry("OUTCOME_UNCERTAIN");

          const lease = admission.lease;
          return yield* Effect.gen(function* () {
            const manifest = yield* runbox.provision(
              {
                scope,
                authority: { ...authority, principal: engineerId },
                repository,
              },
              lease.id,
            );
            const verified = yield* runbox.readPreparedAssignmentWorkspace(
              scope,
              lease.id,
              engineerId,
              repository,
            );
            if (verified?.workspaceRef !== manifest.workspaceRef)
              return yield* new SlpRunboxError({ reason: "OUTCOME_UNCERTAIN" });
            return prepared(verified.workspaceRef, operationKey);
          }).pipe(
            Effect.onError(() =>
              accounts.abandonAssignmentPreparation(scope, lease).pipe(Effect.ignore),
            ),
          );
        }),
      );
    },
    Effect.scoped,
    Effect.provide(os),
    Effect.orElseSucceed(() => retry("OUTCOME_UNCERTAIN")),
  ) satisfies SlpAssignmentPreparation;
});
