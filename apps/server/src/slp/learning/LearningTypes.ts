import * as Schema from "effect/Schema";

import { Digest, Id } from "../memory/MemoryTypes.ts";

export class LearningError extends Schema.TaggedError<LearningError>()("SlpLearningError", {
  code: Schema.Literals([
    "VALIDATION_ERROR",
    "SCOPE_DENIED",
    "SOURCE_MISSING",
    "REVOKED_SOURCE",
    "DUPLICATE_PAYLOAD_CONFLICT",
    "VERSION_CONFLICT",
    "CANDIDATE_CHANGED",
    "ORACLE_CHANGED",
    "CAPABILITY_ESCALATION",
    "STOPPED",
    "POLICY_CHANGED",
    "BUDGET_EXHAUSTED",
    "RESOURCE_UNAVAILABLE",
    "STORE_ERROR",
  ]),
}) {}

const Count = Schema.Int.check(Schema.isGreaterThanOrEqualTo(0));
const Version = Schema.Int.check(Schema.isGreaterThanOrEqualTo(1));
const Text = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(2048));
const Ids = Schema.Array(Id).check(Schema.isMaxLength(64));
const SourceSlice = Schema.Struct({
  artifactRef: Id,
  sourceId: Id,
  sourceVersion: Version,
  sourceDigest: Digest,
  sourceScope: Id,
  sourcePermissionGeneration: Version,
  allowedUse: Schema.Literal("learning"),
  derivationRef: Id,
  selectedRanges: Schema.Array(Schema.Struct({ start: Count, end: Version })).check(Schema.isMaxLength(64)),
  sourceTime: Count,
  outcome: Id,
  correctionRef: Schema.NullOr(Id),
  sensitivityClass: Id,
  revokedAt: Schema.NullOr(Count),
});
export const SourceSlices = Schema.Array(SourceSlice).check(Schema.isMaxLength(256));
export type SourceSlice = typeof SourceSlice.Type;

const Job = Schema.Struct({
  scopeId: Id,
  triggerId: Id,
  purpose: Id,
  generation: Count,
  policyRevision: Version,
  curatorVersion: Id,
  sourceMissionIds: Ids,
  sourceSessionRefs: Ids,
  sourceRuns: Ids,
  requestedSources: Ids.check(Schema.isMinLength(1)),
  budgetReservation: Id,
  resourceLeaseId: Id,
  allowedCapabilities: Ids,
});
export type LearningJob = typeof Job.Type;
export const CreateJob = Schema.Struct({ ...Job.fields, operationKey: Id });
export const Packet = Schema.Struct({
  job: Job,
  inputDigest: Digest,
  sourceUseDigest: Digest,
  sources: SourceSlices,
});

export const Allocation = Schema.Struct({ allocationId: Id, sessionRef: Id });
export type Allocation = typeof Allocation.Type;
export const Candidate = Schema.Struct({
  kind: Schema.Literals(["fact", "preference", "procedure", "hypothesis", "failure_observation"]),
  target: Schema.Literals(["memory", "skill"]),
  candidateRef: Id,
  candidateDigest: Digest,
  parentRef: Schema.NullOr(Id),
  parentDigest: Digest,
  claimedBenefit: Text,
  appliesWhen: Text,
  counterExamples: Schema.Array(Text).check(Schema.isMaxLength(16)),
  requestedCapabilities: Ids,
  riskClass: Id,
});
export type Candidate = typeof Candidate.Type;

const TargetState = Schema.Struct({ targetId: Id, generation: Count, state: Id });
const CommittedEffect = Schema.Struct({ businessKey: Id, count: Count });
const Case = Schema.Struct({
  id: Id,
  split: Schema.Literals(["TRAINING", "HOLDOUT", "REGRESSION"]),
  fixtureDigest: Digest,
  expected: Schema.Struct({ ...TargetState.fields, committed: Schema.Array(CommittedEffect).check(Schema.isMaxLength(64)) }),
});
export const Plan = Schema.Struct({
  candidateDigest: Digest,
  baselineDigest: Digest,
  oracleDigest: Digest,
  runtimeTupleDigest: Digest,
  evaluator: Allocation,
  permittedTools: Ids,
  budgetReservation: Id,
  cases: Schema.Array(Case).check(Schema.isMinLength(3), Schema.isMaxLength(64)),
});
export type Plan = typeof Plan.Type;
export const FrozenPlan = Schema.Struct({ ...Plan.fields, evaluatorId: Id, proposalId: Id });

const Readback = Schema.Struct({
  evidenceRef: Id,
  evidenceDigest: Digest,
  subjectDigest: Digest,
  observation: Schema.Struct({
    owner: Schema.NullOr(TargetState),
    projection: Schema.NullOr(TargetState),
    effects: Schema.NullOr(Schema.Array(Schema.Struct({
      businessKey: Id,
      rawRequests: Count,
      committed: Count,
    })).check(Schema.isMaxLength(64))),
  }),
});
const Outcome = Schema.Struct({ id: Id, baseline: Readback, candidate: Readback });
export const Report = Schema.Struct({
  planId: Digest,
  candidateDigest: Digest,
  runtimeTupleDigest: Digest,
  environmentManifest: Id,
  costUsd: Schema.NullOr(Schema.Number.check(Schema.isFinite(), Schema.isGreaterThanOrEqualTo(0))),
  results: Schema.Array(Outcome).check(Schema.isMaxLength(64)),
});
export const Evaluation = Schema.Struct({
  ...Report.fields,
  results: Schema.Array(Schema.Struct({
    ...Outcome.fields,
    baselineIssues: Schema.Array(Id),
    candidateIssues: Schema.Array(Id),
  })),
  verdict: Schema.Literals(["PASS", "FAIL", "INSUFFICIENT_EVIDENCE"]),
  sampleCount: Count,
  improvedCases: Ids,
});
