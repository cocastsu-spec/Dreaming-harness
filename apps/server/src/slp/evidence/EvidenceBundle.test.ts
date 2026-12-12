import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "vite-plus/test";

import type { ExecutionDetails } from "./EvidenceBundle.ts";

const canary = "synthetic-d1-login-canary-629317";
const owner = { principalId: "controller:a", role: "TEST_CONTROLLER" } as const;
const other = { principalId: "reviewer:b", role: "REVIEWER" } as const;
const producer = "target:fixture";
const digest = "sha256:" + "1".repeat(64);

const execution: ExecutionDetails = {
  schemaVersion: 1,
  executionId: "execution:fixture-1",
  caseId: "M14-T07",
  requirementIds: ["M14-R01", "M14-R06"],
  scope: "D1",
  verdict: "PASS",
  capabilityState: "SUPPORTED",
  candidateCommit: "a".repeat(40),
  packageDigest: null,
  specDigest: digest,
  fixtureDigest: digest,
  oracleVersion: "fixture-oracle:v1",
  environment: {
    os: "windows",
    architecture: "x64",
    hostAlias: "host:isolated",
    backend: "WORKTREE",
    backendVersion: "1",
    imageDigest: null,
    runtimeVersions: [],
    toolchainManifestDigest: digest,
    permissionManifestDigest: digest,
  },
  resourceLeaseId: "W02C-PURE",
  dependencyModes: [{ dependency: "target", mode: "LOCAL_FIXTURE", version: "1" }],
  actions: [{ argv: ["fixture-test"], cwd: "private-checkout", exitCode: 0 }],
  expected: "One effect",
  actual: "One effect",
  independentOracle: "Independent target counter",
  startedAt: "2026-12-04T17:00:00Z",
  endedAt: "2026-12-04T17:00:01Z",
  blocker: null,
  limitations: ["Fixture proof"],
};

function artifact(bytes: Uint8Array, overrides = {}) {
  return {
    id: "evidence:effect-readback",
    mediaType: "text/plain",
    producer,
    redactionChecked: true,
    digest: "sha256:" + createHash("sha256").update(bytes).digest("hex"),
    bytes,
    ...overrides,
  };
}

