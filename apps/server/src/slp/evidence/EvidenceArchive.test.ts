// @effect-diagnostics nodeBuiltinImport:off -- Exercises the real filesystem and verifies digests independently.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, readdir, rm, truncate, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "vite-plus/test";

import { createEvidenceArchive } from "./EvidenceArchive.ts";
import type { ExecutionDetails } from "./EvidenceBundle.ts";

const owner = { principalId: "controller:fixture", role: "TEST_CONTROLLER" } as const;
const reviewer = { principalId: "reviewer:fixture", role: "REVIEWER" } as const;
const scope = {
  environmentId: "environment:fixture",
  projectId: "project:fixture",
  executionId: "execution:original",
};
const canary = "synthetic-d1-login-canary-629317";
const manifestDigest = `sha256:${"a".repeat(64)}`;
const artifactId = "proof:independent";
const execution: ExecutionDetails = {
  schemaVersion: 1,
  executionId: scope.executionId,
  caseId: "M14-T07",
  requirementIds: ["M14-R01", "M14-R06"],
  scope: "D1",
  verdict: "FAIL",
  capabilityState: "SUPPORTED",
  candidateCommit: "a".repeat(40),
  packageDigest: null,
  specDigest: manifestDigest,
  fixtureDigest: manifestDigest,
  oracleVersion: "fixture:1",
  environment: {
    os: "windows",
    architecture: "x64",
    hostAlias: "host:fixture",
    backend: "WORKTREE",
    backendVersion: "1",
    imageDigest: null,
    runtimeVersions: [],
    toolchainManifestDigest: manifestDigest,
    permissionManifestDigest: manifestDigest,
  },
  resourceLeaseId: "W02C-ARCHIVE-FIXTURE",
  dependencyModes: [{ dependency: "target", mode: "LOCAL_FIXTURE", version: "1" }],
  actions: [{ argv: ["fixture"], cwd: "isolated-source", exitCode: 1 }],
  expected: "One effect",
  actual: "Two effects",
  independentOracle: "Independent target counter",
  startedAt: "2026-12-04T18:25:00Z",
  endedAt: "2026-12-04T18:25:01Z",
  blocker: null,
  limitations: [],
};

function digest(bytes: Uint8Array) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

function artifact(bytes: Uint8Array, id = artifactId) {
  return {
    id,
    mediaType: "text/plain",
    producer: "target:fixture",
    redactionChecked: true,
    digest: digest(bytes),
    bytes,
  };
}

function evidence(bytes: Uint8Array = Buffer.from("Two target effects\n")) {
  return { readers: [reviewer.principalId], execution, artifacts: [artifact(bytes)] };
}

