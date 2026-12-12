import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";

import {
  decodeSlpEvidenceEvaluationRequest,
  decodeSlpEvidenceReadRequest,
  decodeSlpEvidenceReadResponse,
  encodeSlpEvidenceReadResponse,
  SlpEvidenceEvaluationResult,
  SlpEvidenceReadResponse,
} from "./slpEvidence.ts";

const request = {
  schemaVersion: 1,
  projectId: "project:1",
  executionId: "execution:1",
} as const;

const artifact = {
  id: "proof:result",
  digest: "sha256:8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4",
  mediaType: "text/plain; charset=utf-8",
  sizeBytes: 2,
} as const;

const available = {
  schemaVersion: 1,
  status: "available",
  archiveDigest: "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
} as const;

const manifest = {
  ...available,
  kind: "manifest",
  manifest: {
    executionId: request.executionId,
    caseId: "M14-T07",
    requirementIds: ["M14"],
    scope: "D1",
    verdict: "PASS",
    capabilityState: "SUPPORTED",
    expected: "Sealed proof reopens",
    actual: "Verified the exact archived proof",
    artifacts: [artifact],
  },
} as const;

const selectedArtifact = { ...available, kind: "artifact", artifact, contentBase64: "aGk=" } as const;

describe("SLP evidence read contract", () => {
  it("accepts execution and artifact selectors and rejects caller authority", () => {
    const artifactRequest = { ...request, artifactId: artifact.id };
    expect(decodeSlpEvidenceReadRequest(request)).toEqual(request);
    expect(decodeSlpEvidenceReadRequest(artifactRequest)).toEqual(artifactRequest);

    for (const invalid of [
      { ...request, schemaVersion: 2 },
      { ...request, projectId: "" },
      { ...request, executionId: "invalid execution" },
      { ...request, artifactId: null },
      { ...request, environmentId: "environment:other" },
      { ...request, principalId: "reader:other" },
      { ...request, role: "REVIEWER" },
    ]) {
      expect(() => decodeSlpEvidenceReadRequest(invalid)).toThrow();
    }
  });

  it("round-trips manifest metadata and a separately requested artifact", () => {
    for (const wire of [
      manifest,
      selectedArtifact,
      {
        ...selectedArtifact,
        artifact: {
          ...artifact,
          digest: "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
          sizeBytes: 0,
        },
        contentBase64: "",
      },
    ]) {
      expect(encodeSlpEvidenceReadResponse(decodeSlpEvidenceReadResponse(wire))).toEqual(wire);
    }
  });

  it("requires canonical digest syntax and excludes archive internals from manifests", () => {
    for (const invalid of [
      { ...manifest, archiveDigest: available.archiveDigest.slice(7) },
      { ...manifest, archiveDigest: available.archiveDigest.toUpperCase() },
      { ...manifest, archiveDigest: available.archiveDigest + "0" },
      { ...manifest, archiveDigest: available.archiveDigest + "\n" },
      { ...manifest, readers: ["reader:private"] },
      ...[
        { ...artifact, digest: "sha256:invalid" },
        { ...artifact, mediaType: "text/plain\r\nX-Other: value" },
        { ...artifact, path: "blobs/private" },
        { ...artifact, contentBase64: selectedArtifact.contentBase64 },
      ].map((ref) => ({ ...manifest, manifest: { ...manifest.manifest, artifacts: [ref] } })),
    ]) {
      expect(() => decodeSlpEvidenceReadResponse(invalid)).toThrow();
    }
  });

  it("bounds manifest metadata and requires unambiguous artifact refs", () => {
    for (const invalid of [
      { expected: "   " },
      { actual: "é".repeat(140_000) },
      { requirementIds: [] },
      { requirementIds: ["M14", "M14"] },
      { artifacts: [artifact, artifact] },
      {
        artifacts: Array.from({ length: 65 }, (_, index) => ({
          ...artifact,
          id: `proof:${index}`,
        })),
      },
    ]) {
      expect(() =>
        decodeSlpEvidenceReadResponse({
          ...manifest,
          manifest: { ...manifest.manifest, ...invalid },
        }),
      ).toThrow();
    }
  });

  it("requires canonical base64 with an exact byte count and enforces the archive's byte limit", () => {
    for (const invalid of [
      { ...selectedArtifact, contentBase64: "aGk" },
      { ...selectedArtifact, contentBase64: "aGl=" },
      { ...selectedArtifact, artifact: { ...artifact, sizeBytes: 1 }, contentBase64: "AB==" },
      { ...selectedArtifact, artifact: { ...artifact, sizeBytes: 3 } },
    ]) {
      expect(() => decodeSlpEvidenceReadResponse(invalid)).toThrow();
    }

    const decode = Schema.decodeUnknownOption(SlpEvidenceReadResponse);
    const contentPrefix = "AAAA".repeat(1_398_101);
    expect(
      decode({
        ...selectedArtifact,
        artifact: { ...artifact, sizeBytes: 4_194_304 },
        contentBase64: contentPrefix + "AA==",
      })._tag,
    ).toBe("Some");
    expect(
      decode({
        ...selectedArtifact,
        artifact: { ...artifact, sizeBytes: 4_194_305 },
        contentBase64: contentPrefix + "AAA=",
      })._tag,
    ).toBe("None");
  });

  it("serializes unavailable uniformly and rejects attached data", () => {
    const unavailable = { schemaVersion: 1, status: "unavailable" } as const;
    expect(
      JSON.stringify(encodeSlpEvidenceReadResponse(decodeSlpEvidenceReadResponse(unavailable))),
    ).toBe('{"schemaVersion":1,"status":"unavailable"}');

    for (const details of [
      { projectId: request.projectId },
      { executionId: request.executionId },
      { artifactId: artifact.id },
      { archiveDigest: available.archiveDigest },
      { reason: "reader denied" },
      { artifact },
    ]) {
      const invalid = { ...unavailable, ...details };
      expect(() => decodeSlpEvidenceReadResponse(invalid)).toThrow();
      expect(() => encodeSlpEvidenceReadResponse(invalid)).toThrow();
    }
  });
});

