import * as Schema from "effect/Schema";
import { RuntimeMode, ProviderInteractionMode } from "./providerPolicy.ts";
import { ProviderInstanceId } from "./providerInstance.ts";

import { NonNegativeInt, PositiveInt, RunId, TrimmedNonEmptyString } from "./baseSchemas.ts";

export const SlpId = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9][A-Za-z0-9._:/-]{0,255}$/));
export type SlpId = typeof SlpId.Type;

export const SlpRole = Schema.Literals([
  "Human",
  "Lead",
  "Supervisor",
  "Engineer",
  "Reviewer",
  "Bot",
  "Curator",
  "Adapter",
  "TestController",
]);
export type SlpRole = typeof SlpRole.Type;

export const SlpDispatchState = Schema.Literals([
  "PREPARED",
  "FORWARDED",
  "ACCEPTED",
  "REJECTED",
  "UNCERTAIN",
  "CANCELLED",
]);
export type SlpDispatchState = typeof SlpDispatchState.Type;

const envelope = {
  schemaVersion: Schema.Literal(1),
  commandId: SlpId,
  operationKey: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1024)),
  correlationId: SlpId,
  expectedVersion: NonNegativeInt,
};

const target = {
  projectId: SlpId,
  missionId: SlpId,
  generation: NonNegativeInt,
};

const MissionTarget = Schema.Struct({
  ...target,
  taskId: Schema.Null,
  attemptId: Schema.Null,
});

const TaskTarget = Schema.Struct({ ...target, taskId: SlpId, attemptId: SlpId });
const Text = TrimmedNonEmptyString.check(Schema.isMaxLength(4096));
const Digest = Schema.String.check(Schema.isPattern(/^sha256:[0-9a-f]{64}$/));
const Commit = Schema.String.check(Schema.isPattern(/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/));
const mission = { projectId: SlpId, missionId: SlpId };
const dependencyFields = { taskId: SlpId, contractVersion: PositiveInt };
const taskPinFields = {
  ...dependencyFields,
  attemptId: SlpId,
  criterionVersion: PositiveInt,
  acceptedCommit: Commit,
  artifactDigest: Digest,
};
const TaskPin = Schema.Struct(taskPinFields);

export const SlpNativeRole = Schema.Literals(["Lead", "Engineer", "Reviewer", "Supervisor"]);
export type SlpNativeRole = typeof SlpNativeRole.Type;

// Codex counts UTF-8 bytes for each application additionalContext entry.
export const SlpRoleInstruction = Schema.String.check(
  Schema.makeFilter(
    (text) => text.trim().length > 0 && new TextEncoder().encode(text).length <= 4_000,
  ),
);
export const SlpPromptVersion = Schema.Struct({
  role: SlpNativeRole,
  version: PositiveInt,
  digest: Digest,
  instruction: SlpRoleInstruction,
});
export type SlpPromptVersion = typeof SlpPromptVersion.Type;
export const SlpPromptConfig = Schema.Struct({
  projectId: SlpId,
  templates: Schema.Array(SlpPromptVersion),
});
export const SlpPromptUpdate = Schema.Struct({
  projectId: SlpId,
  role: SlpNativeRole,
  expectedVersion: PositiveInt,
  operationKey: envelope.operationKey,
  instruction: SlpRoleInstruction,
}).annotate({ parseOptions: { onExcessProperty: "error" } });
export type SlpPromptUpdate = typeof SlpPromptUpdate.Type;

const SlpRoleActor = Schema.Struct({
  actorId: SlpId,
  role: SlpNativeRole,
  ordinal: PositiveInt,
  threadId: Schema.NullOr(SlpId),
  taskId: Schema.NullOr(SlpId),
  attemptId: Schema.NullOr(SlpId),
  assignmentId: Schema.NullOr(SlpId),
  generation: NonNegativeInt,
  plannedOperationId: Schema.NullOr(SlpId),
});
export const SlpLaunchManifest = Schema.Struct({
  role: SlpNativeRole,
  actorId: SlpId,
  version: PositiveInt,
  digest: Digest,
  threadId: SlpId,
  runId: RunId,
  generation: NonNegativeInt,
  injectionMode: Schema.Literal("codex.turn/start.additionalContext.application"),
});
export type SlpLaunchManifest = typeof SlpLaunchManifest.Type;

