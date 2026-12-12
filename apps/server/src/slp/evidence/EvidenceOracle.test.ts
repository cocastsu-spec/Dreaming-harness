import assert from "node:assert/strict";
import { it } from "vite-plus/test";

import type { EvidenceObservation, EvidenceTrace, OracleRun } from "./EvidenceOracle.ts";

const identity = {
  traceId: "trace:one",
  operationId: "operation:revision",
  correlationId: "correlation:retry",
  projectId: "project:a",
  missionId: "mission:a",
  taskId: "task:a",
  attemptId: "attempt:second",
  generation: 4,
};

const ingress = {
  ...identity,
  spanId: "span:1",
  parentSpanId: null,
  stage: "INGRESS",
  proofRef: "command:3",
} as const;
const owner = {
  ...identity,
  spanId: "span:2",
  parentSpanId: "span:1",
  stage: "OWNER",
  proofRef: "operation:revision",
} as const;
const native = {
  ...identity,
  spanId: "span:3",
  parentSpanId: "span:2",
  stage: "NATIVE",
  proofRef: "native:receipt",
  binding: {
    adapterId: "adapter:a",
    hostId: "host:a",
    adapterVersion: "1",
    nativeSessionId: "session:a",
  },
} as const;
const effect = {
  ...identity,
  spanId: "span:4",
  parentSpanId: "span:3",
  stage: "EFFECT",
  proofRef: "target:proof",
} as const;
const stages = ["INGRESS", "OWNER", "NATIVE", "EFFECT"] as const;

const clean: EvidenceObservation = {
  owner: { targetId: "mission:a", generation: 4, state: "STOPPED" },
  projection: { targetId: "mission:a", generation: 4, state: "STOPPED" },
  effects: [{ businessKey: "write:1", rawRequests: 2, committed: 1 }],
};

const expected = {
  targetId: "mission:a",
  generation: 4,
  state: "STOPPED",
  committed: [{ businessKey: "write:1", count: 1 }],
} as const;

it("M14-T01 resolves explicit causal parents and exposes a missing span", async () => {
  const { traceOperation } = await import("./EvidenceOracle.ts");
  const unrelated = { ...native, attemptId: "attempt:first", generation: 3 };
  const spanSet: readonly EvidenceTrace[] = [effect, unrelated, owner, native, ingress];
  assert.deepEqual(traceOperation(identity, stages, spanSet), {
    status: "COMPLETE",
    proofRefs: ["command:3", "operation:revision", "native:receipt", "target:proof"],
  });
  const ambiguous = { ...owner, stage: "INTENT" } as const;
  assert.deepEqual(traceOperation(identity, stages, [ingress, owner, ambiguous, native, effect]), {
    status: "MISSING",
    stages: ["OWNER", "NATIVE", "EFFECT"],
  });
  assert.deepEqual(traceOperation(identity, stages, [effect, unrelated, owner, ingress]), {
    status: "MISSING",
    stages: ["NATIVE", "EFFECT"],
  });
});

it("M14-T01 reports native evidence missing for absent or blank proof and binding fields", async () => {
  const { traceOperation } = await import("./EvidenceOracle.ts");
  const missing = { status: "MISSING", stages: ["NATIVE", "EFFECT"] };
  for (const blank of [undefined, "", " \t "]) {
    const noProof = { ...native, proofRef: blank } as EvidenceTrace;
    assert.deepEqual(
      traceOperation(identity, stages, [ingress, owner, noProof, effect]),
      missing,
      "proof ref",
    );
    for (const field of ["adapterId", "hostId", "adapterVersion", "nativeSessionId"]) {
      const noBinding = {
        ...native,
        binding: { ...native.binding, [field]: blank },
      } as EvidenceTrace;
      assert.deepEqual(
        traceOperation(identity, stages, [ingress, owner, noBinding, effect]),
        missing,
        field,
      );
    }
  }
  const blankIdentity = { ...identity, operationId: " \t " };
  assert.deepEqual(
    traceOperation(
      blankIdentity,
      stages,
      [ingress, owner, native, effect].map((span) => ({ ...span, ...blankIdentity })),
    ),
    { status: "MISSING", stages },
  );
});