describe("SLP evidence evaluation contract", () => {
  const operation = { schemaVersion: 1, projectId: "project:1", operationId: "operation:1" };

  it("accepts only the project and operation selectors", () => {
    expect(decodeSlpEvidenceEvaluationRequest(operation)).toEqual(operation);
    for (const invalid of [
      { ...operation, schemaVersion: 2 },
      { ...operation, projectId: "" },
      { ...operation, operationId: "invalid operation" },
      { ...operation, environmentId: "environment:other" },
      { ...operation, principalId: "controller:other" },
      { ...operation, role: "TEST_CONTROLLER" },
      { ...operation, endpoint: "http://127.0.0.1" },
      { ...operation, verdict: "PASS" },
    ]) {
      expect(() => decodeSlpEvidenceEvaluationRequest(invalid)).toThrow();
    }
  });

  it("returns a sealed execution receipt with a definitive verdict", () => {
    const decode = Schema.decodeUnknownSync(SlpEvidenceEvaluationResult, {
      onExcessProperty: "error",
    });
    const result = {
      schemaVersion: 1,
      executionId: request.executionId,
      archiveDigest: available.archiveDigest,
    };
    for (const verdict of ["PASS", "FAIL"]) {
      expect(decode({ ...result, verdict })).toEqual({ ...result, verdict });
    }
    expect(() => decode({ ...result, verdict: "INCONCLUSIVE" })).toThrow();
    expect(() => decode({ ...result, verdict: "PASS", archiveDigest: "invalid" })).toThrow();
    expect(() => decode({ ...result, verdict: "PASS", path: "archive.zip" })).toThrow();
  });
});