async function fixture<A>(
  run: (fixture: {
    root: string;
    source: string;
    access: Set<string>;
    projects: Set<string>;
    archive: () => ReturnType<typeof createEvidenceArchive>;
  }) => Promise<A>,
): Promise<A> {
  const directory = await mkdtemp(join(tmpdir(), "slp-evidence-archive-"));
  const root = join(directory, "archive");
  const access = new Set<string>([owner.principalId, reviewer.principalId]);
  const projects = new Set([JSON.stringify([scope.environmentId, scope.projectId])]);
  const archive = () =>
    createEvidenceArchive({
      privateRoot: root,
      canaries: [canary],
      hasProjectAccess: (principalId, environmentId, projectId) =>
        access.has(principalId) && projects.has(JSON.stringify([environmentId, projectId])),
    });
  try {
    await mkdir(root, { mode: 0o700 });
    return await run({ root, source: join(directory, "isolated-source"), access, projects, archive });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

async function publishedDirectory(root: string) {
  const entries = await readdir(root);
  assert.equal(entries.length, 1);
  const [entry] = entries;
  assert.ok(entry);
  return join(root, entry);
}

function readUnavailable(reason: RegExp) {
  return (error: unknown) => {
    assert.ok(error instanceof Error);
    assert.equal(error.message, "Evidence archive read unavailable");
    assert.ok(error.cause instanceof Error);
    assert.match(error.cause.message, reason);
    return true;
  };
}

it("M14-T07 reopens independent bundle and artifact digests after the source is removed", async () => {
  await fixture(async ({ root, source, archive }) => {
    await mkdir(source);
    const report = Buffer.from("Two target effects\n");
    const reportPath = join(source, "target.txt");
    await writeFile(reportPath, report);
    const original = await archive().publish(owner, scope, evidence(await readFile(reportPath)));
    const stored = await publishedDirectory(root);
    const bundleBytes = await readFile(join(stored, "bundle.json"));
    const record = JSON.parse(await readFile(join(stored, "record.json"), "utf8"));
    assert.equal(record.digest, digest(bundleBytes));
    assert.equal(original.digest, record.digest);

    await rm(source, { recursive: true });
    await assert.rejects(readFile(reportPath), { code: "ENOENT" });

    const reopened = await archive().read(reviewer, scope);
    assert.equal(reopened.digest, original.digest);
    assert.equal(reopened.execution.verdict, "FAIL");
    assert.equal(reopened.execution.evidenceRefs[0]?.digest, digest(report));
    assert.deepEqual(reopened.artifacts.get(artifactId)?.bytes, report);
    assert.equal(reopened.artifacts.get(artifactId)?.producer, "target:fixture");

    const retestScope = { ...scope, executionId: "execution:retest" };
    const retest = {
      ...evidence(Buffer.from("One target effect\n")),
      execution: {
        ...execution,
        executionId: retestScope.executionId,
        verdict: "PASS",
        actions: [{ argv: ["fixture"], cwd: "isolated-source", exitCode: 0 }],
        actual: "One effect",
      } satisfies ExecutionDetails,
    };
    await archive().publish(owner, retestScope, retest);
    assert.equal((await archive().read(reviewer, retestScope)).execution.verdict, "PASS");
    assert.equal((await archive().read(reviewer, scope)).execution.verdict, "FAIL");
    await assert.rejects(archive().publish(owner, scope, retest), /execution identity/u);
  });
});

it("requires current scope access and the recorded reader ACL on every read", async () => {
  await fixture(async ({ archive, access, projects }) => {
    const opened = archive();
    await opened.publish(owner, scope, evidence());
    await opened.read(reviewer, scope);
    const other = { ...reviewer, principalId: "reviewer:unlisted" };
    access.add(other.principalId);
    await assert.rejects(opened.read(other, scope), readUnavailable(/read denied/u));
    for (const otherScope of [
      { ...scope, projectId: "project:other" },
      { ...scope, environmentId: "environment:other" },
    ]) {
      await assert.rejects(
        opened.read(reviewer, otherScope),
        readUnavailable(/project access denied/u),
      );
      projects.add(JSON.stringify([otherScope.environmentId, otherScope.projectId]));
      await assert.rejects(opened.read(reviewer, otherScope), readUnavailable(/missing/u));
    }
    access.delete(reviewer.principalId);
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/project access denied/u));
    access.delete(owner.principalId);
    await assert.rejects(opened.read(owner, scope), readUnavailable(/project access denied/u));
    await assert.rejects(opened.publish(owner, scope, evidence()), /project access denied/u);
  });
});

it("rejects tampered or missing bytes and a mismatched persisted scope", async () => {
  await fixture(async ({ root, archive }) => {
    const opened = archive();
    const original = Buffer.from("original artifact");
    const input = evidence(original);
    await opened.publish(owner, scope, input);
    const stored = await publishedDirectory(root);
    const bundlePath = join(stored, "bundle.json");
    const recordPath = join(stored, "record.json");
    const bundleBytes = await readFile(bundlePath);
    const recordBytes = await readFile(recordPath);
    const record = JSON.parse(recordBytes.toString());
    const tampered = Buffer.from(
      bundleBytes.toString().replace(original.toString("base64"), "dGFtcGVyZWQ="),
    );
    assert.notDeepEqual(tampered, bundleBytes);
    await writeFile(bundlePath, tampered);
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/bundle digest mismatch/u));

    await writeFile(recordPath, JSON.stringify({ ...record, digest: digest(tampered) }));
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/bytes digest mismatch/u));

    await writeFile(bundlePath, bundleBytes);
    await writeFile(recordPath, JSON.stringify({ ...record, scopeKey: "b".repeat(64) }));
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/scope mismatch/u));

    await writeFile(recordPath, recordBytes);
    const wrongExecution = Buffer.from(
      bundleBytes.toString().replace(scope.executionId, "execution:other"),
    );
    await writeFile(bundlePath, wrongExecution);
    await writeFile(recordPath, JSON.stringify({ ...record, digest: digest(wrongExecution) }));
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/execution identity/u));

    await writeFile(recordPath, recordBytes);
    await rm(bundlePath);
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/missing/u));
    await assert.rejects(opened.publish(owner, scope, input), /already exists/u);
  });
});

