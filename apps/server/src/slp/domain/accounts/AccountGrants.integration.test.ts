import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  CodexSettings,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
} from "@t3tools/contracts";
import type { ProviderInstance } from "@t3tools/provider-core/server/driver";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as Clock from "effect/Clock";
import * as Sqlite from "../../../persistence/Sqlite.ts";
import { makeSlpRoleAuthority } from "../../persistence/SlpRoleAuthority.ts";
import { makeSlpIntentStore } from "../../persistence/SlpIntentStore.ts";
import type { SlpIntentIdentity } from "../../persistence/SlpIntentStore.ts";
import { makeSlpDispatchWorkSource } from "../../integrations/SlpDispatchWorkSource.ts";
import * as DateTime from "effect/DateTime";
import * as EventSink from "../../../orchestration-v2/EventSink.ts";
import * as CommandReceiptStore from "../../../orchestration-v2/CommandReceiptStore.ts";
import { slpProofDigest } from "../missions/MissionProof.ts";
import * as EventStore from "../../../orchestration-v2/EventStore.ts";
import * as Projections from "../../../orchestration-v2/ProjectionStore.ts";
import * as IdAllocator from "@t3tools/provider-core/server/IdAllocator";
import { GitVcsDriver } from "../../../vcs/GitVcsDriver.ts";
import * as ProviderEventIngestor from "../../../orchestration-v2/ProviderEventIngestor.ts";
import * as ThreadCommandExecutor from "../../../orchestration-v2/ThreadCommandExecutor.ts";
import * as Orchestrator from "../../../orchestration-v2/Orchestrator.ts";
import * as ProviderReplayHarness from "../../../orchestration-v2/testkit/ProviderReplayHarness.ts";
import * as ProviderAdapterRegistry from "../../../orchestration-v2/ProviderAdapterRegistry.ts";
import { checkSlpResponseCommand } from "../../persistence/SlpRuntimeResponses.ts";
import {
  CommandId,
  EventId,
  NodeId,
  ProviderSessionId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  RunId,
  RuntimeRequestId,
  MessageId,
  ProjectId,
  ThreadId,
  TurnItemId,
} from "@t3tools/contracts";
import { rolePreparationPhase } from "../allocations/ResourceAdmission.ts";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { SqlClient } from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";

