import assert from "node:assert/strict";
import { it } from "vite-plus/test";

import {
  activateLease,
  canUseLease,
  fenceLease,
  initialAssignmentPreparationPhase,
  orderAdmissionQueue,
  planResourceAdmission,
  releaseLease,
  renewLease,
  startProvisioning,
  type AllocationReadback,
  type DrainEvidence,
  type HostBudget,
  type ResourceAuthority,
  type ResourceLease,
  type ResourceRequest,
} from "./ResourceAdmission.ts";

const now = 1_000;
const digest = "sha256:" + "a".repeat(64);
const compute = { cpuUnits: 2, ramMiB: 256, diskMiB: 32, pids: 4, gpuSlots: 0 };
const authority: ResourceAuthority = {
  principal: "project:p/assignment:engineer",
  hostEpoch: 2,
  jobGeneration: 5,
  authorityRevision: 12,
};
const budget: HostBudget = {
  hostId: "host:fixture",
  hostEpoch: 2,
  capacity: { cpuUnits: 5, ramMiB: 1024, diskMiB: 120, pids: 16, gpuSlots: 0 },
  reservedForUser: { cpuUnits: 1, ramMiB: 512, diskMiB: 20, pids: 2, gpuSlots: 0 },
  maxBackgroundLeases: 1,
  observedAt: 990,
  validUntil: 5_000,
  leaseDurationMs: 100,
  probes: [
    {
      profile: "CONTAINER",
      digest,
      capabilities: ["filesystem", "network", "credentials"],
      enforceableLimits: ["cpuUnits", "ramMiB", "pids"],
    },
  ],
};

const request = (name: string, extras: Partial<ResourceRequest> = {}): ResourceRequest => ({
  jobId: "job:" + name,
  missionId: "mission:fixture",
  taskId: "task:" + name,
  attemptId: "attempt:1",
  phase: "PURE",
  baseCommit: "b".repeat(40),
  candidateDigest: digest,
  jobGeneration: authority.jobGeneration,
  authorityRevision: authority.authorityRevision,
  operationKey: "request:" + name,
  deadline: 2_000,
  priority: "normal",
  requirements: {
    profile: "CONTAINER",
    capabilities: ["filesystem"],
    capacity: compute,
    resourceKeys: ["workspace:" + name, "browser:" + name],
  },
  ...extras,
});

const reserve = (
  job: ResourceRequest,
  existing: readonly ResourceLease[] = [],
  host = budget,
  current = authority,
  at = now,
) =>
  planResourceAdmission({
    request: job,
    authority: { ...current, hostEpoch: host.hostEpoch },
    now: at,
    host,
    leases: existing,
    leaseId: "lease:" + job.jobId,
    allocationId: "allocation:" + job.jobId,
  });

const reserved = (decision: ReturnType<typeof reserve>): ResourceLease => {
  assert.equal(decision.state, "RESERVED");
  if (decision.state !== "RESERVED") throw new Error("expected a reservation");
  return decision.lease;
};

const handle = (lease: ResourceLease) => ({
  leaseId: lease.id,
  allocationId: lease.allocationId,
  hostEpoch: lease.hostEpoch,
  fencingToken: lease.fencingToken,
});

const readback = (lease: ResourceLease): AllocationReadback => ({
  ...handle(lease),
  profile: "CONTAINER",
  enforcementProbeDigest: digest,
  manifestDigest: digest,
  effectiveCapabilities: ["filesystem"],
  effectiveLimits: { cpuUnits: 2, ramMiB: 256, pids: 4 },
});

const activated = (provisioning: ResourceLease, lease: ResourceLease): ResourceLease => {
  const result = activateLease(provisioning, authority, readback(lease), now);
  assert.equal(result.state, "ACTIVE");
  if (result.state !== "ACTIVE") throw new Error("expected an active lease");
  return result.lease;
};

const drain = (lease: ResourceLease): DrainEvidence => ({
  ...handle(lease),
  digest,
  provisioningFenced: true,
  processesStopped: true,
  inputFenced: true,
  artifactsRetained: true,
});