export const SlpRoleInboxItem = Schema.Struct({
  messageId: SlpId,
  senderId: SlpId,
  recipientId: SlpId,
  generation: NonNegativeInt,
  taskId: Schema.NullOr(SlpId),
  text: Text,
  digest: Digest,
  state: Schema.Literals(["SENT", "DELIVERED", "CONSUMED"]),
  deliveryReceipt: Schema.NullOr(SlpId),
});
export const SlpSupervisorIncident = Schema.Struct({
  incidentId: SlpId,
  generation: NonNegativeInt,
  taskId: Schema.NullOr(SlpId),
  reason: Text,
  state: Schema.Literals(["OPEN", "WAITING_FOR_CAPACITY", "NEEDS_OPERATOR", "RESOLVED"]),
  evidenceRefs: Schema.Array(SlpId),
  recommendation: Schema.NullOr(Text),
});

export const SlpMissionAuthority = Schema.Struct({
  contractVersion: Schema.Literal(1),
  startPlan: Schema.Struct({
    operationId: SlpId,
    requestedProfileId: Schema.NullOr(SlpId),
    policyRevision: Schema.NullOr(PositiveInt),
    ownsExecution: Schema.Boolean,
  }),
  participants: Schema.Array(
    Schema.Struct({ actorId: SlpId, role: SlpNativeRole, ordinal: PositiveInt }),
  ),
  operatorId: SlpId,
  actors: Schema.Array(SlpRoleActor),
  promptPins: Schema.Array(SlpPromptVersion),
  lineages: Schema.Array(
    Schema.Struct({
      taskId: SlpId,
      taskLineageId: SlpId,
      reviewRounds: NonNegativeInt,
    }),
  ),
  launches: Schema.Array(SlpLaunchManifest),
});
export type SlpMissionAuthority = typeof SlpMissionAuthority.Type;
export const SLP_AUTHORITY_CONTRACT_VERSION = 1 as const;
export const SLP_MAX_REVIEW_ROUNDS = 6 as const;

const SlpTaskCriterion = Schema.Struct({ id: SlpId, oracleRef: Text, expectedBehavior: Text });
export const SlpMissionGraph = Schema.Struct({
  ...mission,
  graphVersion: PositiveInt,
  tasks: Schema.Array(
    Schema.Struct({
      ...mission,
      ...dependencyFields,
      criterionVersion: PositiveInt,
      criteriaIds: Schema.Array(SlpId),
      dependencies: Schema.Array(Schema.Struct(dependencyFields)),
    }),
  ),
  requiredTasks: Schema.Array(SlpId),
  criteria: Schema.Array(SlpTaskCriterion),
  integrationCriteria: Schema.Array(SlpId),
});
export type SlpMissionGraph = typeof SlpMissionGraph.Type;

