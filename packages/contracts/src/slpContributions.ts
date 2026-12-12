import * as Schema from "effect/Schema";

import { ThreadId } from "./baseSchemas.ts";

const contributionId = Schema.String.check(Schema.isPattern(/^[a-z][a-z0-9-]{0,63}$/));
const operationKey = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9:_-]{1,100}$/));

export const SlpContributionAction = Schema.Literals(["enable", "disable", "remove", "upgrade", "rollback"]);
export type SlpContributionAction = typeof SlpContributionAction.Type;

export const SlpContributionRequest = Schema.Struct({
  id: contributionId,
  key: operationKey,
  action: SlpContributionAction,
});
export type SlpContributionRequest = typeof SlpContributionRequest.Type;

export const SlpContributionOutcome = Schema.Literals([
  "APPLIED",
  "NO_CHANGE",
  "UNKNOWN_CONTRIBUTION",
  "MISSING_DEPENDENCY",
  "DEPENDENT_ACTIVE",
  "BACKEND_UNAVAILABLE",
  "ROLLBACK_DATA_WRITTEN",
  "INVOCATION_UNCERTAIN",
  "OPERATION_CONFLICT",
  "INTERRUPTED",
]);
export type SlpContributionOutcome = typeof SlpContributionOutcome.Type;

export const SlpContributionSnapshot = Schema.Struct({
  id: contributionId,
  label: Schema.String,
  owner: Schema.String,
  state: Schema.Literals(["DISABLED", "BLOCKED", "READY", "DRAINING", "DEGRADED", "REMOVED"]),
  reason: Schema.NullOr(SlpContributionOutcome),
  dependencies: Schema.Array(contributionId),
  activeVersion: Schema.NullOr(Schema.Number),
  packagedVersion: Schema.Number,
  rollbackVersion: Schema.NullOr(Schema.Number),
  migration: Schema.Literals(["IDLE", "PREPARING", "INTERRUPTED"]),
  sourceDigest: Schema.String,
  grantFence: Schema.Number,
  tools: Schema.Array(Schema.Struct({ id: Schema.String, name: Schema.String })),
});
export type SlpContributionSnapshot = typeof SlpContributionSnapshot.Type;

export const SlpContributionsSnapshot = Schema.Array(SlpContributionSnapshot);

export const SlpContributionReceipt = Schema.Struct({
  key: operationKey,
  outcome: SlpContributionOutcome,
  module: Schema.NullOr(SlpContributionSnapshot),
});
export type SlpContributionReceipt = typeof SlpContributionReceipt.Type;

export const SlpContributionToolGrant = Schema.Struct({
  threadId: ThreadId,
  toolId: Schema.String.check(Schema.isPattern(/^sha256:[a-f0-9]{64}$/)),
  enabled: Schema.Boolean,
});
export type SlpContributionToolGrant = typeof SlpContributionToolGrant.Type;

export const SlpContributionToolGrantResult = Schema.Struct({
  status: Schema.Literals(["APPLIED", "DENIED"]),
});
