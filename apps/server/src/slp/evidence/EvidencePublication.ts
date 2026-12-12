// @effect-diagnostics-next-line nodeBuiltinImport:off -- Match the archive's synchronous digest and use opaque execution identifiers.
import { createHash, randomUUID } from "node:crypto";

import { createEvidenceArchive } from "./EvidenceArchive.ts";
import type { ExecutionDetails } from "./EvidenceBundle.ts";
import { checkEvidenceOracle, traceOperation, type EvidenceObservation } from "./EvidenceOracle.ts";
import { isEvidenceId } from "./EvidenceScalars.ts";

type Expectation = Parameters<typeof checkEvidenceOracle>[0];
type Trace = Parameters<typeof traceOperation>;
type TraceIdentity = Omit<Trace[0], "correlationId"> & { readonly correlationId: string | null };
type Provenance = Pick<ExecutionDetails, "candidateCommit" | "specDigest" | "fixtureDigest"> & {
  readonly environment: NonNullable<ExecutionDetails["environment"]>;
};

export interface EvidenceOperation {
  readonly projectId: string;
  readonly operationId: string;
}

export interface EvidenceEvaluation {
  readonly expected: Expectation;
  readonly observed: EvidenceObservation;
  readonly trace: { readonly identity: TraceIdentity; readonly stages: Trace[1]; readonly spans: Trace[2] };
  readonly ownerStatus: string | null;
  readonly projectionStatus: string | null;
  readonly targetMode: "LIVE" | "LOCAL_FIXTURE";
}

interface PublisherOptions {
  readonly privateRoot: string;
  readonly environmentId: string;
  readonly canaries: readonly string[];
  readonly provenance: Provenance;
  readonly readersForProject: (projectId: string) => readonly string[];
  readonly isActiveProject: (projectId: string) => Promise<boolean>;
  readonly evaluate: (operation: EvidenceOperation) => Promise<EvidenceEvaluation>;
}

const evaluator = { principalId: "slp:evidence:evaluator", role: "TEST_CONTROLLER" } as const;
const oracleVersion = "slp:evidence:1";

function status(value: string | null) {
  if (value !== null && !/^[a-z][a-z0-9_-]{0,63}$/iu.test(value)) {
    throw new Error("Invalid evidence status");
  }
  return value;
}

function businessIdentifier(businessKey: string) {
  if (!isEvidenceId(businessKey)) throw new Error("Invalid evidence business identifier");
  return businessKey;
}

function projectState({ targetId, generation, state }: NonNullable<EvidenceObservation["owner"]>) {
  if (!Number.isSafeInteger(generation) || generation < 0) throw new Error("Invalid evidence generation");
  status(state);
  return { targetId: businessIdentifier(targetId), generation, state };
}

function projectTrace({ identity: raw, stages, spans }: EvidenceEvaluation["trace"], { projectId, operationId }: EvidenceOperation) {
  if (raw.operationId !== operationId || raw.projectId !== projectId) {
    return { status: "MISSING", requiredStages: stages, missingStages: stages, identity: null } as const;
  }
  const identity: TraceIdentity = {
    traceId: businessIdentifier(raw.traceId),
    operationId,
    correlationId: raw.correlationId === null ? null : businessIdentifier(raw.correlationId),
    projectId,
    missionId: businessIdentifier(raw.missionId),
    taskId: raw.taskId === null ? null : businessIdentifier(raw.taskId),
    attemptId: raw.attemptId === null ? null : businessIdentifier(raw.attemptId),
    generation: raw.generation,
  };
  if (!Number.isSafeInteger(identity.generation) || identity.generation < 0) {
    throw new Error("Invalid evidence generation");
  }
  const result = identity.correlationId === null
    ? { status: "MISSING", stages } as const
    : traceOperation({ ...identity, correlationId: identity.correlationId }, stages, spans);
  return result.status === "COMPLETE"
    ? { status: result.status, requiredStages: stages, identity, proofRefs: result.proofRefs }
    : { status: result.status, requiredStages: stages, identity, missingStages: result.stages };
}

/** Runs a server-owned evaluation under a project already authorized for the invoking controller. */
export function makeEvidencePublisher({
  privateRoot, environmentId, canaries, provenance, readersForProject, isActiveProject, evaluate,
}: PublisherOptions) {
  const archive = createEvidenceArchive({
    privateRoot, canaries,
    hasProjectAccess: (principal, environment, project) =>
      principal === evaluator.principalId && environment === environmentId && isActiveProject(project),
  });

  return async ({ projectId, operationId }: EvidenceOperation) => {
    if (!isEvidenceId(projectId) || !isEvidenceId(operationId) || !(await isActiveProject(projectId))) {
      throw new Error("Evidence evaluation project unavailable");
    }
    const executionId = `evaluation:${randomUUID()}`;
    const startedAt = new Date().toISOString();
    const { expected: expectation, observed, trace: inputTrace, ownerStatus, projectionStatus, targetMode } =
      await evaluate({ projectId, operationId });
    if (expectation.committed.length > 64 || (observed.effects?.length ?? 0) > 64 || inputTrace.spans.length > 64) {
      throw new Error("Evidence evaluation limit exceeded");
    }
    const expected = {
      ...projectState(expectation),
      committed: expectation.committed.map(({ businessKey, count }) => ({ businessKey: businessIdentifier(businessKey), count })),
    };
    const actual = {
      owner: observed.owner === null ? null : projectState(observed.owner),
      projection: observed.projection === null ? null : projectState(observed.projection),
      effects: observed.effects?.map(({ businessKey, rawRequests, committed }) => ({ businessKey: businessIdentifier(businessKey), rawRequests, committed })) ?? null,
      ownerStatus: status(ownerStatus),
      projectionStatus: status(projectionStatus),
    };
    const trace = projectTrace(inputTrace, { projectId, operationId });
    const issues = checkEvidenceOracle(expected, actual);
    const verdict = issues.length === 0 && trace.status === "COMPLETE" ? "PASS" : "FAIL";
    // This artifact consists only of the projected oracle fields and its validated source refs.
    const artifact = Buffer.from(JSON.stringify({ projectId, operationId, expected, actual, trace, issues }));
    const execution: ExecutionDetails = {
      ...provenance,
      schemaVersion: 1,
      executionId,
      caseId: "M14-T02",
      requirementIds: ["M14-R01", "M14-R03"],
      scope: "D1",
      verdict,
      capabilityState: "SUPPORTED",
      packageDigest: null,
      resourceLeaseId: null,
      oracleVersion,
      dependencyModes: [
        { dependency: "owner-and-projection", mode: "LIVE", version: oracleVersion },
        { dependency: "committed-effect-target", mode: targetMode, version: oracleVersion },
      ],
      actions: [],
      expected: JSON.stringify(expected),
      actual: JSON.stringify({ ...actual, trace, issues }),
      independentOracle: "SLP owner, T3 projection, and committed target readbacks",
      startedAt,
      endedAt: new Date().toISOString(),
      blocker: null,
      limitations: [],
    };
    const { digest: archiveDigest } = await archive.publish(evaluator, { environmentId, projectId, executionId }, {
      readers: readersForProject(projectId), execution,
      artifacts: [{
        id: "evaluation:oracle", bytes: artifact,
        producer: evaluator.principalId, mediaType: "application/json", redactionChecked: true,
        digest: `sha256:${createHash("sha256").update(artifact).digest("hex")}`,
      }],
    });
    return { schemaVersion: 1, executionId, archiveDigest, verdict } as const;
  };
}