const evidenceFields = { evidenceRef: SlpId, environmentRef: SlpId, command: Text };
const criterionEvidence = Schema.Struct({
  ...evidenceFields,
  criterionId: SlpId,
  verdict: Schema.Literals(["PASS", "FAIL", "BLOCKED", "NOT_RUN"]),
});
const reviewBinding = { reviewId: SlpId, artifactDigest: Digest };
const handbackFields = {
  commit: Commit,
  artifactDigest: Digest,
  runInstructions: Schema.optionalKey(Text),
  dirtyPatchDigest: Schema.optionalKey(Digest),
  changedPaths: Schema.optionalKey(Schema.Array(Text)),
  limitations: Schema.optionalKey(Schema.Array(Text)),
  evidence: Schema.Array(Schema.Struct(evidenceFields)).check(Schema.isMinLength(1)),
};
export const SlpArtifactManifest = Schema.Struct({
  schemaVersion: Schema.Literal(1),
  baseCommit: Commit,
  commit: Commit,
  tree: Commit,
  patchDigest: Digest,
});
export type SlpArtifactManifest = typeof SlpArtifactManifest.Type;
const reviewerFields = { reviewerId: SlpId, artifactDigest: Digest };
const decisionFields = {
  ...reviewBinding,
  reviewedCommit: Commit,
  criterionVersion: PositiveInt,
  checkoutRef: SlpId,
  outputsRef: SlpId,
  verdict: Schema.Literals(["PASS", "REQUEST_CHANGES", "INSUFFICIENT_EVIDENCE", "BLOCKED"]),
  findings: Schema.Array(
    Schema.Struct({
      findingId: SlpId,
      criterionId: SlpId,
      evidenceRef: SlpId,
      severity: Schema.Literals(["BLOCKING", "ADVISORY"]),
      status: Schema.Literals(["OPEN", "CLOSED"]),
      summary: Text,
    }),
  ),
  criterionEvidence: Schema.Array(criterionEvidence),
};
const completionFields = {
  graphVersion: PositiveInt,
  outputManifestDigest: Digest,
  integrationEvidence: Schema.Array(criterionEvidence),
  requiredTasks: Schema.Array(TaskPin),
};

