// @effect-diagnostics-next-line nodeBuiltinImport:off -- canonical operation IDs use a synchronous digest.
import * as NodeCrypto from "node:crypto";

import {
  CommandId,
  FrozenWorkspaceCommit,
  ProjectId,
  ThreadId,
  decodeSlpCommand,
  decodeSlpEvidencePublication,
  SlpCommandError,
  type SlpCommand,
  type SlpMissionReadTarget,
  type SlpMissionReadback,
  type SlpMissionRuntime,
  type SlpAttemptDiffTarget,
  SlpIntegrationResult,
  type OrchestrationV2Command,
  SlpOperationReceipt,
  type SlpPrepareAssignmentInput,
  type SlpPrepareAssignmentResult,
  SlpPromptUpdate,
  SlpRoleCommand,
  type SlpRole,
  type SlpTraceContext,
} from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import {
  isIntegrationGitProofActive,
  whileIntegrationGitProofHeld,
  type SlpIntegrationGitProof,
  type SlpIntegrationGitVerifier,
} from "../integrations/SlpGitArtifact.ts";
import type { SlpNativeSendGate } from "../integrations/SlpNativeSendGate.ts";
import type { ThreadLaunchService } from "../../orchestration-v2/ThreadLaunchService.ts";
import { workflowAgentIds } from "../../workflows/WorkflowAgentThreads.ts";
import type { CapturedSlpArtifact, SlpArtifactCapture } from "../domain/missions/MissionProof.ts";
import type { AccountLaunchSelection } from "./SlpAccountGrants.ts";
import {
  frozenSkillSelectionKey,
  isFrozenSkillSelection,
  type SlpForwardPlan,
  type SlpIntentIdentity,
  type SlpIntentStore,
} from "./SlpIntentStore.ts";
import {
  makeSlpRoleAuthority,
  slpRoleCanAct,
  type SlpNativeCredential,
} from "./SlpRoleAuthority.ts";
import { makeSlpWorkspaceProjection } from "./SlpWorkspaceProjection.ts";
import { makeSlpCriterionRunner, type SlpCriterionInput } from "../evidence/SlpCriterionRunner.ts";
import type { SlpStageAdmission } from "./SlpMissionCommunication.ts";
import { makeSlpMissionReviewStore } from "./SlpMissionReviewStore.ts";
import { finishSlpMissionDrain, readSlpStopRecovery } from "./SlpMissionDrain.ts";
import { pausedSlpParticipants, planSlpPause } from "./SlpPause.ts";
import { makeSlpRestart } from "../integrations/SlpRestart.ts";
import type { SlpResourceReservations } from "./SlpResourceReservations.ts";
import type { SlpRuntimeBindings } from "./SlpRuntimeBindings.ts";

export type { SlpForwardPlan } from "./SlpIntentStore.ts";
export { SlpCommandError };

export interface SlpAuthenticatedContext {
  readonly projectId: string;
  readonly principalId: string;
  readonly stableOperationOwnerId: string;
  readonly role: SlpRole;
  readonly requireActiveProject?: true;
  readonly environmentId?: string;
  readonly native?: {
    readonly credential: SlpNativeCredential;
    readonly live: Effect.Effect<boolean>;
  };
}

const storedReceipt = Schema.fromJsonString(SlpOperationReceipt);
const decodeReceipt = Schema.decodeEffect(storedReceipt);
const encodeReceipt = Schema.encodeEffect(storedReceipt);
const isCommandError = Schema.is(SlpCommandError);
const isFrozenWorkspaceCommit = Schema.is(FrozenWorkspaceCommit);

const fail = (code: SlpCommandError["code"]) => new SlpCommandError({ code });
const invalidWorkspace = (detail: string) =>
  new SlpCommandError({ code: "VALIDATION_ERROR", detail });
const digest = (value: unknown) =>
  NodeCrypto.createHash("sha256").update(JSON.stringify(value), "utf8").digest("hex");

function canAct(action: SlpCommand["action"], role: SlpRole): boolean {
  switch (action) {
    case "slp.task.handback":
      return role === "Engineer";
    case "slp.review.record":
      return role === "Reviewer";
    case "slp.mission.create":
    case "slp.task.stop":
    case "slp.mission.stop":
      return role === "Lead" || role === "Human";
    default:
      return role === "Lead";
  }
}

type CommitTransactionResult =
  | { readonly receipt: SlpOperationReceipt; readonly committed: false }
  | {
      readonly receipt: SlpOperationReceipt;
      readonly committed: true;
      readonly cancelled: readonly { intentId: string }[];
    };
interface MissionRow {
  readonly stableOwnerId: string;
  readonly version: number;
  readonly generation: number;
  readonly status: "DRAFT" | "RUNNING" | "STOPPING" | "STOPPED";
}

interface PreparedAssignment extends Omit<SlpForwardPlan, "input" | "bindingId"> {
  readonly worktreePath: string;
  readonly branch: string;
  readonly selection: AccountLaunchSelection;
}

export type SlpPreparedAssignmentResolver = (input: {
  readonly command: Extract<SlpCommand, { action: "slp.task.assign" }>;
  readonly repository: string;
}) => Effect.Effect<PreparedAssignment | undefined>;

export type SlpAssignmentPreparation = (
  input: SlpPrepareAssignmentInput,
  project: { readonly workspaceRoot: string; readonly defaultModelSelection: string | null },
) => Effect.Effect<SlpPrepareAssignmentResult>;

