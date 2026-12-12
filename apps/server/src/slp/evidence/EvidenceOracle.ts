import { isDeepStrictEqual } from "node:util";

import { isEvidenceCommit, isEvidenceDigest, isEvidenceId } from "./EvidenceScalars.ts";

function hasText(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

interface TraceIdentity {
  readonly traceId: string;
  readonly operationId: string;
  readonly correlationId: string;
  readonly projectId: string;
  readonly missionId: string;
  readonly taskId: string | null;
  readonly attemptId: string | null;
  readonly generation: number;
}

type TraceStage =
  | "INGRESS"
  | "OWNER"
  | "INTENT"
  | "NATIVE_RECEIPT"
  | "NATIVE"
  | "EFFECT"
  | "ARTIFACT"
  | "REVIEW"
  | "PROJECTION";

export interface EvidenceTrace extends TraceIdentity {
  readonly spanId: string;
  readonly parentSpanId: string | null;
  readonly stage: TraceStage;
  readonly binding?: {
    readonly adapterId: string;
    readonly hostId: string;
    readonly adapterVersion: string;
    readonly nativeSessionId: string;
  };
  readonly proofRef: string;
}

export function traceOperation(
  identity: TraceIdentity,
  stages: readonly TraceStage[],
  spans: readonly EvidenceTrace[],
) {
  if (stages.length === 0) throw new Error("Required trace stages are missing");
  if (
    !identity ||
    ![
      identity.traceId,
      identity.operationId,
      identity.correlationId,
      identity.projectId,
      identity.missionId,
    ].every(isEvidenceId) ||
    (identity.taskId !== null && !isEvidenceId(identity.taskId)) ||
    (identity.attemptId !== null && !isEvidenceId(identity.attemptId)) ||
    !Number.isSafeInteger(identity.generation) ||
    identity.generation < 0
  ) {
    return { status: "MISSING", stages } as const;
  }
  const candidates = spans.filter(
    (span) =>
      span.traceId === identity.traceId &&
      span.operationId === identity.operationId &&
      span.correlationId === identity.correlationId &&
      span.projectId === identity.projectId &&
      span.missionId === identity.missionId &&
      span.taskId === identity.taskId &&
      span.attemptId === identity.attemptId &&
      span.generation === identity.generation,
  );
  let parentSpanId: string | null = null;
  const spanIdCounts = new Map<string, number>();
  for (const span of candidates) {
    spanIdCounts.set(span.spanId, (spanIdCounts.get(span.spanId) ?? 0) + 1);
  }
  const proofRefs: string[] = [];

  for (const [index, stage] of stages.entries()) {
    const matches = candidates.filter(
      (span) => span.stage === stage && span.parentSpanId === parentSpanId,
    );
    const match = matches[0];
    if (
      matches.length !== 1 ||
      !match ||
      !isEvidenceId(match.spanId) ||
      !isEvidenceId(match.proofRef) ||
      spanIdCounts.get(match.spanId) !== 1 ||
      (stage === "NATIVE" &&
        (![match.binding?.adapterId, match.binding?.hostId, match.binding?.nativeSessionId].every(
          isEvidenceId,
        ) ||
          !hasText(match.binding?.adapterVersion)))
    ) {
      return { status: "MISSING", stages: stages.slice(index) } as const;
    }
    parentSpanId = match.spanId;
    proofRefs.push(match.proofRef);
  }
  return { status: "COMPLETE", proofRefs } as const;
}

interface TargetState {
  readonly targetId: string;
  readonly generation: number;
  readonly state: string;
}

interface OracleExpectation extends TargetState {
  readonly committed: readonly { readonly businessKey: string; readonly count: number }[];
}

export interface EffectReadback {
  readonly businessKey: string;
  readonly rawRequests: number;
  readonly committed: number;
}

export interface EvidenceObservation {
  readonly owner: TargetState | null;
  readonly projection: TargetState | null;
  readonly effects: readonly EffectReadback[] | null;
}

type OracleIssue =
  | "OWNER_EVIDENCE_MISSING"
  | "OWNER_STATE_MISMATCH"
  | "PROJECTION_EVIDENCE_MISSING"
  | "PROJECTION_MISMATCH"
  | "TARGET_EVIDENCE_MISSING"
  | "COMMITTED_EFFECT_MISMATCH";

function matchesTarget(expected: TargetState, actual: TargetState): boolean {
  return (
    isEvidenceId(expected.targetId) &&
    Number.isSafeInteger(expected.generation) &&
    expected.generation >= 0 &&
    hasText(expected.state) &&
    expected.targetId === actual.targetId &&
    expected.generation === actual.generation &&
    expected.state === actual.state
  );
}

export function checkEvidenceOracle(
  expected: OracleExpectation,
  observed: EvidenceObservation,
): readonly OracleIssue[] {
  const issues: OracleIssue[] = [];
  if (!observed.owner) issues.push("OWNER_EVIDENCE_MISSING");
  else if (!matchesTarget(expected, observed.owner)) issues.push("OWNER_STATE_MISMATCH");
  if (!observed.projection) issues.push("PROJECTION_EVIDENCE_MISSING");
  else if (!matchesTarget(expected, observed.projection)) issues.push("PROJECTION_MISMATCH");
  if (!observed.effects) {
    issues.push("TARGET_EVIDENCE_MISSING");
  } else {
    const effects = new Map(observed.effects.map((effect) => [effect.businessKey, effect]));
    const counts = new Map(expected.committed.map((effect) => [effect.businessKey, effect.count]));
    if (
      effects.size !== observed.effects.length ||
      counts.size !== expected.committed.length ||
      observed.effects.some(
        (effect) =>
          !hasText(effect.businessKey) ||
          !Number.isSafeInteger(effect.rawRequests) ||
          effect.rawRequests < effect.committed ||
          !Number.isSafeInteger(effect.committed) ||
          effect.committed < 0 ||
          effect.committed !== (counts.get(effect.businessKey) ?? 0),
      ) ||
      expected.committed.some(
        (effect) =>
          !hasText(effect.businessKey) ||
          (effects.get(effect.businessKey)?.committed ?? 0) !== effect.count,
      )
    ) {
      issues.push("COMMITTED_EFFECT_MISMATCH");
    }
  }
  return issues;
}

interface ContinuationObservation {
  readonly source: string;
  readonly mode: "NATIVE" | "LOGICAL" | "UNKNOWN";
  readonly costUsd: number | null;
}

export function summarizeContinuation(samples: readonly ContinuationObservation[]) {
  const source = samples[0]?.source ?? null;
  const continuation = { NATIVE: 0, LOGICAL: 0, UNKNOWN: 0 };
  let known = 0;
  let observedTotal = 0;

  for (const sample of samples) {
    if (sample.source !== source)
      throw new Error("Continuation metrics require one source per sample set");
    continuation[sample.mode] += 1;
    if (sample.costUsd !== null && Number.isFinite(sample.costUsd) && sample.costUsd >= 0) {
      known += 1;
      observedTotal += sample.costUsd;
    }
  }

  return {
    source,
    sampleCount: samples.length,
    continuation,
    cost: {
      unit: "USD",
      known,
      unknown: samples.length - known,
      observedTotal: known > 0 ? observedTotal : null,
    },
  };
}

export interface OracleRun {
  readonly executionId: string;
  readonly candidateCommit: string;
  readonly mode: "STANDALONE" | "INTEGRATED";
  readonly tuple: {
    readonly caseId: string;
    readonly specDigest: string;
    readonly fixtureDigest: string;
    readonly oracleVersion: string;
    readonly contractVersions: Readonly<Record<string, string>>;
    readonly dependencyModes: Readonly<Record<string, "LIVE" | "LOCAL_FIXTURE" | "SIMULATED">>;
    readonly environmentRef: string;
    readonly clockMode: "DETERMINISTIC" | "LIVE";
  };
  readonly observation: EvidenceObservation;
}

function hasNamedValues(value: unknown, validValue: (value: unknown) => boolean) {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const entries = Object.entries(value);
  return entries.length > 0 && entries.every(([key, entry]) => hasText(key) && validValue(entry));
}

function validRunProvenance(run: OracleRun) {
  const tuple = run.tuple;
  return (
    isEvidenceId(run.executionId) &&
    isEvidenceCommit(run.candidateCommit) &&
    (run.mode === "STANDALONE" || run.mode === "INTEGRATED") &&
    !!tuple &&
    isEvidenceId(tuple.caseId) &&
    isEvidenceDigest(tuple.specDigest) &&
    isEvidenceDigest(tuple.fixtureDigest) &&
    hasText(tuple.oracleVersion) &&
    isEvidenceId(tuple.environmentRef) &&
    (tuple.clockMode === "DETERMINISTIC" || tuple.clockMode === "LIVE") &&
    hasNamedValues(tuple.contractVersions, hasText) &&
    hasNamedValues(
      tuple.dependencyModes,
      (mode) => mode === "LIVE" || mode === "LOCAL_FIXTURE" || mode === "SIMULATED",
    )
  );
}

export function compareEvidenceRuns(
  expected: OracleExpectation,
  standalone: OracleRun,
  integrated: OracleRun,
) {
  if (!validRunProvenance(standalone) || !validRunProvenance(integrated)) {
    return { verdict: "INCOMPARABLE", reason: "RUN_PROVENANCE_INVALID" } as const;
  }
  if (standalone.executionId === integrated.executionId) {
    return { verdict: "INCOMPARABLE", reason: "EXECUTION_NOT_DISTINCT" } as const;
  }
  if (standalone.mode !== "STANDALONE" || integrated.mode !== "INTEGRATED") {
    return { verdict: "INCOMPARABLE", reason: "RUN_PROVENANCE_INVALID" } as const;
  }
  if (!isDeepStrictEqual(standalone.tuple, integrated.tuple)) {
    return { verdict: "INCOMPARABLE", reason: "FROZEN_TUPLE_MISMATCH" } as const;
  }
  const baselineIssues = checkEvidenceOracle(expected, standalone.observation);
  if (baselineIssues.length > 0) {
    return { verdict: "INCOMPARABLE", reason: "BASELINE_FAILED", issues: baselineIssues } as const;
  }
  const issues = checkEvidenceOracle(expected, integrated.observation);
  return issues.length > 0
    ? ({ verdict: "REGRESSION", issues } as const)
    : ({ verdict: "EQUIVALENT" } as const);
}
