// @effect-diagnostics nodeBuiltinImport:off -- Exercises the real archive and verifies digests independently.
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it } from "vite-plus/test";
import * as Effect from "effect/Effect";
import * as RpcGroup from "effect/rpc/RpcGroup";
import * as RpcTest from "effect/rpc/RpcTest";
import {
  AuthEvidenceReadScope,
  AuthOrchestrationReadScope,
  AuthSessionId,
  WS_METHODS,
  WsRpcGroup,
  WsSlpReadEvidenceRpc,
} from "@t3tools/contracts";

import type { AuthenticatedSession } from "../../auth/EnvironmentAuth.ts";
import { createEvidenceArchive } from "./EvidenceArchive.ts";
import type { ExecutionDetails } from "./EvidenceBundle.ts";
import { makeSlpEvidenceReader } from "./SlpEvidenceReader.ts";

const group = RpcGroup.make(WsSlpReadEvidenceRpc);
const scope = {
  environmentId: "environment:fixture",
  projectId: "project:fixture",
  executionId: "execution:fixture",
};
const request = { schemaVersion: 1, projectId: scope.projectId, executionId: scope.executionId };
const unavailable = { schemaVersion: 1, status: "unavailable" };
const owner = { principalId: "controller:fixture", role: "TEST_CONTROLLER" } as const;
const readerKey = Buffer.alloc(32, 1).toString("base64url");
const otherKey = Buffer.alloc(32, 2).toString("base64url");
const grantEntries = [readerKey, otherKey].map((proofKeyThumbprint) => ({
  projectId: scope.projectId,
  proofKeyThumbprint,
}));
const session: AuthenticatedSession = {
  sessionId: AuthSessionId.make("session:fixture"),
  method: "dpop-access-token",
  subject: "one-time-token",
  scopes: [AuthOrchestrationReadScope, AuthEvidenceReadScope],
  proofKeyThumbprint: readerKey,
};

const digest = (bytes: Uint8Array) => `sha256:${createHash("sha256").update(bytes).digest("hex")}`;

