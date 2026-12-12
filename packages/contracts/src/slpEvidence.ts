import * as Schema from "effect/Schema";

import { NonNegativeInt } from "./baseSchemas.ts";
import { SlpId } from "./slp.ts";

const schemaVersion = Schema.Literal(1);
const strict = { onExcessProperty: "error" } as const;

// These artifact limits match the W02C archive. The manifest has its own JSON wire budget.
const maxArtifactCount = 64;
const maxArtifactBytes = 4 * 1024 * 1024;
const maxManifestBytes = 256 * 1024;
const utf8 = new TextEncoder();

export const SlpEvidenceReadRequest = Schema.Struct({
  schemaVersion,
  projectId: SlpId,
  executionId: SlpId,
  artifactId: Schema.optionalKey(SlpId),
});
export type SlpEvidenceReadRequest = typeof SlpEvidenceReadRequest.Type;

export const decodeSlpEvidenceReadRequest = Schema.decodeUnknownSync(SlpEvidenceReadRequest, strict);

const Digest = Schema.String.check(Schema.isPattern(/^sha256:[0-9a-f]{64}$/u));
export const SlpEvidenceEvaluationRequest = Schema.Struct({
  schemaVersion,
  projectId: SlpId,
  operationId: SlpId,
});
export type SlpEvidenceEvaluationRequest = typeof SlpEvidenceEvaluationRequest.Type;

export const decodeSlpEvidenceEvaluationRequest = Schema.decodeUnknownSync(
  SlpEvidenceEvaluationRequest,
  strict,
);

export const SlpEvidenceEvaluationResult = Schema.Struct({
  schemaVersion,
  executionId: SlpId,
  archiveDigest: Digest,
  verdict: Schema.Literals(["PASS", "FAIL"]),
});
export type SlpEvidenceEvaluationResult = typeof SlpEvidenceEvaluationResult.Type;

const MediaType = Schema.String.check(
  Schema.isMaxLength(256),
  Schema.isPattern(
    /^[A-Za-z0-9][A-Za-z0-9!#$&^_.+-]*\/[A-Za-z0-9][A-Za-z0-9!#$&^_.+-]*(?:;[ -~]*)?$/u,
  ),
);
const Description = Schema.String.check(
  Schema.isMaxLength(maxManifestBytes),
  Schema.makeFilter((value) => value.trim().length > 0 || "Expected a non-blank description"),
);

const ArtifactRef = Schema.Struct({
  id: SlpId,
  digest: Digest,
  mediaType: MediaType,
  sizeBytes: NonNegativeInt.check(Schema.isLessThanOrEqualTo(maxArtifactBytes)),
});

const Manifest = Schema.Struct({
  executionId: SlpId,
  caseId: SlpId,
  requirementIds: Schema.NonEmptyArray(SlpId).check(Schema.isMaxLength(16_384)),
  scope: Schema.Literals(["D1", "FULL", "DOCUMENT_ONLY"]),
  verdict: Schema.Literals(["PASS", "FAIL", "BLOCKED", "NOT_RUN"]),
  capabilityState: Schema.Literals(["SUPPORTED", "UNSUPPORTED", "UNKNOWN", "DEGRADED"]),
  expected: Description,
  actual: Schema.NullOr(Description),
  artifacts: Schema.Array(ArtifactRef).check(Schema.isMaxLength(maxArtifactCount)),
}).check(
  Schema.makeFilter(({ artifacts, requirementIds }) => {
    if (new Set(requirementIds).size !== requirementIds.length) {
      return "Evidence requirements must have unique IDs";
    }
    return (
      new Set(artifacts.map(({ id }) => id)).size === artifacts.length ||
      "Evidence artifacts must have unique IDs"
    );
  }),
  Schema.makeFilter((manifest) => {
    const json = JSON.stringify(manifest);
    return (
      (json.length <= maxManifestBytes && utf8.encode(json).byteLength <= maxManifestBytes) ||
      "Evidence manifest exceeds the wire budget"
    );
  }),
);

const available = {
  schemaVersion,
  status: Schema.Literal("available"),
  archiveDigest: Digest,
};

const AvailableArtifact = Schema.Struct({
  ...available,
  kind: Schema.Literal("artifact"),
  artifact: ArtifactRef,
  contentBase64: Schema.String.check(
    Schema.isMaxLength(Math.ceil(maxArtifactBytes / 3) * 4),
    Schema.isBase64(),
  ),
}).check(
  Schema.makeFilter(({ artifact, contentBase64 }) => {
    const tail = contentBase64.slice(-4);
    const padding = tail.endsWith("==") ? 2 : tail.endsWith("=") ? 1 : 0;

    // Canonical base64 zeros the unused bits of the last sextet.
    if (
      (padding === 2 && !/[AQgw]==$/u.test(tail)) ||
      (padding === 1 && !/[AEIMQUYcgkosw048]=$/u.test(tail))
    ) {
      return "Expected canonical base64 padding bits";
    }
    return (
      (contentBase64.length / 4) * 3 - padding === artifact.sizeBytes ||
      "Artifact size does not match its base64 content"
    );
  }),
);

// Available data is projected after the server verifies the archive and its reader policy.
export const SlpEvidenceReadResponse = Schema.Union([
  Schema.Struct({ ...available, kind: Schema.Literal("manifest"), manifest: Manifest }),
  AvailableArtifact,
  Schema.Struct({ schemaVersion, status: Schema.Literal("unavailable") }),
]);
export type SlpEvidenceReadResponse = typeof SlpEvidenceReadResponse.Type;

export const decodeSlpEvidenceReadResponse = Schema.decodeUnknownSync(SlpEvidenceReadResponse, strict);
export const encodeSlpEvidenceReadResponse = Schema.encodeSync(SlpEvidenceReadResponse, strict);