it("commits exactly one complete first publication across independent writers", async () => {
  await fixture(async ({ root, archive }) => {
    const contenders = [Buffer.from("first candidate"), Buffer.from("second candidate")];
    const results = await Promise.allSettled(
      contenders.map((bytes) => archive().publish(owner, scope, evidence(bytes))),
    );
    const committed = results.findIndex((result) => result.status === "fulfilled");
    assert.equal(results.filter((result) => result.status === "fulfilled").length, 1);
    const rejected = results.find((result) => result.status === "rejected");
    assert.match(String(rejected?.reason), /already exists/u);
    const reopened = await archive().read(reviewer, scope);
    assert.deepEqual(reopened.artifacts.get(artifactId)?.bytes, contenders[committed]);
    await publishedDirectory(root);
  });
});

it("ignores an interrupted stage and accepts a complete retry", async () => {
  await fixture(async ({ root, archive }) => {
    const interrupted = join(root, ".stage-interrupted");
    await mkdir(interrupted);
    await writeFile(join(interrupted, "record.json"), '{"schemaVersion":1');
    await assert.rejects(archive().read(reviewer, scope), readUnavailable(/missing/u));
    await archive().publish(owner, scope, evidence());
    assert.equal((await archive().read(reviewer, scope)).execution.executionId, scope.executionId);
  });
});

it("bounds publication inputs and both stored reads", async () => {
  await fixture(async ({ root, archive }) => {
    const input = evidence();
    const opened = archive();
    await assert.rejects(
      opened.publish(owner, scope, { ...input, artifacts: Array(65).fill(input.artifacts[0]) }),
      /limit/u,
    );
    const mib = 1024 * 1024;
    await assert.rejects(
      opened.publish(owner, scope, evidence(Buffer.alloc(4 * mib + 1))),
      /limit/u,
    );
    const large = Buffer.alloc(4 * mib);
    await assert.rejects(
      opened.publish(owner, scope, {
        ...input,
        artifacts: [
          artifact(large, "proof:a"),
          artifact(large, "proof:b"),
          artifact(Buffer.alloc(1)),
        ],
      }),
      /limit/u,
    );
    await assert.rejects(
      opened.publish(owner, scope, {
        ...input,
        execution: { ...execution, actual: "x".repeat(mib) },
      }),
      /limit/u,
    );
    assert.deepEqual(await readdir(root), []);
    await opened.publish(owner, scope, input);
    const stored = await publishedDirectory(root);
    await truncate(join(stored, "bundle.json"), 16 * mib + 1);
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/limit/u));
    await truncate(join(stored, "record.json"), mib);
    await assert.rejects(opened.read(reviewer, scope), readUnavailable(/limit/u));
  });
});

it("M14-T05 rejects canaries and unreviewed artifacts before any stage is written", async () => {
  await fixture(async ({ root, archive }) => {
    const input = evidence();
    const opened = archive();
    for (const bytes of [Buffer.from(canary), Buffer.from(canary, "utf16le")]) {
      await assert.rejects(opened.publish(owner, scope, evidence(bytes)), /redaction/u);
    }
    await assert.rejects(
      opened.publish(owner, scope, { ...input, execution: { ...execution, actual: canary } }),
      /redaction/u,
    );
    await assert.rejects(
      opened.publish(owner, scope, {
        ...input,
        artifacts: [{ ...artifact(Buffer.from("clean")), redactionChecked: false }],
      }),
      /redaction/u,
    );
    assert.deepEqual(await readdir(root), []);
  });
});