it("M14-T01 rejects malformed IDs even in a consistently linked trace", async () => {
  const { traceOperation } = await import("./EvidenceOracle.ts");
  const spans = [ingress, owner, native, effect];
  const altered = { ...identity, attemptId: identity.attemptId + " " };
  assert.deepEqual(
    traceOperation(
      altered,
      stages,
      spans.map((span) => ({ ...span, ...altered })),
    ),
    { status: "MISSING", stages },
  );
  const missing = { status: "MISSING", stages: ["NATIVE", "EFFECT"] };
  assert.deepEqual(
    traceOperation(identity, stages, [
      ingress,
      owner,
      { ...native, spanId: "span:three " },
      { ...effect, parentSpanId: "span:three " },
    ]),
    missing,
  );
  assert.deepEqual(
    traceOperation(identity, stages, [
      ingress,
      owner,
      { ...native, proofRef: native.proofRef + " " },
      effect,
    ]),
    missing,
  );
  for (const field of ["adapterId", "hostId", "nativeSessionId"] as const) {
    const binding = { ...native.binding, [field]: native.binding[field] + " " };
    assert.deepEqual(
      traceOperation(identity, stages, [ingress, owner, { ...native, binding }, effect]),
      missing,
      field,
    );
  }
  const missionScope = { ...identity, taskId: null, attemptId: null };
  assert.equal(
    traceOperation(
      missionScope,
      stages,
      spans.map((span) => ({
        ...span,
        ...missionScope,
        ...(span.stage === "NATIVE"
          ? { binding: { ...native.binding, adapterVersion: "SDK 1.0+windows" } }
          : {}),
      })),
    ).status,
    "COMPLETE",
  );
});

it("M14-T02 detects false running and duplicate target effects with a clean retest", async () => {
  const { checkEvidenceOracle } = await import("./EvidenceOracle.ts");
  assert.deepEqual(checkEvidenceOracle(expected, clean), []);
  assert.deepEqual(
    checkEvidenceOracle(expected, {
      ...clean,
      projection: { targetId: "mission:a", generation: 3, state: "RUNNING" },
      effects: [{ businessKey: "write:1", rawRequests: 2, committed: 2 }],
    }),
    ["PROJECTION_MISMATCH", "COMMITTED_EFFECT_MISMATCH"],
  );
  assert.deepEqual(checkEvidenceOracle(expected, { ...clean, owner: null, effects: null }), [
    "OWNER_EVIDENCE_MISSING",
    "TARGET_EVIDENCE_MISSING",
  ]);
  assert.deepEqual(checkEvidenceOracle(expected, clean), []);
});

it("M14-T02 refuses equally malformed owner and projection identities", async () => {
  const { checkEvidenceOracle } = await import("./EvidenceOracle.ts");
  for (const target of [
    { ...expected, targetId: "mission:a " },
    { ...expected, generation: -1 },
    { ...expected, state: " " },
  ]) {
    assert.deepEqual(checkEvidenceOracle(target, { ...clean, owner: target, projection: target }), [
      "OWNER_STATE_MISMATCH",
      "PROJECTION_MISMATCH",
    ]);
  }
  assert.deepEqual(
    checkEvidenceOracle(
      { ...expected, committed: [{ businessKey: " ", count: 1 }] },
      {
        ...clean,
        effects: [{ businessKey: " ", rawRequests: 1, committed: 1 }],
      },
    ),
    ["COMMITTED_EFFECT_MISMATCH"],
  );
});

it("M14-T03 counts unknown usage and keeps native and logical observations separate", async () => {
  const { summarizeContinuation } = await import("./EvidenceOracle.ts");
  assert.deepEqual(
    summarizeContinuation([
      { source: "provider", mode: "NATIVE", costUsd: null },
      { source: "provider", mode: "LOGICAL", costUsd: 0 },
      { source: "provider", mode: "UNKNOWN", costUsd: null },
    ]),
    {
      source: "provider",
      sampleCount: 3,
      continuation: { NATIVE: 1, LOGICAL: 1, UNKNOWN: 1 },
      cost: { unit: "USD", known: 1, unknown: 2, observedTotal: 0 },
    },
  );
  assert.equal(
    summarizeContinuation([{ source: "provider", mode: "NATIVE", costUsd: null }]).cost
      .observedTotal,
    null,
  );
});

const baseline: OracleRun = {
  executionId: "execution:standalone",
  mode: "STANDALONE",
  candidateCommit: "a".repeat(40),
  tuple: {
    caseId: "M14-T06",
    specDigest: "sha256:" + "1".repeat(64),
    fixtureDigest: "sha256:" + "2".repeat(64),
    oracleVersion: "target-assertions:v1",
    contractVersions: { effect: "1" },
    dependencyModes: { target: "LOCAL_FIXTURE" },
    environmentRef: "host:fixture:v1",
    clockMode: "DETERMINISTIC",
  },
  observation: clean,
};
const integrated = {
  ...baseline,
  executionId: "execution:integrated",
  mode: "INTEGRATED" as const,
  candidateCommit: "b".repeat(40),
};