const scopedTarget = Schema.Union([MissionTarget, TaskTarget]);
export const SlpRoleCommand = Schema.Union([
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.message.send"),
    target: scopedTarget,
    payload: Schema.Struct({ recipientId: SlpId, text: Text }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.supervisor.request"),
    target: scopedTarget,
    payload: Schema.Struct({ reason: Text, evidenceRefs: Schema.Array(SlpId) }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.worker.pause"),
    target: TaskTarget,
    payload: Schema.Struct({ assignmentId: SlpId, runId: RunId, reason: Text }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.mission.resume"),
    target: MissionTarget,
    payload: Schema.Struct({ recoveryRef: SlpId, reason: Text }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.integration.assign"),
    target: TaskTarget,
    payload: Schema.Struct({
      engineerId: SlpId,
      acceptedHeads: Schema.Array(TaskPin),
      criteriaIds: Schema.Array(SlpId),
    }),
  }),
]);
export type SlpRoleCommand = typeof SlpRoleCommand.Type;

export const SlpCommand = Schema.Union([
  SlpRoleCommand,
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.mission.create"),
    target: MissionTarget,
    payload: Schema.Struct({
      objective: Text,
      scope: Text,
      requestedProfileId: Schema.optionalKey(ProviderInstanceId),
    }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.task.assign"),
    target: TaskTarget,
    payload: Schema.Struct({ assignmentId: SlpId, engineerId: SlpId, workspaceRef: SlpId }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.task.stop"),
    target: TaskTarget,
    payload: Schema.Struct({ assignmentId: SlpId, engineerId: SlpId, reason: Text }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.mission.stop"),
    target: MissionTarget,
    payload: Schema.Struct({ reason: Text }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.graph.update"),
    target: MissionTarget,
    payload: SlpMissionGraph,
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.task.handback"),
    target: TaskTarget,
    payload: Schema.Struct({ ...handbackFields, artifactDigest: Schema.optionalKey(Digest) }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.review.request"),
    target: TaskTarget,
    payload: Schema.Struct(reviewerFields),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.review.record"),
    target: TaskTarget,
    payload: Schema.Struct(decisionFields),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.task.revise"),
    target: TaskTarget,
    payload: Schema.Struct({
      newAttemptId: SlpId, artifactDigest: Digest, reason: Text,
      resumeThread: Schema.optionalKey(Schema.Literal(true)),
    }),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.task.accept"),
    target: TaskTarget,
    payload: Schema.Struct(reviewBinding),
  }),
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.mission.complete"),
    target: MissionTarget,
    payload: Schema.Struct(completionFields),
  }),
]);
export type SlpCommand = typeof SlpCommand.Type;

export const decodeSlpCommand = Schema.decodeUnknownSync(SlpCommand, { onExcessProperty: "error" });

const isPolicyInstance = Schema.is(ProviderInstanceId);
const policyInstance = Schema.String.check(Schema.makeFilter((id) => isPolicyInstance(id)));
const policyFields = {
  orderedIds: Schema.Array(policyInstance).check(Schema.isMaxLength(128)),
  excludedIds: Schema.Array(policyInstance).check(Schema.isMaxLength(128)),
  allowedModels: Schema.Array(Schema.String.check(
    Schema.isMinLength(1), Schema.isMaxLength(512), Schema.makeFilter((s) => s.trim() === s),
  )).check(Schema.isMaxLength(512)),
  maxConcurrent: PositiveInt,
};
export const SlpAccountPolicy = Schema.Struct({ ...policyFields, revision: PositiveInt });
export type SlpAccountPolicy = typeof SlpAccountPolicy.Type;
export const SlpPolicyTarget = Schema.Struct({ projectId: SlpId })
  .annotate({ parseOptions: { onExcessProperty: "error" } });
export const SlpPolicyUpdate = Schema.Struct({
  ...policyFields,
  projectId: SlpId,
  expectedRevision: Schema.NullOr(PositiveInt),
  expectedPrincipalId: SlpId,
}).annotate({ parseOptions: { onExcessProperty: "error" } });
export type SlpPolicyUpdate = typeof SlpPolicyUpdate.Type;
export const SlpPolicyReadback = Schema.Struct({
  projectId: SlpId,
  environmentId: Schema.String,
  principalId: SlpId,
  policy: Schema.NullOr(SlpAccountPolicy),
});
export type SlpPolicyReadback = typeof SlpPolicyReadback.Type;

export const SlpPrepareAssignmentInput = Schema.Struct({
  target: TaskTarget,
  expectedVersion: envelope.expectedVersion,
  assignmentId: SlpId,
  engineerId: SlpId,
});
export type SlpPrepareAssignmentInput = typeof SlpPrepareAssignmentInput.Type;
export const decodeSlpPrepareAssignmentInput = Schema.decodeUnknownSync(SlpPrepareAssignmentInput, {
  onExcessProperty: "error",
});

export const SlpPrepareAssignmentResult = Schema.Union([
  Schema.Struct({
    state: Schema.Literal("PREPARED"),
    workspaceRef: SlpId,
    operationKey: envelope.operationKey,
  }),
  Schema.Struct({
    state: Schema.Literal("RETRYABLE"),
    reason: Schema.Literals(["ACCOUNT_UNAVAILABLE", "RESOURCE_UNAVAILABLE", "OUTCOME_UNCERTAIN"]),
  }),
]);
export type SlpPrepareAssignmentResult = typeof SlpPrepareAssignmentResult.Type;

export const SlpOperationReceipt = Schema.Struct({
  schemaVersion: Schema.Literal(1),
  operationId: SlpId,
  projectId: SlpId,
  missionId: SlpId,
  action: Schema.Literals([
    "slp.message.send",
    "slp.supervisor.request",
    "slp.worker.pause",
    "slp.mission.resume",
    "slp.integration.assign",
    "slp.mission.create",
    "slp.task.assign",
    "slp.mission.stop",
    "slp.task.stop",
    "slp.graph.update",
    "slp.task.handback",
    "slp.review.request",
    "slp.review.record",
    "slp.task.revise",
    "slp.task.accept",
    "slp.mission.complete",
  ]),
  version: NonNegativeInt,
  generation: NonNegativeInt,
  eventSequence: NonNegativeInt,
  intentIds: Schema.Array(SlpId),
  actor: Schema.optionalKey(
    Schema.Struct({
      actorId: SlpId,
      role: SlpRole,
      threadId: Schema.NullOr(SlpId),
      taskId: Schema.NullOr(SlpId),
      attemptId: Schema.NullOr(SlpId),
      providerInstanceId: Schema.NullOr(SlpId),
      providerSessionId: Schema.NullOr(SlpId),
    }),
  ),
});
export type SlpOperationReceipt = typeof SlpOperationReceipt.Type;

export class SlpCommandError extends Schema.TaggedError<SlpCommandError>()("SlpCommandError", {
  code: Schema.Literals([
    "VALIDATION_ERROR",
    "SCOPE_DENIED",
    "ROLE_DENIED",
    "VERSION_CONFLICT",
    "STALE_GENERATION",
    "IDEMPOTENCY_CONFLICT",
    "TRANSACTION_SCOPE",
    "RESOURCE_UNAVAILABLE",
    "STORE_ERROR",
    "INVALID_GRAPH",
    "DEPENDENCY_BLOCKED",
    "PROOF_REQUIRED",
    "STALE_EVIDENCE",
    "MISSION_CLOSED",
    "ATTEMPT_ADMISSION_PENDING",
    "REVIEW_LIMIT",
  ]),
  detail: Schema.optional(Schema.String),
}) {
  override get message(): string {
    return this.detail ?? this.code;
  }
}

export const SlpMissionReadTarget = Schema.Struct({ ...mission, taskId: Schema.NullOr(SlpId) });
export type SlpMissionReadTarget = typeof SlpMissionReadTarget.Type;
export const SlpIdentityTarget = Schema.Struct({ projectId: SlpId });
export const SlpIdentityReadback = Schema.Struct({
  projectId: SlpId,
  principalId: SlpId,
  isEnrolled: Schema.Boolean,
});

const taskReviewSubject = {
  kind: Schema.Literal("task-review"),
  taskId: SlpId,
  attemptId: SlpId,
  reviewId: SlpId,
  criterionId: SlpId,
  checkoutRef: SlpId,
  outputsRef: SlpId,
};
export const SlpTaskReviewCheckout = Schema.Struct({ ...target, ...taskReviewSubject, cwd: Text });
const ProofSubject = Schema.Union([
  Schema.Struct(taskReviewSubject),
  Schema.Struct({
    kind: Schema.Literal("mission-integration"),
    graphVersion: PositiveInt,
    outputManifestDigest: Digest,
    criterionId: SlpId,
  }),
]);
export const SlpEvidencePublication = Schema.Struct({
  ...target,
  subject: ProofSubject,
  bundleDigest: Digest,
  bundleBase64: Schema.String.check(Schema.isMaxLength(2 * 1024 * 1024)),
}).annotate({ parseOptions: { onExcessProperty: "error" } });
export type SlpEvidencePublication = typeof SlpEvidencePublication.Type;
export const decodeSlpEvidencePublication = Schema.decodeUnknownSync(SlpEvidencePublication);
export const SlpEvidenceReceipt = Schema.Struct({ evidenceRef: SlpId, bundleDigest: Digest });
export const SlpMissionOutputManifest = Schema.Struct({
  ...mission,
  schemaVersion: Schema.Literal(1),
  graphVersion: PositiveInt,
  requiredTasks: Schema.Array(TaskPin),
});
export type SlpMissionOutputManifest = typeof SlpMissionOutputManifest.Type;

export const SlpTaskAcceptance = Schema.Struct({
  ...mission,
  ...taskPinFields,
  acceptanceId: SlpId,
  leadId: SlpId,
  reviewId: SlpId,
  dependencies: Schema.Array(TaskPin),
  acceptedAt: Text,
});
export type SlpTaskAcceptance = typeof SlpTaskAcceptance.Type;

export const SlpMissionCompletion = Schema.Struct({
  ...completionFields,
  acceptanceId: SlpId,
  leadId: SlpId,
  acceptedAt: Text,
});
export type SlpMissionCompletion = typeof SlpMissionCompletion.Type;

// Stop reconciles an already terminal run without issuing a new command.
const terminalPrefix = "native-terminal:";
const isRunId = Schema.is(RunId);
const StopReceiptRef = Schema.Union([
  SlpId,
  Schema.String.check(
    Schema.makeFilter(
      (ref) => ref.startsWith(terminalPrefix) && isRunId(ref.slice(terminalPrefix.length)),
    ),
  ),
]);

export const SlpMissionRecovery = Schema.Struct({
  recoveryRef: SlpId,
  reason: Text,
  allowedActions: Schema.Array(Schema.Literals(["resume", "stop"])),
});

export type SlpMissionRecovery = typeof SlpMissionRecovery.Type;

export const SlpTaskContract = Schema.Struct({
  taskId: SlpId,
  attemptId: SlpId,
  graphVersion: PositiveInt,
  contractVersion: PositiveInt,
  criterionVersion: PositiveInt,
  criteria: Schema.Array(SlpTaskCriterion),
  dependencies: Schema.Array(TaskPin),
});

export type SlpTaskContract = typeof SlpTaskContract.Type;

const MissionStatus = Schema.Literals(["DRAFT", "RUNNING", "STOPPING", "STOPPED", "COMPLETED"]);
export const SlpMissionList = Schema.Struct({
  missions: Schema.Array(
    Schema.Struct({
      missionId: SlpId,
      objective: Text,
      status: MissionStatus,
      version: NonNegativeInt,
      generation: NonNegativeInt,
      updatedAt: Schema.NullOr(Schema.String),
    }),
  ),
});
export const SlpAttemptDiffTarget = Schema.Struct({
  ...mission,
  taskId: SlpId,
  attemptId: SlpId,
  commit: Commit,
  artifactDigest: Digest,
  offset: Schema.optionalKey(NonNegativeInt),
}).annotate({ parseOptions: { onExcessProperty: "error" } });
export type SlpAttemptDiffTarget = typeof SlpAttemptDiffTarget.Type;
export const SlpAttemptDiff = Schema.Struct({
  baseCommit: Commit,
  commit: Commit,
  artifactDigest: Digest,
  patchDigest: Digest,
  patchBase64: Schema.String,
  byteLength: NonNegativeInt,
  offset: NonNegativeInt,
  nextOffset: Schema.NullOr(NonNegativeInt),
});
export const SlpIntegrationResult = Schema.Struct({
  taskId: SlpId,
  attemptId: SlpId,
  branch: Text,
  baseCommit: Commit,
  commit: Commit,
  artifactDigest: Digest,
  runInstructions: Text,
  acceptedHeads: Schema.Array(TaskPin),
});
export type SlpIntegrationResult = typeof SlpIntegrationResult.Type;
const progress = {
  status: Text,
  waitingReason: Schema.NullOr(Text),
  updatedAt: Schema.NullOr(Schema.String),
};
const holder = { actorId: SlpId, threadId: SlpId, runId: RunId, generation: NonNegativeInt };
export const SlpEffectiveExecution = Schema.Struct({
  providerInstanceId: ProviderInstanceId,
  model: Text,
  runtimeMode: RuntimeMode,
  interactionMode: ProviderInteractionMode,
  accountId: SlpId,
  accountLabel: Schema.NullOr(Text),
  workspaceMode: Schema.NullOr(Schema.Literal("local-worktree")),
});
export const SlpMissionRuntime = Schema.Struct({
  participants: Schema.Array(Schema.Struct({ actorId: SlpId, ...progress })),
  tasks: Schema.Array(Schema.Struct({ taskId: SlpId, ...progress })),
  holders: Schema.Array(
    Schema.Struct({
      ...holder,
      taskId: Schema.NullOr(SlpId),
      attemptId: Schema.NullOr(SlpId),
      assignmentId: Schema.NullOr(SlpId),
      state: Schema.Literals(["ENQUEUING", "ENQUEUED"]),
      updatedAt: Schema.String,
      effective: Schema.NullOr(SlpEffectiveExecution),
    }),
  ),
  pausableWorkers: Schema.Array(
    Schema.Struct({ ...holder, taskId: SlpId, attemptId: SlpId, assignmentId: SlpId }),
  ),
});
export type SlpMissionRuntime = typeof SlpMissionRuntime.Type;

export const SlpMissionReadback = Schema.Struct({
  runtime: Schema.optionalKey(SlpMissionRuntime),
  integrationResult: Schema.optionalKey(SlpIntegrationResult),
  taskContract: Schema.optionalKey(SlpTaskContract),
  recovery: Schema.optionalKey(Schema.NullOr(SlpMissionRecovery)),
  authority: Schema.optionalKey(SlpMissionAuthority),
  messages: Schema.optionalKey(Schema.Array(SlpRoleInboxItem)),
  incidents: Schema.optionalKey(Schema.Array(SlpSupervisorIncident)),
  mission: Schema.Struct({
    ...mission,
    objective: Text,
    scope: Text,
    version: NonNegativeInt,
    generation: NonNegativeInt,
    status: MissionStatus,
  }),
  graph: Schema.NullOr(SlpMissionGraph),
  tasks: Schema.Array(Schema.Struct({ taskId: SlpId, currentAttemptId: SlpId, status: Text })),
  attempts: Schema.Array(
    Schema.Struct({
      taskId: SlpId,
      attemptId: SlpId,
      previousAttemptId: Schema.NullOr(SlpId),
      engineerId: SlpId,
      workspaceRef: SlpId,
      assignmentId: SlpId,
      graphVersion: PositiveInt,
      baseCommit: Commit,
      contractVersion: PositiveInt,
      criterionVersion: PositiveInt,
      dependencies: Schema.Array(TaskPin),
      revision: Schema.NullOr(
        Schema.Struct({ operationId: SlpId, leadId: SlpId, reason: Text, revisedAt: Text }),
      ),
      handback: Schema.NullOr(
        Schema.Struct({
          ...handbackFields,
          artifact: SlpArtifactManifest,
          handbackId: SlpId,
          submittedAt: Text,
        }),
      ),
      review: Schema.NullOr(
        Schema.Struct({
          ...reviewerFields,
          reviewId: SlpId,
          reviewedCommit: Commit,
          criterionVersion: PositiveInt,
          dependencies: Schema.Array(TaskPin),
          previewIndex: PositiveInt,
          requestedBy: SlpId,
          requestedAt: Text,
          decision: Schema.NullOr(
            Schema.Struct({
              ...decisionFields,
              decisionId: SlpId,
              applied: Schema.Boolean,
              recordedAt: Text,
            }),
          ),
        }),
      ),
      acceptance: Schema.NullOr(SlpTaskAcceptance),
    }),
  ),
  completion: Schema.NullOr(SlpMissionCompletion),
  outputManifest: Schema.NullOr(
    Schema.Struct({ manifest: SlpMissionOutputManifest, digest: Digest }),
  ),
  completionDrain: Schema.NullOr(
    Schema.Array(
      Schema.Struct({
        intentId: SlpId,
        state: SlpDispatchState,
        targetRunId: Schema.NullOr(RunId),
        nativeReceiptRef: Schema.NullOr(StopReceiptRef),
        nativeRunId: Schema.NullOr(RunId),
      }),
    ),
  ),
});
export type SlpMissionReadback = typeof SlpMissionReadback.Type;

export interface SlpGrantRevision {
  readonly grantRevision: number;
  readonly accountUseGrantRef: string;
  readonly resourceLeaseRef: string;
}

export interface SlpTraceContext {
  readonly correlationId: SlpId;
  readonly operationId: SlpId;
  readonly generation: number;
}
