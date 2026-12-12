import assert from "node:assert/strict";
import { it } from "vite-plus/test";

import type { ServerProviderUsageLimits } from "@t3tools/contracts";
import { normalizeAccountQuota } from "@t3tools/contracts/slpAccounts";
import { projectNativeAccount } from "./AccountQuota.ts";

const observedAt = "2026-12-04T18:00:00.000Z";
const now = Date.parse("2026-12-04T18:04:00.000Z");
const reading: ServerProviderUsageLimits = {
  checkedAt: observedAt,
  windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 70 }],
};

it("reports source time and remaining percentage from the provider's used percentage", () => {
  const quota = normalizeAccountQuota(reading, now);
  assert.equal(quota.observedAt, observedAt);
  assert.equal(quota.ageMs, 240_000);
  assert.equal(quota.state, "fresh");
  assert.equal(quota.windows[0]?.usedPercent, 70);
  assert.equal(quota.windows[0]?.remainingPercent, 30);
});

it("keeps the original observed time and remaining percentage when the source fails", () => {
  const quota = normalizeAccountQuota(reading, now, true);
  assert.equal(quota.state, "stale");
  assert.equal(quota.issue, "source-error");
  assert.equal(quota.observedAt, observedAt);
  assert.equal(quota.windows[0]?.remainingPercent, 30);
  assert.equal(normalizeAccountQuota(reading, now + 900_000).ageMs, 1_140_000);
  assert.equal(normalizeAccountQuota(reading, now + 900_000).state, "stale");
});

it("reports missing, unsupported or invalid observations without inventing quota", () => {
  for (const source of [
    undefined,
    { ...reading, unavailable: { reason: "unsupported" as const } },
    {
      ...reading,
      windows: [{ ...reading.windows[0]!, usedPercent: Number.NaN }],
    },
  ]) {
    const quota = normalizeAccountQuota(source, now);
    assert.equal(quota.state, "unknown");
    assert.equal(quota.observedAt, null);
    assert.deepEqual(quota.windows, []);
  }
});

it("marks a passed reset as awaiting a new observation without refilling the window", () => {
  const quota = normalizeAccountQuota(
    {
      ...reading,
      windows: [{ ...reading.windows[0]!, usedPercent: 100, resetsAt: "2026-12-04T18:02:00.000Z" }],
    },
    now,
  );
  assert.equal(quota.windows[0]?.resetElapsed, true);
  assert.equal(quota.windows[0]?.remainingPercent, 0);
});

it("preserves a zero spend cap without creating a percentage", () => {
  const quota = normalizeAccountQuota(
    { checkedAt: observedAt, windows: [], zeroSpendCap: true },
    now,
  );
  assert.equal(quota.zeroSpendCap, true);
  assert.equal(quota.observedAt, observedAt);
  assert.deepEqual(quota.windows, []);
});

it("keeps valid windows but marks an incomplete source reading stale", () => {
  const quota = normalizeAccountQuota(
    {
      ...reading,
      windows: [
        ...reading.windows,
        { id: "other", label: "Other", kind: "other", usedPercent: -1 },
      ],
    },
    now,
  );
  assert.equal(quota.state, "stale");
  assert.equal(quota.issue, "source-error");
  assert.deepEqual(
    quota.windows.map((window) => window.id),
    ["weekly"],
  );
});

it("keeps provider instance and environment scope and omits private identity metadata", () => {
  const account = projectNativeAccount(
    "env-work",
    {
      instanceId: "codex-work",
      driver: "codex",
      enabled: true,
      installed: true,
      status: "ready",
      auth: { status: "authenticated", email: "fixture@example.invalid" },
      checkedAt: observedAt,
      models: [{ slug: "model-a" }],
      usageLimits: reading,
    },
    now,
  );
  assert.equal(account.providerInstanceId, "codex-work");
  assert.equal(account.environmentId, "env-work");
  assert.equal(account.authCheckedAt, observedAt);
  assert.deepEqual(account.models, ["model-a"]);
  assert.doesNotMatch(JSON.stringify(account), /fixture@example\.invalid/);
});
