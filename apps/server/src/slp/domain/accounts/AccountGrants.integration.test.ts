import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { CodexSettings, ProviderDriverKind, ProviderInstanceId, type ServerProvider } from "@t3tools/contracts";
import type { ProviderInstance } from "@t3tools/provider-core/server/driver";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { SqlClient } from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";

import { CodexProviderCapabilitiesV2 } from "../../../orchestration-v2/Adapters/CodexAdapterV2.ts";
import { codexContinuationIdentity, resolveCodexHomeLayout } from "../../../provider/Drivers/CodexHomeLayout.ts";
import type { ProviderInstanceRegistry } from "../../../provider/ProviderInstanceRegistry.ts";
import { makeSlpAccountAuthority } from "../../integrations/accounts/SlpAccountAuthority.ts";
import { makeSlpNativeSendGate } from "../../integrations/SlpNativeSendGate.ts";
import { makeSlpRuntimeBindings } from "../../persistence/SlpRuntimeBindings.ts";
import migrateCore from "../../../persistence/Migrations/120_SlpCore.ts";
import migrateResources from "../../../persistence/Migrations/121_SlpResourceReservations.ts";
import migrateAccounts from "../../../persistence/Migrations/123_SlpAccountGrants.ts";
import { makeSlpResourceReservations, profileBusy } from "../../persistence/SlpResourceReservations.ts";
import { initialAssignmentPreparationPhase, type HostBudget, type ResourceRequest } from "../allocations/ResourceAdmission.ts";
import { makeSlpAccountGrants, type AccountUseGrant } from "../../persistence/SlpAccountGrants.ts";

const scope = {
  projectId: "project:fixture",
  missionId: "mission:fixture",
  generation: 0,
  environmentId: "environment:fixture",
};
const request = { ...scope, principal: "engineer:fixture" };
const policy = {
  scope,
  revision: 1,
  orderedIds: ["codex-fixture"],
  excludedIds: [],
  allowedModels: ["gpt-fixture"],
  maxConcurrent: 1,
};
const selection = { instanceId: "codex-fixture", model: "gpt-fixture", runtimeMode: "approval-required", interactionMode: "default" } as const;
const grant: AccountUseGrant = {
  ...request,
  grantId: "grant:fixture",
  accountId: selection.instanceId,
  policyRevision: policy.revision,
  expiresAt: 10_000,
  requested: selection,
  effective: selection,
  driver: "codex",
  identityRef: `sha256:${"a".repeat(64)}`,
};

const setup = Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* migrateCore;
  yield* migrateResources;
  yield* migrateAccounts;
  yield* sql`
    INSERT INTO slp_missions (project_id, mission_id, stable_owner_id, objective, scope, version, generation, status)
    VALUES (${scope.projectId}, ${scope.missionId}, 'owner:fixture', 'fixture', 'fixture', 1, 0, 'RUNNING')
  `;
  const store = makeSlpAccountGrants(sql);
  assert.isTrue(yield* store.setPolicy(policy, null));
  assert.isTrue(yield* store.issue(grant));
  return { sql, store };
});

