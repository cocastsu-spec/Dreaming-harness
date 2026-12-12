import assert from "node:assert/strict";
import { it } from "vite-plus/test";

import type { ServerProviderUsageLimits } from "@t3tools/contracts";
import { projectNativeAccount } from "./AccountQuota.ts";
import { selectEligibleAccount, type AccountPoolPolicy } from "./AccountPoolPolicy.ts";

const checkedAt = "2026-12-04T18:00:00.000Z";
const now = Date.parse("2026-12-04T18:04:00.000Z");
const policy: AccountPoolPolicy = {
  scope: { projectId: "project-a", environmentId: "env-a" },
  revision: 7,
  orderedIds: ["account-a", "account-b", "account-c"],
  excludedIds: ["account-c"],
  allowedModels: ["model-a"],
  maxConcurrent: 1,
};
const request = { scope: policy.scope, expectedRevision: 7, model: "model-a" };
const quota = (usedPercent: number, resetsAt?: string): ServerProviderUsageLimits => ({
  checkedAt,
  windows: [
    {
      id: "weekly",
      kind: "weekly",
      label: "Weekly",
      usedPercent,
      ...(resetsAt ? { resetsAt } : {}),
    },
  ],
});
function account(id: string, usageLimits?: ServerProviderUsageLimits, environmentId = "env-a") {
  return projectNativeAccount(
    environmentId,
    {
      instanceId: id,
      driver: "codex",
      enabled: true,
      installed: true,
      status: "ready",
      auth: { status: "authenticated" },
      checkedAt,
      models: [{ slug: "model-a" }],
      usageLimits,
    },
    now,
  );
}

it("uses explicit priority, skips exhausted and excluded accounts, and returns policy only", () => {
  const result = selectEligibleAccount(
    policy,
    request,
    [
      account("account-c", quota(1)),
      account("account-b", quota(70)),
      account("account-a", quota(100)),
    ],
    now,
  );
  assert.deepEqual(result, {
    kind: "eligible",
    accountId: "account-b",
    policyRevision: 7,
    maxConcurrent: 1,
  });
});

it("waits for a fresh observation after reset and never enables an excluded account", () => {
  const before = selectEligibleAccount(
    policy,
    request,
    [
      account("account-a", quota(100, "2026-12-04T18:01:00.000Z")),
      account("account-b"),
      account("account-c", quota(0)),
    ],
    now,
  );
  assert.deepEqual(before, {
    kind: "waiting",
    reason: "no-eligible-account",
    accounts: [
      { accountId: "account-a", reason: "quota-stale" },
      { accountId: "account-b", reason: "quota-unknown" },
      { accountId: "account-c", reason: "excluded" },
    ],
  });
  const after = selectEligibleAccount(
    policy,
    request,
    [
      account("account-a", {
        ...quota(10),
        checkedAt: "2026-12-04T18:03:00.000Z",
      }),
    ],
    now,
  );
  assert.equal(after.kind, "eligible");
});

it("rejects stale policy revisions, foreign scope and unsupported models", () => {
  const accounts = [account("account-a", quota(10))];
  assert.deepEqual(
    selectEligibleAccount(policy, { ...request, expectedRevision: 6 }, accounts, now),
    {
      kind: "waiting",
      reason: "policy-changed",
      accounts: [],
    },
  );
  assert.deepEqual(
    selectEligibleAccount(
      policy,
      {
        ...request,
        scope: { ...request.scope, projectId: "foreign" },
      },
      accounts,
      now,
    ),
    { kind: "waiting", reason: "scope-mismatch", accounts: [] },
  );
  assert.deepEqual(selectEligibleAccount(policy, { ...request, model: "model-b" }, accounts, now), {
    kind: "waiting",
    reason: "model-not-allowed",
    accounts: [],
  });
  const crossEnvironment = selectEligibleAccount(
    policy,
    request,
    [account("account-a", quota(10), "env-other")],
    now,
  );
  assert.equal(crossEnvironment.kind, "waiting");
});

it("does not use stale observations or model-specific windows from another model", () => {
  const stale = selectEligibleAccount(
    policy,
    request,
    [account("account-a", quota(10))],
    now + 900_000,
  );
  assert.equal(stale.kind, "waiting");
  const anotherModel = account("account-a", {
    ...quota(10),
    windows: [{ ...quota(10).windows[0]!, modelIds: ["model-b"] }],
  });
  assert.equal(selectEligibleAccount(policy, request, [anotherModel], now).kind, "waiting");
});

it("does not use a positive session window when the same source reports a zero spend cap", () => {
  const result = selectEligibleAccount(
    policy,
    request,
    [account("account-a", { ...quota(10), zeroSpendCap: true })],
    now,
  );
  assert.equal(result.kind, "waiting");
});

it("does not treat a window for another backend as evidence for the requested model", () => {
  const otherBackend = account("account-a", {
    ...quota(10),
    windows: [{ ...quota(10).windows[0]!, providerIds: ["other"] }],
  });
  assert.equal(selectEligibleAccount(policy, request, [otherBackend], now).kind, "waiting");
});

it("allows Codex seat quota to be used before exhausted individual credits", () => {
  const plan = quota(20).windows[0]!;
  const individual = { ...plan, id: "individual", usedPercent: 100 };
  const evaluate = (windows: ServerProviderUsageLimits["windows"]) =>
    selectEligibleAccount(policy, request, [account("account-a", { checkedAt, windows })], now);

  assert.equal(evaluate([{ ...plan, id: "primary" }, individual]).kind, "eligible");
  assert.equal(evaluate([{ ...plan, id: "secondary" }, individual]).kind, "eligible");
  assert.equal(evaluate([individual]).kind, "waiting");
  assert.equal(
    evaluate([{ ...plan, id: "primary", usedPercent: 100 }, individual]).kind,
    "waiting",
  );
});

it("does not apply the Codex seat credit rule to another provider", () => {
  const plan = quota(20).windows[0]!;
  const windows = [
    { ...plan, id: "primary" },
    { ...plan, id: "individual", usedPercent: 100 },
  ];
  const observation = account("account-a", { checkedAt, windows });
  assert.equal(
    selectEligibleAccount(policy, request, [{ ...observation, driver: "claudeAgent" }], now).kind,
    "waiting",
  );
});