it("M15-T02 reserves the complete bundle and charges the user headroom", () => {
  const first = reserved(reserve(request("a")));
  const second = reserved(reserve(request("b"), [first]));
  assert.equal(first.capacity.cpuUnits + second.capacity.cpuUnits, 4);
  assert.deepEqual(reserve(request("c"), [first, second]), {
    state: "QUEUED",
    reason: "RESOURCE_UNAVAILABLE",
  });
  assert.equal(reserve(request("b"), [first, second]).state, "REPLAYED");
  assert.equal(first.resourceKeys.includes("workspace:a"), true);
  assert.equal(first.resourceKeys.includes("workspace:c"), false);
});

it("M15-T02 serializes a shared desktop key and overlapping inclusive port bundles", () => {
  const a = request("a");
  const first = reserved(
    reserve({
      ...a,
      requirements: { ...a.requirements, resourceKeys: ["desktop:guest"], portRange: [5431, 5432] },
    }),
  );
  const b = request("b");
  for (const requirements of [
    { ...b.requirements, resourceKeys: ["desktop:guest"] },
    { ...b.requirements, portRange: [5432, 5433] as const },
  ]) {
    assert.deepEqual(reserve({ ...b, requirements }, [first]), {
      state: "QUEUED",
      reason: "RESOURCE_UNAVAILABLE",
    });
  }
  assert.equal(
    reserve(
      {
        ...b,
        requirements: { ...b.requirements, portRange: [5433, 5434] },
      },
      [first],
    ).state,
    "RESERVED",
  );
});

it("M15-T10 holds a host-exclusive request against shared work in both directions", () => {
  const a = request("a");
  const exclusive = { ...a, requirements: { ...a.requirements, hostExclusive: true } };
  const b = reserved(reserve(request("b")));
  assert.equal(reserve(exclusive, [b]).state, "QUEUED");
  const maintenance = reserved(reserve(exclusive));
  assert.equal(reserve(request("b"), [maintenance]).state, "QUEUED");
});

it("orders trusted enqueue ordinals FIFO within a priority band with bounded aging", () => {
  const first = { request: request("first"), enqueuedAt: 700, ordinal: 1 };
  const second = { request: request("second"), enqueuedAt: 700, ordinal: 2 };
  const urgent = {
    request: request("urgent", { priority: "high" }),
    enqueuedAt: 750,
    ordinal: 3,
  };
  const expired = {
    request: request("expired", { priority: "high", deadline: 775 }),
    enqueuedAt: 700,
    ordinal: 0,
  };
  const queue = [urgent, second, first, expired];
  assert.deepEqual(orderAdmissionQueue(queue, 780, 100), [urgent, first, second]);
  assert.deepEqual(orderAdmissionQueue(queue, 800, 100), [first, second, urgent]);
});

it("caps background leases while leaving remaining host capacity for foreground", () => {
  const first = reserved(reserve(request("a", { priority: "background" })));
  assert.deepEqual(reserve(request("b", { priority: "background" }), [first]), {
    state: "QUEUED",
    reason: "BACKGROUND_LIMIT",
  });
  assert.equal(reserve(request("b"), [first]).state, "RESERVED");
});

it("rejects changed payload under the same operation key and stale authority for a new key", () => {
  const a = request("a");
  const first = reserved(reserve(a));
  const replay = {
    ...a,
    requirements: { ...a.requirements, resourceKeys: [...a.requirements.resourceKeys].reverse() },
  };
  assert.equal(reserve(replay, [first], budget, authority, first.expiry).state, "REPLAYED");
  assert.deepEqual(reserve({ ...a, deadline: 1_500 }, [first]), {
    state: "BLOCKED",
    reason: "IDEMPOTENCY_CONFLICT",
  });
  assert.deepEqual(reserve(a, [], budget, { ...authority, jobGeneration: 6 }), {
    state: "BLOCKED",
    reason: "STALE_GENERATION",
  });
});