it.effect("keeps a scoped grant durable and never resurrects a revoked ID", () =>
  Effect.gen(function* () {
    const { sql, store } = yield* setup;
    const reopened = makeSlpAccountGrants(sql);
    assert.deepEqual(yield* reopened.current(request, grant.grantId, 1), grant);
    assert.isUndefined(yield* reopened.current({ ...request, principal: "another" }, grant.grantId, 1));
    assert.isUndefined(yield* reopened.current({ ...request, environmentId: "another" }, grant.grantId, 1));
    assert.isTrue(yield* store.revoke(request, grant.grantId, 1));
    assert.isFalse(yield* store.revoke(request, grant.grantId, 1));
    assert.isUndefined(yield* reopened.current(request, grant.grantId, 1));
    assert.isFalse(yield* store.issue(grant));
  }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
);

it.effect("compares policy revisions and excludes obsolete or expired grants", () =>
  Effect.gen(function* () {
    const { store } = yield* setup;
    assert.isFalse(yield* store.setPolicy({ ...policy, revision: 2 }, 0));
    assert.isFalse(yield* store.setPolicy({ ...policy, revision: 2, orderedIds: ["bad:id"] }, 1));
    assert.isFalse(yield* store.setPolicy({ ...policy, revision: 2, excludedIds: ["bad:id"] }, 1));
    assert.isFalse(yield* store.issue({ ...grant, grantId: "grant:wrong", accountId: "wrong" }));
    assert.isTrue(yield* store.setPolicy({ ...policy, revision: 2 }, 1));
    assert.isUndefined(yield* store.current(request, grant.grantId, 1));
    const newer = { ...grant, grantId: "grant:second", policyRevision: 2 };
    assert.isTrue(yield* store.issue(newer));
    assert.deepEqual(yield* store.current(request, newer.grantId, 2), newer);
    yield* TestClock.adjust("10 seconds");
    assert.isUndefined(yield* store.current(request, newer.grantId, 2));
  }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
);

it.effect("reserves one canonical account slot and rejects copied authority after revoke", () =>
  Effect.gen(function* () {
    const { sql, store } = yield* setup;
    const resources = makeSlpResourceReservations(sql, "epoch:fixture", undefined, store.reservationGrant);
    const sibling = { ...grant, grantId: "grant:alternate-profile", accountId: "codex-alternate",
      effective: { ...selection, instanceId: "codex-alternate" }, policyRevision: 2 };
    assert.isTrue(yield* store.setPolicy({ ...policy, revision: 2, orderedIds: [selection.instanceId, sibling.accountId] }, 1));
    const updated = { ...grant, grantId: "grant:updated", policyRevision: 2 };
    assert.isTrue(yield* store.issue(updated));
    assert.isTrue(yield* store.issue(sibling));
    const authority = { principal: request.principal, hostEpoch: 1, jobGeneration: 0, authorityRevision: 1 };
    const capacity = { cpuUnits: 4, ramMiB: 1024, diskMiB: 0, pids: 32, gpuSlots: 0 };
    const leaseCapacity = { cpuUnits: 1, ramMiB: 256, diskMiB: 0, pids: 8, gpuSlots: 0 };
    const host: HostBudget = {
      hostId: "host:fixture", hostEpoch: 1, capacity, maxBackgroundLeases: 4,
      reservedForUser: { cpuUnits: 0, ramMiB: 0, diskMiB: 0, pids: 0, gpuSlots: 0 },
      observedAt: 0, validUntil: 100_000, leaseDurationMs: 2_000,
      probes: [{ profile: "PROCESS", digest: `sha256:${"b".repeat(64)}`,
        capabilities: ["credentials"], enforceableLimits: ["cpuUnits", "ramMiB", "pids"] }],
    };
    const offer = (selected: Pick<typeof grant, "grantId" | "accountId" | "identityRef" | "policyRevision">, tag: string) => {
      const request: ResourceRequest = {
        jobId: `job:${tag}`, missionId: scope.missionId, taskId: `task:${tag}`,
        attemptId: `attempt:${tag}`, phase: "fixture", baseCommit: "a".repeat(40),
        candidateDigest: `sha256:${"a".repeat(64)}`, jobGeneration: 0, authorityRevision: 1,
        operationKey: `operation:${tag}`, deadline: 9_999, priority: "normal",
        requirements: { profile: "PROCESS", capacity: leaseCapacity, capabilities: ["credentials"],
          resourceKeys: [`provider-profile:${selected.accountId}`] },
        accountGrantRef: { accountId: selected.identityRef, grantId: selected.grantId,
          policyRevision: selected.policyRevision, permissionGeneration: 0 },
      };
      return { scope, request, leaseId: `lease:${tag}`, allocationId: `allocation:${tag}` };
    };
    const first = offer(updated, "first");
    const second = offer(sibling, "second");
    const [reserved, queued] = yield* Effect.all([
      resources.reserve(first, authority, host),
      resources.reserve(second, authority, host),
    ], { concurrency: 2 });
    assert.deepEqual([reserved.state, queued.state].sort(), ["QUEUED", "RESERVED"]);

    const winner = reserved.state === "RESERVED" ? first : second;
    const ref = winner.request.accountGrantRef!;
    const copiedAuthority = yield* store.reservationGrant(request, ref);
    assert.isDefined(copiedAuthority);
    yield* sql.withTransaction(Effect.gen(function* () {
      assert.isTrue(yield* store.revoke(request, ref.grantId, ref.policyRevision));
      assert.isTrue(yield* resources.fenceAccountAuthorityInTransaction(scope, [ref.grantId]));
    }));
    const draining = yield* resources.inspectOwned(scope, winner.leaseId, request.principal);
    assert.strictEqual(draining?.state, "DRAINING");
    assert.deepEqual(yield* resources.reserve(winner, { ...authority, accountGrant: copiedAuthority! }, host),
      { state: "BLOCKED", reason: "SCOPE_DENIED" });
  }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
);

const nativePool = Effect.gen(function* () {
    const { sql, store } = yield* setup;
    const files = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const root = yield* files.makeTempDirectoryScoped({ prefix: "slp-account-fixture-" });
    const accountA = ProviderInstanceId.make("codex-fixture-a");
    const accountB = ProviderInstanceId.make("codex-fixture-b");
    const pi = ProviderInstanceId.make("pi-fixture");
    const driver = ProviderDriverKind.make("codex");
    const piDriver = ProviderDriverKind.make("pi");
    const observedAt = "1970-01-01T00:00:00.000Z";
    const pathA = path.join(root, "a", "fixture.json");
    const pathB = path.join(root, "b", "fixture.json");
    yield* files.makeDirectory(path.dirname(pathA));
    yield* files.makeDirectory(path.dirname(pathB));
    const setFixture = (file: string, identity: string, usedPercent: number) =>
      files.writeFileString(file, JSON.stringify({ identity, usedPercent }));
    yield* setFixture(pathA, "fixture-identity-a", 100);
    yield* setFixture(pathB, "fixture-identity-b", 40);
    const untouched = yield* files.readFileString(pathB);
    const snapshots = (instanceId: ProviderInstanceId, file: string, kind: typeof driver) =>
      files.readFileString(file).pipe(Effect.orDie, Effect.map((text): ServerProvider => {
        const { identity, usedPercent } = JSON.parse(text) as { identity: string; usedPercent: number };
        return {
          instanceId, driver: kind, installed: true, enabled: true, status: "ready",
          version: "1.0.0-fixture", checkedAt: observedAt, slashCommands: [], skills: [],
          auth: { status: "authenticated", ...(kind === "codex" ? { workspaceId: identity } : {}) },
          models: [{ slug: selection.model, name: "Fixture model", isCustom: false, capabilities: null }],
          usageLimits: { checkedAt: observedAt, windows: [{ id: "weekly", kind: "weekly", label: "Fixture", usedPercent }] },
        };
      }));
    const roots = new Map<string, ProviderInstance["continuationIdentity"]>();
    for (const file of [pathA, pathB]) {
      const layout = yield* resolveCodexHomeLayout(
        Schema.decodeSync(CodexSettings)({ homePath: path.dirname(file) }),
      );
      roots.set(file, codexContinuationIdentity(layout));
    }
    const provider = (instanceId: ProviderInstanceId, file: string, kind = driver) => ({
      instanceId, driverKind: kind, enabled: true,
      continuationIdentity: roots.get(file),
      snapshot: { getSnapshot: snapshots(instanceId, file, kind) },
      orchestrationAdapter: { instanceId, driver: kind, getCapabilities: () => Effect.succeed(CodexProviderCapabilitiesV2) },
    }) as unknown as ProviderInstance;
    const instances = new Map([
      [accountA, provider(accountA, pathA)], [accountB, provider(accountB, pathB)],
      [pi, provider(pi, pathA, piDriver)],
    ]);
    const registry: ProviderInstanceRegistry["Service"] = {
      getInstance: (id) => Effect.succeed(instances.get(id)),
      listInstances: Effect.succeed([...instances.values()]),
      listUnavailable: Effect.succeed([]), streamChanges: Stream.empty,
      subscribeChanges: Effect.die("Registry subscription is outside fixture scope"),
    };
    const authority = yield* makeSlpAccountAuthority(sql, registry, scope.environmentId);
    const gate = yield* makeSlpNativeSendGate(makeSlpRuntimeBindings(sql));
    const resources = makeSlpResourceReservations(sql, "epoch:fixture", gate.withMission, authority.reservationGrant);
    const service = authority.management(resources, gate);
    const offer = { ...request, driver: "codex", policyRevision: 2, expiresAt: 10000, requested: { ...selection, instanceId: accountA } } as const;
    return { store, service, resources, accountA, accountB, pi, offer, files, pathA, pathB,
      setFixture, untouched, instances, provider };
});

it.effect("uses separate configured account fixture roots and grants only a verified eligible identity", () =>
  Effect.gen(function* () {
    const { store, service, accountA, accountB, pi, offer, files, pathA, pathB, setFixture, untouched } = yield* nativePool;
    assert.isTrue(yield* store.setPolicy({ ...policy, revision: 2, orderedIds: [accountA, accountB, pi] }, 1));
    assert.deepEqual(yield* service.policyModels(accountA), [selection.model]);
    assert.isUndefined(yield* service.policyModels("missing-instance"));
    const first = yield* service.issue({ ...offer, grantId: "grant:fixture-fallback" });
    if (first.kind !== "granted") return assert.fail(`Expected a fallback grant, received ${first.reason}`);
    assert.strictEqual(first.grant.effective.instanceId, accountB);
    assert.strictEqual(first.grant.requested.instanceId, accountA);
    assert.notInclude(JSON.stringify(first.grant), "fixture-identity-b");
    yield* setFixture(pathA, "fixture-identity-a", 5);
    assert.strictEqual(yield* files.readFileString(pathB), untouched);
    const second = yield* service.issue({ ...offer, grantId: "grant:fixture-rechecked" });
    if (second.kind !== "granted") return assert.fail(`Expected a rechecked grant, received ${second.reason}`);
    assert.strictEqual(second.grant.effective.instanceId, accountA);
    assert.notEqual(second.grant.identityRef, first.grant.identityRef);
    assert.strictEqual((yield* service.observe(pi)).state, "UNKNOWN");
    const replacement = { ...policy, revision: 3, orderedIds: [accountB], excludedIds: [accountB] };
    assert.isTrue(yield* service.setPolicy(replacement, 2));
    assert.isFalse(yield* service.setPolicy({ ...replacement, excludedIds: [] }, 2));
    assert.deepEqual((yield* service.getPolicy(scope))?.excludedIds, [accountB]);
    assert.isUndefined(yield* store.current(request, first.grant.grantId, 2));
  }).pipe(Effect.provide(Layer.merge(NodeSqliteClient.layer({ filename: ":memory:" }), NodeServices.layer))),
);

for (const maxConcurrent of [1, 2]) {
  it.effect(`D02 admits isolated Codex profiles in order under one identity with cap ${maxConcurrent}`, () =>
    Effect.gen(function* () {
      const { store, service, resources, accountA, accountB, offer, pathA, pathB,
        setFixture, instances, provider } = yield* nativePool;
      yield* setFixture(pathA, "same-team", 5);
      yield* setFixture(pathB, "same-team", 5);
      assert.isTrue(yield* store.setPolicy({
        ...policy, revision: 2, maxConcurrent, orderedIds: [accountA, accountB],
      }, 1));
      const host: HostBudget = {
        hostId: "fixture-host", hostEpoch: 1, maxBackgroundLeases: 0, probes: [],
        observedAt: 0, validUntil: 10000, leaseDurationMs: 5000,
        capacity: { cpuUnits: 4, ramMiB: 2048, diskMiB: 2048, pids: 64, gpuSlots: 0 },
        reservedForUser: { cpuUnits: 0, ramMiB: 0, diskMiB: 0, pids: 0, gpuSlots: 0 },
      };
      const reserve = (id: string) => service.issueAndReserveImmediately({
        ...offer, host, grantId: "grant:" + id, principal: "engineer:" + id,
        authority: { hostEpoch: 1, jobGeneration: 0, authorityRevision: 2 },
        offer: {
          leaseId: "lease:" + id, allocationId: "allocation:" + id,
          request: {
            jobId: "job:" + id, taskId: "task:" + id, attemptId: "attempt:" + id,
            missionId: scope.missionId, phase: initialAssignmentPreparationPhase,
            operationKey: "operation:" + id, deadline: 9999, priority: "normal",
            baseCommit: "a".repeat(40), candidateDigest: "sha256:" + "b".repeat(64),
            jobGeneration: 0, authorityRevision: 2,
            requirements: {
              profile: "WORKTREE", capabilities: [], resourceKeys: [],
              capacity: { cpuUnits: 1, ramMiB: 256, diskMiB: 256, pids: 4, gpuSlots: 0 },
            },
          },
        },
      });
      const first = yield* reserve("a");
      if (first.state !== "RESERVED") return assert.fail("First profile was not reserved");
      assert.include(first.lease.resourceKeys, "provider-profile:" + accountA);
      assert.notInclude(JSON.stringify(first.lease), pathA);
      const busy = { state: "QUEUED", reason: "RESOURCE_UNAVAILABLE" };
      instances.set(accountB, provider(accountB, pathA));
      assert.deepEqual(yield* reserve("b"), busy);
      const isolated = provider(accountB, pathB);
      instances.set(accountB, {
        ...isolated,
        continuationIdentity: { ...isolated.continuationIdentity, continuationKey: "unknown" },
      });
      assert.deepEqual(yield* reserve("b"), busy);
      yield* setFixture(pathB, "different-team", 5);
      assert.deepEqual(yield* reserve("b"), busy);
      const unproven = {
        ...first.lease.request,
        requirements: { ...first.lease.request.requirements, resourceKeys: ["provider-profile:" + accountA] },
      };
      const home = "sha256:" + "b".repeat(64);
      assert.isTrue(profileBusy([{ request: unproven, driver: "codex" }], accountB, "codex", home));
      assert.isFalse(profileBusy([{ request: unproven, driver: "pi" }], accountB, "codex", home));
      assert.isTrue(profileBusy([{ request: unproven, driver: "pi" }], accountA, "codex", home));
      yield* setFixture(pathB, "same-team", 5);
      instances.set(accountB, isolated);
      const second = yield* reserve("b");
      if (maxConcurrent === 1) {
        assert.deepEqual(second, busy);
        assert.isUndefined(yield* store.current({ ...scope, principal: "engineer:b" }, "grant:b", 2));
      } else {
        if (second.state !== "RESERVED") return assert.fail("Second profile was not reserved");
        assert.include(second.lease.resourceKeys, "provider-profile:" + accountB);
        assert.strictEqual(second.lease.request.accountGrantRef?.accountId, first.lease.request.accountGrantRef?.accountId);
        assert.deepEqual(yield* reserve("c"), busy);
      }
      const replay = yield* resources.readAssignmentPreparation(
        scope, "engineer:a", "operation:a", "task:a", "job:a",
      );
      assert.deepEqual(replay, { kind: "exact", lease: first.lease, bound: false });
      assert.lengthOf(yield* resources.heldProfiles(host.hostId), maxConcurrent);
    }).pipe(Effect.provide(Layer.merge(NodeSqliteClient.layer({ filename: ":memory:" }), NodeServices.layer))),
  );
}