it("uses the registered RPC to read the sealed manifest and artifact for the enrolled proof key", async () => {
  expect(WsRpcGroup.requests.get(WS_METHODS.slpReadEvidence)).toBe(WsSlpReadEvidenceRpc);
  const secretsDir = await mkdtemp(join(tmpdir(), "slp-evidence-reader-"));
  try {
    const root = join(secretsDir, "slp-evidence");
    await mkdir(root, { mode: 0o700 });
    const source = join(secretsDir, "removed-source.txt");
    const bytes = Buffer.from("Two observed target effects\n");
    await writeFile(source, bytes);
    const artifactId = "proof:fixture";
    const details: ExecutionDetails = {
      schemaVersion: 1,
      executionId: scope.executionId,
      caseId: "M14-T07",
      requirementIds: ["M14-R01", "M14-R06"],
      scope: "D1",
      verdict: "FAIL",
      capabilityState: "SUPPORTED",
      candidateCommit: "a".repeat(40),
      packageDigest: null,
      specDigest: digest(Buffer.from("spec")),
      fixtureDigest: digest(Buffer.from("fixture")),
      oracleVersion: "fixture:1",
      environment: {
        os: "windows",
        architecture: "x64",
        hostAlias: "host:fixture",
        backend: "WORKTREE",
        backendVersion: "1",
        imageDigest: null,
        runtimeVersions: [],
        toolchainManifestDigest: digest(Buffer.from("tools")),
        permissionManifestDigest: digest(Buffer.from("permissions")),
      },
      resourceLeaseId: "fixture:lease",
      dependencyModes: [{ dependency: "target", mode: "LOCAL_FIXTURE", version: "1" }],
      actions: [{ argv: ["fixture"], cwd: "private-source-directory", exitCode: 1 }],
      expected: "One effect",
      actual: "Two effects",
      independentOracle: "Private oracle description",
      startedAt: "2026-12-04T18:25:00Z",
      endedAt: "2026-12-04T18:25:01Z",
      blocker: null,
      limitations: [],
    };
    const producerPrincipal = `slp:principal:${createHash("sha256").update(JSON.stringify(["proof-key", readerKey])).digest("hex")}`;
    const archive = createEvidenceArchive({
      privateRoot: root,
      canaries: ["synthetic-d1-secret-canary"],
      hasProjectAccess: (principalId) => principalId === owner.principalId,
    });
    const { digest: archiveDigest } = await archive.publish(owner, scope, {
      readers: [producerPrincipal],
      execution: details,
      artifacts: [
        {
          id: artifactId,
          digest: digest(bytes),
          mediaType: "text/plain",
          producer: "private:producer",
          redactionChecked: true,
          bytes: await readFile(source),
        },
      ],
    });
    await rm(source);
    const entries = await readdir(root);
    expect(entries).toHaveLength(1);
    const [entry] = entries;
    if (entry === undefined) throw new Error("Missing published archive");
    const bundlePath = join(root, entry, "bundle.json");
    expect(archiveDigest).toBe(digest(await readFile(bundlePath)));

    let activeProject = true;
    const options = {
      secretsDir,
      environmentId: scope.environmentId,
      readersJson: JSON.stringify(grantEntries),
      isActiveProject: (projectId: string) =>
        Effect.succeed(activeProject && projectId === scope.projectId),
    };
    const call = (connection: AuthenticatedSession, input: unknown, deps = options) => {
      const read = makeSlpEvidenceReader(deps);
      return Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const client = yield* RpcTest.makeClient(group).pipe(
              Effect.provide(
                group.toLayerHandler(WS_METHODS.slpReadEvidence, (input) => read(connection, input)),
              ),
            );
            return yield* client[WS_METHODS.slpReadEvidence](input);
          }),
        ),
      );
    };
    const artifactRef = {
      id: artifactId,
      mediaType: "text/plain",
      digest: digest(bytes),
      sizeBytes: bytes.byteLength,
    };
    expect(await call(session, request)).toEqual({
      schemaVersion: 1,
      status: "available",
      kind: "manifest",
      archiveDigest,
      manifest: {
        executionId: scope.executionId,
        caseId: details.caseId,
        requirementIds: details.requirementIds,
        scope: details.scope,
        verdict: details.verdict,
        capabilityState: details.capabilityState,
        expected: details.expected,
        actual: details.actual,
        artifacts: [artifactRef],
      },
    });
    const byteRequest = { ...request, artifactId };
    const reconnected = { ...session, sessionId: AuthSessionId.make("session:renewed") };
    const byteReply = await call(reconnected, byteRequest);
    expect(byteReply).toEqual({
      schemaVersion: 1,
      status: "available",
      kind: "artifact",
      archiveDigest,
      artifact: artifactRef,
      contentBase64: bytes.toString("base64"),
    });
    if (byteReply.status !== "available" || byteReply.kind !== "artifact") {
      throw new Error("Missing artifact");
    }
    expect(digest(Buffer.from(byteReply.contentBase64, "base64"))).toBe(byteReply.artifact.digest);

    const { proofKeyThumbprint: _proof, ...unbound } = session;
    const malformedEnrollment = JSON.stringify([
      ...grantEntries,
      { projectId: scope.projectId, proofKeyThumbprint: "invalid-thumbprint" },
    ]);
    for (const input of [request, byteRequest]) {
      expect(await call({ ...session, scopes: [AuthOrchestrationReadScope] }, input)).toEqual(
        unavailable,
      );
      expect(await call({ ...session, proofKeyThumbprint: otherKey }, input)).toEqual(unavailable);
      expect(await call(unbound, input)).toEqual(unavailable);
      expect(await call({ ...session, method: "bearer-access-token" }, input)).toEqual(unavailable);
      expect(await Effect.runPromise(makeSlpEvidenceReader(options)(undefined, input))).toEqual(
        unavailable,
      );
      expect(await call(session, { ...input, projectId: "project:other" })).toEqual(unavailable);
      expect(await call(session, { ...input, executionId: "execution:missing" })).toEqual(unavailable);
      expect(await call(session, { ...input, environmentId: scope.environmentId })).toEqual(unavailable);
      expect(await call(session, { ...input, principalId: producerPrincipal })).toEqual(unavailable);
      expect(await call(session, input, { ...options, environmentId: "environment:other" })).toEqual(
        unavailable,
      );
      expect(await call(session, input, { ...options, readersJson: "[]" })).toEqual(unavailable);
      expect(await call(session, input, { ...options, readersJson: malformedEnrollment })).toEqual(
        unavailable,
      );
    }
    expect(await call(session, { ...byteRequest, artifactId: "proof:missing" })).toEqual(unavailable);
    activeProject = false;
    expect(await call(session, byteRequest)).toEqual(unavailable);
    activeProject = true;
    await writeFile(bundlePath, "tampered archive");
    expect(await call(session, request)).toEqual(unavailable);
    expect(await call(session, byteRequest)).toEqual(unavailable);
    await rm(bundlePath);
    expect(await call(session, request)).toEqual(unavailable);
    expect(await call(session, byteRequest)).toEqual(unavailable);
  } finally {
    await rm(secretsDir, { recursive: true, force: true });
  }
});
