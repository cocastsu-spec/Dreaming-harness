// @effect-diagnostics-next-line nodeBuiltinImport:off -- Effect's SHA-256 is asynchronous, and the bundle API is synchronous.
import { createHash } from "node:crypto";

import {
  evidenceInstantAfter,
  isEvidenceCommit,
  isEvidenceDigest,
  isEvidenceId,
  parseEvidenceInstant,
} from "./EvidenceScalars.ts";

interface Actor {
  readonly principalId: string;
  readonly role: string;
}

interface ExecutionEnvironment {
  readonly os: string;
  readonly architecture: string;
  readonly hostAlias: string;
  readonly backend: string;
  readonly backendVersion: string;
  readonly imageDigest: string | null;
  readonly runtimeVersions: readonly {
    readonly kind: string;
    readonly version: string;
    readonly binaryDigest: string | null;
  }[];
  readonly toolchainManifestDigest: string;
  readonly permissionManifestDigest: string;
}

export interface ExecutionDetails {
  readonly schemaVersion: 1;
  readonly executionId: string;
  readonly caseId: string;
  readonly requirementIds: readonly string[];
  readonly scope: "D1" | "FULL" | "DOCUMENT_ONLY";
  readonly verdict: "PASS" | "FAIL" | "BLOCKED" | "NOT_RUN";
  readonly capabilityState: "SUPPORTED" | "UNSUPPORTED" | "UNKNOWN" | "DEGRADED";
  readonly candidateCommit: string | null;
  readonly packageDigest: string | null;
  readonly specDigest: string;
  readonly fixtureDigest: string;
  readonly oracleVersion: string;
  readonly environment: ExecutionEnvironment | null;
  readonly resourceLeaseId: string | null;
  readonly dependencyModes: readonly {
    readonly dependency: string;
    readonly mode: "LIVE" | "LOCAL_FIXTURE" | "SIMULATED";
    readonly version: string;
  }[];
  readonly actions: readonly {
    readonly argv: readonly string[];
    readonly cwd: string;
    readonly exitCode: number | null;
  }[];
  readonly expected: string;
  readonly actual: string | null;
  readonly independentOracle: string;
  readonly startedAt: string | null;
  readonly endedAt: string | null;
  readonly blocker: {
    readonly reason: string;
    readonly proofRef: string;
    readonly resumeCondition: string;
  } | null;
  readonly limitations: readonly string[];
}

interface EvidenceRef {
  readonly id: string;
  readonly path: string;
  readonly digest: string;
  readonly mediaType: string;
  readonly redactionChecked: boolean;
}

interface ArtifactInput extends Omit<EvidenceRef, "path"> {
  readonly producer: string;
  readonly bytes: Uint8Array;
}

interface Bundle {
  readonly schemaVersion: 1;
  readonly controller: string;
  readonly readers: readonly string[];
  readonly execution: ExecutionDetails & { readonly evidenceRefs: readonly EvidenceRef[] };
  readonly attachments: readonly {
    readonly id: string;
    readonly producer: string;
    readonly content: string;
  }[];
}

const executionFields = [
  "schemaVersion",
  "executionId",
  "caseId",
  "requirementIds",
  "scope",
  "verdict",
  "capabilityState",
  "candidateCommit",
  "packageDigest",
  "specDigest",
  "fixtureDigest",
  "oracleVersion",
  "environment",
  "resourceLeaseId",
  "dependencyModes",
  "actions",
  "expected",
  "actual",
  "independentOracle",
  "startedAt",
  "endedAt",
  "blocker",
  "limitations",
] as const satisfies readonly (keyof ExecutionDetails)[];

function exactly(value: unknown, keys: readonly string[]): boolean {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    Object.keys(value).length === keys.length &&
    keys.every((key) => Object.hasOwn(value, key))
  );
}