export function makeSlpCommandUow(
  sql: SqlClient,
  intents: SlpIntentStore,
  bindings: SlpRuntimeBindings,
  gate: SlpNativeSendGate["Service"],
  reservations: SlpResourceReservations["Service"],
  publish: (trace: SlpTraceContext) => Effect.Effect<void> = () => Effect.void,
  resolveWorkspaceBase?: ThreadLaunchService["Service"]["resolveFrozenWorkspaceBase"],
  captureArtifact?: SlpArtifactCapture,
  resolvePreparedAssignment?: SlpPreparedAssignmentResolver,
  prepareWorkspace?: SlpAssignmentPreparation,
  reconcileCancelled?: (intentId: string) => Effect.Effect<void>,
  verifyReviewHead?: (input: {
    readonly projectId: string;
    readonly missionId: string;
    readonly generation: number;
    readonly taskId: string;
    readonly attemptId: string;
    readonly assignmentId: string;
    readonly engineerId: string;
    readonly workspaceRef: string;
    readonly baseCommit: string;
    readonly commit: string;
    readonly repository: string;
  }) => Effect.Effect<boolean>,
  extensions?: {
    refreshRecovery?(target: SlpMissionReadTarget & { generation: number }): Effect.Effect<void, SlpCommandError>;
    admitIdleStageEngineer?(
      scope: { projectId: string; missionId: string; generation: number }, engineerId: string, threadId: string,
    ): Effect.Effect<boolean, SlpCommandError>;
    afterOperation?(command: SlpCommand, operationId: string): Effect.Effect<void, SlpCommandError>;
    planResponse?(
      command: Extract<OrchestrationV2Command, { type: "runtime-request.respond" }>,
      actor: SlpAuthenticatedContext,
    ): Effect.Effect<void | OrchestrationV2Command["commandId"], SlpCommandError>;
    completionResult?(
      target: SlpMissionReadTarget & { generation: number },
      operationId: string,
    ): Effect.Effect<SlpIntegrationResult, SlpCommandError>;
    // Runs in the existing owner's transaction. Native delivery belongs to the committed outbox.
    execute(
      command: SlpRoleCommand,
      actor: SlpAuthenticatedContext,
      operationId: string,
      admission?: SlpStageAdmission,
    ): Effect.Effect<readonly string[], SlpCommandError>;
    read(
      target: SlpMissionReadTarget & { readonly generation: number; readonly version: number },
      actor: SlpAuthenticatedContext,
    ): Effect.Effect<
      Pick<SlpMissionReadback, "messages" | "incidents" | "recovery"> & {
        runtimeUpdates?: Pick<SlpMissionRuntime, "participants" | "tasks">;
      },
      SlpCommandError
    >;
  },
  accountLabel?: (id: string) => Effect.Effect<string | null>,
  verifyIntegrationGit?: SlpIntegrationGitVerifier,
) {
  const roles = makeSlpRoleAuthority(sql);
  const restart = makeSlpRestart(sql, reservations.serverEpoch);
  const workspace = makeSlpWorkspaceProjection(sql, accountLabel);
  const reviews = makeSlpMissionReviewStore(sql, intents, bindings);
  const criteria = makeSlpCriterionRunner(sql, reviews);
  const storeError = (error: unknown) => (isCommandError(error) ? error : fail("STORE_ERROR"));
  const nativeContext = Effect.fn("SlpCommandUow.nativeContext")(function* (
    native: NonNullable<SlpAuthenticatedContext["native"]>,
    target: SlpMissionReadTarget & {
      readonly attemptId?: string | null;
      readonly generation?: number;
    },
  ) {
    if (!(yield* native.live)) return yield* fail("SCOPE_DENIED");
    const bound = yield* roles
      .resolveCredential(native.credential, target, target.taskId, target.attemptId)
      .pipe(Effect.mapError(storeError));
    if (target.generation !== undefined && bound.generation !== target.generation)
      return yield* fail("STALE_GENERATION");
    return {
      projectId: target.projectId,
      principalId: bound.actorId,
      stableOperationOwnerId: bound.actorId,
      role: bound.role,
      native,
      requireActiveProject: true as const,
    };
  });
  // Completion advances the Mission generation. An exact retry by the original live MCP caller
  // may read its committed receipt after that transition without regaining mutation authority.
  const replayCompletion = Effect.fn("SlpCommandUow.replayCompletion")(function* (
    command: Extract<SlpCommand, { action: "slp.mission.complete" }>,
    native: NonNullable<SlpAuthenticatedContext["native"]>,
  ) {
    if (!(yield* native.live)) return yield* fail("SCOPE_DENIED");
    const { target, action, operationKey, payload } = command;
    const [row] = yield* sql<{
      owner: string;
      operationId: string;
      payloadHash: string;
      receipt: string;
    }>`SELECT o.stable_owner_id AS owner,o.operation_id AS operationId,
      o.business_payload_hash AS payloadHash,o.receipt_json AS receipt FROM slp_integration_results r
      JOIN slp_operations o ON o.operation_id=r.operation_id AND o.project_id=r.project_id AND o.mission_id=r.mission_id
      JOIN projection_projects p ON p.project_id=o.project_id AND p.archived_at IS NULL AND p.deleted_at IS NULL
      WHERE r.project_id=${target.projectId} AND r.mission_id=${target.missionId} AND o.action=${action} AND o.operation_key=${operationKey}
        AND json_extract(o.receipt_json,'$.actor.role')='Lead' AND json_extract(o.receipt_json,'$.actor.actorId')=o.stable_owner_id
        AND json_extract(o.receipt_json,'$.actor.threadId')=${native.credential.threadId}
        AND json_extract(o.receipt_json,'$.actor.providerInstanceId')=${native.credential.providerInstanceId}
        AND json_extract(o.receipt_json,'$.actor.providerSessionId')=${native.credential.providerSessionId}
        AND json_extract(r.git_receipt_json,'$.generation')=${target.generation}
        AND json_extract(r.git_receipt_json,'$.version')=${command.expectedVersion}`;
    if (!row) return;
    if (
      row.operationId !== "slp:op:" + digest([target.projectId, row.owner, action, operationKey]) ||
      row.payloadHash !==
        "sha256:" + digest([target.missionId, target.taskId, target.attemptId, payload])
    )
      return yield* fail("IDEMPOTENCY_CONFLICT");
    return yield* decodeReceipt(row.receipt);
  }, Effect.mapError(storeError));
  const recheckNative = Effect.fn("SlpCommandUow.recheckNative")(function* (
    actor: SlpAuthenticatedContext,
    target: SlpMissionReadTarget & {
      readonly attemptId?: string | null;
      readonly generation?: number;
    },
  ) {
    if (!actor.native) return yield* fail("ROLE_DENIED");
    const bound = yield* nativeContext(actor.native, target);
    if (
      actor.principalId !== bound.principalId ||
      actor.stableOperationOwnerId !== bound.stableOperationOwnerId ||
      actor.role !== bound.role
    )
      return yield* fail("ROLE_DENIED");
  });
  const readProject = (projectId: string) => sql<{
    readonly workspaceRoot: string;
    readonly defaultModelSelection: string | null;
  }>`
    SELECT workspace_root AS workspaceRoot, default_model_selection_json AS defaultModelSelection
    FROM projection_projects
    WHERE project_id = ${projectId} AND deleted_at IS NULL AND archived_at IS NULL
  `;
  const checkProject = Effect.fn("SlpCommandUow.checkProject")(function* (
    actor: SlpAuthenticatedContext,
    expectedWorkspaceRoot?: string,
  ) {
    if (!actor.requireActiveProject && expectedWorkspaceRoot === undefined) return;
    const [project] = yield* readProject(actor.projectId);
    if (
      !project ||
      (expectedWorkspaceRoot !== undefined && project.workspaceRoot !== expectedWorkspaceRoot)
    ) {
      return yield* fail("SCOPE_DENIED");
    }
    return project;
  });

  const prepareAssignment = Effect.fn("SlpCommandUow.prepareAssignment")(function* (
    input: SlpPrepareAssignmentInput,
    actor: SlpAuthenticatedContext,
  ) {
    const { target, assignmentId, expectedVersion } = input;
    const { projectId, missionId, generation } = target;
    if (!actor.principalId || !actor.stableOperationOwnerId || actor.projectId !== projectId)
      return yield* fail("SCOPE_DENIED");
    if (actor.role !== "Lead") return yield* fail("ROLE_DENIED");
    if (
      gate.sql !== sql ||
      reservations.sql !== sql ||
      Option.isSome(yield* Effect.serviceOption(sql.transactionService))
    )
      return yield* fail("TRANSACTION_SCOPE");

    return yield* gate.withMission(
      projectId,
      missionId,
      Effect.gen(function* () {
        const project = yield* sql
          .withTransaction(
            Effect.gen(function* () {
              const [project] = yield* readProject(projectId);
              const [mission] = yield* sql<MissionRow>`
          SELECT stable_owner_id AS stableOwnerId, version, generation, status
          FROM slp_missions WHERE project_id = ${projectId} AND mission_id = ${missionId}
        `;
              if (yield* roles.exists(target)) {
                yield* recheckNative(actor, target);
                if (!(yield* roles.actorIs(target, input.engineerId, "Engineer")))
                  return yield* fail("ROLE_DENIED");
              }
              if (
                !project ||
                !mission ||
                (!actor.native && mission.stableOwnerId !== actor.stableOperationOwnerId)
              )
                return yield* fail("SCOPE_DENIED");
              if ((yield* reviews.completion(target)) !== null)
                return yield* fail("MISSION_CLOSED");
              if (
                generation !== mission.generation ||
                mission.status === "STOPPING" ||
                mission.status === "STOPPED"
              )
                return yield* fail("STALE_GENERATION");
              if (expectedVersion !== mission.version) return yield* fail("VERSION_CONFLICT");
              yield* reviews.validateInitialAssignment(target, assignmentId);
              return project;
            }),
          )
          .pipe(Effect.mapError((error) => (isCommandError(error) ? error : fail("STORE_ERROR"))));
        // Provider, filesystem and Git work stay outside SQLite while Stop is serialized by the gate.
        if (prepareWorkspace !== undefined) return yield* prepareWorkspace(input, project);
        return { state: "RETRYABLE", reason: "RESOURCE_UNAVAILABLE" } as const;
      }),
    );
  });

  const assign = Effect.fn("SlpCommandUow.assign")(function* (
    command: Extract<SlpCommand, { readonly action: "slp.task.assign" }>,
    operationId: string,
    plan: SlpForwardPlan,
    now: string,
  ) {
    const { projectId, missionId, taskId, attemptId, generation } = command.target;
    const { assignmentId, engineerId, workspaceRef } = command.payload;
    const workflowAgentKey = `slp-forward-v1:${operationId}:0`;
    const ids = workflowAgentIds(workflowAgentKey);
    const { input: nativeInput, ...frozenPlan } = plan;
    const continued = nativeInput.thread !== undefined;
    const intent: SlpIntentIdentity = {
      intentId: `${operationId}:0`,
      operationId,
      missionId,
      generation,
      projectId: ProjectId.make(projectId),
      bindingId: plan.bindingId,
      environmentId: plan.environmentId,
      sourceIntentId: plan.revision?.sourceIntentId ?? null,
      action: continued ? "continue" : "start",
      commandId: ids.commandId,
      messageId: ids.messageId,
      threadId: nativeInput.thread === undefined ? ids.threadId : ThreadId.make(nativeInput.thread),
      relatedCommandId: continued ? null : CommandId.make(`${ids.commandId}:initial-message`),
      runId: null,
      input: { ...nativeInput, key: workflowAgentKey, environment: plan.environmentId },
      plan: frozenPlan,
    };

    if (!continued) {
      yield* sql`
        INSERT INTO slp_tasks (project_id, mission_id, task_id, current_attempt_id, status)
        VALUES (${projectId}, ${missionId}, ${taskId}, ${attemptId}, 'ASSIGNED')
        ON CONFLICT (project_id, mission_id, task_id) DO NOTHING
      `;
    }
    const [task] = yield* sql<{ readonly attemptId: string; readonly status: string }>`
      SELECT current_attempt_id AS attemptId, status FROM slp_tasks
      WHERE project_id = ${projectId} AND mission_id = ${missionId} AND task_id = ${taskId}
    `;
    if (task?.attemptId !== attemptId || task.status === "STOPPED") return yield* fail("VERSION_CONFLICT");
    if (continued) {
      const [assigned] = yield* sql`
        SELECT assignment_id FROM slp_assignments
        WHERE assignment_id = ${assignmentId} AND project_id = ${projectId} AND mission_id = ${missionId}
          AND task_id = ${taskId} AND attempt_id = ${attemptId} AND engineer_id = ${engineerId}
          AND workspace_ref = ${workspaceRef} AND generation = ${generation} AND active = 1
      `;
      if (assigned === undefined) return yield* fail("VERSION_CONFLICT");
    } else {
      yield* sql`
        INSERT INTO slp_attempts (project_id, mission_id, task_id, attempt_id)
        VALUES (${projectId}, ${missionId}, ${taskId}, ${attemptId}) ON CONFLICT DO NOTHING
      `;
      const [assigned] = yield* sql`
        INSERT INTO slp_assignments (
          assignment_id, project_id, mission_id, task_id, attempt_id, engineer_id,
          workspace_ref, generation, active
        ) VALUES (
          ${assignmentId}, ${projectId}, ${missionId}, ${taskId}, ${attemptId}, ${engineerId},
          ${workspaceRef}, ${generation}, 1
        ) ON CONFLICT DO NOTHING RETURNING assignment_id
      `;
      if (assigned === undefined) return yield* fail("VERSION_CONFLICT");
    }
    if (
      !(yield* reservations.bindInTransaction({
        ...plan,
        projectId,
        missionId,
        generation,
        assignmentId,
        engineerId,
        taskId,
        attemptId,
      }))
    )
      return yield* fail("RESOURCE_UNAVAILABLE");
    if (yield* roles.exists(command.target)) {
      const instanceId = nativeInput.model?.instanceId;
      if (!instanceId || !(yield* roles.actorIs(command.target, engineerId, "Engineer")))
        return yield* fail("ROLE_DENIED");
      yield* roles.planThread(
        command.target,
        engineerId,
        operationId,
        assignmentId,
        intent.threadId,
        instanceId,
      );
    }
    if (!(yield* bindings.plan(intent, assignmentId))) return yield* fail("VERSION_CONFLICT");
    yield* intents.add(intent, now);
    return intent.intentId;
  });

  const commit = Effect.fn("SlpCommandUow.commit")(function* (
    input: unknown,
    actor: SlpAuthenticatedContext,
    plan?: SlpForwardPlan,
  ) {
    const decoded = yield* Effect.try({
      try: () => decodeSlpCommand(input),
      catch: () => fail("VALIDATION_ERROR"),
    });
    const { action, operationKey, target, payload, correlationId } = decoded;
    const { projectId, missionId, taskId, attemptId } = target;
    if (
      actor.projectId !== projectId ||
      actor.stableOperationOwnerId.length === 0 ||
      actor.principalId.length === 0
    )
      return yield* fail("SCOPE_DENIED");
    const storedProtocol = yield* roles.protocol(target).pipe(Effect.mapError(storeError));
    const r1 =
      storedProtocol === 1 || (storedProtocol === undefined && action === "slp.mission.create");
    if (!r1 && (actor.native || Schema.is(SlpRoleCommand)(decoded)))
      return yield* fail("ROLE_DENIED");
    if (r1 && actor.principalId !== actor.stableOperationOwnerId)
      return yield* fail("SCOPE_DENIED");
    if (!(r1 ? slpRoleCanAct(action, actor.role) : canAct(action, actor.role))) {
      return yield* fail("ROLE_DENIED");
    }
    if (
      intents.sql !== sql ||
      bindings.sql !== sql ||
      gate.sql !== sql ||
      reservations.sql !== sql ||
      Option.isSome(yield* Effect.serviceOption(sql.transactionService))
    ) {
      return yield* fail("TRANSACTION_SCOPE");
    }

    if (r1 && decoded.action === "slp.mission.complete" && actor.native) {
      const replay = yield* replayCompletion(decoded, actor.native);
      if (replay && replay.actor?.actorId === actor.principalId) return replay;
    }
    if (r1 && actor.role !== "Human") yield* recheckNative(actor, target);
    if (
      r1 &&
      actor.role === "Human" &&
      !(yield* roles.enrolled(projectId, actor.principalId).pipe(Effect.mapError(storeError)))
    )
      return yield* fail("SCOPE_DENIED");
    const forwardPlan = yield* Effect.try({
      try: () => (plan === undefined ? undefined : structuredClone(plan)),
      catch: () => fail("VALIDATION_ERROR"),
    });
    if (forwardPlan?.revision !== undefined) return yield* fail("VALIDATION_ERROR");
    const owner = actor.stableOperationOwnerId;
    const operationId = `slp:op:${digest([projectId, owner, action, operationKey])}`;
    const selection = forwardPlan?.skillSelection;
    if (selection !== undefined && (action !== "slp.task.assign" || !isFrozenSkillSelection(selection))) {
      return yield* fail("VALIDATION_ERROR");
    }
    const businessPayload = selection === undefined
      ? [missionId, taskId, attemptId, payload]
      : [missionId, taskId, attemptId, payload, frozenSkillSelectionKey(selection)];
    const payloadHash = `sha256:${digest(businessPayload)}`;
    const previousOperation = () => sql<{ readonly payloadHash: string; readonly receipt: string }>`
      SELECT business_payload_hash AS payloadHash, receipt_json AS receipt
      FROM slp_operations WHERE operation_id = ${operationId}
    `;
    const readMission = () => sql<MissionRow & { objective: string; scope: string }>`
      SELECT stable_owner_id AS stableOwnerId, version, generation, status, objective, scope
      FROM slp_missions
      WHERE project_id = ${projectId} AND mission_id = ${missionId}
    `;
    if (decoded.action === "slp.mission.resume" && extensions?.refreshRecovery) {
      const refresh = extensions.refreshRecovery;
      yield* Effect.gen(function* () {
        const authorized = yield* gate.withMission(projectId, missionId, sql.withTransaction(Effect.gen(function* () {
          yield* checkProject(actor);
          const [mission] = yield* readMission();
          if (mission?.stableOwnerId !== actor.principalId || actor.role !== "Human") return false;
          if (mission.status !== "RUNNING" || mission.version !== decoded.expectedVersion || mission.generation !== target.generation)
            return false;
          if ((yield* previousOperation()).length) return false;
          const pending = yield* restart.read({ ...target, version: mission.version });
          return pending?.recoveryRef === decoded.payload.recoveryRef;
        })));
        // Manifest inspection takes the allocation lock; it runs outside both the UoW and Mission gate.
        if (authorized) yield* refresh(target);
      }).pipe(Effect.mapError(storeError));
    }
    let captured: CapturedSlpArtifact | undefined;
    if (
      action === "slp.task.handback" &&
      captureArtifact !== undefined &&
      decoded.payload.dirtyPatchDigest === undefined
    ) {
      const baseCommit = yield* sql
        .withTransaction(
          Effect.gen(function* () {
            yield* checkProject(actor);
            const [mission] = yield* readMission();
            if (
              mission?.generation !== target.generation ||
              mission.version !== decoded.expectedVersion ||
              (mission.status !== "DRAFT" && mission.status !== "RUNNING") ||
              (yield* previousOperation()).length !== 0
            )
              return undefined;
            return yield* reviews.handbackBase(target, actor.principalId);
          }),
        )
        .pipe(Effect.mapError((error) => (isCommandError(error) ? error : fail("STORE_ERROR"))));
      if (baseCommit !== undefined) {
        captured = yield* captureArtifact({
          projectId,
          baseCommit,
          commit: decoded.payload.commit,
        });
      }
    }
    let frozenBase: string | undefined;
    if (
      action === "slp.task.assign" &&
      forwardPlan !== undefined &&
      forwardPlan.input.thread === undefined &&
      resolveWorkspaceBase !== undefined
    ) {
      const workspace = forwardPlan.input.launch?.workspace;
      if (
        workspace?.type === "worktree" &&
        workspace.baseRef === forwardPlan.workspaceBase &&
        workspace.frozenBaseCommit === undefined &&
        workspace.startFromOrigin !== true &&
        (workspace.repositories?.length ?? 0) === 0 &&
        forwardPlan.input.project === projectId
      ) {
        const [mission] = yield* readMission().pipe(Effect.mapError(() => fail("STORE_ERROR")));
        if (
          mission &&
          (actor.native || mission.stableOwnerId === owner) &&
          mission.generation === target.generation &&
          mission.version === decoded.expectedVersion &&
          (mission.status === "DRAFT" || mission.status === "RUNNING") &&
          (yield* previousOperation().pipe(Effect.mapError(() => fail("STORE_ERROR")))).length === 0
        ) {
          frozenBase = yield* resolveWorkspaceBase({
            commandId: CommandId.make(decoded.commandId),
            projectId: ProjectId.make(projectId),
            baseRef: workspace.baseRef,
          }).pipe(Effect.orElseSucceed(() => undefined));
        }
      }
    }
    let preparedAssignment: { repository: string; launch: PreparedAssignment } | undefined;
    if (action === "slp.task.assign" && forwardPlan === undefined && resolvePreparedAssignment) {
      const repository = yield* sql
        .withTransaction(
          Effect.gen(function* () {
            const [project] = yield* readProject(projectId);
            const [mission] = yield* readMission();
            if (
              !project ||
              !mission ||
              (!actor.native && mission.stableOwnerId !== owner) ||
              mission.generation !== target.generation ||
              mission.version !== decoded.expectedVersion ||
              (mission.status !== "DRAFT" && mission.status !== "RUNNING") ||
              (yield* previousOperation()).length !== 0 ||
              (yield* reviews.completion(target)) !== null ||
              (yield* reviews.prepareAssignment(decoded)) === undefined
            )
              return undefined;
            return project.workspaceRoot;
          }),
        )
        .pipe(Effect.mapError((error) => (isCommandError(error) ? error : fail("STORE_ERROR"))));
      // Git readback runs outside SQLite and the Mission gate. Binding rechecks the lease in the transaction.
      if (repository !== undefined) {
        const launch = yield* resolvePreparedAssignment({ command: decoded, repository });
        if (launch !== undefined) preparedAssignment = { repository, launch };
      }
    }
    let stage: { command: Extract<SlpCommand, { action: "slp.task.assign" }>; launch: PreparedAssignment; repository: string } | undefined;
    let prepareStage: Effect.Effect<void, SlpCommandError> | undefined;
    if (decoded.action === "slp.integration.assign" && prepareWorkspace && resolvePreparedAssignment &&
        !(yield* previousOperation().pipe(Effect.mapError(storeError))).length) {
      const snapshot = yield* gate.withMission(projectId, missionId, sql.withTransaction(Effect.gen(function* () {
        yield* recheckNative(actor, decoded.target);
        if ((yield* previousOperation()).length) return undefined;
        const project = yield* checkProject(actor);
        const [mission] = yield* readMission();
        if (!project || !mission || mission.generation !== decoded.target.generation ||
            mission.version !== decoded.expectedVersion || mission.status !== "RUNNING")
          return yield* fail("VERSION_CONFLICT");
        const [earlier] = yield* sql`SELECT 1 FROM slp_integration_plans WHERE project_id=${projectId} AND mission_id=${missionId}`;
        if (earlier) return yield* fail("VERSION_CONFLICT");
        yield* reviews.stageGraph(decoded);
        const [engineer] = yield* sql<{ thread: string | null }>`SELECT thread_id AS thread FROM slp_role_actors
          WHERE project_id=${projectId} AND mission_id=${missionId} AND generation=${mission.generation}
          AND actor_id=${decoded.payload.engineerId} AND role='Engineer' AND revoked=0`;
        if (!engineer) return yield* fail("ROLE_DENIED");
        return { project, engineer };
      }))).pipe(Effect.mapError(storeError));
      if (snapshot?.engineer.thread && (!extensions?.admitIdleStageEngineer ||
          !(yield* extensions.admitIdleStageEngineer(decoded.target, decoded.payload.engineerId, snapshot.engineer.thread))))
        return yield* fail("ATTEMPT_ADMISSION_PENDING");
      if (snapshot) prepareStage = Effect.gen(function* () {
        if ((yield* previousOperation()).length) return;
        const project = yield* sql.withTransaction(Effect.gen(function* () {
          yield* recheckNative(actor, decoded.target);
          const active = yield* checkProject(actor);
          const [live] = yield* readMission();
          if (!active || active.workspaceRoot !== snapshot.project.workspaceRoot || !live || live.status !== "RUNNING" ||
              live.version !== decoded.expectedVersion || live.generation !== decoded.target.generation)
            return yield* fail("VERSION_CONFLICT");
          const [idle] = yield* sql`SELECT 1 FROM slp_role_actors WHERE project_id=${projectId} AND mission_id=${missionId}
            AND actor_id=${decoded.payload.engineerId} AND role='Engineer' AND revoked=0 AND generation=${live.generation}
            AND thread_id IS NULL`;
          if (!idle) return yield* fail("ATTEMPT_ADMISSION_PENDING");
          return active;
        }));
        const assignmentId = "slp:stage:" + digest(operationId);
        const preparation = yield* prepareWorkspace({
          target: decoded.target, assignmentId, engineerId: decoded.payload.engineerId, expectedVersion: decoded.expectedVersion,
        }, project);
        if (preparation.state !== "PREPARED") return yield* fail("RESOURCE_UNAVAILABLE");
        const command = {
          ...decoded, action: "slp.task.assign" as const, operationKey: preparation.operationKey,
          payload: { engineerId: decoded.payload.engineerId, assignmentId, workspaceRef: preparation.workspaceRef },
        };
        const launch = yield* resolvePreparedAssignment({ command, repository: snapshot.project.workspaceRoot });
        if (!launch || !isFrozenWorkspaceCommit(launch.workspaceBase)) return yield* fail("RESOURCE_UNAVAILABLE");
        stage = { command, launch, repository: project.workspaceRoot };
      }).pipe(Effect.mapError(storeError));
    }
    let checkedHead: string | undefined;
    if (verifyReviewHead && (action === "slp.task.handback" || action === "slp.task.accept" ||
        (action === "slp.task.revise" && decoded.payload.resumeThread))) {
      // Do not run Git inside SQLite. Recheck the exact owner, version and assignment below.
      const candidate = yield* sql
        .withTransaction(
          Effect.gen(function* () {
            const [mission] = yield* readMission();
            if (
              mission?.status !== "RUNNING" ||
              mission.generation !== target.generation ||
              mission.version !== decoded.expectedVersion ||
              (action !== "slp.task.handback" &&
                !actor.native &&
                mission.stableOwnerId !== owner) ||
              (yield* previousOperation()).length !== 0
            )
              return undefined;
            const [project] = yield* readProject(projectId);
            if (!project) return undefined;
            const info = yield* reviews.reviewHead(decoded, actor.principalId);
            return info && { ...info, repository: project.workspaceRoot };
          }),
        )
        .pipe(Effect.mapError(() => fail("STORE_ERROR")));
      if (candidate && (yield* verifyReviewHead(candidate)))
        checkedHead = JSON.stringify(candidate);
    }
    const commitTransaction = (
      gitProof?: SlpIntegrationGitProof,
    ): Effect.Effect<CommitTransactionResult, SlpCommandError> =>
      sql
        .withTransaction(
          Effect.gen(function* () {
            const activeProject = yield* checkProject(
              r1 ? { ...actor, requireActiveProject: true } : actor,
              captured?.workspaceRoot,
            );
            const [mission] = yield* readMission();
            if (mission && r1 !== (yield* roles.exists(target)))
              return yield* fail("VERSION_CONFLICT");
            if (r1 && actor.role !== "Human") yield* recheckNative(actor, target);
            if (action === "slp.task.handback" || action === "slp.review.record") {
              if (!mission || !(yield* reviews.participantCanCommit(decoded, actor.principalId))) {
                return yield* fail("ROLE_DENIED");
              }
            } else if (mission !== undefined && !actor.native && mission.stableOwnerId !== owner) {
              return yield* fail("SCOPE_DENIED");
            }
            const [previous] = yield* previousOperation();
            if (previous !== undefined) {
              if (previous.payloadHash !== payloadHash) return yield* fail("IDEMPOTENCY_CONFLICT");
              return {
                receipt: yield* decodeReceipt(previous.receipt),
                committed: false as const,
              };
            }

            const now = DateTime.formatIso(yield* DateTime.now);
            const intentIds: Array<string> = [];
            let cancelled: readonly { intentId: string }[] = [];
            const version = (mission?.version ?? 0) + 1;
            const recoveryStop = r1 && action === "slp.mission.stop" && mission?.status === "STOPPING";
            const fencesMission =
              (action === "slp.mission.stop" && !recoveryStop) || action === "slp.mission.complete";
            const generation = (mission?.generation ?? 0) + (fencesMission ? 1 : 0);

            if (action === "slp.mission.create") {
              if (
                mission !== undefined ||
                decoded.expectedVersion !== 0 ||
                target.generation !== 0
              ) {
                return yield* fail("VERSION_CONFLICT");
              }
              yield* sql`
            INSERT INTO slp_missions (
              project_id, mission_id, stable_owner_id, objective, scope, version, generation, status
            ) VALUES (
              ${projectId}, ${missionId}, ${owner}, ${decoded.payload.objective},
              ${decoded.payload.scope}, ${version}, ${generation}, 'DRAFT'
            )
          `;
              if (r1) {
                yield* roles.create(
                  target,
                  operationId,
                  actor.environmentId,
                  decoded.payload.requestedProfileId,
                );
              }
            } else {
              if (mission === undefined) return yield* fail("SCOPE_DENIED");
              if ((yield* reviews.completion(target)) !== null) {
                return yield* fail("MISSION_CLOSED");
              }
              if (target.generation !== mission.generation) return yield* fail("STALE_GENERATION");
              if (decoded.expectedVersion !== mission.version)
                return yield* fail("VERSION_CONFLICT");
              const recovered = r1 && mission.status === "RUNNING"
                ? yield* restart.read({ ...target, version: mission.version })
                : null;
              if (recovered && action !== "slp.mission.stop" && action !== "slp.mission.resume")
                return yield* fail("RESOURCE_UNAVAILABLE");
              if (
                (mission.status === "STOPPED" || mission.status === "STOPPING") &&
                action !== "slp.mission.resume" && !recoveryStop
              ) {
                return yield* fail("STALE_GENERATION");
              }

              if (verifyReviewHead && (action === "slp.task.handback" || action === "slp.task.accept" ||
        (action === "slp.task.revise" && decoded.payload.resumeThread))) {
                const info = yield* reviews.reviewHead(decoded, actor.principalId);
                if (!checkedHead || !activeProject || !info ||
                    JSON.stringify({ ...info, repository: activeProject.workspaceRoot }) !== checkedHead)
                  return yield* fail("STALE_EVIDENCE");
              }
              let status: MissionRow["status"] = mission.status;
              if (recoveryStop) {
                if (actor.role !== "Human" || taskId !== null || attemptId !== null)
                  return yield* fail("SCOPE_DENIED");
                const scoped = { ...target, version: mission.version };
                const fence = yield* readSlpStopRecovery(sql, scoped);
                const recovery = extensions ? (yield* extensions.read(scoped, actor)).recovery : undefined;
                if (!fence || !(recovery === undefined ? fence : recovery)?.allowedActions.includes("stop"))
                  return yield* fail("STALE_EVIDENCE");
                // The original fence still owns these interrupts. Retry inspection without issuing a new start.
                const uncertain = yield* sql<{ intentId: string }>`SELECT intent_id AS intentId FROM slp_dispatch_intents
                  WHERE project_id=${projectId} AND mission_id=${missionId} AND state='UNCERTAIN'
                    AND (generation=${generation - 1} OR (generation=${generation} AND action='stop'))`;
                for (const item of uncertain) yield* intents.requestReconciliation(item.intentId);
                cancelled = yield* sql<{ intentId: string }>`SELECT intent_id AS intentId FROM slp_dispatch_intents
                  WHERE project_id=${projectId} AND mission_id=${missionId}
                    AND ((generation=${generation - 1} AND action='start' AND state='CANCELLED')
                      OR (generation=${generation} AND action='stop' AND state='ACCEPTED'))`;
              } else if (Schema.is(SlpRoleCommand)(decoded)) {
                if (
                  decoded.action === "slp.message.send" &&
                  decoded.payload.recipientId !== mission.stableOwnerId
                ) {
                  const [recipient] =
                    yield* sql`SELECT 1 FROM slp_role_actors WHERE project_id=${projectId} AND mission_id=${missionId}
                    AND generation=${target.generation} AND actor_id=${decoded.payload.recipientId} AND revoked=0`;
                  if (!recipient) return yield* fail("SCOPE_DENIED");
                }
                let waitingIncident: string | undefined;
                if (decoded.action === "slp.worker.pause") {
                  const snapshot = yield* readMissionForPause(target, actor);
                  waitingIncident = snapshot.incidents?.find((incident) =>
                    incident.generation === target.generation && incident.state === "WAITING_FOR_CAPACITY")?.incidentId;
                  if (
                    !snapshot.runtime?.pausableWorkers.some(
                      (w) =>
                        w.generation === target.generation &&
                        w.taskId === taskId &&
                        w.attemptId === attemptId &&
                        w.assignmentId === decoded.payload.assignmentId &&
                        w.runId === decoded.payload.runId,
                    )
                  )
                    return yield* fail("SCOPE_DENIED");
                }
                if (
                  decoded.action === "slp.integration.assign" &&
                  !(yield* roles.actorIs(target, decoded.payload.engineerId, "Engineer"))
                )
                  return yield* fail("ROLE_DENIED");
                // Each downstream owner supplies its transactional implementation at composition.
                if (decoded.action === "slp.mission.resume" && recovered) {
                  if (actor.role !== "Human") return yield* fail("ROLE_DENIED");
                  yield* restart.resume({ ...target, version: mission.version }, decoded.payload.recoveryRef);
                } else {
                  if (decoded.action === "slp.worker.pause") {
                    if (!waitingIncident) return yield* fail("SCOPE_DENIED");
                    intentIds.push(yield* planSlpPause(intents, decoded, operationId, now, waitingIncident));
                  } else {
                    if (!extensions) return yield* fail("RESOURCE_UNAVAILABLE");
                    if (decoded.action === "slp.mission.resume") {
                      const { recovery } = yield* extensions.read({ ...target, version: mission.version }, actor);
                      if (!recovery?.allowedActions.includes("resume") || recovery.recoveryRef !== decoded.payload.recoveryRef)
                        return yield* fail("STALE_EVIDENCE");
                    }
                    if (decoded.action === "slp.integration.assign") {
                      yield* workspace.planIntegration(decoded, operationId);
                      const stageCommand = decoded;
                      const staged = stage;
                      const admission: SlpStageAdmission | undefined = staged ? {
                        admitStage: () => Effect.gen(function* () {
                          if (activeProject?.workspaceRoot !== staged.repository) return yield* fail("STALE_EVIDENCE");
                          const graphAttempt = yield* reviews.prepareAssignment(staged.command);
                          if (!graphAttempt) return yield* fail("INVALID_GRAPH");
                          const { worktreePath, branch, selection, ...authority } = staged.launch;
                          const { runtimeMode, interactionMode, ...model } = selection;
                          const plan: SlpForwardPlan = {
                            ...authority, bindingId: operationId + ":binding",
                            input: {
                              origin: { runId: operationId, workflow: "slp", step: "integration" },
                              title: "Integrate " + stageCommand.target.taskId,
                              prompt: JSON.stringify({
                                objective: mission.objective, target: stageCommand.target, assignment: staged.command.payload,
                                acceptedHeads: stageCommand.payload.acceptedHeads, criteria: graphAttempt.criteria,
                                nextAction: "Use t3_slp_stage_merge({target}) and execute each returned shellCommand verbatim in the native shell until MERGES_ATTEMPTED. In this staging worktree merge the frozen accepted SHAs in the supplied order. Resolve conflicts here. Run each source check and the interaction checks on the final commit. Use t3_slp_run_criterion with kind stage-handback and your commit for each. Submit those receipts, changed paths, limitations and tested local runInstructions in slp.task.handback. End your turn.",
                              }),
                              outputSchema: undefined, model, project: projectId, environment: authority.environmentId,
                              thread: undefined, launch: { workspace: { type: "existing_worktree", worktreePath, branch }, runtimeMode, interactionMode },
                            },
                          };
                          const id = yield* assign(staged.command, operationId, plan, now);
                          yield* reviews.recordAssignment(target, { ...graphAttempt, baseCommit: authority.workspaceBase });
                          return id;
                        }).pipe(Effect.mapError(storeError)),
                      } : undefined;
                      intentIds.push(...(yield* extensions.execute(decoded, actor, operationId, admission)));
                    } else {
                      intentIds.push(...(yield* extensions.execute(decoded, actor, operationId)));
                    }
                  }
                }
              } else if (action === "slp.task.assign") {
                const graphAttempt = yield* reviews.prepareAssignment(decoded);
                let plan = forwardPlan;
                if (
                  plan === undefined &&
                  preparedAssignment !== undefined &&
                  graphAttempt !== undefined
                ) {
                  const project = activeProject ?? (yield* readProject(projectId))[0];
                  if (project?.workspaceRoot !== preparedAssignment.repository)
                    return yield* fail("RESOURCE_UNAVAILABLE");
                  const { worktreePath, branch, selection, ...authority } =
                    preparedAssignment.launch;
                  const { runtimeMode, interactionMode, ...model } = selection;
                  plan = {
                    ...authority,
                    bindingId: `${operationId}:binding`,
                    input: {
                      origin: { runId: operationId, workflow: "slp", step: "assign" },
                      title: `Task ${graphAttempt.taskId}`,
                      prompt: JSON.stringify(
                        {
                          objective: mission.objective,
                          scope: mission.scope,
                          ...(r1
                            ? {
                                readTarget: { projectId, missionId, taskId: graphAttempt.taskId },
                                target: {
                                  projectId,
                                  missionId,
                                  generation,
                                  taskId: graphAttempt.taskId,
                                  attemptId: graphAttempt.attemptId,
                                },
                                assignmentId: decoded.payload.assignmentId,
                                engineerId: decoded.payload.engineerId,
                                nextAction:
                                  "Pass readTarget to t3_slp_read for the current version, participants and criteria. Use target in messages and handback through t3_slp_commit. End the turn when waiting.",
                              }
                            : {}),
                          taskId: graphAttempt.taskId,
                          attemptId: graphAttempt.attemptId,
                          contractVersion: graphAttempt.contractVersion,
                          criterionVersion: graphAttempt.criterionVersion,
                          criteria: graphAttempt.criteria,
                          dependencies: graphAttempt.dependencies,
                        },
                        null,
                        2,
                      ),
                      outputSchema: undefined,
                      model,
                      project: projectId,
                      environment: authority.environmentId,
                      thread: undefined,
                      launch: {
                        workspace: { type: "existing_worktree", worktreePath, branch },
                        runtimeMode,
                        interactionMode,
                      },
                    },
                  };
                }
                if (plan === undefined) return yield* fail("RESOURCE_UNAVAILABLE");
                if (
                  plan.bindingId.length === 0 ||
                  plan.environmentId.length === 0 ||
                  plan.grantRevision < 0 ||
                  !Number.isSafeInteger(plan.grantRevision) ||
                  plan.accountUseGrantRef.length === 0 ||
                  plan.resourceLeaseRef.length === 0 ||
                  plan.requestedProfileRef.length === 0 ||
                  plan.effectiveProfileRef.length === 0 ||
                  typeof plan.workspaceBase !== "string" ||
                  plan.input.issue !== undefined ||
                  (plan.input.environment !== undefined &&
                    plan.input.environment !== plan.environmentId) ||
                  (plan.input.thread === undefined
                    ? plan.input.project !== projectId ||
                      plan.input.model === undefined ||
                      plan.input.launch?.runtimeMode === undefined ||
                      plan.input.launch.interactionMode === undefined
                    : plan.input.launch !== undefined)
                )
                  return yield* fail("VALIDATION_ERROR");
                const { input } = plan;
                let baseCommit: string;
                if (forwardPlan === undefined) {
                  if (!isFrozenWorkspaceCommit(plan.workspaceBase))
                    return yield* fail("RESOURCE_UNAVAILABLE");
                  baseCommit = plan.workspaceBase;
                  intentIds.push(yield* assign(decoded, operationId, plan, now));
                } else if (input.thread === undefined) {
                  const launch = input.launch;
                  const workspace = launch?.workspace;
                  if (
                    workspace?.type !== "worktree" ||
                    workspace.baseRef !== plan.workspaceBase ||
                    workspace.frozenBaseCommit !== undefined ||
                    workspace.startFromOrigin === true ||
                    (workspace.repositories?.length ?? 0) > 0
                  ) {
                    return yield* invalidWorkspace(
                      "The assignment requires a new single-repository worktree with a local Git base.",
                    );
                  }
                  if (!isFrozenWorkspaceCommit(frozenBase)) {
                    return yield* invalidWorkspace(
                      "The workspace owner could not resolve the selected Git revision in a supported layout.",
                    );
                  }
                  baseCommit = frozenBase;
                  intentIds.push(
                    yield* assign(
                      decoded,
                      operationId,
                      {
                        ...plan,
                        workspaceBase: frozenBase,
                        input: {
                          ...input,
                          launch: {
                            ...launch,
                            workspace: {
                              type: "worktree",
                              baseRef: frozenBase,
                              frozenBaseCommit: frozenBase,
                              ...(workspace.branch === undefined
                                ? {}
                                : { branch: workspace.branch }),
                            },
                          },
                        },
                      },
                      now,
                    ),
                  );
                } else {
                  const originalPlan = yield* intents.getInitialAssignmentPlan({
                    projectId,
                    missionId,
                    bindingId: plan.bindingId,
                    threadId: input.thread,
                  });
                  if (
                    originalPlan === undefined ||
                    !isFrozenWorkspaceCommit(originalPlan.workspaceBase) ||
                    plan.workspaceBase !== originalPlan.workspaceBase
                  ) {
                    return yield* invalidWorkspace(
                      "A continuation requires the frozen Git revision from its original assignment.",
                    );
                  }
                  if (frozenSkillSelectionKey(plan.skillSelection) !== frozenSkillSelectionKey(originalPlan.skillSelection)) {
                    return yield* fail("VALIDATION_ERROR");
                  }
                  baseCommit = originalPlan.workspaceBase;
                  intentIds.push(yield* assign(decoded, operationId, plan, now));
                }
                if (graphAttempt !== undefined)
                  yield* reviews.recordAssignment(target, { ...graphAttempt, baseCommit });
                status = "RUNNING";
              } else if (
                action === "slp.mission.stop" ||
                action === "slp.task.stop" ||
                action === "slp.mission.complete"
              ) {
                if (action === "slp.mission.complete") {
                  const [pendingStop] = yield* sql`
                    SELECT 1 FROM slp_dispatch_intents
                    WHERE project_id = ${projectId} AND mission_id = ${missionId}
                      AND action = 'stop' AND state <> 'ACCEPTED' LIMIT 1
                  `;
                  if (pendingStop) return yield* fail("ATTEMPT_ADMISSION_PENDING");
                  yield* reviews.apply(decoded, operationId, actor.principalId, now);
                  if (r1) {
                    if (!extensions?.completionResult) return yield* fail("PROOF_REQUIRED");
                    const result = yield* extensions.completionResult(target, operationId);
                    if (
                      !Schema.is(SlpIntegrationResult)(result) ||
                      !decoded.payload.integrationEvidence.length
                    )
                      return yield* fail("PROOF_REQUIRED");
                    for (const evidence of decoded.payload.integrationEvidence) {
                      if (
                        !(yield* reviews.matchesIntegrationCommit(
                          target,
                          evidence.evidenceRef,
                          result.commit,
                        ))
                      )
                        return yield* fail("STALE_EVIDENCE");
                    }
                    yield* workspace.saveIntegration(target, result, operationId, gitProof);
                  }
                }
                const reason = action === "slp.mission.complete" ? "Mission completed" : decoded.payload.reason;
                const targets = yield* intents.pendingStopTargets(
                  projectId,
                  missionId,
                  target.generation,
                  action === "slp.task.stop" ? decoded.payload.assignmentId : undefined,
                );
                if (action === "slp.task.stop") {
                  const { assignmentId, engineerId } = decoded.payload;
                  const stopped = yield* sql`
                    UPDATE slp_assignments SET active = 0
                    WHERE project_id = ${projectId} AND mission_id = ${missionId}
                      AND generation = ${target.generation} AND task_id = ${taskId}
                      AND attempt_id = ${attemptId} AND assignment_id = ${assignmentId}
                      AND engineer_id = ${engineerId} AND active = 1
                    RETURNING assignment_id
                  `;
                  if (stopped.length !== 1) return yield* fail("VERSION_CONFLICT");
                  const changed = yield* sql`
                    UPDATE slp_tasks SET status = 'STOPPED'
                    WHERE project_id = ${projectId} AND mission_id = ${missionId}
                      AND task_id = ${taskId} AND current_attempt_id = ${attemptId}
                      AND status IN ('ASSIGNED', 'IN_PROGRESS', 'WAITING_FOR_TERMINAL', 'RECOVERY_REQUIRED')
                    RETURNING task_id
                  `;
                  if (changed.length !== 1) return yield* fail("VERSION_CONFLICT");
                  cancelled = yield* intents.cancelPrepared(projectId, missionId, generation, assignmentId);
                  yield* bindings.revokeAssignment(projectId, missionId, generation, assignmentId);
                  if (!(yield* reservations.fenceAssignmentInTransaction(
                    projectId, missionId, generation, assignmentId,
                  ))) return yield* fail("TRANSACTION_SCOPE");
                } else {
                  cancelled = yield* intents.cancelPrepared(projectId, missionId, target.generation);
                  yield* bindings.revoke(projectId, missionId, target.generation);
                  if (!(yield* reservations.fenceMissionInTransaction(
                    projectId, missionId, target.generation,
                  ))) return yield* fail("TRANSACTION_SCOPE");
                  if (action === "slp.mission.stop")
                    yield* sql`UPDATE slp_tasks AS t SET status='STOPPED'
                      WHERE t.project_id=${projectId} AND t.mission_id=${missionId}
                        AND t.status NOT IN ('STOPPED','ACCEPTED') AND EXISTS (
                          SELECT 1 FROM slp_assignments a WHERE a.project_id=t.project_id
                            AND a.mission_id=t.mission_id AND a.task_id=t.task_id
                            AND a.attempt_id=t.current_attempt_id AND a.generation=${target.generation} AND a.active=1)`;
                  yield* sql`
                    UPDATE slp_assignments SET active = 0
                    WHERE project_id = ${projectId} AND mission_id = ${missionId}
                      AND generation = ${target.generation}
                  `;
                }
                for (const previousIntent of targets) {
                  const ordinal = intentIds.length;
                  const intentId = `${operationId}:${ordinal}`;
                  const ids = workflowAgentIds(`slp-forward-v1:${operationId}:${ordinal}`);
                  yield* intents.add(
                    {
                      intentId,
                      operationId,
                      projectId: previousIntent.projectId,
                      missionId,
                      bindingId: previousIntent.bindingId,
                      environmentId: previousIntent.environmentId,
                      generation,
                      action: "stop",
                      commandId: ids.commandId,
                      threadId: previousIntent.threadId,
                      messageId: null,
                      relatedCommandId: null,
                      sourceIntentId: previousIntent.intentId,
                      runId: previousIntent.nativeRunId,
                      stopReason: reason,
                    },
                    now,
                  );
                  intentIds.push(intentId);
                }
                if (fencesMission && r1) {
                  status = "STOPPING";
                } else if (fencesMission) {
                  const [pending] = yield* sql`
                    SELECT 1 FROM slp_dispatch_intents
                    WHERE project_id = ${projectId} AND mission_id = ${missionId}
                      AND action = 'stop' AND state <> 'ACCEPTED' LIMIT 1
                  `;
                  status = pending ? "STOPPING" : "STOPPED";
                }
              } else {
                if (
                  r1 &&
                  decoded.action === "slp.review.request" &&
                  !(yield* roles.actorIs(target, decoded.payload.reviewerId, "Reviewer"))
                )
                  return yield* fail("ROLE_DENIED");
                if (r1 && decoded.action === "slp.review.record") yield* criteria.checkDecision(decoded, actor);
                if (r1 && decoded.action === "slp.task.handback")
                  yield* criteria.checkStageHandback(decoded, actor);
                const revision = yield* reviews.apply(
                  decoded,
                  operationId,
                  actor.principalId,
                  now,
                  captured,
                  actor.native?.credential,
                );
                if (decoded.action === "slp.task.revise" && decoded.payload.resumeThread) {
                  if (!revision || !checkedHead) return yield* fail("STALE_EVIDENCE");
                  const { assignmentId, engineerId, workspaceRef, previousAttemptId, commit } = revision;
                  const { taskId } = decoded.target;
                  const source = yield* intents.revisionSource({ projectId, missionId, generation, assignmentId });
                  const initial = source?.original;
                  const plan = initial?.plan;
                  if (!source || !initial || !plan || !initial.input?.model || plan.revision ||
                      plan.environmentId !== initial.environmentId || plan.skillSelection !== undefined)
                    return yield* new SlpCommandError({
                      code: "ATTEMPT_ADMISSION_PENDING",
                      detail: "The assigned Engineer's preceding native turn and same-session continuation could not be verified. Keep this assignment and worktree; inspect its terminal or recovery state before retrying.",
                    });
                  const attemptId = decoded.payload.newAttemptId;
                  if (!(yield* reservations.moveAttemptInTransaction({
                    ...plan, projectId, missionId, generation, assignmentId, engineerId, taskId, attemptId,
                  }, previousAttemptId))) return yield* fail("RESOURCE_UNAVAILABLE");
                  const followup: SlpForwardPlan = {
                    ...plan,
                    revision: {
                      sourceIntentId: source.previousId, assignmentId, engineerId, taskId,
                      workspaceRef, commit, nativeThreadId: source.nativeThreadId,
                    },
                    input: {
                      origin: { runId: operationId, workflow: "slp", step: "revise" },
                      title: `Revision ${taskId}`, thread: initial.threadId, project: undefined,
                      environment: plan.environmentId, outputSchema: undefined, model: initial.input.model,
                      prompt: JSON.stringify({
                        objective: mission.objective, scope: mission.scope, taskId, attemptId,
                        previousAttemptId, reviewedCommit: commit, reviewId: revision.reviewId,
                        reason: decoded.payload.reason, findings: revision.findings,
                        criteria: revision.criteria, dependencies: revision.dependencies,
                      }, null, 2),
                    },
                  };
                  intentIds.push(yield* assign({
                    ...decoded, action: "slp.task.assign", target: { ...decoded.target, attemptId },
                    payload: { assignmentId, engineerId, workspaceRef },
                  }, operationId, followup, now));
                }
              }
              yield* sql`
            UPDATE slp_missions SET version = ${version}, generation = ${generation}, status = ${status}
            WHERE project_id = ${projectId} AND mission_id = ${missionId}
          `;
              if (r1 && (fencesMission || recoveryStop))
                yield* finishSlpMissionDrain(sql, { projectId, missionId, generation }, true);
            }

            if (r1 && extensions?.afterOperation)
              yield* extensions.afterOperation(decoded, operationId);
            const [event] = yield* sql<{ readonly sequence: number }>`
          INSERT INTO slp_events (
            project_id, mission_id, operation_id, correlation_id, action, generation, occurred_at
          ) VALUES (
            ${projectId}, ${missionId}, ${operationId}, ${correlationId},
            ${action}, ${generation}, ${now}
          ) RETURNING sequence
        `;
            if (event === undefined) return yield* fail("STORE_ERROR");
            const receipt = {
              schemaVersion: 1,
              operationId,
              projectId,
              missionId,
              action,
              version,
              generation,
              eventSequence: event.sequence,
              intentIds,
              ...(r1
                ? {
                    actor: {
                      actorId: actor.principalId,
                      role: actor.role,
                      taskId,
                      attemptId,
                      threadId: actor.native?.credential.threadId ?? null,
                      providerInstanceId: actor.native?.credential.providerInstanceId ?? null,
                      providerSessionId: actor.native?.credential.providerSessionId ?? null,
                    },
                  }
                : {}),
            } satisfies SlpOperationReceipt;
            const receiptJson = yield* encodeReceipt(receipt);
            yield* sql`
          INSERT INTO slp_operations (
            operation_id, project_id, mission_id, stable_owner_id, action, operation_key,
            business_payload_hash, receipt_json
          ) VALUES (
            ${operationId}, ${projectId}, ${missionId}, ${owner}, ${action}, ${operationKey},
            ${payloadHash}, ${receiptJson}
          )
        `;
            if (gitProof && !isIntegrationGitProofActive(gitProof))
              return yield* fail("STALE_EVIDENCE");
            return { receipt, committed: true as const, cancelled };
          }),
        )
        .pipe(Effect.mapError(storeError));
    const result = yield* gate
      .withMission(
        projectId,
        missionId,
        Effect.scoped(
          Effect.gen(function* () {
            if (prepareStage) yield* prepareStage;
            if (!r1 || decoded.action !== "slp.mission.complete") return yield* commitTransaction();
            if (!actor.native || !extensions?.completionResult || !verifyIntegrationGit)
              return yield* fail("PROOF_REQUIRED");
            const replay = yield* replayCompletion(decoded, actor.native);
            if (replay && replay.actor?.actorId === actor.principalId)
              return { receipt: replay, committed: false };
            const snapshot = yield* sql.withTransaction(
              Effect.gen(function* () {
                yield* recheckNative(actor, target);
                const info = yield* workspace.integrationTarget(target, operationId);
                if (
                  info.version !== decoded.expectedVersion ||
                  info.generation !== target.generation ||
                  info.leadId !== actor.principalId
                )
                  return yield* fail("STALE_EVIDENCE");
                return info;
              }),
            );
            const gitProof = yield* verifyIntegrationGit(snapshot);
            return yield* whileIntegrationGitProofHeld(gitProof, commitTransaction(gitProof));
          }),
        ),
      )
      .pipe(Effect.mapError(storeError));
    if (result.committed) {
      if (reconcileCancelled && "cancelled" in result && result.cancelled) {
        for (const item of result.cancelled) yield* reconcileCancelled(item.intentId);
      }
      yield* publish({ correlationId, operationId, generation: result.receipt.generation });
    }
    return result.receipt;
  });

  const readMission = Effect.fn("SlpCommandUow.readMission")(function* (
    target: SlpMissionReadTarget,
    actor: SlpAuthenticatedContext,
  ): Effect.fn.Return<SlpMissionReadback, SlpCommandError> {
    if (
      actor.projectId !== target.projectId ||
      !actor.principalId ||
      !actor.stableOperationOwnerId
    ) {
      return yield* fail("SCOPE_DENIED");
    }
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          yield* checkProject(actor);
          if (!(yield* roles.exists(target)))
            return yield* reviews.read(
              target,
              actor.principalId,
              actor.stableOperationOwnerId,
              actor.role === "Lead" || actor.role === "Human",
            );
          const [mission] = yield* sql<{
            owner: string;
          }>`SELECT stable_owner_id AS owner FROM slp_missions
            WHERE project_id=${target.projectId} AND mission_id=${target.missionId}`;
          if (!mission) return yield* fail("SCOPE_DENIED");
          if (actor.role === "Human") {
            if (
              mission.owner !== actor.principalId ||
              !(yield* roles.enrolled(target.projectId, actor.principalId))
            )
              return yield* fail("SCOPE_DENIED");
          } else yield* recheckNative(actor, target);
          const scopedObserver = actor.role === "Supervisor" && target.taskId !== null;
          const broad =
            actor.role === "Human" ||
            actor.role === "Lead" ||
            (actor.role === "Supervisor" && !scopedObserver);
          const view = yield* reviews.read(
            target,
            actor.principalId,
            mission.owner,
            broad,
            scopedObserver,
          );
          const { recovery, runtimeUpdates, ...communication } = extensions
            ? yield* extensions.read(
                { ...target, generation: view.mission.generation, version: view.mission.version },
                actor,
              )
            : {};
          const canReadRecovery = actor.role === "Human" && target.taskId === null;
          const restartRecovery = canReadRecovery && view.mission.status === "RUNNING"
            ? yield* restart.read(view.mission)
            : null;
          const availableRecovery = restartRecovery ?? (canReadRecovery && recovery === undefined && view.mission.status === "STOPPING"
            ? yield* readSlpStopRecovery(sql, view.mission)
            : recovery);
          const incidents = [
            ...(communication.incidents ?? []),
            ...(yield* roles.blockedReviews(target, target.taskId)),
          ];
          const authority = yield* roles.read(
            target,
            mission.owner,
            broad ? undefined : actor.principalId,
          );
          const visible = { ...view, ...communication, incidents, authority };
          const paused = yield* pausedSlpParticipants(sql, { ...target, generation: view.mission.generation });
          const observation = yield* workspace.runtime(target, visible, authority, {
            participants: [...paused.participants, ...(runtimeUpdates?.participants ?? [])],
            tasks: [...paused.tasks, ...(runtimeUpdates?.tasks ?? [])],
          });
          const runtime =
            actor.role === "Human" ? observation : { ...observation, pausableWorkers: [] };
          const integrationResult =
            broad && target.taskId === null && view.completion
              ? yield* workspace.integration(target)
              : undefined;
          return {
            ...visible,
            runtime,
            ...(integrationResult ? { integrationResult } : {}),
            ...(canReadRecovery && availableRecovery !== undefined ? { recovery: availableRecovery } : {}),
          };
        }),
      )
      .pipe(Effect.mapError((error) => (isCommandError(error) ? error : fail("STORE_ERROR"))));
  });

  const readMissionForPause = (target: SlpMissionReadTarget, actor: SlpAuthenticatedContext) =>
    readMission({ ...target, taskId: null }, actor);
  const publishEvidence = Effect.fn("SlpCommandUow.publishEvidence")(function* (
    input: unknown,
    actor: SlpAuthenticatedContext,
  ) {
    const publication = yield* Effect.try({
      try: () => decodeSlpEvidencePublication(input),
      catch: () => fail("VALIDATION_ERROR"),
    });
    const { projectId, missionId, generation } = publication;
    if (projectId !== actor.projectId || !actor.principalId || !actor.stableOperationOwnerId) {
      return yield* fail("SCOPE_DENIED");
    }
    if (actor.role !== "TestController") return yield* fail("ROLE_DENIED");
    if (gate.sql !== sql || Option.isSome(yield* Effect.serviceOption(sql.transactionService))) {
      return yield* fail("TRANSACTION_SCOPE");
    }
    return yield* gate
      .withMission(
        projectId,
        missionId,
        sql.withTransaction(
          Effect.gen(function* () {
            yield* checkProject(actor);
            const [mission] = yield* sql<MissionRow>`
        SELECT stable_owner_id AS stableOwnerId, version, generation, status FROM slp_missions
        WHERE project_id = ${projectId} AND mission_id = ${missionId}
      `;
            if (!mission) return yield* fail("SCOPE_DENIED");
            if (
              mission.stableOwnerId === actor.stableOperationOwnerId ||
              mission.stableOwnerId === actor.principalId
            )
              return yield* fail("ROLE_DENIED");
            if ((yield* reviews.completion(publication)) !== null)
              return yield* fail("MISSION_CLOSED");
            if (
              generation !== mission.generation ||
              mission.status === "STOPPING" ||
              mission.status === "STOPPED"
            ) {
              return yield* fail("STALE_GENERATION");
            }
            return yield* reviews.publishEvidence(publication, actor.principalId);
          }),
        ),
      )
      .pipe(Effect.mapError((error) => (isCommandError(error) ? error : fail("STORE_ERROR"))));
  });

  const listMissions = Effect.fn("SlpCommandUow.listMissions")(function* (
    actor: SlpAuthenticatedContext,
    legacy: boolean,
  ) {
    if (actor.role !== "Human" || actor.principalId !== actor.stableOperationOwnerId)
      return yield* fail("SCOPE_DENIED");
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          yield* checkProject({ ...actor, requireActiveProject: true });
          if (!(yield* roles.enrolled(actor.projectId, actor.principalId)))
            return yield* fail("SCOPE_DENIED");
          return yield* workspace.list(actor.projectId, actor.principalId, legacy);
        }),
      )
      .pipe(Effect.mapError(storeError));
  });
  const readAttemptDiff = Effect.fn("SlpCommandUow.readAttemptDiff")(function* (
    target: SlpAttemptDiffTarget,
    actor: SlpAuthenticatedContext,
  ) {
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          const view = yield* readMission(target, actor);
          return yield* workspace.diff(
            target,
            view.attempts.find(
              (a) => a.taskId === target.taskId && a.attemptId === target.attemptId,
            ),
          );
        }),
      )
      .pipe(Effect.mapError(storeError));
  });
  const planResponse = Effect.fn("SlpCommandUow.planResponse")(function* (
    command: Extract<OrchestrationV2Command, { type: "runtime-request.respond" }>,
    authenticate: (projectId: string) => Effect.Effect<SlpAuthenticatedContext, SlpCommandError>,
  ) {
    const ownership = () => sql<{
      projectId: string;
      missionId: string;
    }>`SELECT project_id AS projectId,mission_id AS missionId
      FROM slp_role_actors WHERE thread_id=${command.threadId}
      UNION SELECT a.project_id,a.mission_id FROM slp_role_launches l JOIN slp_role_actors a USING(actor_id) WHERE l.thread_id=${command.threadId}
      UNION SELECT b.project_id,b.mission_id FROM slp_runtime_bindings b JOIN slp_mission_start_plans p USING(project_id,mission_id)
        WHERE b.thread_id=${command.threadId}`;
    const rows = yield* ownership().pipe(Effect.mapError(storeError));
    if (!rows.length) return;
    const scope = rows[0]!;
    if (rows.length !== 1) return yield* fail("SCOPE_DENIED");
    const actor = yield* authenticate(scope.projectId);
    return yield* gate
      .withMission(
        scope.projectId,
        scope.missionId,
        sql.withTransaction(
          Effect.gen(function* () {
            yield* checkProject({ ...actor, requireActiveProject: true });
            const [allowed] =
              yield* sql`SELECT 1 FROM slp_role_actors a JOIN slp_missions m USING(project_id,mission_id,generation)
        JOIN slp_project_operators op ON op.project_id=m.project_id AND op.principal_id=m.stable_owner_id
        JOIN slp_mission_start_plans p USING(project_id,mission_id)
        WHERE a.thread_id=${command.threadId} AND a.project_id=${scope.projectId} AND a.mission_id=${scope.missionId}
        AND m.stable_owner_id=${actor.principalId} AND a.revoked=0 AND p.execution_owner=1 AND m.status IN ('RUNNING','DRAFT')`;
            if (
              !allowed ||
              actor.role !== "Human" ||
              actor.projectId !== scope.projectId ||
              actor.stableOperationOwnerId !== actor.principalId
            )
              return yield* fail("SCOPE_DENIED");
            if (!extensions?.planResponse) return yield* fail("RESOURCE_UNAVAILABLE");
            return yield* extensions.planResponse(command, actor);
          }),
        ),
      )
      .pipe(Effect.mapError(storeError));
  });
  const operatorAccess = Effect.fn("SlpCommandUow.operatorAccess")(function* (
    projectId: string,
    principalId: string,
    source: "bootstrap" | "configured" | null,
  ) {
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          if (!(yield* readProject(projectId))[0]) return false;
          if (source) yield* roles.enroll(projectId, principalId, source === "bootstrap");
          else
            yield* sql`DELETE FROM slp_project_operators WHERE project_id=${projectId} AND principal_id=${principalId} AND bootstrapped=0`;
          return yield* roles.enrolled(projectId, principalId);
        }),
      )
      .pipe(Effect.mapError(storeError));
  });
  const promptConfig = Effect.fn("SlpCommandUow.promptConfig")(function* (
    projectId: string,
    principalId: string,
  ) {
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          if (
            !(yield* roles.enrolled(projectId, principalId)) ||
            !(yield* readProject(projectId))[0]
          )
            return yield* fail("SCOPE_DENIED");
          return yield* roles.readPrompts(projectId);
        }),
      )
      .pipe(Effect.mapError(storeError));
  });
  const savePrompt = Effect.fn("SlpCommandUow.savePrompt")(function* (
    input: unknown,
    principalId: string,
  ) {
    const update = yield* Effect.try({
      try: () => Schema.decodeUnknownSync(SlpPromptUpdate)(input),
      catch: () => fail("VALIDATION_ERROR"),
    });
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          if (
            !(yield* roles.enrolled(update.projectId, principalId)) ||
            !(yield* readProject(update.projectId))[0]
          )
            return yield* fail("SCOPE_DENIED");
          return yield* roles.savePrompt(update, principalId);
        }),
      )
      .pipe(Effect.mapError(storeError));
  });
  const runCriterion = (input: typeof SlpCriterionInput.Type, actor: SlpAuthenticatedContext) =>
    gate.withMission(input.target.projectId, input.target.missionId, sql.withTransaction(Effect.gen(function* () {
      yield* recheckNative(actor, input.target);
      yield* checkProject(actor);
      return yield* criteria.runCriterion(input, actor);
    }))).pipe(Effect.mapError(storeError));
  const stageMerge = (target: typeof SlpCriterionInput.Type["target"], actor: SlpAuthenticatedContext) =>
    gate.withMission(target.projectId, target.missionId, sql.withTransaction(Effect.gen(function* () {
      yield* recheckNative(actor, target);
      yield* checkProject(actor);
      return yield* criteria.merge(target, actor);
    }))).pipe(Effect.mapError(storeError));
  return {
    commit,
    runCriterion,
    stageMerge,
    prepareAssignment,
    readMission,
    publishEvidence,
    nativeContext,
    replayCompletion,
    operatorAccess,
    listMissions,
    readAttemptDiff,
    planResponse,
    missionProtocol: (scope: Pick<SlpMissionReadTarget, "projectId" | "missionId">) =>
      roles.protocol(scope).pipe(Effect.mapError(storeError)),
    promptConfig,
    savePrompt,
  };
}

export class SlpCommandUow extends Context.Service<
  SlpCommandUow,
  ReturnType<typeof makeSlpCommandUow>
>()("t3/slp/persistence/SlpCommandUow") {}