it("M14-T06 detects a shared-contract mutant on fresh target evidence with a frozen tuple", async () => {
  const { compareEvidenceRuns } = await import("./EvidenceOracle.ts");
  assert.deepEqual(
    compareEvidenceRuns(expected, baseline, {
      ...integrated,
      observation: {
        ...clean,
        effects: [{ businessKey: "write:1", rawRequests: 3, committed: 1 }],
      },
    }),
    { verdict: "EQUIVALENT" },
  );
  assert.deepEqual(
    compareEvidenceRuns(expected, baseline, {
      ...integrated,
      observation: {
        ...clean,
        effects: [{ businessKey: "write:1", rawRequests: 3, committed: 2 }],
      },
    }),
    { verdict: "REGRESSION", issues: ["COMMITTED_EFFECT_MISMATCH"] },
  );
  assert.deepEqual(
    compareEvidenceRuns(expected, baseline, {
      ...integrated,
      tuple: { ...baseline.tuple, oracleVersion: "changed" },
    }),
    { verdict: "INCOMPARABLE", reason: "FROZEN_TUPLE_MISMATCH" },
  );
  assert.deepEqual(compareEvidenceRuns(expected, baseline, { ...integrated, mode: "STANDALONE" }), {
    verdict: "INCOMPARABLE",
    reason: "RUN_PROVENANCE_INVALID",
  });
  assert.deepEqual(
    compareEvidenceRuns(expected, baseline, { ...integrated, candidateCommit: "branch-not-a-sha" }),
    { verdict: "INCOMPARABLE", reason: "RUN_PROVENANCE_INVALID" },
  );
  assert.deepEqual(compareEvidenceRuns(expected, baseline, baseline), {
    verdict: "INCOMPARABLE",
    reason: "EXECUTION_NOT_DISTINCT",
  });
});
it("M14-T06 refuses incomplete frozen tuples even when both runs report equal provenance", async () => {
  const { compareEvidenceRuns } = await import("./EvidenceOracle.ts");
  const reason = { verdict: "INCOMPARABLE", reason: "RUN_PROVENANCE_INVALID" };
  const invalidTuples = [
    undefined,
    {
      caseId: baseline.tuple.caseId,
      specDigest: "",
      fixtureDigest: "",
      oracleVersion: "",
      contractVersions: {},
      dependencyModes: {},
      environmentRef: "",
      clockMode: baseline.tuple.clockMode,
    },
    ...["specDigest", "fixtureDigest", "caseId", "oracleVersion", "environmentRef"].flatMap(
      (field) => [undefined, "", " \t "].map((blank) => ({ ...baseline.tuple, [field]: blank })),
    ),
    { ...baseline.tuple, specDigest: "sha256:short" },
    { ...baseline.tuple, fixtureDigest: "1".repeat(64) },
    { ...baseline.tuple, contractVersions: {} },
    { ...baseline.tuple, contractVersions: undefined },
    { ...baseline.tuple, contractVersions: { effect: " " } },
    { ...baseline.tuple, contractVersions: { " ": "1" } },
    { ...baseline.tuple, dependencyModes: {} },
    { ...baseline.tuple, dependencyModes: [] },
    { ...baseline.tuple, dependencyModes: { target: "UNKNOWN" } },
    { ...baseline.tuple, dependencyModes: { " ": "LIVE" } },
    { ...baseline.tuple, clockMode: "UNCERTAIN" },
  ];
  for (const invalid of invalidTuples) {
    const tuple = invalid as OracleRun["tuple"];
    assert.deepEqual(
      compareEvidenceRuns(expected, { ...baseline, tuple }, { ...integrated, tuple }),
      reason,
    );
    assert.deepEqual(compareEvidenceRuns(expected, baseline, { ...integrated, tuple }), reason);
  }
  for (const executionId of [undefined, "", " \t "]) {
    assert.deepEqual(
      compareEvidenceRuns(expected, baseline, { ...integrated, executionId } as OracleRun),
      reason,
    );
  }
});
it("M14-T06 uses canonical execution, case and environment IDs without trimming aliases", async () => {
  const { compareEvidenceRuns } = await import("./EvidenceOracle.ts");
  const invalid = { verdict: "INCOMPARABLE", reason: "RUN_PROVENANCE_INVALID" };
  const reuse = { ...integrated, executionId: baseline.executionId };
  assert.deepEqual(compareEvidenceRuns(expected, baseline, reuse), {
    verdict: "INCOMPARABLE",
    reason: "EXECUTION_NOT_DISTINCT",
  });
  assert.deepEqual(
    compareEvidenceRuns(expected, baseline, { ...reuse, executionId: reuse.executionId + " " }),
    invalid,
  );
  for (const badId of [
    " " + integrated.executionId,
    "exec:with\tspace",
    "exec:newline\n",
    "/exec:bad",
    "e".repeat(257),
  ]) {
    assert.deepEqual(
      compareEvidenceRuns(expected, baseline, { ...integrated, executionId: badId }),
      invalid,
    );
  }
  for (const key of ["caseId", "environmentRef"] as const) {
    const tuple = { ...baseline.tuple, [key]: baseline.tuple[key] + " " };
    assert.deepEqual(
      compareEvidenceRuns(expected, { ...baseline, tuple }, { ...integrated, tuple }),
      invalid,
      key,
    );
    assert.deepEqual(compareEvidenceRuns(expected, baseline, { ...reuse, tuple }), invalid, key);
  }
  const validId = "a" + "_-:./".repeat(51);
  assert.deepEqual(
    compareEvidenceRuns(expected, baseline, { ...integrated, executionId: validId }),
    {
      verdict: "EQUIVALENT",
    },
  );
});