import { CodexProviderCapabilitiesV2 } from "../../../orchestration-v2/Adapters/CodexAdapterV2.ts";
import {
  codexContinuationIdentity,
  resolveCodexHomeLayout,
} from "../../../provider/Drivers/CodexHomeLayout.ts";
import { ProviderInstanceRegistry } from "../../../provider/ProviderInstanceRegistry.ts";
import { makeSlpAccountAuthority } from "../../integrations/accounts/SlpAccountAuthority.ts";
import { makeSlpNativeSendGate } from "../../integrations/SlpNativeSendGate.ts";
import { makeSlpRuntimeBindings } from "../../persistence/SlpRuntimeBindings.ts";
import migrateCore from "../../../persistence/Migrations/120_SlpCore.ts";
import migrateResources from "../../../persistence/Migrations/121_SlpResourceReservations.ts";
import migrateAccounts from "../../../persistence/Migrations/123_SlpAccountGrants.ts";
import {
  makeSlpResourceReservations,
  profileBusy,
} from "../../persistence/SlpResourceReservations.ts";
import {
  initialAssignmentPreparationPhase,
  type HostBudget,
  type ResourceRequest,
} from "../allocations/ResourceAdmission.ts";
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
  if (!(yield* sql`SELECT 1 FROM sqlite_master WHERE name='slp_missions'`).length) {
    yield* migrateCore;
    yield* migrateResources;
    yield* migrateAccounts;
  }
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
      snapshot: {
        getSnapshot: snapshots(instanceId, file, kind),
        refresh: snapshots(instanceId, file, kind).pipe(Effect.flatMap(snapshot =>
          Clock.currentTimeMillis.pipe(Effect.map(now => ({...snapshot, checkedAt: new Date(now).toISOString(),
            usageLimits: {...snapshot.usageLimits, checkedAt: new Date(now).toISOString()} }))))),
      },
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
    return { sql, authority, store, service, resources, accountA, accountB, pi, offer, files, pathA, pathB,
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
      const busy = { state: "QUEUED", reason: "RESOURCE_UNAVAILABLE" } as const;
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

const boundRoleFixture = (unpinned = false) => Effect.gen(function* () {
  const { sql, authority, service, resources, store, accountA, accountB, pathA, setFixture, offer } =
    yield* nativePool;
  const roles = makeSlpRoleAuthority(sql),
    bindings = makeSlpRuntimeBindings(sql);
  const intents = makeSlpIntentStore(sql, { serverEpoch: "epoch:fixture", bindings });
  const gate = yield* makeSlpNativeSendGate(
    bindings,
    (permit, selection) =>
      authority
        .authorizeSend(permit, selection)
        .pipe(
          Effect.flatMap((ok) =>
            ok
              ? resources
                  .canDispatch({ ...permit, generation: permit.expectedGeneration })
                  .pipe(Effect.orElseSucceed(() => false))
              : Effect.succeed(false),
          ),
        ),
    authority.withPolicy,
  );
  yield* setFixture(pathA, "same-verified-role-account", 10);
  const policyInstance = unpinned ? accountB : accountA;
  assert.isTrue(
    yield* store.setPolicy({ ...policy, revision: 2, orderedIds: [policyInstance], maxConcurrent: 2 }, 1),
  );
  const operationId = "op/lead";
  yield* sql`INSERT INTO slp_operations VALUES(${operationId},${scope.projectId},${scope.missionId},'human','slp.mission.create','key','hash','{}')`;
  yield* roles.create(scope, operationId, scope.environmentId, unpinned ? undefined : accountA);
  const [actor] = yield* sql<{
    id: string;
  }>`SELECT actor_id AS id FROM slp_role_actors WHERE role='Lead'`;
  const actorId = actor!.id,
    threadId = ThreadId.make("thread:lead"),
    bindingId = "binding/lead",
    leaseId = "lease/lead",
    grantId = "grant/lead";
  const selected = yield* service.selectProfile({ ...scope, principal: actorId }, offer.requested);
  assert.strictEqual(selected, policyInstance);
  yield* roles.planThread(
    { ...scope, taskId: null, attemptId: null },
    actorId,
    operationId,
    null,
    threadId,
    policyInstance,
  );
  const capacity = { cpuUnits: 1, ramMiB: 64, diskMiB: 16, pids: 1, gpuSlots: 0 };
  const host: HostBudget = {
    hostId: "host",
    hostEpoch: 1,
    observedAt: 0,
    validUntil: 99,
    leaseDurationMs: 100,
    maxBackgroundLeases: 0,
    probes: [],
    capacity: { cpuUnits: 6, ramMiB: 1024, diskMiB: 1024, pids: 10, gpuSlots: 0 },
    reservedForUser: { cpuUnits: 0, ramMiB: 0, diskMiB: 0, pids: 0, gpuSlots: 0 },
  };
  const auth = { hostEpoch: 1, principal: actorId, jobGeneration: 0, authorityRevision: 2 };
  const base = "a".repeat(40),
    manifest = "sha256:" + "c".repeat(64);
  const reserve = (principal: string, suffix: string) =>
    service.issueAndReserveImmediately({
      ...offer,
      expiresAt: 100,
      roleExecution: true,
      principal,
      grantId: "grant/" + suffix,
      host,
      authority: auth,
      offer: {
        leaseId: "lease/" + suffix,
        allocationId: "allocation/" + suffix,
        request: {
          jobId: principal,
          taskId: null,
          attemptId: null,
          missionId: scope.missionId,
          phase: rolePreparationPhase,
          operationKey: "prepare/" + suffix,
          jobGeneration: 0,
          authorityRevision: 2,
          priority: "normal",
          baseCommit: base,
          candidateDigest: manifest,
          deadline: 100,
          requirements: { profile: "WORKTREE", capacity, capabilities: [], resourceKeys: [] },
        },
      },
    });
  const admitted = yield* reserve(actorId, "lead");
  if (admitted.state !== "RESERVED") throw new Error(JSON.stringify(admitted));
  const handle = {
    leaseId,
    allocationId: admitted.lease.allocationId,
    hostEpoch: 1,
    fencingToken: admitted.lease.fencingToken,
  };
  assert.isDefined(yield* resources.beginProvisioning(scope, handle, auth));
  assert.strictEqual(
    (yield* resources.activate(
      scope,
      {
        ...handle,
        profile: "WORKTREE",
        manifestDigest: manifest,
        enforcementProbeDigest: null,
        effectiveCapabilities: [],
        effectiveLimits: {},
      },
      auth,
    )).state,
    "ACTIVE",
  );
  const plan = {
    bindingId,
    grantRevision: 2,
    accountUseGrantRef: grantId,
    resourceLeaseRef: leaseId,
    environmentId: scope.environmentId,
    requestedProfileRef: "WORKTREE",
    effectiveProfileRef: manifest,
    workspaceBase: base,
  };
  const enqueue = Effect.fn(function* (action: "start" | "continue", ordinal: number) {
    const intent: SlpIntentIdentity = {
      ...scope,
      projectId: ProjectId.make(scope.projectId),
      threadId,
      operationId,
      bindingId,
      action,
      intentId: "intent/" + ordinal,
      commandId: CommandId.make("command/" + ordinal),
      messageId: MessageId.make("message/" + ordinal),
      relatedCommandId: null,
      sourceIntentId: null,
      runId: null,
      input:{
        key:"fixture/"+ordinal,origin:{runId:"workflow",workflow:"slp",step:action},title:"Role",prompt:"Read the scoped task.",
        outputSchema:undefined,model:{instanceId:accountA,model:selection.model},project:scope.projectId,
        environment:scope.environmentId,thread: action==="continue" ? threadId : undefined,
        ...(action==="start" ? {launch:{workspace:{type:"worktree",baseRef:base,frozenBaseCommit:base},runtimeMode:"approval-required",interactionMode:"default"}} : {}),
      },
      plan,
    };
    yield* sql.withTransaction(
      Effect.gen(function* () {
        assert.isTrue(yield* bindings.plan(intent, { roleActorId: actorId }));
        assert.isTrue(
          yield* resources.bindRoleInTransaction({ ...scope, ...plan, roleActorId: actorId }),
        );
        yield* intents.add(intent, "1970-01-01T00:00:00.000Z");
      }),
    );
    const claim = yield* intents.claim("worker", "normal");
    assert.strictEqual(claim?.intent.intentId, intent.intentId);
    if (action === "start") {
      yield* sql`UPDATE slp_missions SET status=\'DRAFT\' WHERE mission_id=${scope.missionId}`;
      assert.isTrue(yield* intents.canForward(claim!));
      yield* sql`UPDATE slp_mission_start_plans SET execution_owner=0 WHERE mission_id=${scope.missionId}`;
      assert.isFalse(yield* intents.canForward(claim!));
      yield* sql`UPDATE slp_mission_start_plans SET execution_owner=1 WHERE mission_id=${scope.missionId}`;
      yield* sql`UPDATE slp_missions SET status=\'RUNNING\' WHERE mission_id=${scope.missionId}`;
    }
    const pin = yield* roles.instruction(threadId);
    return {
      ownership: "slp" as const,
      threadId,
      messageId: intent.messageId!,
      selection: { ...selection, instanceId: policyInstance },
      launch: {
        providerInstanceId: policyInstance,
        providerSessionId: "mcp/lead",
        nativeSessionId: "session/shared",
        instruction: pin!.instruction,
        injectionMode: "codex.turn/start.additionalContext.application" as const,
        runId: "run/" + ordinal,
      },
    };
  });
  return {
    sql,
    service,
    resources,
    store,
    gate,
    actorId,
    threadId,
    leaseId,
    grantId,
    enqueue,
    reserve,
    accountA,
    intents,
    bindings,
    roles,
    authority,
    plan,
    auth,
    manifest,
  };
});

const boundRole = boundRoleFixture();

it.effect(
  "resolves one eligible policy instance for both pre-graph Lead planning and grant admission",
  () =>
    Effect.gen(function* () {
      const { sql, store, gate, actorId, grantId, accountA, enqueue } =
        yield* boundRoleFixture(true);
      const grant = yield* store.current({ ...scope, principal: actorId }, grantId, 2);
      assert.strictEqual(grant!.requested.instanceId, accountA);
      assert.notStrictEqual(grant!.effective.instanceId, accountA);
      const wire = yield* enqueue("start", 1);
      assert.strictEqual(wire.launch.providerInstanceId, grant!.effective.instanceId);
      assert.isTrue(
        yield* gate
          .send({ ...wire, selection: { ...wire.selection, instanceId: accountA } }, Effect.void)
          .pipe(Effect.isFailure),
      );
      yield* gate.send(wire, Effect.void);
      const [sent] = yield* sql<{
        id: string;
      }>`SELECT provider_instance_id AS id FROM slp_turn_slots WHERE state=\'ENQUEUED\'`;
      assert.strictEqual(sent?.id, grant!.effective.instanceId);
    }).pipe(Effect.provide(runtimeFixture)),
);

it.effect("renews a bound role more than twice past its original preparation deadline", () =>
  Effect.gen(function* () {
    const { sql, gate, service, store, resources, leaseId, grantId, actorId, enqueue, reserve } =
      yield* boundRole;
    const [other] = yield* sql<{
      id: string;
    }>`SELECT actor_id AS id FROM slp_role_actors WHERE role='Supervisor'`;
    assert.strictEqual((yield* reserve(other!.id, "supervisor")).state, "RESERVED");
    assert.strictEqual((yield* reserve("unknown-actor", "foreign")).state, "BLOCKED");
    const first = yield* enqueue("start", 1);
    let wire = 0;
    yield* gate.send(
      first,
      Effect.sync(() => wire++),
    );
    assert.lengthOf(yield* gate.slots.holders(scope), 1);
    assert.isEmpty(yield* gate.slots.reconcile(scope));
    for (const now of [60, 120, 180]) {
      yield* TestClock.setTime(now);
      yield* service.renewBoundLeases();
      const lease = yield* resources.inspectOwned(scope, leaseId, actorId);
      assert.strictEqual(lease?.expiry, now + 100);
      assert.strictEqual(lease?.request.deadline, 100);
      const fresh = yield* store.current({ ...scope, principal: actorId }, grantId, 2);
      assert.isAbove(fresh!.expiresAt, now + 100);
    }
    const next = yield* enqueue("continue", 2);
    assert.isTrue(yield* gate.prepare(next.threadId, next.messageId, next.selection));
    assert.isTrue(
      yield* gate
        .send(
          next,
          Effect.sync(() => wire++),
        )
        .pipe(Effect.isFailure),
    );
    assert.strictEqual(wire, 1);
    yield* projectNativeRun(first, "completed");
    assert.lengthOf(yield* gate.slots.reconcile(scope), 1);
    yield* gate.send(
      next,
      Effect.sync(() => wire++),
    );
    assert.strictEqual(wire, 2);
    assert.isTrue(yield* service.revoke({ ...scope, principal: actorId }, grantId, 2));
    assert.isTrue(
      yield* gate.prepare(next.threadId, next.messageId, next.selection).pipe(Effect.isFailure),
    );
    assert.strictEqual((yield* resources.inspectOwned(scope, leaseId, actorId))?.state, "DRAINING");
    assert.lengthOf(yield* gate.slots.holders(scope), 1);
  }).pipe(Effect.provide(runtimeFixture)),
);

const runtimeFixture = Layer.merge(
  NodeServices.layer,
  EventSink.layer.pipe(
    Layer.provideMerge(Layer.merge(Projections.layer, EventStore.layer)),
    Layer.provideMerge(Sqlite.layerMemory),
  ),
);
type TestLaunch = Effect.Success<ReturnType<Effect.Success<typeof boundRole>["enqueue"]>>;
const projectNativeRun = Effect.fn(function* (launch: TestLaunch, status: "running" | "completed") {
  const projections = yield* Projections.ProjectionStoreV2;
  const now = yield* DateTime.now,
    threadId = launch.threadId,
    runId = RunId.make(launch.launch.runId);
  const providerInstanceId = ProviderInstanceId.make(launch.launch.providerInstanceId);
  const providerSessionId = ProviderSessionId.make(launch.launch.nativeSessionId),
    driver = ProviderDriverKind.make("codex");
  const nodeId = NodeId.make(runId + "/root"),
    providerThreadId = ProviderThreadId.make(threadId + "/provider");
  const attemptId = RunAttemptId.make(runId + "/attempt"),
    providerTurnId = ProviderTurnId.make(runId + "/turn");
  const event = { threadId, runId, nodeId, providerInstanceId, occurredAt: now };
  const completedAt = status === "completed" ? now : null;
  yield* projections.apply({
    ...event,
    id: EventId.make("p/" + status + runId),
    type: "provider-thread.updated",
    driver,
    payload: {
      id: providerThreadId,
      driver,
      providerInstanceId,
      providerSessionId,
      appThreadId: threadId,
      ownerNodeId: null,
      nativeThreadRef: { driver, nativeId: "native/" + threadId, strength: "strong" },
      nativeConversationHeadRef: null,
      status: "active",
      firstRunOrdinal: 1,
      lastRunOrdinal: 1,
      handoffIds: [],
      forkedFrom: null,
      createdAt: now,
      updatedAt: now,
    },
  });
  yield* projections.apply({
    ...event,
    id: EventId.make("r/" + status + runId),
    type: "run.updated",
    payload: {
      id: runId,
      threadId,
      ordinal: 1,
      providerInstanceId,
      modelSelection: { instanceId: providerInstanceId, model: selection.model },
      providerThreadId,
      userMessageId: launch.messageId,
      rootNodeId: nodeId,
      activeAttemptId: attemptId,
      status,
      requestedAt: now,
      startedAt: now,
      completedAt,
      checkpointId: null,
      contextHandoffId: null,
    },
  });
  yield* projections.apply({
    ...event,
    id: EventId.make("a/" + status + runId),
    type: "run-attempt.updated",
    driver,
    payload: {
      id: attemptId,
      runId,
      attemptOrdinal: 1,
      rootNodeId: nodeId,
      providerInstanceId,
      providerThreadId,
      providerTurnId,
      reason: "initial",
      status,
      startedAt: now,
      completedAt,
    },
  });
  yield* projections.apply({
    ...event,
    id: EventId.make("n/" + status + runId),
    type: "node.updated",
    payload: {
      id: nodeId,
      threadId,
      runId,
      parentNodeId: null,
      rootNodeId: nodeId,
      kind: "root_turn",
      status,
      countsForRun: true,
      providerThreadId,
      providerTurnId,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: now,
      completedAt,
    },
  });
  yield* projections.apply({
    ...event,
    id: EventId.make("t/" + status + runId),
    type: "provider-turn.updated",
    driver,
    payload: {
      id: providerTurnId,
      providerThreadId,
      nodeId,
      runAttemptId: attemptId,
      nativeTurnRef: { driver, nativeId: "native/" + providerTurnId, strength: "strong" },
      ordinal: 1,
      status,
      startedAt: now,
      completedAt,
    },
  });
  return { event, providerSessionId, driver, providerTurnId };
});

const responseFixture = Layer.merge(
  runtimeFixture,
  ProviderReplayHarness.layerWithRegistry(
    { name: "slp-runtime-response" },
    ProviderAdapterRegistry.layerFromAdapters([]),
    { databaseLayer: Sqlite.layerMemory, runEffectWorker: false },
  ),
);
const liveRole = Effect.fn(function* () {
    const role = yield* boundRole;
    const { gate, enqueue, threadId, sql } = role;
    yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,scripts_json,created_at,updated_at)
      VALUES(${scope.projectId},'Fixture','/repo','[]','now','now')`;
    yield* sql`INSERT INTO slp_project_operators(project_id,principal_id,bootstrapped) VALUES(${scope.projectId},'owner:fixture',1)`;
    const turn = yield* enqueue("start", 1);
    yield* gate.send(turn, Effect.void);
    const { event, providerSessionId, driver, providerTurnId } = yield* projectNativeRun(
      turn,
      "running",
    );
    const projections = yield* Projections.ProjectionStoreV2;
    yield* projections.apply({
      ...event,
      id: EventId.make("fixture/thread"),
      type: "thread.created",
      payload: {
        id: threadId,
        projectId: ProjectId.make(scope.projectId),
        title: "Role",
        createdBy: "user",
        creationSource: "web",
        providerInstanceId: event.providerInstanceId,
        modelSelection: { instanceId: event.providerInstanceId, model: selection.model },
        runtimeMode: "approval-required",
        interactionMode: "default",
        branch: null,
        worktreePath: null,
        activeProviderThreadId: ProviderThreadId.make(threadId + "/provider"),
        lineage: { rootThreadId: threadId, parentThreadId: null, relationshipToParent: null },
        forkedFrom: null,
        createdAt: event.occurredAt,
        updatedAt: event.occurredAt,
        archivedAt: null,
        deletedAt: null,
        settledOverride: null,
        settledAt: null,
        snoozedUntil: null,
        snoozedAt: null,
        lastVisitedAt: null,
      },
    });
    yield* projections.apply({
      ...event, id: EventId.make("fixture/session"), type: "provider-session.attached",
      payload: {
        id: providerSessionId, driver, providerInstanceId: event.providerInstanceId, status: "ready", cwd: "/repo",
        model: selection.model, capabilities: CodexProviderCapabilitiesV2, createdAt: event.occurredAt,
        updatedAt: event.occurredAt, lastError: null,
      },
    });
    const question = Effect.fn(function* (ordinal: number, kind: "command" | "file-change" | "user_input") {
      const requestId = RuntimeRequestId.make("request/" + ordinal);
      const nodeId = NodeId.make("approval/" + ordinal);
      const providerThreadId = ProviderThreadId.make(threadId + "/provider");
      yield* projections.apply({
        ...event, nodeId, id: EventId.make("question-node/" + ordinal), type: "node.updated",
        payload: {
          id: nodeId, threadId, runId: event.runId, parentNodeId: event.nodeId, rootNodeId: event.nodeId,
          kind: kind === "user_input" ? "user_input_request" : "approval_request", status: "waiting", countsForRun: false,
          providerThreadId, providerTurnId, nativeItemRef: null, runtimeRequestId: requestId, checkpointScopeId: null,
          startedAt: event.occurredAt, completedAt: null,
        },
      });
      const itemId = TurnItemId.make("approval-item/" + ordinal);
      yield* projections.apply({
        ...event, nodeId, id: EventId.make("question-item/" + ordinal), type: "turn-item.updated",
        payload: {
          id: itemId, threadId, runId: event.runId, nodeId, providerThreadId, providerTurnId, nativeItemRef: null,
          parentItemId: null, ordinal: ordinal + 1, status: "waiting", title: null, startedAt: event.occurredAt,
          completedAt: null, updatedAt: event.occurredAt, requestId,
          ...(kind === "user_input" ? {type: "user_input_request" as const, questions: []} :
            {type: "approval_request" as const, requestKind: kind}),
        },
      });
      yield* projections.apply({
        ...event, nodeId, id: EventId.make("question/" + ordinal), type: "runtime-request.updated",
        payload: {
          id: requestId, nodeId, providerTurnId, nativeRequestRef: { driver, nativeId: "native/" + ordinal, strength: "strong" },
          kind, status: "pending", responseCapability: { type: "live", providerSessionId },
          createdAt: event.occurredAt, resolvedAt: null,
        },
      });
      return { requestId, itemId };
    });
    return { ...role, event, providerSessionId, providerTurnId, driver, projections, question };
});

it.effect.each(["revoked grant", "replaced policy", "expired lease", "fenced host", "changed native request", "stopped run", "changed actor session", "revoked operator"] as const)(
  "keeps the request pending when admission finds a %s",
  (change) => Effect.gen(function* () {
    const { gate, sql, service, actorId, grantId, threadId, event, providerSessionId, question, projections } = yield* liveRole();
    const { requestId, itemId } = yield* question(0, "command");
    const command = { type: "runtime-request.respond" as const, commandId: CommandId.make("operator/answer"), threadId, requestId, decision: "accept" as const };
    yield* gate.responses.plan(command);
    assert.isTrue(yield* checkSlpResponseCommand(sql, command, "command"));
    assert.isTrue(yield* gate.responses.prepare(command, providerSessionId).pipe(Effect.isFailure));
    switch (change) {
      case "revoked grant":
        assert.isTrue(yield* service.revoke({ ...scope, principal: actorId }, grantId, 2));
        break;
      case "replaced policy":
        assert.isTrue(yield* service.setPolicy({ ...policy, revision: 3 }, 2));
        break;
      case "expired lease":
        yield* TestClock.setTime(101);
        break;
      case "fenced host":
        yield* sql`UPDATE slp_resource_hosts SET host_epoch=host_epoch+1`;
        break;
      case "changed native request":
        yield* sql`UPDATE orchestration_v2_projection_runtime_requests SET payload_json=json_set(payload_json,'$.nativeRequestRef.nativeId','other-native-request')
          WHERE thread_id=${threadId} AND runtime_request_id=${requestId}`;
        break;
      case "stopped run":
        yield* sql`UPDATE orchestration_v2_projection_runs SET status='interrupted' WHERE run_id=${event.runId}`;
        break;
      case "revoked operator":
        yield* sql`DELETE FROM slp_project_operators WHERE project_id=${scope.projectId} AND principal_id='owner:fixture'`;
        break;
      case "changed actor session":
        yield* sql`UPDATE slp_role_actors SET provider_session_id='other-session' WHERE actor_id=${actorId}`;
        break;
    }
    assert.isFalse(yield* checkSlpResponseCommand(sql, command, "command"));
    const sink = yield* EventSink.EventSinkV2;
    assert.isTrue(yield* sink.commitCommand({
      commandId: command.commandId, threadId, commandType: command.type, runtimeResponse: command, acceptedAt: event.occurredAt,
      events: [], effects: [{ id: "effect/answer", threadId, commandId: command.commandId,
        request: { type: command.type, requestId, providerSessionId, decision: command.decision, resolveOnDelivery: true } }],
    }).pipe(Effect.isFailure));
    assert.isEmpty(yield* sql`SELECT 1 FROM orchestration_command_receipts WHERE command_id=${command.commandId}`);
    assert.isEmpty(yield* sql`SELECT 1 FROM orchestration_v2_effect_outbox WHERE command_id=${command.commandId}`);
    assert.isEmpty(yield* sql`SELECT 1 FROM orchestration_events WHERE command_id=${command.commandId}`);
    assert.strictEqual((yield* projections.getRuntimeRequest(threadId, requestId))?.status, "pending");
    assert.strictEqual((yield* projections.getTurnItem({ threadId, itemId }))?.status, "waiting");
    let offers = 0;
    const offered = gate.responses.prepare(command, providerSessionId).pipe(Effect.flatMap((permit) => permit.send(Effect.sync(() => offers++))));
    assert.isTrue(yield* offered.pipe(Effect.isFailure));
    assert.strictEqual(offers, 0);
  }).pipe(Effect.provide(runtimeFixture)),
);

it.effect.each(["revocation", "uncertain enqueue"] as const)(
  "preserves pending delivery and fences competing answers after %s",
  (outcome) => Effect.gen(function* () {
    const { gate, service, sql, actorId, grantId, threadId, providerSessionId, question, projections } = yield* liveRole();
    const { requestId, itemId } = yield* question(0, "command");
    const command = { type: "runtime-request.respond" as const, commandId: CommandId.make("human/answer"), threadId, requestId, decision: "accept" as const };
    const orchestrator = yield* Orchestrator.OrchestratorV2;
    yield* gate.responses.plan(command);
    yield* orchestrator.dispatch(command);
    const prepared = yield* gate.responses.prepare(command, providerSessionId);
    let attempts = 0;
    if (outcome === "revocation") assert.isTrue(yield* service.revoke({ ...scope, principal: actorId }, grantId, 2));
    const offer = Effect.sync(() => attempts++).pipe(Effect.andThen(Effect.fail("transport outcome unavailable")));
    assert.isTrue(yield* prepared.send(offer).pipe(Effect.isFailure));
    assert.isTrue(yield* gate.responses.prepare(command, providerSessionId).pipe(Effect.isFailure));
    assert.strictEqual(attempts, outcome === "revocation" ? 0 : 1);
    const [permit] = yield* sql<{state: string}>`SELECT state FROM slp_runtime_response_permits WHERE command_id=${command.commandId}`;
    assert.strictEqual(permit?.state, outcome === "revocation" ? "PLANNED" : "ENQUEUING");
    const retry = { ...command, commandId: CommandId.make("another-click") };
    if (outcome === "revocation") {
      assert.isTrue(yield* gate.responses.plan(retry).pipe(Effect.isFailure));
    } else {
      const canonical = yield* gate.responses.plan(retry);
      assert.strictEqual(canonical, command.commandId);
      assert.isTrue((yield* orchestrator.dispatch({ ...retry, commandId: canonical! })).replayed);
      assert.strictEqual(attempts, 1);
    }
    assert.isTrue(yield* gate.responses.plan({ ...retry, decision: "decline" }).pipe(Effect.isFailure));
    yield* orchestrator.dispatch({ type: "runtime-request.delivery.fail", commandId: CommandId.make(command.commandId + ":delivery-failed"), threadId, requestId });
    assert.strictEqual((yield* projections.getRuntimeRequest(threadId, requestId))?.status, "pending");
    assert.strictEqual((yield* projections.getTurnItem({ threadId, itemId }))?.status, "waiting");
    assert.isTrue(yield* orchestrator.dispatch({
      ...command, type: "runtime-request.delivery.confirm", commandId: CommandId.make(command.commandId + ":delivery-confirmed"),
      sourceCommandId: command.commandId,
    }).pipe(Effect.isFailure));
    assert.strictEqual((yield* projections.getRuntimeRequest(threadId, requestId))?.status, "pending");
  }).pipe(Effect.provide(responseFixture)),
);

const terminalFixture = ProviderEventIngestor.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(
    responseFixture,
    Layer.mock(ProviderInstanceRegistry)({}),
    Layer.mock(GitVcsDriver)({}),
    ThreadCommandExecutor.layer,
    IdAllocator.layer,
  )),
);

it.effect.each(["before offer", "during offer", "after offer", "after confirmation", "interrupted"] as const)(
  "settles a native user-input card truthfully when the provider finishes %s",
  (order) => Effect.gen(function* () {
    const { gate, sql, event, threadId, providerSessionId, providerTurnId, driver, projections, question } = yield* liveRole();
    const { requestId, itemId } = yield* question(0, "user_input");
    const other = yield* question(1, "user_input");
    const command = {
      type: "runtime-request.respond" as const, commandId: CommandId.make("human/answer"), threadId, requestId,
      answers: { choice: { answers: ["blue"] } },
    };
    const orchestrator = yield* Orchestrator.OrchestratorV2;
    const ingestor = yield* ProviderEventIngestor.ProviderEventIngestorV2;
    yield* gate.responses.plan(command);
    yield* orchestrator.dispatch(command);
    const confirmation = {
      ...command, type: "runtime-request.delivery.confirm" as const, sourceCommandId: command.commandId,
      commandId: CommandId.make(command.commandId + ":delivery-confirmed"), answers: { choice: ["blue"] },
    };
    const prepared = yield* gate.responses.prepare(command, providerSessionId);
    const terminal = Effect.fn(function* () {
      const status = order === "interrupted" ? "interrupted" as const : "completed" as const;
      const current = yield* projections.getRunProviderRecords(threadId, event.runId, event.nodeId);
      const turn = current.providerTurns.find((t) => t.id === providerTurnId)!;
      const source = { threadId, providerSessionId, providerInstanceId: event.providerInstanceId, runId: event.runId };
      // Codex can publish both the terminal control and the final provider-turn snapshot.
      const settled = yield* ingestor.ingestNormalized({ ...source, event: {
        type: "turn.terminal", driver, providerTurnId, providerThreadId: turn.providerThreadId, status,
        failure: null, runOrdinal: 1, threadDisposition: "reusable",
      }});
      yield* ingestor.ingestNormalized({ ...source, event: {
        type: "provider_turn.updated", driver, providerTurn: { ...turn, status, completedAt: event.occurredAt },
      }});
      return settled;
    });
    let offers = 0;
    const offer = Effect.sync(() => { offers++; });
    if (order === "before offer") {
      yield* terminal();
      assert.isTrue(yield* prepared.send(offer).pipe(Effect.isFailure));
      assert.isTrue(yield* orchestrator.dispatch(confirmation).pipe(Effect.isFailure));
    } else {
      if (order === "during offer") {
        yield* prepared.send(offer.pipe(Effect.andThen(terminal())));
      } else {
        yield* prepared.send(offer);
      }
      if (order === "after confirmation") yield* orchestrator.dispatch(confirmation);
      if (order !== "during offer") yield* terminal();
      if (order !== "after confirmation") yield* orchestrator.dispatch(confirmation);
    }
    const cancelled = order === "before offer" || order === "interrupted";
    const request = yield* projections.getRuntimeRequest(threadId, requestId);
    assert.strictEqual(request?.status, cancelled ? "cancelled" : "resolved");
    assert.deepEqual(request?.answers, cancelled ? undefined : { choice: ["blue"] });
    const item = yield* projections.getTurnItem({ threadId, itemId });
    const { node } = yield* projections.getRuntimeResponseContext(threadId, requestId);
    assert.strictEqual(node?.status, cancelled ? "cancelled" : "completed");
    assert.strictEqual(item?.status, cancelled ? "cancelled" : "completed");
    assert.strictEqual((yield* projections.getRuntimeRequest(threadId, other.requestId))?.status, "cancelled");
    assert.strictEqual((yield* projections.getTurnItem({ threadId, itemId: other.itemId }))?.status, "cancelled");
    assert.strictEqual(offers, order === "before offer" ? 0 : 1);
    const [count] = yield* sql<{n: number}>`SELECT COUNT(*) AS n FROM orchestration_v2_effect_outbox
      WHERE thread_id=${threadId} AND effect_type='runtime-request.respond'`;
    assert.strictEqual(count?.n, 1);
    const retry = { ...command, commandId: CommandId.make("lost-ack"), answers: {choice: ["blue"]} };
    if (cancelled) assert.isTrue(yield* gate.responses.plan(retry).pipe(Effect.isFailure));
    else assert.strictEqual(yield* gate.responses.plan(retry), command.commandId);
  }).pipe(Effect.provide(terminalFixture)),
);

it.effect("resumes a legacy accepted answer only against its recorded native request", () =>
  Effect.gen(function* () {
    const { gate, sql, event, threadId, providerSessionId, question, projections } = yield* liveRole();
    const { requestId } = yield* question(0, "command");
    const command = { type: "runtime-request.respond" as const, commandId: CommandId.make("legacy/answer"), threadId, requestId, decision: "accept" as const };
    yield* gate.responses.plan(command);
    const legacyDigest = slpProofDigest(JSON.stringify(["command", "accept", null, []]));
    yield* sql`UPDATE slp_runtime_response_permits SET response_digest=${legacyDigest} WHERE command_id=${command.commandId}`;
    const pending = (yield* projections.getRuntimeRequest(threadId, requestId))!;
    const resolution = {
      ...event, id: EventId.make("legacy/resolution"), nodeId: pending.nodeId, type: "runtime-request.updated" as const,
      payload: { ...pending, decision: command.decision, status: "resolved" as const, resolvedAt: event.occurredAt },
    };
    const events = yield* EventStore.EventStoreV2;
    const [stored] = yield* events.append({ commandId: command.commandId, events: [resolution] });
    yield* projections.apply(resolution);
    yield* CommandReceiptStore.CommandReceiptStoreV2.use((receipts) => receipts.upsert({
      commandId: command.commandId, commandType: command.type, threadId, resultSequence: stored!.sequence,
      status: "accepted", acceptedAt: event.occurredAt, error: null,
    })).pipe(Effect.provide(CommandReceiptStore.layer));
    const prepared = yield* gate.responses.prepare(command, providerSessionId);
    const reassigned = { ...resolution, id: EventId.make("legacy/reassigned"), payload: {
      ...resolution.payload, nativeRequestRef: { ...pending.nativeRequestRef!, nativeId: "other" },
    }};
    yield* projections.apply(reassigned);
    assert.isTrue(yield* prepared.send(Effect.die("Unexpected offer")).pipe(Effect.isFailure));
    yield* projections.apply(resolution);
    let offers = 0;
    yield* prepared.send(Effect.sync(() => offers++));
    assert.isTrue((yield* gate.responses.prepare(command, providerSessionId)).delivered);
    assert.strictEqual(offers, 1);
  }).pipe(Effect.provide(runtimeFixture)),
);

it.effect("binds one Human response to its native request, and rechecks Stop at the wire", () =>
  Effect.gen(function* () {
    const { gate, sql, threadId, event, providerSessionId, projections, question } = yield* liveRole();
    const orchestrator = yield* Orchestrator.OrchestratorV2;
    let responses = 0;
    let replayAfterFence = Effect.void;
    let deniedClickAfterFence = Effect.void;
    for (const [ordinal, kind] of (["command", "file-change", "user_input", "command"] as const).entries()) {
      const { requestId, itemId } = yield* question(ordinal, kind);
      const command = {
        type: "runtime-request.respond" as const,
        commandId: CommandId.make("human/" + ordinal),
        threadId,
        requestId,
        ...(kind === "user_input"
          ? { answers: { question: ["blue"] } }
          : { decision: ordinal === 1 ? ("decline" as const) : ("accept" as const) }),
      };
      assert.isFalse(yield* checkSlpResponseCommand(sql, command, kind));
      if (ordinal === 0) {
        const sink = yield* EventSink.EventSinkV2;
        const rejected = {
          ...command,
          commandId: CommandId.make("rejected"),
          decision: "decline" as const,
        };
        const interrupted = { ...rejected, commandId: CommandId.make("interrupted") };
        assert.isTrue(
          yield* gate.responses
            .plan({ ...rejected, feedback: "unsupported by this native request" })
            .pipe(Effect.isFailure),
        );
        yield* gate.responses.plan(rejected);
        yield* sink.commitRejectedCommand({
          commandId: rejected.commandId,
          threadId,
          commandType: command.type,
          rejectedAt: event.occurredAt,
          error: "fixture rejection before admission",
        });
        yield* gate.responses.plan(interrupted);
        assert.isFalse(yield* checkSlpResponseCommand(sql, rejected, kind));
        yield* gate.responses.plan(command);
        assert.isFalse(yield* checkSlpResponseCommand(sql, interrupted, kind));
        const commit = (answer: typeof command) =>
          sink.commitCommand({
            commandId: answer.commandId, threadId, commandType: answer.type, runtimeResponse: answer,
            acceptedAt: event.occurredAt, events: [],
            effects: [{
              id: "effect/" + answer.commandId, commandId: answer.commandId, threadId,
              request: { ...answer, type: "runtime-request.respond", providerSessionId, resolveOnDelivery: true },
            }],
          });
        assert.isTrue(yield* commit(interrupted).pipe(Effect.isFailure));
        assert.strictEqual(
          (yield* projections.getRuntimeRequest(threadId, requestId))?.status,
          "pending",
        );
        assert.isEmpty(
          yield* sql`SELECT * FROM orchestration_command_receipts WHERE command_id=${interrupted.commandId}`,
        );

      }
      yield* gate.responses.plan(command);
      assert.isTrue(yield* checkSlpResponseCommand(sql, command, kind));
      assert.isFalse(
        yield* checkSlpResponseCommand(
          sql,
          { ...command, commandId: CommandId.make("foreign") },
          kind,
        ),
      );
      assert.isFalse(
        yield* checkSlpResponseCommand(sql, { ...command, feedback: "changed response" }, kind),
      );
      yield* orchestrator.dispatch(command);
      const readStatus = () => projections.getRuntimeRequest(threadId, requestId).pipe(Effect.map((r) => r?.status));
      assert.strictEqual(yield* readStatus(), "pending");
      assert.strictEqual((yield* projections.getTurnItem({ threadId, itemId }))?.status, "waiting");
      const confirmation = {
        ...command, type: "runtime-request.delivery.confirm" as const, sourceCommandId: command.commandId,
        commandId: CommandId.make(command.commandId + ":delivery-confirmed"),
      };
      const [queued] = yield* sql<{payload: string}>`SELECT payload_json AS payload FROM orchestration_v2_effect_outbox
        WHERE command_id=${command.commandId}`;
      assert.isTrue(JSON.parse(queued!.payload).resolveOnDelivery);
      const replay = Effect.fn(function* () {
        for (const commandId of [command.commandId, CommandId.make("fresh-click/" + ordinal)]) {
          const click = { ...command, commandId };
          const original = yield* gate.responses.plan(click);
          assert.strictEqual(original, command.commandId);
          const result = yield* orchestrator.dispatch({ ...click, commandId: original! });
          assert.isTrue(result.replayed);
        }
        const [effects] = yield* sql<{count: number}>`SELECT COUNT(*) AS count FROM orchestration_v2_effect_outbox
          WHERE thread_id=${threadId} AND effect_type='runtime-request.respond' AND json_extract(payload_json,'$.requestId')=${requestId}`;
        assert.strictEqual(effects?.count, 1);
        const changed = kind === "user_input"
          ? { ...command, answers: { question: ["red"] } }
          : { ...command, decision: command.decision === "accept" ? "decline" as const : "accept" as const };
        assert.isTrue(yield* gate.responses.plan(changed).pipe(Effect.isFailure));
      });
      yield* replay();
      assert.isTrue(yield* gate.responses.prepare(command, "wrong-session").pipe(Effect.isFailure));
      const permitted = yield* gate.responses.prepare(command, providerSessionId);
      assert.isFalse(permitted.delivered);
      if (ordinal === 3) {
        yield* gate.withMission(
          scope.projectId,
          scope.missionId,
          sql`UPDATE slp_missions SET generation=1,status='STOPPING' WHERE mission_id=${scope.missionId}`,
        );
        assert.isTrue(yield* permitted.send(Effect.sync(() => responses++)).pipe(Effect.isFailure));
        yield* orchestrator.dispatch({
          type: "runtime-request.delivery.fail", commandId: CommandId.make(command.commandId + ":delivery-failed"), threadId, requestId,
        });
        assert.strictEqual(yield* readStatus(), "pending");
        const [failure] = yield* sql<{title: string}>`SELECT json_extract(payload_json,'$.title') AS title
          FROM orchestration_v2_projection_turn_items WHERE thread_id=${threadId} AND type='error'`;
        assert.strictEqual(failure?.title, "Answer delivery not confirmed");
        assert.isTrue(yield* orchestrator.dispatch(confirmation).pipe(Effect.isFailure));
      } else {
        yield* permitted.send(Effect.sync(() => responses++));
        yield* replay();
        assert.strictEqual(yield* readStatus(), "pending");
        assert.isTrue((yield* gate.responses.prepare(command, providerSessionId)).delivered);
        yield* orchestrator.dispatch(confirmation);
        assert.strictEqual(yield* readStatus(), "resolved");
        yield* replay();
        assert.strictEqual((yield* projections.getTurnItem({ threadId, itemId }))?.status, ordinal === 1 ? "cancelled" : "completed");
        assert.isFalse(yield* checkSlpResponseCommand(sql, command, kind));
        assert.isEmpty(yield* sql`SELECT 1 FROM orchestration_v2_effect_outbox WHERE command_id=${confirmation.commandId}`);
        if (ordinal === 0) {
          assert.strictEqual(yield* gate.responses.plan(command), command.commandId);
          const click = { ...command, commandId: CommandId.make("second-ui-click") };
          assert.strictEqual(yield* gate.responses.plan(click), command.commandId);
          assert.isTrue(
            yield* gate.responses.plan({ ...click, decision: "decline" }).pipe(Effect.isFailure),
          );
          deniedClickAfterFence = gate.responses.plan(click).pipe(
            Effect.isFailure,
            Effect.map((denied) => assert.isTrue(denied)),
          );
        }
        replayAfterFence = gate.responses.prepare(command, providerSessionId).pipe(
          Effect.map((p) => assert.isTrue(p.delivered)),
          Effect.orDie,
        );
      }
    }
    yield* replayAfterFence;
    yield* deniedClickAfterFence;
    assert.strictEqual(responses, 3);
  }).pipe(Effect.provide(responseFixture)),
);

it.effect(
  "queues the third native role without consuming an outbox send and preserves a Stop fence",
  () =>
    Effect.gen(function* () {
      const {
        sql,
        gate,
        enqueue,
        reserve,
        accountA,
        resources,
        intents,
        bindings,
        roles,
        authority,
        plan,
        auth,
        manifest,
      } = yield* boundRole;
      const first = yield* enqueue("start", 1);
      yield* gate.send(first, Effect.void);
      const base = yield* intents.get("intent/1");
      if (!base) throw new Error("Missing original intent");
      const nativeTarget = Effect.fn(function* (role: "Supervisor" | "Reviewer") {
        const [actor] = yield* sql<{
          id: string;
        }>`SELECT actor_id AS id FROM slp_role_actors WHERE role=${role}`;
        const id = actor!.id,
          threadId = ThreadId.make("thread/" + role),
          operationId = "operation/" + role;
        yield* sql`INSERT INTO slp_operations VALUES(${operationId},${scope.projectId},${scope.missionId},'lead',
        'slp.supervisor.request',${role},'hash','{"generation":0,"actor":{"taskId":null,"attemptId":null}}')`;
        if (role === "Supervisor")
          yield* roles.planThread(
            { ...scope, taskId: null, attemptId: null },
            id,
            operationId,
            null,
            threadId,
            accountA,
          );
        else {
          // The review contract is tested separately. This local fixture seeds an already assigned Reviewer.
          yield* sql`UPDATE slp_role_actors SET thread_id=${threadId},provider_instance_id=${accountA},planned_operation_id=${operationId}
          WHERE actor_id=${id}`;
        }
        const decision = yield* reserve(id, role);
        if (decision.state !== "RESERVED") throw new Error(JSON.stringify(decision));
        const lease = decision.lease,
          handle = { ...lease, leaseId: lease.id };
        const owner = { ...auth, principal: id };
        assert.isDefined(yield* resources.beginProvisioning(scope, handle, owner));
        assert.strictEqual(
          (yield* resources.activate(
            scope,
            {
              ...handle,
              profile: "WORKTREE",
              manifestDigest: manifest,
              enforcementProbeDigest: null,
              effectiveCapabilities: [],
              effectiveLimits: {},
            },
            owner,
          )).state,
          "ACTIVE",
        );
        const nextPlan = {
          ...plan,
          bindingId: "binding/" + role,
          resourceLeaseRef: lease.id,
          accountUseGrantRef: "grant/" + role,
        };
        const messageId = MessageId.make("message/" + role);
        const intent = {
          ...base,
          operationId,
          threadId,
          messageId,
          bindingId: nextPlan.bindingId,
          intentId: "intent/" + role,
          commandId: CommandId.make("command/" + role),
          plan: nextPlan,
        };
        yield* sql.withTransaction(
          Effect.gen(function* () {
            assert.isTrue(yield* bindings.plan(intent, { roleActorId: id }));
            assert.isTrue(
              yield* resources.bindRoleInTransaction({ ...scope, ...nextPlan, roleActorId: id }),
            );
            yield* intents.add(intent, "1970-01-01T00:00:00.000Z");
          }),
        );
        const claim = yield* intents.claim("worker", "normal");
        assert.strictEqual(claim?.intent.intentId, intent.intentId);
        const pin = yield* roles.instruction(threadId);
        const turn = {
          ...first,
          threadId,
          messageId,
          launch: {
            ...first.launch,
            providerSessionId: "mcp/" + role,
            runId: "run/" + role,
            instruction: pin!.instruction,
          },
        };
        return { turn, claim: claim!, intent };
      });
      const second = yield* nativeTarget("Supervisor");
      yield* gate.send(second.turn, Effect.void);
      const third = yield* nativeTarget("Reviewer");
      let offers = 0;
      assert.isTrue(
        yield* gate
          .send(
            third.turn,
            Effect.sync(() => offers++),
          )
          .pipe(Effect.isFailure),
      );
      const source = yield* makeSlpDispatchWorkSource(
        intents,
        gate,
        {
          lookup: () => Effect.succeed({ kind: "absent" }),
          forward: () =>
            Effect.sync(() => {
              offers++;
            }),
        },
        resources,
        { authorize: authority.authorize },
      );
      yield* source.execute(third.claim);
      assert.strictEqual((yield* intents.get(third.intent.intentId))?.state, "PREPARED");
      assert.strictEqual(offers, 0);
      assert.lengthOf(yield* gate.slots.holders(scope), 2);
      yield* gate.withMission(
        scope.projectId,
        scope.missionId,
        sql.withTransaction(
          Effect.gen(function* () {
            yield* sql`UPDATE slp_missions SET generation=1,status='STOPPING' WHERE mission_id=${scope.missionId}`;
            yield* bindings.revoke(scope.projectId, scope.missionId, 0);
            yield* intents.cancelPrepared(scope.projectId, scope.missionId, 0);
          }),
        ),
      );
      assert.strictEqual((yield* intents.get(third.intent.intentId))?.state, "CANCELLED");
      assert.isFalse(yield* intents.deferForCapacity(third.claim));
      assert.lengthOf(yield* gate.slots.holders(scope), 2);
    }).pipe(Effect.provide(runtimeFixture)),
);
