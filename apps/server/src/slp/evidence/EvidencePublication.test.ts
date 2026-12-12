// @effect-diagnostics nodeBuiltinImport:off -- The test independently opens the private on-disk archive.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "vite-plus/test";

import { makeEvidenceTargetFixture } from "../testing/EvidenceTargetFixture.ts";
import { createEvidenceArchive } from "./EvidenceArchive.ts";
import { slpEvidenceArchiveRoot, slpEvidencePrincipalId } from "./EvidenceAuthority.ts";
import { makeEvidencePublisher, type EvidenceEvaluation } from "./EvidencePublication.ts";

const projectId = "project:evaluation";
const environmentId = "environment:evaluation";
const operationId = "operation:original";
const targetId = "run:reconciled";
const businessKey = "dispatch:report";
const canary = "synthetic-private-credential-302187";
const reader = { principalId: slpEvidencePrincipalId("A".repeat(43)), role: "REVIEWER" };
const manifestDigest = `sha256:${"a".repeat(64)}`;
const provenance = {
  candidateCommit: "a".repeat(40),
  specDigest: manifestDigest,
  fixtureDigest: manifestDigest,
  environment: {
    os: "windows",
    architecture: "x64",
    hostAlias: environmentId,
    backend: "WORKTREE",
    backendVersion: "1",
    imageDigest: null,
    runtimeVersions: [],
    toolchainManifestDigest: manifestDigest,
    permissionManifestDigest: manifestDigest,
  },
};

function evaluated(duplicate: boolean, operation = operationId): EvidenceEvaluation {
  const target = makeEvidenceTargetFixture(duplicate ? { duplicateBusinessKey: businessKey } : {});
  target.submit(businessKey);
  target.submit(businessKey);
  const state = { targetId, generation: 3, state: "COMMITTED" };
  const owner = { ...state, privateHeader: canary };
  const identity = {
    traceId: `trace:${operation}`,
    operationId: operation,
    correlationId: `correlation:${operation}`,
    projectId,
    missionId: "mission:example",
    taskId: "task:example",
    attemptId: "attempt:example",
    generation: 3,
  };
  return {
    expected: { ...state, committed: [{ businessKey, count: 1 }] },
    observed: {
      owner,
      projection: duplicate ? { ...state, state: "RUNNING" } : state,
      effects: target.readback(),
    },
    ownerStatus: "ACCEPTED",
    projectionStatus: duplicate ? "running" : "completed",
    trace: {
      identity,
      stages: ["OWNER", "EFFECT"],
      spans: [
        { ...identity, stage: "OWNER", spanId: "span:owner", parentSpanId: null, proofRef: operation },
        { ...identity, stage: "EFFECT", spanId: "span:effect", parentSpanId: "span:owner", proofRef: businessKey },
      ],
    },
    targetMode: "LOCAL_FIXTURE",
  };
}

async function withinArchive(run: (root: string) => Promise<void>) {
  const directory = await mkdtemp(join(tmpdir(), "slp-evidence-publication-"));
  const root = slpEvidenceArchiveRoot(directory);
  try {
    await mkdir(root, { mode: 0o700 });
    await run(root);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

it("publishes independent stale projection and duplicate effect failures beside a clean rerun", async () => {
  await withinArchive(async (privateRoot) => {
    const rerunOperation = "operation:rerun";
    const publish = makeEvidencePublisher({
      privateRoot, environmentId, canaries: [canary], provenance,
      readersForProject: (id) => id === projectId ? [reader.principalId] : [],
      isActiveProject: async (id) => id === projectId,
      evaluate: async ({ operationId: operation }) => evaluated(operation === operationId, operation),
    });
    const failed = await publish({ projectId, operationId });
    const rerun = await publish({ projectId, operationId: rerunOperation });
    assert.notEqual(failed.executionId, rerun.executionId);
    assert.equal(failed.verdict, "FAIL");
    assert.equal(rerun.verdict, "PASS");

    const verifier = createEvidenceArchive({
      privateRoot, canaries: [],
      hasProjectAccess: (principalId, environment, project) =>
        principalId === reader.principalId && environment === environmentId && project === projectId,
    });
    for (const result of [failed, rerun]) {
      const entry = await verifier.read(reader, { projectId, environmentId, executionId: result.executionId });
      assert.equal(entry.digest, result.archiveDigest);
      assert.equal(entry.execution.verdict, result.verdict);
      const bytes = entry.artifacts.get("evaluation:oracle")?.bytes;
      assert.ok(bytes);
      assert.equal(entry.execution.evidenceRefs[0]?.digest, `sha256:${createHash("sha256").update(bytes).digest("hex")}`);
      const report = JSON.parse(bytes.toString("utf8"));
      assert.equal(bytes.includes(canary), false);
      assert.deepEqual(report.expected.committed, [{ businessKey, count: 1 }]);
      assert.deepEqual(report.actual.effects, [{ businessKey, rawRequests: 2, committed: result.verdict === "PASS" ? 1 : 2 }]);
      assert.deepEqual(report.issues, result.verdict === "PASS" ? [] : ["PROJECTION_MISMATCH", "COMMITTED_EFFECT_MISMATCH"]);
    }
  });
});

it("rejects a tainted projected value before storage and retains a misbound required trace as a failure", async () => {
  await withinArchive(async (privateRoot) => {
    const original = evaluated(false);
    const getPublisher = (evaluation: EvidenceEvaluation) => makeEvidencePublisher({
      privateRoot, environmentId, canaries: [canary], provenance,
      readersForProject: () => [reader.principalId],
      isActiveProject: async () => true,
      evaluate: async () => evaluation,
    });
    const tainted = { ...original, observed: { ...original.observed, projection: { ...original.expected, targetId: canary } } };
    await assert.rejects(getPublisher(tainted)({ projectId, operationId }), /redaction failed/u);
    assert.deepEqual(await readdir(privateRoot), []);

    const misbound = { ...original, trace: { ...original.trace, spans: original.trace.spans.slice(0, 1) } };
    const failed = await getPublisher(misbound)({ projectId, operationId });
    const archive = createEvidenceArchive({ privateRoot, canaries: [], hasProjectAccess: () => true });
    const entry = await archive.read(reader, { projectId, environmentId, executionId: failed.executionId });
    assert.equal(failed.verdict, "FAIL");
    assert.deepEqual(JSON.parse(entry.execution.actual ?? "null").trace, {
      status: "MISSING",
      requiredStages: ["OWNER", "EFFECT"],
      identity: original.trace.identity,
      missingStages: ["EFFECT"],
    });
  });
});