it("M14-T07 opens digest-verified bytes from a fresh bundle after the source is deleted", async () => {
  const { createEvidenceBundle, openEvidenceBundle } = await import("./EvidenceBundle.ts");
  const directory = await mkdtemp(join(tmpdir(), "slp-evidence-"));
  try {
    const source = join(directory, "source.txt");
    const exported = join(directory, "bundle.json");
    await writeFile(source, "target readback\n");
    const input = await readFile(source);
    const bundle = createEvidenceBundle(
      owner,
      [other.principalId],
      execution,
      [artifact(input)],
      [canary],
    );
    input.fill(0);
    await writeFile(exported, bundle.bytes);
    await rm(source);
    const fresh = openEvidenceBundle(other, await readFile(exported), bundle.digest);
    assert.equal(fresh.execution.candidateCommit, "a".repeat(40));
    assert.equal(
      fresh.execution.evidenceRefs[0]?.digest,
      "sha256:" + createHash("sha256").update("target readback\n").digest("hex"),
    );
    assert.equal(
      fresh.artifacts.get("evidence:effect-readback")?.bytes.toString(),
      "target readback\n",
    );
    assert.equal(fresh.artifacts.get("evidence:effect-readback")?.producer, producer);
    assert.equal(bundle.bytes.includes(source), false);
    assert.throws(
      () =>
        openEvidenceBundle({ ...other, principalId: "reviewer:c" }, bundle.bytes, bundle.digest),
      /denied/iu,
    );
    await assert.rejects(readFile(source), { code: "ENOENT" });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

it("M14-T05 rejects canary text in export metadata and decoded artifact content", async () => {
  const { createEvidenceBundle } = await import("./EvidenceBundle.ts");
  const clean = artifact(Buffer.from("login failure [redacted]"));
  assert.throws(
    () => createEvidenceBundle(owner, [], { ...execution, actual: canary }, [clean], [canary]),
    /redaction/iu,
  );
  assert.throws(
    () =>
      createEvidenceBundle(
        owner,
        [],
        execution,
        [artifact(Buffer.from(canary, "utf16le"))],
        [canary],
      ),
    /redaction/iu,
  );
  assert.throws(
    () => createEvidenceBundle(owner, [], execution, [artifact(Buffer.from(canary))], [canary]),
    /redaction/iu,
  );
  assert.throws(
    () =>
      createEvidenceBundle(
        owner,
        [],
        execution,
        [artifact(Buffer.from("safe"), { redactionChecked: false })],
        [canary],
      ),
    /redaction/iu,
  );
});

it("rejects missing evidence, unverified actor, repeated IDs and digest corruption", async () => {
  const { createEvidenceBundle, openEvidenceBundle } = await import("./EvidenceBundle.ts");
  const evidence = artifact(Buffer.from("clean"));
  assert.throws(() => createEvidenceBundle(owner, [], execution, []), /evidence required/iu);
  assert.throws(
    () => createEvidenceBundle({ ...owner, role: "ENGINEER" }, [], execution, [evidence]),
    /denied/iu,
  );
  assert.throws(
    () => createEvidenceBundle(owner, [], execution, [evidence, evidence]),
    /duplicate/iu,
  );
  assert.throws(
    () => createEvidenceBundle(owner, [], execution, [{ ...evidence, digest }]),
    /digest mismatch/iu,
  );
  assert.throws(
    () => createEvidenceBundle(owner, [], { ...execution, verdict: "BLOCKED" }, []),
    /blocker/iu,
  );
  assert.throws(
    () => createEvidenceBundle(owner, [], { ...execution, verdict: "NOT_RUN" }, [evidence]),
    /unexecuted/iu,
  );
  assert.throws(
    () => createEvidenceBundle(owner, [], { ...execution, dependencyModes: [] }, [evidence]),
    /provenance/iu,
  );
  const bundle = createEvidenceBundle(owner, [], execution, [evidence]);
  const tampered = Buffer.from(bundle.bytes.toString().replace("Y2xlYW4=", "aGFybQ=="));
  assert.throws(() => openEvidenceBundle(owner, tampered, bundle.digest), /digest mismatch/iu);
  const rehashed = "sha256:" + createHash("sha256").update(tampered).digest("hex");
  assert.throws(() => openEvidenceBundle(owner, tampered, rehashed), /digest mismatch/iu);
});

it("M14-T07 rejects impossible execution instants on publication and independently rehashed import", async () => {
  const { createEvidenceBundle, openEvidenceBundle } = await import("./EvidenceBundle.ts");
  const evidence = artifact(Buffer.from("execution date proof"));
  const published = createEvidenceBundle(owner, [other.principalId], execution, [evidence]);
  const invalidInstants = [
    "2026-02-30T00:00:00Z",
    "2026-02-29T00:00:00Z",
    "1900-02-29T00:00:00Z",
    "2028-04-31T04:00:00-04:00",
    "2028-01-00T00:00:00Z",
    "2028-13-01T00:00:00Z",
    "2028-02-29T24:00:00Z",
    "2028-02-29T00:60:00Z",
    "2028-02-29T00:00:61Z",
    "2028-06-30T23:59:60Z",
    "2016-12-31T22:59:60Z",
    "2028-02-29T00:00:00+24:00",
    "2028-02-29T00:00:00-01:60",
    "2028-02-29T00:00:00+0100",
    "2028-02-29T00:00:00.",
    "2028-02-29T00:00:00.Z",
    "2028-02-29T00:00:00,1Z",
    "2028-02-29T00:00:00",
    "2028-02-29T00:00Z",
    "2028-02-29T00:00:00Z ",
  ];
  function status(run: () => unknown) {
    try {
      run();
      return "ACCEPTED";
    } catch (error) {
      assert.match(String(error), /provenance/iu);
      return "REJECTED";
    }
  }
  for (const instant of invalidInstants) {
    for (const field of ["startedAt", "endedAt"] as const) {
      const times = {
        startedAt: "0000-01-01T00:00:00Z",
        endedAt: "9999-12-31T23:59:59Z",
        [field]: instant,
      };
      const manifest = JSON.parse(published.bytes.toString());
      Object.assign(manifest.execution, times);
      const tampered = Buffer.from(JSON.stringify(manifest));
      const recomputed = "sha256:" + createHash("sha256").update(tampered).digest("hex");
      assert.deepEqual(
        {
          publication: status(() =>
            createEvidenceBundle(owner, [], { ...execution, ...times }, [evidence]),
          ),
          import: status(() => openEvidenceBundle(other, tampered, recomputed)),
        },
        { publication: "REJECTED", import: "REJECTED" },
        `${field} ${instant}`,
      );
    }
  }
});

it("M14-T07 orders execution instants by UTC and full fractional precision", async () => {
  const { createEvidenceBundle, openEvidenceBundle } = await import("./EvidenceBundle.ts");
  const evidence = artifact(Buffer.from("execution ordering proof"));
  const publish = (startedAt: string, endedAt: string) =>
    createEvidenceBundle(owner, [], { ...execution, startedAt, endedAt }, [evidence]);

  for (const [start, end] of [
    ["2028-03-01T00:00:00+01:00", "2028-02-29T23:00:00-00:00"],
    ["2028-02-29T23:00:00.00090Z", "2028-02-29T23:00:00.0009+00:00"],
    ["2028-02-29t23:00:00.000100000000000001z", "2028-03-01T00:00:00.000100000000000002+01:00"],
    ["2000-02-29T10:03:00.9001-09:30", "2000-02-29T19:33:00.9002Z"],
    ["2028-02-29T00:00:00+23:59", "2028-02-29T00:00:00-23:59"],
    ["2016-12-31T23:59:59.999999Z", "2017-01-01T00:59:60.000001+01:00"],
    ["2016-12-31T23:59:60.999999Z", "2017-01-01T00:00:00Z"],
  ] as const) {
    const bundle = publish(start, end);
    const restored = openEvidenceBundle(owner, bundle.bytes, bundle.digest);
    assert.equal(restored.execution.startedAt, start);
    assert.equal(restored.execution.endedAt, end);
  }

  const good = publish("2028-03-01T00:00:00Z", "2028-03-01T00:00:01Z");
  for (const [startedAt, endedAt] of [
    ["2028-03-01T00:00:00.0002+01:00", "2028-02-29T23:00:00.0001Z"],
    ["2028-02-29T23:00:00Z", "2028-03-01T00:59:59.99+02:00"],
    ["2016-12-31T23:59:60.0001Z", "2016-12-31T23:59:59.9999Z"],
  ] as const) {
    assert.throws(() => publish(startedAt, endedAt), /provenance/iu);
    const manifest = JSON.parse(good.bytes.toString());
    Object.assign(manifest.execution, { startedAt, endedAt });
    const tampered = Buffer.from(JSON.stringify(manifest));
    const recomputed = "sha256:" + createHash("sha256").update(tampered).digest("hex");
    assert.throws(() => openEvidenceBundle(owner, tampered, recomputed), /provenance/iu);
  }
});

it("M14-T07 rejects sparse provenance arrays before they can serialize into an unreadable bundle", async () => {
  const { createEvidenceBundle } = await import("./EvidenceBundle.ts");
  const evidence = artifact(Buffer.from("array provenance proof"));
  const { environment } = execution;
  assert.ok(environment);
  for (const record of [
    { ...execution, requirementIds: Array<string>(1) },
    { ...execution, limitations: Array<string>(1) },
    { ...execution, dependencyModes: Array<ExecutionDetails["dependencyModes"][number]>(1) },
    {
      ...execution,
      environment: {
        ...environment,
        runtimeVersions: Array<(typeof environment.runtimeVersions)[number]>(1),
      },
    },
    { ...execution, actions: Array<ExecutionDetails["actions"][number]>(1) },
    { ...execution, actions: [{ argv: Array<string>(1), cwd: "fixture", exitCode: 0 }] },
  ]) {
    assert.throws(() => createEvidenceBundle(owner, [], record, [evidence]), /provenance/iu);
  }
  assert.throws(
    () => createEvidenceBundle(owner, Array<string>(1), execution, [evidence]),
    /readers/iu,
  );
});
