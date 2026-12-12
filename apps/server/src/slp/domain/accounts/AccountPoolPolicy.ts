import { ACCOUNT_QUOTA_MAX_AGE_MS } from "@t3tools/contracts/slpAccounts";
import { codexUsageWindowApplies } from "@t3tools/shared/codexUsageWindow";

import type { NativeAccountObservation } from "./AccountQuota.ts";

interface PoolScope {
  readonly projectId: string;
  readonly environmentId: string;
}

export interface AccountPoolPolicy {
  readonly scope: PoolScope;
  readonly revision: number;
  readonly orderedIds: readonly string[];
  readonly excludedIds: readonly string[];
  readonly allowedModels: readonly string[];
  readonly maxConcurrent: number;
}

interface PoolRequest {
  readonly scope: PoolScope;
  readonly expectedRevision: number;
  readonly model: string;
}

type AccountWaitReason =
  | "excluded"
  | "unavailable"
  | "auth-unverified"
  | "model-unavailable"
  | "quota-unknown"
  | "quota-stale"
  | "quota-exhausted";

type PoolDecision =
  | {
      readonly kind: "eligible";
      readonly accountId: string;
      readonly policyRevision: number;
      readonly maxConcurrent: number;
    }
  | {
      readonly kind: "waiting";
      readonly reason:
        | "scope-mismatch"
        | "invalid-policy"
        | "policy-changed"
        | "model-not-allowed"
        | "no-eligible-account";
      readonly accounts: readonly {
        readonly accountId: string;
        readonly reason: AccountWaitReason;
      }[];
    };

function reachedObservationLimit(checkedAt: string, now: number): boolean {
  const age = now - Date.parse(checkedAt);
  return !Number.isFinite(age) || age < 0 || age >= ACCOUNT_QUOTA_MAX_AGE_MS;
}

function accountWaitReason(
  account: NativeAccountObservation | undefined,
  model: string,
  now: number,
): AccountWaitReason | null {
  if (!account?.available) return "unavailable";
  if (account.authStatus !== "authenticated" || reachedObservationLimit(account.authCheckedAt, now))
    return "auth-unverified";
  if (!account.models.includes(model)) return "model-unavailable";
  const quota = account.quota;
  const modelProvider = model.split("/", 1)[0] ?? "";
  const windows = quota.windows.filter(
    (window) =>
      (window.modelIds === undefined || window.modelIds.includes(model)) &&
      (window.providerIds === undefined || window.providerIds.includes(modelProvider)) &&
      (account.driver !== "codex" || codexUsageWindowApplies(window.id, quota.windows)),
  );
  if (quota.observedAt === null) return "quota-unknown";
  if (
    quota.state === "stale" ||
    reachedObservationLimit(quota.observedAt, now) ||
    windows.some((window) => window.resetsAt !== undefined && Date.parse(window.resetsAt) <= now)
  )
    return "quota-stale";
  if (quota.zeroSpendCap || windows.some((window) => window.remainingPercent === 0))
    return "quota-exhausted";
  return windows.length === 0 ? "quota-unknown" : null;
}

export function selectEligibleAccount(
  policy: AccountPoolPolicy,
  request: PoolRequest,
  observations: readonly NativeAccountObservation[],
  now: number,
): PoolDecision {
  if (
    !policy.scope.projectId ||
    !policy.scope.environmentId ||
    policy.scope.projectId !== request.scope.projectId ||
    policy.scope.environmentId !== request.scope.environmentId
  ) {
    return { kind: "waiting", reason: "scope-mismatch", accounts: [] };
  }
  if (
    !Number.isSafeInteger(policy.revision) ||
    policy.revision < 0 ||
    !Number.isSafeInteger(policy.maxConcurrent) ||
    policy.maxConcurrent < 1
  ) {
    return { kind: "waiting", reason: "invalid-policy", accounts: [] };
  }
  if (policy.revision !== request.expectedRevision)
    return { kind: "waiting", reason: "policy-changed", accounts: [] };
  if (!policy.allowedModels.includes(request.model))
    return { kind: "waiting", reason: "model-not-allowed", accounts: [] };

  const accounts: { accountId: string; reason: AccountWaitReason }[] = [];
  const excluded = new Set(policy.excludedIds);
  for (const accountId of new Set(policy.orderedIds)) {
    const matching = observations.filter(
      (account) =>
        account.providerInstanceId === accountId &&
        account.environmentId === request.scope.environmentId,
    );
    const reason = excluded.has(accountId)
      ? "excluded"
      : accountWaitReason(matching.length === 1 ? matching[0] : undefined, request.model, now);
    if (reason === null) {
      return {
        kind: "eligible",
        accountId,
        policyRevision: policy.revision,
        maxConcurrent: policy.maxConcurrent,
      };
    }
    accounts.push({ accountId, reason });
  }
  return { kind: "waiting", reason: "no-eligible-account", accounts };
}
