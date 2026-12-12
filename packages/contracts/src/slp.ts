import * as Schema from "effect/Schema";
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
  criteria: Schema.Array(Schema.Struct({ id: SlpId, oracleRef: Text, expectedBehavior: Text })),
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
  dirtyPatchDigest: Schema.optionalKey(Digest),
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

export const SlpCommand = Schema.Union([
  Schema.Struct({
    ...envelope,
    action: Schema.Literal("slp.mission.create"),
    target: MissionTarget,
    payload: Schema.Struct({ objective: Text, scope: Text }),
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

export const SlpMissionReadback = Schema.Struct({
  mission: Schema.Struct({
    ...mission,
    objective: Text,
    scope: Text,
    version: NonNegativeInt,
    generation: NonNegativeInt,
    status: Schema.Literals(["DRAFT", "RUNNING", "STOPPING", "STOPPED", "COMPLETED"]),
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