function text(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function allItems<A>(values: readonly A[], valid: (value: A) => boolean): boolean {
  if (!Array.isArray(values)) return false;
  for (const value of values) {
    if (!valid(value)) return false;
  }
  return true;
}

function validEnvironment(environment: ExecutionEnvironment): boolean {
  return (
    exactly(environment, [
      "os",
      "architecture",
      "hostAlias",
      "backend",
      "backendVersion",
      "imageDigest",
      "runtimeVersions",
      "toolchainManifestDigest",
      "permissionManifestDigest",
    ]) &&
    [
      environment.os,
      environment.architecture,
      environment.backend,
      environment.backendVersion,
    ].every(text) &&
    isEvidenceId(environment.hostAlias) &&
    (environment.imageDigest === null || text(environment.imageDigest)) &&
    isEvidenceDigest(environment.toolchainManifestDigest) &&
    isEvidenceDigest(environment.permissionManifestDigest) &&
    allItems(
      environment.runtimeVersions,
      (runtime) =>
        exactly(runtime, ["kind", "version", "binaryDigest"]) &&
        text(runtime.kind) &&
        text(runtime.version) &&
        (runtime.binaryDigest === null || isEvidenceDigest(runtime.binaryDigest)),
    )
  );
}

function validateExecution(execution: ExecutionDetails, artifactCount: number) {
  const start = parseEvidenceInstant(execution?.startedAt);
  const end = parseEvidenceInstant(execution?.endedAt);
  if (
    !exactly(execution, executionFields) ||
    execution.schemaVersion !== 1 ||
    !isEvidenceId(execution.executionId) ||
    !isEvidenceId(execution.caseId) ||
    !Array.isArray(execution.requirementIds) ||
    execution.requirementIds.length === 0 ||
    !allItems(execution.requirementIds, isEvidenceId) ||
    new Set(execution.requirementIds).size !== execution.requirementIds.length ||
    !["D1", "FULL", "DOCUMENT_ONLY"].includes(execution.scope) ||
    !["PASS", "FAIL", "BLOCKED", "NOT_RUN"].includes(execution.verdict) ||
    !["SUPPORTED", "UNSUPPORTED", "UNKNOWN", "DEGRADED"].includes(execution.capabilityState) ||
    (execution.candidateCommit !== null && !isEvidenceCommit(execution.candidateCommit)) ||
    (execution.packageDigest !== null && !isEvidenceDigest(execution.packageDigest)) ||
    !isEvidenceDigest(execution.specDigest) ||
    !isEvidenceDigest(execution.fixtureDigest) ||
    !text(execution.oracleVersion) ||
    !text(execution.expected) ||
    !text(execution.independentOracle) ||
    (execution.actual !== null && !text(execution.actual)) ||
    (execution.environment !== null && !validEnvironment(execution.environment)) ||
    (execution.resourceLeaseId !== null && !isEvidenceId(execution.resourceLeaseId)) ||
    (execution.startedAt !== null && !start) ||
    (execution.endedAt !== null && !end) ||
    (start !== undefined && end !== undefined && evidenceInstantAfter(start, end)) ||
    !Array.isArray(execution.dependencyModes) ||
    execution.dependencyModes.length === 0 ||
    !allItems(
      execution.dependencyModes,
      (dependency) =>
        exactly(dependency, ["dependency", "mode", "version"]) &&
        text(dependency.dependency) &&
        text(dependency.version) &&
        ["LIVE", "LOCAL_FIXTURE", "SIMULATED"].includes(dependency.mode),
    ) ||
    new Set(execution.dependencyModes.map(({ dependency }) => dependency)).size !==
      execution.dependencyModes.length ||
    !allItems(
      execution.actions,
      (action) =>
        exactly(action, ["argv", "cwd", "exitCode"]) &&
        text(action.cwd) &&
        Array.isArray(action.argv) &&
        action.argv.length > 0 &&
        allItems(action.argv, (arg: unknown) => typeof arg === "string") &&
        (action.exitCode === null || Number.isInteger(action.exitCode)),
    ) ||
    !allItems(execution.limitations, text) ||
    (execution.blocker !== null &&
      (!exactly(execution.blocker, ["reason", "proofRef", "resumeCondition"]) ||
        ![
          execution.blocker.reason,
          execution.blocker.proofRef,
          execution.blocker.resumeCondition,
        ].every(text)))
  ) {
    throw new Error("Invalid execution provenance");
  }
  if (
    (execution.verdict === "PASS" || execution.verdict === "FAIL") &&
    (!execution.candidateCommit ||
      !execution.actual ||
      !execution.environment ||
      !execution.startedAt ||
      !execution.endedAt ||
      artifactCount === 0)
  ) {
    throw new Error("Completed execution provenance and evidence required");
  }
  if (execution.verdict === "BLOCKED" && execution.blocker === null) {
    throw new Error("Blocked execution requires blocker proof and resume condition");
  }
  if (
    execution.verdict === "NOT_RUN" &&
    (execution.actual !== null ||
      execution.startedAt !== null ||
      execution.endedAt !== null ||
      artifactCount > 0)
  ) {
    throw new Error("Unexecuted case cannot carry execution evidence");
  }
}

function hash(bytes: Uint8Array): string {
  return "sha256:" + createHash("sha256").update(bytes).digest("hex");
}

function blobPath(digest: string): string {
  return `blobs/${digest.slice("sha256:".length)}`;
}

function assertCanaryFree(bytes: Buffer, canaries: readonly string[]) {
  for (const canary of canaries) {
    if (!text(canary)) throw new Error("Invalid redaction canary");
    const wide = Buffer.from(canary, "utf16le");
    for (const encoded of [
      Buffer.from(canary),
      Buffer.from(JSON.stringify(canary).slice(1, -1)),
      wide,
      Buffer.from(wide).swap16(),
    ]) {
      if (bytes.includes(encoded)) throw new Error("Evidence redaction failed");
    }
  }
}

// Caller supplies an authenticated actor and artifacts already cleared by their producer.
export function createEvidenceBundle(
  actor: Actor,
  readers: readonly string[],
  execution: ExecutionDetails,
  artifacts: readonly ArtifactInput[],
  canaries: readonly string[] = [],
) {
  if (!isEvidenceId(actor.principalId) || !["TEST_CONTROLLER", "REVIEWER"].includes(actor.role)) {
    throw new Error("Evidence verdict write denied");
  }
  if (!allItems(readers, isEvidenceId)) throw new Error("Invalid evidence readers");
  validateExecution(execution, artifacts.length);
  const evidenceRefs: EvidenceRef[] = [];
  const attachments: Bundle["attachments"][number][] = [];
  const seen = new Set<string>();
  for (const artifact of artifacts) {
    if (
      !isEvidenceId(artifact.id) ||
      !text(artifact.mediaType) ||
      !isEvidenceId(artifact.producer)
    ) {
      throw new Error("Invalid evidence artifact");
    }
    if (seen.has(artifact.id)) throw new Error("Duplicate evidence ID");
    if (artifact.redactionChecked !== true) throw new Error("Evidence requires a redaction check");
    const bytes = Buffer.from(artifact.bytes);
    assertCanaryFree(bytes, canaries);
    const digest = hash(bytes);
    if (digest !== artifact.digest) throw new Error("Evidence bytes digest mismatch");
    seen.add(artifact.id);
    evidenceRefs.push({
      id: artifact.id,
      path: blobPath(digest),
      digest,
      mediaType: artifact.mediaType,
      redactionChecked: true,
    });
    attachments.push({
      id: artifact.id,
      producer: artifact.producer,
      content: bytes.toString("base64"),
    });
  }
  const bundle: Bundle = {
    schemaVersion: 1,
    controller: actor.principalId,
    readers: [...new Set(readers)],
    execution: { ...execution, evidenceRefs },
    attachments,
  };
  const bytes = Buffer.from(JSON.stringify(bundle));
  assertCanaryFree(bytes, canaries);
  return { bytes, digest: hash(bytes) };
}

// The expected digest comes from the authorized publication record, independent of these bytes.
export function openEvidenceBundle(actor: Actor, bytes: Uint8Array, expectedDigest: string) {
  if (hash(bytes) !== expectedDigest) throw new Error("Evidence bundle digest mismatch");
  const bundle = JSON.parse(Buffer.from(bytes).toString("utf8")) as Bundle;
  if (
    !exactly(bundle, ["schemaVersion", "controller", "readers", "execution", "attachments"]) ||
    bundle.schemaVersion !== 1 ||
    !isEvidenceId(bundle.controller) ||
    !allItems(bundle.readers, isEvidenceId) ||
    !exactly(bundle.execution, [...executionFields, "evidenceRefs"]) ||
    !Array.isArray(bundle.execution.evidenceRefs) ||
    !Array.isArray(bundle.attachments)
  ) {
    throw new Error("Invalid evidence bundle");
  }
  if (actor.principalId !== bundle.controller && !bundle.readers.includes(actor.principalId)) {
    throw new Error("Evidence read denied");
  }
  const { evidenceRefs, ...execution } = bundle.execution;
  validateExecution(execution, evidenceRefs.length);

  const artifacts = new Map<string, { readonly bytes: Buffer; readonly producer: string }>();
  if (bundle.attachments.length !== evidenceRefs.length)
    throw new Error("Evidence artifact missing");
  for (const [index, ref] of evidenceRefs.entries()) {
    const attachment = bundle.attachments[index];
    if (
      !exactly(ref, ["id", "path", "digest", "mediaType", "redactionChecked"]) ||
      !isEvidenceId(ref.id) ||
      !isEvidenceDigest(ref.digest) ||
      ref.path !== blobPath(ref.digest) ||
      !text(ref.mediaType) ||
      ref.redactionChecked !== true ||
      !attachment ||
      !exactly(attachment, ["id", "producer", "content"]) ||
      attachment.id !== ref.id ||
      !isEvidenceId(attachment.producer) ||
      typeof attachment.content !== "string" ||
      artifacts.has(ref.id)
    ) {
      throw new Error("Invalid evidence artifact reference");
    }
    const decoded = Buffer.from(attachment.content, "base64");
    if (decoded.toString("base64") !== attachment.content || hash(decoded) !== ref.digest) {
      throw new Error("Evidence bytes digest mismatch");
    }
    artifacts.set(ref.id, { bytes: decoded, producer: attachment.producer });
  }
  return { execution: bundle.execution, artifacts };
}
