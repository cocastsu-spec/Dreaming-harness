import * as Schema from "effect/Schema";
import { NonNegativeInt, PositiveInt, RunId } from "./baseSchemas.ts";
import { SlpId } from "./slp.ts";

export class SlpMemoryError extends Schema.TaggedError<SlpMemoryError>()("SlpMemoryError", {
  code: Schema.Literals([
    "VALIDATION_ERROR",
    "SCOPE_DENIED",
    "NOT_FOUND",
    "VERSION_CONFLICT",
    "IDEMPOTENCY_CONFLICT",
    "DIGEST_MISMATCH",
    "OUTCOME_UNCERTAIN",
    "OPERATION_ABANDONED",
    "BACKEND_UNAVAILABLE",
    "QUERY_LIMIT",
    "STORE_ERROR",
  ]),
}) {}

export const SlpMemoryDigest = Schema.String.check(Schema.isPattern(/^sha256:[a-f0-9]{64}$/));
const Instant = NonNegativeInt;
const Version = PositiveInt;

export const SlpMemoryKind = Schema.Literals([
  "observation",
  "preference",
  "procedure",
  "unverified-claim",
]);
export const SlpMemorySourceRef = Schema.Struct({
  artifactId: SlpId,
  sourceDigest: SlpMemoryDigest,
  producerRunId: Schema.optionalKey(RunId),
  locator: SlpId,
  capturedAt: Instant,
  grantRevision: Version,
});
export type SlpMemorySourceRef = typeof SlpMemorySourceRef.Type;

export const SlpMemoryRecordRef = Schema.Struct({ recordId: SlpId, version: Version });
export type SlpMemoryRecordRef = typeof SlpMemoryRecordRef.Type;

export const SlpMemoryRevision = Schema.Struct({
  ...SlpMemoryRecordRef.fields,
  scopeId: SlpId,
  kind: SlpMemoryKind,
  contentRef: Schema.String,
  contentDigest: SlpMemoryDigest,
  sourceRefs: Schema.Array(SlpMemorySourceRef),
  observedAt: Instant,
  effectiveFrom: Schema.NullOr(Instant),
  effectiveTo: Schema.NullOr(Instant),
  conflictKey: Schema.NullOr(SlpId),
  scopeRevision: Version,
  supersedesVersion: Schema.NullOr(Version),
});
export type SlpMemoryRevision = typeof SlpMemoryRevision.Type;

const target = {
  projectId: SlpId,
  scopeId: SlpId,
};
const mutation = {
  ...target,
  operationKey: SlpId,
  content: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(32768)),
  sourceIds: Schema.Array(SlpId).check(Schema.isMinLength(1), Schema.isMaxLength(16)),
  observedAt: Instant,
  effectiveFrom: Schema.optionalKey(Instant),
  effectiveTo: Schema.optionalKey(Instant),
};
export const SlpMemoryIngest = Schema.Struct({
  ...mutation,
  kind: SlpMemoryKind,
  conflictKey: Schema.optionalKey(SlpId),
});
export const SlpMemoryCorrect = Schema.Struct({
  ...mutation,
  recordId: SlpId,
  expectedVersion: Version,
});
export const SlpMemoryQuery = Schema.Struct({
  ...target,
  asOf: Schema.optionalKey(Instant),
  knownAt: Schema.optionalKey(Instant),
  conflictKey: Schema.optionalKey(SlpId),
});
export const SlpMemoryRead = Schema.Struct({ ...target, recordId: SlpId });
export const SlpMemoryReceipt = Schema.Struct({
  ...SlpMemoryRevision.fields,
  operationId: SlpMemoryDigest,
  acceptedDigest: SlpMemoryDigest,
  recordedAt: Instant,
  manifestRevision: Version,
});
export const SlpMemoryHit = Schema.Struct({
  ...SlpMemoryReceipt.fields,
  content: Schema.String,
  temporalStatus: Schema.Literals(["UNSPECIFIED", "SPECIFIED"]),
});
export const SlpMemoryQueryResult = Schema.Struct({
  hits: Schema.Array(SlpMemoryHit),
  conflicts: Schema.Array(
    Schema.Struct({
      conflictKey: SlpId,
      candidates: Schema.Array(SlpMemoryRecordRef),
    }),
  ),
});