it("M15-T03 rejects absent CPU/RAM/PID enforcement and worktree capability spoofing", () => {
  const a = request("a");
  const limitsMissing = {
    ...budget,
    probes: [{ ...budget.probes[0]!, enforceableLimits: ["cpuUnits", "ramMiB"] as const }],
  };
  const missing = { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" };
  assert.deepEqual(reserve(a, [], limitsMissing), missing);
  const worktree = { ...a, requirements: { ...a.requirements, profile: "WORKTREE" as const } };
  assert.deepEqual(
    reserve(worktree, [], {
      ...budget,
      probes: [{ ...budget.probes[0]!, profile: "WORKTREE" }],
    }),
    missing,
  );
  assert.equal(
    reserve({
      ...worktree,
      requirements: { ...worktree.requirements, capabilities: [] },
    }).state,
    "RESERVED",
  );
});

it("requires a current native assignment grant without granting worktree credentials", () => {
  const ref = {
    accountId: "account:assignment",
    grantId: "grant:assignment",
    policyRevision: authority.authorityRevision,
    permissionGeneration: authority.jobGeneration,
  };
  const account = { ...authority, accountGrant: { ref, expiresAt: 1_800, maxConcurrent: 1 } };
  const job = request("assignment");
  const worktree = {
    ...job,
    phase: initialAssignmentPreparationPhase,
    requirements: { ...job.requirements, profile: "WORKTREE" as const, capabilities: [] },
  };
  const granted = {
    ...worktree,
    accountGrantRef: ref,
    requirements: {
      ...worktree.requirements,
      resourceKeys: [...worktree.requirements.resourceKeys, "provider-profile:assignment"],
    },
  };
  assert.deepEqual(reserve(worktree), { state: "BLOCKED", reason: "VALIDATION_ERROR" });
  assert.deepEqual(reserve(granted), { state: "BLOCKED", reason: "SCOPE_DENIED" });
  assert.equal(reserve(granted, [], budget, account).state, "RESERVED");
  assert.deepEqual(
    reserve(
      { ...granted, requirements: { ...granted.requirements, capabilities: ["credentials"] } },
      [],
      budget,
      account,
    ),
    { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" },
  );
});

it("rejects invalid compute values and refuses stale host measurements", () => {
  const a = request("a");
  assert.deepEqual(
    reserve({
      ...a,
      requirements: { ...a.requirements, capacity: { ...compute, ramMiB: -1 } },
    }),
    { state: "BLOCKED", reason: "VALIDATION_ERROR" },
  );
  assert.deepEqual(reserve(a, [], { ...budget, validUntil: now }), {
    state: "BLOCKED",
    reason: "BLOCKED_ENVIRONMENT",
  });
});

it("M15-T03 validates actual activation readback against the reserved requirements", () => {
  const lease = reserved(reserve(request("a")));
  const provisioning = startProvisioning(lease, authority, handle(lease), now);
  assert.ok(provisioning);
  assert.deepEqual(
    activateLease(
      provisioning,
      authority,
      {
        ...readback(lease),
        effectiveLimits: { cpuUnits: 2, ramMiB: 256 },
      },
      now,
    ),
    { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" },
  );
  assert.deepEqual(
    activateLease(
      provisioning,
      authority,
      {
        ...readback(lease),
        effectiveLimits: { cpuUnits: 3, ramMiB: 256, pids: 4 },
      },
      now,
    ),
    { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" },
  );
  assert.deepEqual(
    activateLease(
      provisioning,
      authority,
      {
        ...readback(lease),
        hostEpoch: lease.hostEpoch + 1,
      },
      now,
    ),
    { state: "BLOCKED", reason: "STALE_GENERATION" },
  );
  const active = activated(provisioning, lease);
  assert.ok(active);
  assert.equal(canUseLease(active, authority, handle(active), now), true);
  assert.equal(
    canUseLease(active, authority, { ...handle(active), leaseId: "foreign:lease" }, now),
    false,
  );
  assert.equal(canUseLease(active, { ...authority, hostEpoch: 3 }, handle(active), now), false);
});

it("M15-T04 expiry rejects operations without returning capacity before fenced drain proof", () => {
  const lease = reserved(reserve(request("a")));
  const provisioning = startProvisioning(lease, authority, handle(lease), now);
  assert.ok(provisioning);
  const active = activated(provisioning, lease);
  assert.ok(active);
  assert.equal(canUseLease(active, authority, handle(active), active.expiry), false);
  assert.equal(renewLease(active, authority, handle(active), active.expiry), undefined);

  const b = request("b");
  const contender = request("b", {
    requirements: { ...b.requirements, resourceKeys: ["workspace:a"] },
  });
  const later = active.expiry;
  assert.equal(reserve(contender, [active], budget, authority, later).state, "QUEUED");
  const fenced = fenceLease(active);
  assert.equal(fenced.state, "DRAINING");
  assert.equal(fenced.fencingToken, active.fencingToken + 1);
  const uncertain = releaseLease(fenced, drain(active));
  assert.equal(uncertain.state, "QUARANTINED");
  assert.equal(
    reserve(contender, [uncertain], { ...budget, hostEpoch: 3 }, authority, later).state,
    "QUEUED",
  );
  assert.equal(
    releaseLease(uncertain, { ...drain(fenced), processesStopped: false }).state,
    "QUARANTINED",
  );
  const provisioningUnresolved = { ...drain(fenced), provisioningFenced: false };
  assert.equal(releaseLease(uncertain, provisioningUnresolved).state, "QUARANTINED");
  const released = releaseLease(uncertain, drain(fenced));
  assert.equal(released.state, "RELEASED");
  assert.equal(reserve(contender, [released], budget, authority, later).state, "RESERVED");
});

it("M15-T09 a delayed provision callback cannot activate after a fence", () => {
  const lease = reserved(reserve(request("a")));
  const provisioning = startProvisioning(lease, authority, handle(lease), now);
  assert.ok(provisioning);
  const stopped = fenceLease(provisioning);
  assert.deepEqual(activateLease(stopped, authority, readback(lease), now), {
    state: "BLOCKED",
    reason: "STALE_GENERATION",
  });
  assert.equal(startProvisioning(stopped, authority, handle(stopped), now), undefined);
  assert.equal(canUseLease(stopped, authority, handle(stopped), now), false);
  assert.equal(fenceLease(stopped), stopped);
  assert.equal(releaseLease(provisioning, drain(provisioning)), provisioning);
});

it("M15-T09 rejects a readback older than the accepted provision transition", () => {
  const job = request("clock", { deadline: 4_800 });
  const lease = reserved(reserve(job, [], budget, authority, 4_500));
  const provisioning = startProvisioning(lease, authority, handle(lease), 4_535);
  assert.ok(provisioning);
  assert.deepEqual(activateLease(provisioning, authority, readback(lease), 4_534), {
    state: "BLOCKED",
    reason: "STALE_GENERATION",
  });
  const activatedAt = 4_537;
  const decision = activateLease(provisioning, authority, readback(lease), activatedAt);
  assert.equal(decision.state, "ACTIVE");
  if (decision.state !== "ACTIVE") throw new Error("expected an active lease");
  const renewed = renewLease(decision.lease, authority, handle(decision.lease), 4_550);
  assert.ok(renewed);
  assert.equal(canUseLease(renewed, authority, handle(renewed), 4_549), false);
  assert.equal(canUseLease(renewed, authority, handle(renewed), 4_551), true);
  assert.equal(canUseLease(renewed, authority, handle(renewed), renewed.expiry), false);
});

it("blocks new same-host reservations during known clock rollback and permits receipt replay", () => {
  const job = request("clock", { deadline: 4_800 });
  const lease = reserved(reserve(job, [], budget, authority, 4_500));
  const provisioning = startProvisioning(lease, authority, handle(lease), 4_535);
  assert.ok(provisioning);
  const contender = request("other", { deadline: 4_800 });
  assert.deepEqual(reserve(contender, [provisioning], budget, authority, 4_534), {
    state: "BLOCKED",
    reason: "BLOCKED_ENVIRONMENT",
  });
  assert.equal(reserve(job, [provisioning], budget, authority, 4_534).state, "REPLAYED");
  assert.equal(reserve(contender, [provisioning], budget, authority, 4_537).state, "RESERVED");

  const fenced = fenceLease(provisioning);
  const released = releaseLease(fenced, drain(fenced));
  assert.equal(released.state, "RELEASED");
  assert.deepEqual(reserve(contender, [released], budget, authority, 4_534), {
    state: "BLOCKED",
    reason: "BLOCKED_ENVIRONMENT",
  });
  assert.equal(reserve(contender, [released], budget, authority, 4_537).state, "RESERVED");
});

it("renews only an active lease with current scoped authority and a forward heartbeat", () => {
  const lease = reserved(reserve(request("a", { deadline: 1_125 })));
  const provisioning = startProvisioning(lease, authority, handle(lease), now);
  assert.ok(provisioning);
  const active = activated(provisioning, lease);
  assert.ok(active);
  assert.equal(
    renewLease(active, { ...authority, authorityRevision: 13 }, handle(active), 1_050),
    undefined,
  );
  assert.equal(renewLease(active, authority, handle(active), 999), undefined);
  const renewed = renewLease(active, authority, handle(active), 1_050);
  assert.equal(renewed?.expiry, 1_125);
  assert.equal(renewed?.heartbeatAt, 1_050);
});

it("M15-T11 treats account grants as authority and reserves the account slot in the bundle", () => {
  const ref = {
    accountId: "account:provider-fixture",
    grantId: "grant:first",
    policyRevision: 4,
    permissionGeneration: 8,
  };
  const withGrant = { ...authority, accountGrant: { ref, expiresAt: 1_800, maxConcurrent: 1 } };
  const a = request("a");
  const first = request("a", {
    accountGrantRef: ref,
    requirements: { ...a.requirements, resourceKeys: ["provider-profile:fixture-a"] },
  });
  const b = request("b");
  const secondRef = { ...ref, grantId: "grant:other" };
  const second = request("b", {
    accountGrantRef: secondRef,
    requirements: { ...b.requirements, resourceKeys: ["provider-profile:fixture-b"] },
  });
  const otherGrant = { ...withGrant, accountGrant: { ...withGrant.accountGrant, ref: secondRef } };
  const lease = reserved(reserve(first, [], budget, withGrant));
  assert.equal(reserve(second, [lease], budget, otherGrant).state, "QUEUED");
  assert.deepEqual(reserve(first, [], budget, authority), {
    state: "BLOCKED",
    reason: "SCOPE_DENIED",
  });
  const provisioning = startProvisioning(lease, withGrant, handle(lease), now);
  assert.ok(provisioning);
  assert.deepEqual(activateLease(provisioning, authority, readback(lease), now), {
    state: "BLOCKED",
    reason: "STALE_GENERATION",
  });
});

it("M15-T02 contending fixture requests see one current bundle at the serialized decision", async () => {
  const gate = Promise.withResolvers<void>();
  const held: ResourceLease[] = [];
  const lastSlot = { ...budget, capacity: { ...budget.capacity, cpuUnits: 3 } };
  const attempt = async (name: string) => {
    await gate.promise;
    const result = reserve(request(name), held, lastSlot);
    if (result.state === "RESERVED") held.push(result.lease);
    return result.state;
  };
  const outcomes = Promise.all([attempt("one"), attempt("two")]);
  gate.resolve();
  assert.deepEqual((await outcomes).sort(), ["QUEUED", "RESERVED"]);
  assert.equal(held.length, 1);
  assert.equal(held[0]?.capacity.cpuUnits, 2);
});

it("requires guest capability and a reserved desktop surface before admitting guest work", () => {
  const a = request("a");
  const guestHost: HostBudget = {
    ...budget,
    probes: [
      ...budget.probes,
      {
        ...budget.probes[0]!,
        profile: "DESKTOP_GUEST",
        capabilities: ["filesystem", "desktop-input"],
      },
    ],
  };
  const guest = {
    ...a,
    requirements: { ...a.requirements, profile: "DESKTOP_GUEST" as const },
  };
  assert.deepEqual(reserve(guest, [], guestHost), { state: "BLOCKED", reason: "VALIDATION_ERROR" });
  assert.equal(
    reserve(
      {
        ...guest,
        requirements: {
          ...guest.requirements,
          resourceKeys: ["desktop:guest/session:2/surface:editor"],
        },
      },
      [],
      guestHost,
    ).state,
    "RESERVED",
  );
  assert.deepEqual(
    reserve(
      {
        ...a,
        requirements: { ...a.requirements, capabilities: ["desktop-input"] },
      },
      [],
      {
        ...budget,
        probes: [{ ...budget.probes[0]!, capabilities: ["desktop-input"] }],
      },
    ),
    { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" },
  );
});

it("fails closed on account execution when the provider-profile credential boundary is unproven", () => {
  const ref = {
    accountId: "account:fixture",
    grantId: "grant:fixture",
    policyRevision: 1,
    permissionGeneration: 2,
  };
  const a = request("a");
  const account = {
    ...a,
    accountGrantRef: ref,
    requirements: { ...a.requirements, resourceKeys: ["provider-profile:fixture"] },
  };
  const grant = { ...authority, accountGrant: { ref, expiresAt: now + 20, maxConcurrent: 1 } };
  assert.deepEqual(
    reserve(
      account,
      [],
      {
        ...budget,
        probes: [{ ...budget.probes[0]!, capabilities: ["filesystem"] }],
      },
      grant,
    ),
    { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" },
  );
  const lease = reserved(reserve(account, [], budget, grant));
  assert.equal(lease.expiry, now + 20);
  const provisioning = startProvisioning(lease, grant, handle(lease), now);
  assert.ok(provisioning);
  assert.deepEqual(activateLease(provisioning, grant, readback(lease), now), {
    state: "BLOCKED",
    reason: "RESOURCE_LIMIT_UNENFORCEABLE",
  });
  assert.equal(
    activateLease(
      provisioning,
      grant,
      {
        ...readback(lease),
        effectiveCapabilities: ["filesystem", "credentials"],
      },
      now,
    ).state,
    "ACTIVE",
  );
});

it("requires additional reserved limits when the request explicitly demands them", () => {
  const a = request("a");
  const strictDisk = {
    ...a,
    requirements: { ...a.requirements, enforceLimits: ["diskMiB"] as const },
  };
  assert.deepEqual(reserve(strictDisk), {
    state: "BLOCKED",
    reason: "RESOURCE_LIMIT_UNENFORCEABLE",
  });
  const diskHost: HostBudget = {
    ...budget,
    probes: [
      { ...budget.probes[0]!, enforceableLimits: ["cpuUnits", "ramMiB", "pids", "diskMiB"] },
    ],
  };
  const lease = reserved(reserve(strictDisk, [], diskHost));
  const provisioning = startProvisioning(lease, authority, handle(lease), now);
  assert.ok(provisioning);
  assert.deepEqual(activateLease(provisioning, authority, readback(lease), now), {
    state: "BLOCKED",
    reason: "RESOURCE_LIMIT_UNENFORCEABLE",
  });
  const evidence = readback(lease);
  assert.equal(
    activateLease(
      provisioning,
      authority,
      {
        ...evidence,
        effectiveLimits: { ...evidence.effectiveLimits, diskMiB: compute.diskMiB },
      },
      now,
    ).state,
    "ACTIVE",
  );
});

it("retains only canonical request and readback fields in the lease evidence", () => {
  const canary = "fixture-sensitive-field";
  const a = request("a");
  const raw = {
    ...a,
    unexpected: canary,
    requirements: { ...a.requirements, capacity: { ...compute, unexpected: canary } },
  };
  const lease = reserved(reserve(raw));
  const provisioning = startProvisioning(lease, authority, handle(lease), now);
  assert.ok(provisioning);
  const read = { ...readback(lease), unexpected: canary };
  const activation = activateLease(provisioning, authority, read, now);
  assert.equal(activation.state, "ACTIVE");
  if (activation.state !== "ACTIVE") throw new Error("expected an active lease");
  const fenced = fenceLease(activation.lease);
  const proof = { ...drain(fenced), unexpected: canary };
  const released = releaseLease(fenced, proof);
  assert.equal(released.state, "RELEASED");
  assert.equal(JSON.stringify(released).includes(canary), false);
});
