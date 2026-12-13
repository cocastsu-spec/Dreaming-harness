import { assert, it } from "@effect/vitest";
import { CommandId, MessageId, RunId, ThreadId } from "@t3tools/contracts";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Ref from "effect/Ref";
import * as SqlClient from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";

import * as EffectOutbox from "../orchestration-v2/EffectOutbox.ts";
import * as EffectWorker from "../orchestration-v2/EffectWorker.ts";
import { runMigrations } from "../persistence/Migrations.ts";
import * as Sqlite from "../persistence/Sqlite.ts";
import {
  makeSlpCommandUow,
  type SlpAuthenticatedContext,
  type SlpForwardPlan,
} from "./persistence/SlpCommandUow.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRuntimeBindings, type SlpSendPermit } from "./persistence/SlpRuntimeBindings.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { seedPreR1Mission } from "./preR1Mission.testkit.ts";
import type { SlpDispatchWorkSource } from "./integrations/SlpDispatchWorkSource.ts";
import type {
  SlpAdmissionBridge,
  SlpAdmissionEvidence,
} from "./integrations/SlpT3AdmissionBridge.ts";
import type {
  AllocationReadback,
  DrainEvidence,
  HostBudget,
  LeaseHandle,
  ResourceAuthority,
  ResourceLease,
  ResourceRequest,
} from "./domain/allocations/ResourceAdmission.ts";

const projectId = "project:fixture";
const missionId = "mission:fixture";
const actor: SlpAuthenticatedContext = {
  projectId,
  principalId: "principal:original",
  stableOperationOwnerId: "lead:fixture",
  role: "Lead",
};

const workspaceCommit = "1298f6b3969f8c915453e2b7d0c37a8013863a88";
const resourceDigest = `sha256:${"a".repeat(64)}`;
const leaseCapacity = { cpuUnits: 1, ramMiB: 256, diskMiB: 0, pids: 8, gpuSlots: 0 };
const host: HostBudget = {
  hostId: "fixture-host",
  hostEpoch: 1,
  capacity: leaseCapacity,
  reservedForUser: { cpuUnits: 0, ramMiB: 0, diskMiB: 0, pids: 0, gpuSlots: 0 },
  maxBackgroundLeases: 1,
  observedAt: 0,
  validUntil: 100_000,
  leaseDurationMs: 100,
  probes: [],
};
const resourceAuthority: ResourceAuthority = {
  principal: "engineer:fixture",
  hostEpoch: 1,
  jobGeneration: 0,
  authorityRevision: 1,
};

function resourceOffer(suffix: string) {
  const request: ResourceRequest = {
    jobId: `job:${suffix}`,
    missionId: missionId + suffix,
    taskId: `task:fixture${suffix}`,
    attemptId: `attempt:fixture${suffix}`,
    phase: "test",
    baseCommit: workspaceCommit,
    candidateDigest: resourceDigest,
    jobGeneration: 0,
    authorityRevision: 1,
    operationKey: `operation:${suffix}`,
    deadline: 100_000,
    priority: "normal",
    requirements: {
      profile: "WORKTREE",
      capabilities: [],
      capacity: leaseCapacity,
      resourceKeys: ["port:3000"],
    },
  };
  return {
    scope: {
      projectId,
      missionId: request.missionId,
      generation: 0,
      environmentId: "environment:fixture",
    },
    request,
    leaseId: `lease:${suffix || "fixture"}`,
    allocationId: `allocation:${suffix || "fixture"}`,
  };
}

const leaseHandle = (lease: ResourceLease): LeaseHandle => ({
  leaseId: lease.id,
  allocationId: lease.allocationId,
  hostEpoch: lease.hostEpoch,
  fencingToken: lease.fencingToken,
});
const resourceReadback = (handle: LeaseHandle): AllocationReadback => ({
  ...handle,
  profile: "WORKTREE",
  enforcementProbeDigest: null,
  manifestDigest: resourceDigest,
  effectiveCapabilities: [],
  effectiveLimits: {},
});
const drainProof = (handle: LeaseHandle): DrainEvidence => ({
  ...handle,
  digest: resourceDigest,
  provisioningFenced: true,
  processesStopped: true,
  inputFenced: true,
  artifactsRetained: true,
});

const plan: SlpForwardPlan = {
  bindingId: "binding:fixture",
  environmentId: "environment:fixture",
  grantRevision: 1,
  accountUseGrantRef: "grant:fixture",
  resourceLeaseRef: "lease:fixture",
  requestedProfileRef: "profile:fixture",
  effectiveProfileRef: resourceDigest,
  workspaceBase: "refs/heads/main",
  input: {
    origin: { runId: "run:workflow", workflow: "slp", step: "fixture" },
    title: "Fixture thread",
    prompt: "Fixture request",
    outputSchema: undefined,
    model: { instanceId: "codex", model: "fixture" },
    project: projectId,
    environment: "environment:fixture",
    thread: undefined,
    launch: {
      workspace: { type: "worktree", baseRef: "refs/heads/main" },
      runtimeMode: "full-access",
      interactionMode: "default",
    },
  },
};

function command(
  action: "slp.mission.create" | "slp.task.assign" | "slp.mission.stop",
  suffix = "",
) {
  const envelope = {
    schemaVersion: 1,
    commandId: `command:${action}${suffix}`,
    operationKey: `operation:${action}${suffix}`,
    correlationId: `correlation:${action}${suffix}`,
    expectedVersion: action === "slp.mission.create" ? 0 : 1,
    target: {
      projectId,
      missionId: missionId + suffix,
      generation: 0,
      taskId: null,
      attemptId: null,
    },
  };
  switch (action) {
    case "slp.mission.create":
      return { ...envelope, action, payload: { objective: "Fixture", scope: "test" } };
    case "slp.task.assign":
      return {
        ...envelope,
        action,
        target: {
          ...envelope.target,
          taskId: "task:fixture" + suffix,
          attemptId: "attempt:fixture" + suffix,
        },
        payload: {
          assignmentId: "assignment:fixture" + suffix,
          engineerId: "engineer:fixture",
          workspaceRef: "workspace:fixture",
        },
      };
    case "slp.mission.stop":
      return { ...envelope, action, payload: { reason: "Stopped by fixture" } };
  }
}

const testLayer = EffectOutbox.layer.pipe(Layer.provideMerge(Sqlite.layerMemory));

const makeFixture = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const outbox = yield* EffectOutbox.EffectOutboxV2;
  const published = yield* Ref.make(0);
  const admitted = yield* Ref.make<ReadonlyArray<string>>([]);
  const stops = yield* Ref.make<ReadonlyArray<string>>([]);
  const knownAdmissions = new Map<string, RunId>();
  // The target records admission independently of the source's accepted/uncertain state.
  const bridge: SlpAdmissionBridge = {
    lookup: (intent) =>
      Effect.sync<SlpAdmissionEvidence>(() => {
        const runId = knownAdmissions.get(intent.commandId);
        return runId === undefined
          ? { kind: "absent" }
          : { kind: "accepted", receiptRef: intent.commandId, runId };
      }),
    forward: (intent) =>
      Effect.gen(function* () {
        if (intent.action === "stop") {
          assert.isNotNull(intent.runId);
          yield* Ref.update(stops, (seen) => [...seen, intent.runId!]);
        } else {
          yield* Ref.update(admitted, (seen) => [...seen, intent.commandId]);
        }
        const runId =
          intent.runId ??
          knownAdmissions.get(intent.commandId) ??
          RunId.make(knownAdmissions.size === 0 ? "run:fixture" : `run:${intent.commandId}`);
        knownAdmissions.set(intent.commandId, runId);
      }),
  };
  const bindings = makeSlpRuntimeBindings(sql);
  const authorizeSend = (permit: SlpSendPermit): Effect.Effect<boolean> =>
    reservations
      .canDispatch({ ...permit, generation: permit.expectedGeneration })
      .pipe(Effect.orElseSucceed(() => false));
  const gate = yield* makeSlpNativeSendGate(bindings, authorizeSend);
  const reservations = makeSlpResourceReservations(sql, "epoch:1", gate.withMission);
  const intents = makeSlpIntentStore(sql, { serverEpoch: "epoch:1" });
  const uow = makeSlpCommandUow(
    sql,
    intents,
    bindings,
    gate,
    reservations,
    () => Ref.update(published, (count) => count + 1),
    ({ projectId: resolvingProject, baseRef }) =>
      Effect.sync(() => {
        assert.equal(resolvingProject, projectId);
        assert.equal(baseRef, plan.workspaceBase);
        return workspaceCommit;
      }),
  );
  const reserveAssignment = (
    suffix: string,
    input: SlpForwardPlan,
    assignment = { missionId: missionId + suffix, engineerId: resourceAuthority.principal },
  ) =>
    Effect.gen(function* () {
      const { scope, request, leaseId, allocationId } = resourceOffer(suffix);
      const accountGrantRef = {
        accountId: "account:fixture",
        grantId: input.accountUseGrantRef,
        policyRevision: input.grantRevision,
        permissionGeneration: 1,
      };
      const authority = {
        ...resourceAuthority,
        principal: assignment.engineerId,
        accountGrant: { ref: accountGrantRef, expiresAt: 100_000, maxConcurrent: 10 },
      };
      const requirements = {
        ...request.requirements,
        profile: "PROCESS" as const,
        resourceKeys: [`provider-profile:fixture${suffix}`],
      };
      const budget: HostBudget = {
        ...host,
        leaseDurationMs: 90_000,
        capacity: { ...leaseCapacity, cpuUnits: 10, ramMiB: 2560, pids: 80 },
        probes: [
          {
            profile: "PROCESS",
            digest: resourceDigest,
            capabilities: ["credentials"],
            enforceableLimits: ["cpuUnits", "ramMiB", "pids"],
          },
        ],
      };
      const allocationScope = {
        ...scope,
        missionId: assignment.missionId,
        environmentId: input.environmentId,
      };
      const reserved = yield* reservations.reserve(
        {
          scope: allocationScope,
          request: { ...request, missionId: assignment.missionId, requirements, accountGrantRef },
          leaseId,
          allocationId,
        },
        authority,
        budget,
      );
      if (reserved.state !== "RESERVED")
        throw new Error(`Fixture reservation was ${reserved.state}`);
      const handle = leaseHandle(reserved.lease);
      const provisioning = yield* reservations.beginProvisioning(
        allocationScope,
        handle,
        authority,
      );
      assert.equal(provisioning?.state, "PROVISIONING");
      const active = yield* reservations.activate(
        allocationScope,
        {
          ...resourceReadback(handle),
          profile: "PROCESS",
          enforcementProbeDigest: resourceDigest,
          effectiveCapabilities: ["credentials"],
          effectiveLimits: { cpuUnits: 1, ramMiB: 256, pids: 8 },
        },
        authority,
      );
      assert.equal(active.state, "ACTIVE");
      return { ...input, resourceLeaseRef: leaseId, effectiveProfileRef: resourceDigest };
    });
  const createHistoricalMission = (suffix = "") =>
    sql
      .withTransaction(
        seedPreR1Mission(sql, projectId, missionId + suffix, actor.stableOperationOwnerId),
      )
      .pipe(Effect.andThen(Ref.update(published, (n) => n + 1)));
  const queued = (suffix = "", input = plan) =>
    Effect.gen(function* () {
      yield* createHistoricalMission(suffix);
      const backed = yield* reserveAssignment(suffix, input);
      return yield* uow.commit(command("slp.task.assign", suffix), actor, backed);
    });
  const makeSource = (options?: {
    bridge?: SlpAdmissionBridge;
    serverEpoch?: string;
    ownerEvidence?: "intact" | "unknown" | "waiting";
  }) =>
    Effect.gen(function* () {
      const { makeSlpDispatchWorkSource } = yield* Effect.promise(
        () => import("./integrations/SlpDispatchWorkSource.ts"),
      );
      return yield* makeSlpDispatchWorkSource(
        options?.serverEpoch === undefined
          ? intents
          : makeSlpIntentStore(sql, { serverEpoch: options.serverEpoch }),
        gate,
        options?.bridge ?? bridge,
        reservations,
        { authorize: () => Effect.succeed(options?.ownerEvidence ?? "intact") },
      );
    });
  return {
    sql,
    outbox,
    published,
    admitted,
    stops,
    knownAdmissions,
    bindings,
    gate,
    intents,
    uow,
    reservations,
    reserveAssignment,
    createHistoricalMission,
    queued,
    makeSource,
  };
});

function provideDatabase<A, E, R>(effect: Effect.Effect<A, E, R>) {
  return effect.pipe(Effect.provide(testLayer));
}

function withWorker<A, E, R>(
  source: SlpDispatchWorkSource["Service"],
  effect: Effect.Effect<A, E, R>,
  executeNative: EffectWorker.OrchestrationEffectExecutorV2["Service"]["execute"] = () =>
    Effect.void,
) {
  return Effect.gen(function* () {
    const { SlpDispatchWorkSource } = yield* Effect.promise(
      () => import("./integrations/SlpDispatchWorkSource.ts"),
    );
    const dependencies = Layer.merge(
      Layer.succeed(SlpDispatchWorkSource, source),
      Layer.succeed(EffectWorker.OrchestrationEffectExecutorV2, { execute: executeNative }),
    );
    return yield* effect.pipe(Effect.provide(EffectWorker.layer.pipe(Layer.provide(dependencies))));
  });
}

it.effect(
  "frozen workspace records the resolved commit in the stored assignment and strategy",
  () =>
    provideDatabase(
      Effect.gen(function* () {
        const f = yield* makeFixture;
        const receipt = yield* f.queued();
        const intent = yield* f.intents.get(receipt.intentIds[0]!);
        assert.equal(intent?.plan?.workspaceBase, workspaceCommit);
        assert.deepEqual(intent?.input?.launch?.workspace, {
          type: "worktree",
          baseRef: workspaceCommit,
          frozenBaseCommit: workspaceCommit,
        });
      }),
    ),
);

it.effect("TX01 rolls back domain, receipt, intent, binding and stream together", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      yield* f.createHistoricalMission();
      const backed = yield* f.reserveAssignment("", plan);
      yield* f.sql`CREATE TRIGGER fail_receipt BEFORE INSERT ON slp_operations
      BEGIN SELECT RAISE(ABORT, 'fixture failure after staged changes'); END`;
      const exit = yield* Effect.exit(f.uow.commit(command("slp.task.assign"), actor, backed));
      assert.isTrue(Exit.isFailure(exit));
      assert.deepEqual(yield* f.sql`SELECT binding_id, state FROM slp_resource_reservations`, [
        { binding_id: null, state: "ACTIVE" },
      ]);
      for (const table of [
        "slp_tasks",
        "slp_attempts",
        "slp_assignments",
        "slp_dispatch_intents",
        "slp_runtime_bindings",
        "slp_message_permits",
      ]) {
        const rows = yield* f.sql<{ count: number }>`SELECT COUNT(*) AS count FROM ${f.sql(table)}`;
        assert.equal(rows[0]?.count, 0, table);
      }
      const missions = yield* f.sql<{ version: number }>`SELECT version FROM slp_missions`;
      assert.equal(missions[0]?.version, 1);
      for (const table of ["slp_operations", "slp_events"]) {
        const rows = yield* f.sql<{ count: number }>`SELECT COUNT(*) AS count FROM ${f.sql(table)}`;
        assert.equal(rows[0]?.count, 1, table);
      }
      assert.equal(yield* Ref.get(f.published), 1);
    }),
  ),
);

it.effect("TX02 the existing daemon sees committed work even without its wake hint", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const ack = yield* f.queued();
      const reached = yield* Deferred.make<void>();
      const source = yield* f.makeSource();
      const recordingSource = {
        ...source,
        execute: (claim: Parameters<typeof source.execute>[0]) =>
          source.execute(claim).pipe(Effect.tap(() => Deferred.succeed(reached, undefined))),
      };
      yield* withWorker(
        recordingSource,
        Effect.gen(function* () {
          const daemon = yield* Effect.forkScoped(
            EffectWorker.runDaemonWithOptions({ concurrency: 1 }),
          );
          yield* Deferred.await(reached);
          yield* Fiber.interrupt(daemon);
        }).pipe(Effect.scoped),
      );
      assert.equal(yield* Ref.get(f.admitted).pipe(Effect.map((ids) => ids.length)), 1);
      assert.equal((yield* f.intents.get(ack.intentIds[0]!))?.state, "ACCEPTED");
    }),
  ),
);

it.effect("TX03 concurrent claims choose one owner and reject a stale settlement", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const ack = yield* f.queued();
      const ready = yield* Ref.make(0);
      const go = yield* Deferred.make<void>();
      const competingClaim = (workerId: string) =>
        Effect.gen(function* () {
          if ((yield* Ref.updateAndGet(ready, (count) => count + 1)) === 2) {
            yield* Deferred.succeed(go, undefined);
          }
          yield* Deferred.await(go);
          return yield* f.intents.claim(workerId, "normal");
        });
      const claims = yield* Effect.all([competingClaim("worker:1"), competingClaim("worker:2")], {
        concurrency: "unbounded",
      });
      const active = claims.filter((claim) => claim !== undefined);
      assert.lengthOf(active, 1);
      const won = active[0]!;
      assert.equal(won.intent.intentId, ack.intentIds[0]);
      assert.equal(won.attempt, 1);
      assert.equal(won.serverEpoch, "epoch:1");
      assert.isFalse(yield* f.intents.settle({ ...won, attempt: 0 }, { state: "CANCELLED" }));
      assert.isTrue(yield* f.intents.settle(won, { state: "CANCELLED" }));
    }),
  ),
);

it.effect("TX04 after a pre-call crash an intact owner admits the same planned IDs", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const ack = yield* f.queued();
      const before = yield* f.intents.claim("worker:old", "normal");
      assert.isDefined(before);
      const source = yield* f.makeSource({ serverEpoch: "epoch:2" });
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.isTrue(yield* worker.runRecoveryOnce);
        }),
      );
      assert.deepEqual(yield* Ref.get(f.admitted), [before!.intent.commandId]);
      const after = yield* f.intents.get(ack.intentIds[0]!);
      assert.equal(after?.state, "ACCEPTED");
      assert.equal(after?.threadId, before!.intent.threadId);
      assert.equal(after?.messageId, before!.intent.messageId);
    }),
  ),
);

it.effect("TX06 and TX12 ambiguous history leaves an intent uncertain without a target call", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const ack = yield* f.queued();
      const source = yield* f.makeSource({ ownerEvidence: "unknown" });
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 1);
        }),
      );
      assert.deepEqual(yield* Ref.get(f.admitted), []);
      assert.equal((yield* f.intents.get(ack.intentIds[0]!))?.state, "UNCERTAIN");
      assert.isTrue(yield* f.intents.requestReconciliation(ack.intentIds[0]!));
      const recovered = yield* f.makeSource({ serverEpoch: "epoch:2", ownerEvidence: "intact" });
      yield* withWorker(
        recovered,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.isTrue(yield* worker.runRecoveryOnce);
        }),
      );
      assert.deepEqual(yield* Ref.get(f.admitted), []);
      assert.equal((yield* f.intents.get(ack.intentIds[0]!))?.state, "UNCERTAIN");
    }),
  ),
);

it.effect("rechecks a waiting account after the claim deadline before forwarding", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const receipt = yield* f.queued();
      const waiting = yield* f.makeSource({ ownerEvidence: "waiting" });
      const claim = yield* waiting.claim("worker:account", "normal");
      assert.isDefined(claim);
      yield* waiting.execute(claim);
      assert.deepEqual(yield* Ref.get(f.admitted), []);
      assert.isUndefined(yield* waiting.claim("worker:account", "normal"));
      yield* TestClock.adjust(Duration.seconds(30));

      const ready = yield* f.makeSource();
      const retry = yield* ready.claim("worker:account", "normal");
      assert.isDefined(retry);
      assert.equal(retry.intent.intentId, receipt.intentIds[0]);
      yield* ready.execute(retry);
      assert.lengthOf(yield* Ref.get(f.admitted), 1);
      assert.equal((yield* f.intents.get(retry.intent.intentId))?.state, "ACCEPTED");
    }),
  ),
);

it.effect("TX07–TX09 Stop fences pending and delayed callbacks and preserves earlier enqueue", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const ack = yield* f.queued();
      yield* f.intents.claim("worker:fixture", "normal");
      const intent = (yield* f.intents.get(ack.intentIds[0]!))!;
      const entered = yield* Deferred.make<void>();
      const resume = yield* Deferred.make<void>();
      const sends = yield* Ref.make(0);
      const target = {
        ownership: "slp" as const,
        threadId: intent.threadId,
        messageId: intent.messageId!,
      };
      const transport = Ref.update(sends, (count) => count + 1);
      yield* f.gate.send(target, transport);
      f.knownAdmissions.set(intent.commandId, RunId.make("run:fixture"));
      const pending = yield* Effect.forkChild(
        Deferred.succeed(entered, undefined).pipe(
          Effect.andThen(Deferred.await(resume)),
          Effect.andThen(f.gate.send(target, transport)),
          Effect.exit,
        ),
      );
      yield* Deferred.await(entered);
      yield* f.uow.commit({ ...command("slp.mission.stop"), expectedVersion: 2 }, actor);
      yield* Deferred.succeed(resume, undefined);
      assert.isTrue(Exit.isFailure(yield* Fiber.join(pending)));
      for (const origin of ["approval", "nudge", "recovery", "timer"] as const) {
        assert.isTrue(
          Exit.isFailure(yield* Effect.exit(f.gate.send({ ...target, origin }, transport))),
        );
      }
      assert.equal(yield* Ref.get(sends), 1);
      assert.equal((yield* f.intents.get(intent.intentId))?.state, "FORWARDED");
      const other = yield* f.queued(":unrelated", { ...plan, bindingId: "binding:unrelated" });
      const otherIntent = (yield* f.intents.get(other.intentIds[0]!))!;
      const otherSource = yield* f.makeSource();
      yield* withWorker(
        otherSource,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          yield* worker.drain();
        }),
      );
      assert.deepEqual(yield* Ref.get(f.stops), ["run:fixture"]);
      yield* f.gate.send(
        { ownership: "slp", threadId: otherIntent.threadId, messageId: otherIntent.messageId! },
        transport,
      );
      assert.equal(yield* Ref.get(sends), 2);
    }),
  ),
);

it.effect(
  "TX10 an authorized successor replays the receipt but foreign actors and payload changes fail",
  () =>
    provideDatabase(
      Effect.gen(function* () {
        const f = yield* makeFixture;
        const ack = yield* f.queued();
        const retry = {
          ...command("slp.task.assign"),
          commandId: "command:retry",
          expectedVersion: 0,
        };
        const successor = { ...actor, principalId: "principal:successor" };
        const staleVersion = yield* Effect.flip(
          f.uow.commit(
            { ...retry, operationKey: "operation:conflicting-assignment" },
            successor,
            plan,
          ),
        );
        assert.equal(staleVersion.code, "VERSION_CONFLICT");
        yield* f.uow.commit({ ...command("slp.mission.stop"), expectedVersion: 2 }, actor);
        assert.deepEqual(yield* f.uow.commit(retry, successor), ack);
        const staleGeneration = yield* Effect.flip(
          f.uow.commit(
            { ...retry, operationKey: "operation:after-stop", expectedVersion: 3 },
            successor,
            plan,
          ),
        );
        assert.equal(staleGeneration.code, "STALE_GENERATION");
        const foreign = yield* Effect.flip(
          f.uow.commit(retry, { ...successor, stableOperationOwnerId: "lead:foreign" }),
        );
        assert.equal(foreign.code, "SCOPE_DENIED");
        const changed = yield* Effect.flip(
          f.uow.commit(
            {
              ...retry,
              payload: { ...retry.payload, engineerId: "engineer:new" },
            },
            successor,
          ),
        );
        assert.equal(changed.code, "IDEMPOTENCY_CONFLICT");
        const spoof = yield* Effect.flip(
          f.uow.commit({ ...retry, role: "Lead" }, { ...successor, role: "Engineer" }),
        );
        assert.equal(spoof.code, "VALIDATION_ERROR");
      }),
    ),
);

it.effect("TX10 same Engineer continuation preserves the accepted assignment and runs once", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const startReceipt = yield* f.queued();
      const source = yield* f.makeSource();
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 1);
          const start = (yield* f.intents.get(startReceipt.intentIds[0]!))!;
          assert.equal(start.state, "ACCEPTED");

          const continuation = {
            ...command("slp.task.assign"),
            commandId: "command:fixture:continuation",
            operationKey: "operation:fixture:continuation",
            correlationId: "correlation:fixture:continuation",
            expectedVersion: startReceipt.version,
          };
          const next = yield* f.uow.commit(continuation, actor, {
            ...plan,
            workspaceBase: workspaceCommit,
            input: {
              ...plan.input,
              thread: start.threadId,
              launch: undefined,
              prompt: "Continue the fixture",
            },
          });
          assert.notEqual(next.operationId, startReceipt.operationId);
          assert.equal(next.version, startReceipt.version + 1);
          assert.deepEqual(yield* f.uow.commit(continuation, actor), next);

          const [assignment] = yield* f.sql`
            SELECT a.assignment_id AS assignmentId, a.engineer_id AS engineerId,
              a.workspace_ref AS workspaceRef, a.active, b.thread_id AS threadId
            FROM slp_assignments AS a
            JOIN slp_runtime_bindings AS b ON b.assignment_id = a.assignment_id
            WHERE a.project_id = ${projectId} AND a.mission_id = ${missionId}
          `;
          assert.deepEqual(assignment, {
            assignmentId: "assignment:fixture",
            engineerId: "engineer:fixture",
            workspaceRef: "workspace:fixture",
            active: 1,
            threadId: start.threadId,
          });
          const assignmentCount = yield* f.sql<{
            readonly count: number;
          }>`SELECT COUNT(*) AS count FROM slp_assignments`;
          assert.equal(assignmentCount[0]?.count, 1);

          const prepared = (yield* f.intents.get(next.intentIds[0]!))!;
          assert.equal(prepared.state, "PREPARED");
          assert.equal(prepared.action, "continue");
          assert.equal(prepared.threadId, start.threadId);
          assert.equal(prepared.bindingId, start.bindingId);
          assert.equal(prepared.plan?.workspaceBase, start.plan?.workspaceBase);
          assert.equal(prepared.input?.thread, start.threadId);
          assert.isUndefined(prepared.input?.launch);
          assert.notEqual(prepared.commandId, start.commandId);
          assert.notEqual(prepared.messageId, start.messageId);

          assert.equal(yield* worker.drain(), 1);
          assert.equal((yield* f.intents.get(prepared.intentId))?.state, "ACCEPTED");
          assert.deepEqual(yield* f.uow.commit(continuation, actor), next);
          assert.equal(yield* worker.drain(), 0);
          assert.deepEqual(yield* Ref.get(f.admitted), [start.commandId, prepared.commandId]);
          assert.deepEqual(yield* f.intents.get(start.intentId), start);
        }),
      );
    }),
  ),
);

it.effect("TX11 a failed local settlement reconciles native acceptance without a second call", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const ack = yield* f.queued();
      yield* f.sql`CREATE TRIGGER fail_accept BEFORE UPDATE OF state ON slp_dispatch_intents
      WHEN NEW.state = 'ACCEPTED' BEGIN SELECT RAISE(ABORT, 'fixture settlement failure'); END`;
      const source = yield* f.makeSource();
      assert.isTrue(
        Exit.isFailure(
          yield* withWorker(
            source,
            Effect.gen(function* () {
              const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
              return yield* Effect.exit(worker.runOnce());
            }),
          ),
        ),
      );
      yield* f.sql`DROP TRIGGER fail_accept`;
      const next = yield* f.makeSource({ serverEpoch: "epoch:2" });
      yield* withWorker(
        next,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          yield* worker.runRecoveryOnce;
        }),
      );
      assert.equal((yield* f.intents.get(ack.intentIds[0]!))?.state, "ACCEPTED");
      assert.lengthOf(yield* Ref.get(f.admitted), 1);
    }),
  ),
);

it.effect(
  "TX14 owned sends fail closed without an exact permit; ordinary native sends still run",
  () =>
    provideDatabase(
      Effect.gen(function* () {
        const f = yield* makeFixture;
        assert.isTrue(
          Exit.isFailure(
            yield* Effect.exit(
              f.gate.send(
                {
                  ownership: "slp",
                  threadId: ThreadId.make("thread:missing"),
                  messageId: MessageId.make("message:missing"),
                },
                Effect.succeed("sent"),
              ),
            ),
          ),
        );
        yield* f.sql`DROP TABLE slp_message_permits`;
        assert.isTrue(
          Exit.isFailure(
            yield* Effect.exit(
              f.gate.send(
                {
                  ownership: "slp",
                  threadId: ThreadId.make("thread:missing"),
                  messageId: MessageId.make("message:missing"),
                },
                Effect.succeed("sent"),
              ),
            ),
          ),
        );
        assert.equal(yield* f.gate.send({ ownership: "native" }, Effect.succeed("sent")), "sent");
      }),
    ),
);

it.effect("TX15 refuses an ambient transaction or a different injected SqlClient", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const nested = yield* Effect.flip(
        f.sql.withTransaction(
          f.uow.commit(command("slp.mission.create"), {
            ...actor,
            role: "Human",
            stableOperationOwnerId: actor.principalId,
          }),
        ),
      );
      assert.equal("code" in nested && nested.code, "TRANSACTION_SCOPE");
      const otherSql = yield* SqlClient.SqlClient.pipe(
        Effect.provide(Layer.fresh(Sqlite.layerMemory)),
      );
      assert.notStrictEqual(otherSql, f.sql);
      const different = makeSlpCommandUow(
        f.sql,
        f.intents,
        f.bindings,
        f.gate,
        makeSlpResourceReservations(otherSql, "epoch:other"),
      );
      const mismatch = yield* Effect.flip(
        different.commit(command("slp.mission.create"), {
          ...actor,
          role: "Human",
          stableOperationOwnerId: actor.principalId,
        }),
      );
      assert.equal(mismatch.code, "TRANSACTION_SCOPE");
    }),
  ),
);

it.effect("migration 120 opens a version 119 database and preserves its existing data", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-w01-migration-" });
      const db = path.join(root, "statev2.sqlite");
      yield* Effect.gen(function* () {
        yield* runMigrations({ toMigrationInclusive: 119 });
        const sql = yield* SqlClient.SqlClient;
        yield* sql`CREATE TABLE fixture_existing_data(value TEXT NOT NULL)`;
        yield* sql`INSERT INTO fixture_existing_data VALUES ('keep')`;
      }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: db })));
      yield* Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient;
        const migrations = yield* sql<{
          id: number;
        }>`SELECT migration_id AS id FROM effect_sql_migrations WHERE migration_id = 120`;
        assert.equal(migrations[0]?.id, 120);
        assert.deepEqual(yield* sql`SELECT value FROM fixture_existing_data`, [{ value: "keep" }]);
        assert.deepEqual(yield* sql`SELECT intent_id FROM slp_dispatch_intents`, []);
        assert.deepEqual(yield* sql`PRAGMA foreign_key_check`, []);
      }).pipe(Effect.provide(Sqlite.layerFromPath(db)));
    }),
  ).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("M15 an unbacked resource ref cannot become a prepared assignment", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      yield* f.createHistoricalMission();
      const result = yield* Effect.result(f.uow.commit(command("slp.task.assign"), actor, plan));
      assert.equal(result._tag, "Failure");
      if (result._tag === "Failure") assert.equal(result.failure.code, "RESOURCE_UNAVAILABLE");
      assert.deepEqual(yield* f.sql`SELECT intent_id FROM slp_dispatch_intents`, []);
      assert.deepEqual(yield* Ref.get(f.admitted), []);
    }),
  ),
);

it.effect("migration 121 installs the resource owner tables on the root SqlClient", () =>
  provideDatabase(
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      const [migration] = yield* sql<{ name: string }>`
        SELECT name FROM effect_sql_migrations WHERE migration_id = 121
      `;
      assert.equal(migration?.name, "SlpResourceReservations");
      assert.deepEqual(yield* sql`SELECT lease_id FROM slp_resource_reservations`, []);
      assert.deepEqual(yield* sql`PRAGMA foreign_key_check`, []);
    }),
  ),
);

it.effect("TX13 one existing pump drains independent native and SLP backlog fairly", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      for (const suffix of ["-a", "-b", "-c", "-d"]) {
        yield* f.queued(suffix, { ...plan, bindingId: "binding:fixture" + suffix });
      }
      yield* f.outbox.enqueue(
        ["-a", "-b", "-c", "-d"].map((suffix) => ({
          id: "effect:fixture" + suffix,
          commandId: CommandId.make("native-command:fixture" + suffix),
          threadId: ThreadId.make("native-thread:fixture" + suffix),
          request: { type: "thread-content.purge" as const },
        })),
      );
      const seen = yield* Ref.make<ReadonlyArray<string>>([]);
      const source = yield* f.makeSource();
      const reporting = {
        ...source,
        execute: (claim: Parameters<typeof source.execute>[0]) =>
          source
            .execute(claim)
            .pipe(Effect.tap(() => Ref.update(seen, (steps) => [...steps, "slp"]))),
      };
      yield* withWorker(
        reporting,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 8);
        }),
        () => Ref.update(seen, (steps) => [...steps, "native"]),
      );
      const steps = yield* Ref.get(seen);
      assert.includeMembers(steps.slice(0, 3), ["native", "slp"]);
      assert.lengthOf(
        steps.filter((kind) => kind === "native"),
        4,
      );
      assert.lengthOf(
        steps.filter((kind) => kind === "slp"),
        4,
      );
    }),
  ),
);

it.effect("TX06 keeps the local outcome when T3 history becomes unavailable", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const receipt = yield* f.queued();
      const source = yield* f.makeSource();
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          yield* worker.drain();
        }),
      );
      const before = (yield* f.intents.get(receipt.intentIds[0]!))!;
      assert.equal(before.state, "ACCEPTED");
      assert.equal(before.nativeRunId, RunId.make("run:fixture"));
      f.knownAdmissions.clear();
      const recovered = yield* f.makeSource({ serverEpoch: "epoch:2", ownerEvidence: "unknown" });
      yield* withWorker(
        recovered,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.isFalse(yield* worker.runRecoveryOnce);
        }),
      );
      const same = yield* f.uow.commit(command("slp.task.assign"), actor);
      assert.equal(same.operationId, receipt.operationId);
      assert.equal((yield* f.intents.get(same.intentIds[0]!))?.nativeRunId, before.nativeRunId);
      assert.lengthOf(yield* Ref.get(f.admitted), 1);
    }),
  ),
);

function stopTask(expectedVersion: number) {
  return {
    schemaVersion: 1,
    action: "slp.task.stop",
    commandId: "command:stop-task",
    operationKey: "operation:stop-task",
    correlationId: "correlation:stop-task",
    expectedVersion,
    target: { projectId, missionId, generation: 0, taskId: "task:fixture", attemptId: "attempt:fixture" },
    payload: {
      assignmentId: "assignment:fixture",
      engineerId: "engineer:fixture",
      reason: "Stop only the selected Engineer",
    },
  };
}

it.effect("D02 stops one accepted Engineer while a prepared sibling can still launch", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const first = yield* f.queued();
      const source = yield* f.makeSource();
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 1);
          const start = (yield* f.intents.get(first.intentIds[0]!))!;
          assert.equal(start.state, "ACCEPTED");
          assert.isNotNull(start.nativeRunId);

          const sibling = command("slp.task.assign", ":sibling");
          const engineerId = "engineer:sibling";
          const backed = yield* f.reserveAssignment(
            ":sibling",
            { ...plan, bindingId: "binding:sibling", accountUseGrantRef: "grant:sibling" },
            { missionId, engineerId },
          );
          const second = yield* f.uow.commit(
            {
              ...sibling,
              expectedVersion: first.version,
              target: { ...sibling.target, missionId },
              payload: { ...sibling.payload, engineerId, workspaceRef: "workspace:sibling" },
            },
            actor,
            backed,
          );
          const peer = (yield* f.intents.get(second.intentIds[0]!))!;
          assert.equal(peer.state, "PREPARED");
          assert.notEqual(peer.threadId, start.threadId);
          const stop = stopTask(second.version);
          const receipt = yield* f.uow.commit(stop, actor);
          assert.equal(receipt.action, "slp.task.stop");
          assert.equal(receipt.version, second.version + 1);
          assert.equal(receipt.generation, 0);
          assert.equal(receipt.intentIds.length, 1);
          const interrupt = (yield* f.intents.get(receipt.intentIds[0]!))!;
          assert.equal(interrupt.action, "stop");
          assert.equal(interrupt.sourceIntentId, start.intentId);
          assert.equal(interrupt.bindingId, start.bindingId);
          assert.equal(interrupt.threadId, start.threadId);
          assert.equal(interrupt.runId, start.nativeRunId);
          assert.deepEqual(yield* f.intents.get(peer.intentId), peer);

          const rows = yield* f.sql`
            SELECT a.engineer_id AS engineer, a.active, b.revoked, t.status, r.state AS lease
            FROM slp_assignments a
            JOIN slp_runtime_bindings b ON b.assignment_id = a.assignment_id
            JOIN slp_resource_reservations r ON r.binding_id = b.binding_id
            JOIN slp_tasks t ON t.project_id = a.project_id AND t.mission_id = a.mission_id
              AND t.task_id = a.task_id AND t.current_attempt_id = a.attempt_id
            WHERE a.project_id = ${projectId} AND a.mission_id = ${missionId}
            ORDER BY a.engineer_id
          `;
          assert.deepEqual(rows, [
            { engineer: "engineer:fixture", active: 0, revoked: 1, status: "STOPPED", lease: "DRAINING" },
            { engineer: engineerId, active: 1, revoked: 0, status: "ASSIGNED", lease: "ACTIVE" },
          ]);
          assert.equal(yield* worker.drain(), 2);
          assert.equal((yield* f.intents.get(interrupt.intentId))?.state, "ACCEPTED");
          const launched = (yield* f.intents.get(peer.intentId))!;
          assert.equal(launched.state, "ACCEPTED");
          assert.isNotNull(launched.nativeRunId);
          assert.notEqual(launched.nativeRunId, start.nativeRunId);
          assert.deepEqual(yield* f.uow.commit({ ...stop, commandId: "command:retry" }, actor), receipt);
          assert.equal(yield* worker.drain(), 0);
          assert.deepEqual(yield* Ref.get(f.stops), [start.nativeRunId]);
          assert.deepEqual(yield* Ref.get(f.admitted), [start.commandId, peer.commandId]);

          const sends = yield* Ref.make(0);
          const enqueue = Ref.update(sends, (n) => n + 1);
          const send = (intent: typeof start) =>
            f.gate.send(
              { ownership: "slp", threadId: intent.threadId, messageId: intent.messageId! },
              enqueue,
            );
          assert.isTrue(Exit.isFailure(yield* Effect.exit(send(start))));
          yield* send(peer);
          assert.equal(yield* Ref.get(sends), 1);
          const missions = yield* f.sql`
            SELECT version, generation, status FROM slp_missions
            WHERE project_id = ${projectId} AND mission_id = ${missionId}
          `;
          assert.deepEqual(missions, [{ version: receipt.version, generation: 0, status: "RUNNING" }]);
        }),
      );
    }),
  ),
);

it.effect("D02 rejects stale or foreign Stop and cancels an unclaimed task without a launch", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const assigned = yield* f.queued();
      const original = (yield* f.intents.get(assigned.intentIds[0]!))!;
      assert.equal(original.state, "PREPARED");
      const stop = stopTask(assigned.version);
      const denied = yield* Effect.flip(
        f.uow.commit(stop, { ...actor, stableOperationOwnerId: "lead:foreign" }),
      );
      assert.equal(denied.code, "SCOPE_DENIED");
      const wrongRole = yield* Effect.flip(f.uow.commit(stop, { ...actor, role: "Engineer" }));
      assert.equal(wrongRole.code, "ROLE_DENIED");
      for (const invalid of [
        { ...stop, expectedVersion: assigned.version - 1 },
        { ...stop, target: { ...stop.target, attemptId: "attempt:stale" } },
        { ...stop, payload: { ...stop.payload, engineerId: "engineer:other" } },
        { ...stop, payload: { ...stop.payload, assignmentId: "assignment:other" } },
      ]) {
        assert.equal((yield* Effect.flip(f.uow.commit(invalid, actor))).code, "VERSION_CONFLICT");
      }
      assert.deepEqual(yield* f.intents.get(original.intentId), original);
      assert.equal(yield* Ref.get(f.published), 2);
      const human = { ...actor, role: "Human" as const };
      const receipt = yield* f.uow.commit(stop, human);
      assert.deepEqual(receipt.intentIds, []);
      assert.deepEqual(yield* f.uow.commit(stop, human), receipt);
      assert.equal(yield* Ref.get(f.published), 3);
      assert.equal((yield* f.intents.get(original.intentId))?.state, "CANCELLED");
      const source = yield* f.makeSource();
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 0);
        }),
      );
      assert.deepEqual(yield* Ref.get(f.admitted), []);
      assert.deepEqual(yield* Ref.get(f.stops), []);
      const missions = yield* f.sql`
        SELECT version, generation, status FROM slp_missions
        WHERE project_id = ${projectId} AND mission_id = ${missionId}
      `;
      assert.deepEqual(missions, [{ version: assigned.version + 1, generation: 0, status: "RUNNING" }]);
    }),
  ),
);

for (const status of ["WAITING_FOR_TERMINAL", "RECOVERY_REQUIRED"]) {
  it.effect(`operator stops the exact active attempt in ${status}`, () =>
    provideDatabase(Effect.gen(function* () {
      const fixture = yield* makeFixture;
      const assigned = yield* fixture.queued();
      yield* fixture.sql`UPDATE slp_tasks SET status=${status} WHERE project_id=${projectId} AND mission_id=${missionId}`;
      const stop = stopTask(assigned.version);
      const human = { ...actor, role: "Human" as const };
      const wrong = yield* Effect.flip(fixture.uow.commit({ ...stop, target: { ...stop.target, attemptId:"attempt:other" } }, human));
      assert.equal(wrong.code, "VERSION_CONFLICT");
      const receipt = yield* fixture.uow.commit(stop, human);
      assert.deepEqual(yield* fixture.uow.commit(stop, human), receipt);
      assert.equal((yield* fixture.intents.get(assigned.intentIds[0]!))?.state, "CANCELLED");
      assert.deepEqual(yield* fixture.sql`SELECT status FROM slp_tasks WHERE project_id=${projectId} AND mission_id=${missionId}`, [{ status:"STOPPED" }]);
    })),
  );
}

it.effect("TX07 Stop cancels prepared work even when it was never claimed", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const ack = yield* f.queued();
      yield* f.uow.commit({ ...command("slp.mission.stop"), expectedVersion: 2 }, actor);
      const source = yield* f.makeSource();
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 0);
        }),
      );
      assert.equal((yield* f.intents.get(ack.intentIds[0]!))?.state, "CANCELLED");
      assert.deepEqual(yield* Ref.get(f.admitted), []);
    }),
  ),
);

it.effect("TX07 Stop invalidates a claimed permit while the adapter waits before enqueue", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const receipt = yield* f.queued();
      const claim = yield* f.intents.claim("worker:at-boundary", "normal");
      assert.equal(claim?.intent.intentId, receipt.intentIds[0]);
      const beforeSend = yield* Deferred.make<void>();
      const resume = yield* Deferred.make<void>();
      const sent = yield* Ref.make(0);
      const delayed = yield* Effect.forkChild(
        Deferred.succeed(beforeSend, undefined).pipe(
          Effect.andThen(Deferred.await(resume)),
          Effect.andThen(
            f.gate.send(
              {
                ownership: "slp",
                threadId: claim!.intent.threadId,
                messageId: claim!.intent.messageId!,
              },
              Ref.update(sent, (value) => value + 1),
            ),
          ),
          Effect.exit,
        ),
      );
      yield* Deferred.await(beforeSend);
      yield* f.uow.commit({ ...command("slp.mission.stop"), expectedVersion: 2 }, actor);
      yield* Deferred.succeed(resume, undefined);
      assert.isTrue(Exit.isFailure(yield* Fiber.join(delayed)));
      assert.equal(yield* Ref.get(sent), 0);
      assert.equal(
        (yield* f.bindings.permit(claim!.intent.threadId, claim!.intent.messageId!))?.revoked,
        1,
      );
    }),
  ),
);

it.effect("M15-T02 competing durable claims admit one bundle and replay its receipt", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-m15-contention-" });
      yield* Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient;
        const store = makeSlpResourceReservations(sql, "epoch:1");
        const offers = [resourceOffer("first"), resourceOffer("second")] as const;
        const ready = [yield* Deferred.make<void>(), yield* Deferred.make<void>()];
        const start = yield* Deferred.make<void>();
        const provisions = yield* Ref.make(0);
        const workers = yield* Effect.forkChild(
          Effect.all(
            offers.map((offer, i) =>
              Effect.gen(function* () {
                yield* Deferred.succeed(ready[i]!, undefined);
                yield* Deferred.await(start);
                const decision = yield* store.reserve(offer, resourceAuthority, host);
                if (decision.state === "RESERVED") {
                  const provision = yield* store.beginProvisioning(
                    offer.scope,
                    leaseHandle(decision.lease),
                    resourceAuthority,
                  );
                  if (provision?.state === "PROVISIONING")
                    yield* Ref.update(provisions, (n) => n + 1);
                }
                return decision;
              }),
            ),
            { concurrency: 2 },
          ),
        );
        yield* Effect.forEach(ready, Deferred.await, { discard: true });
        yield* Deferred.succeed(start, undefined);
        const [first, second] = yield* Fiber.join(workers);
        assert.deepEqual([first!.state, second!.state].sort(), ["QUEUED", "RESERVED"]);
        assert.equal(yield* Ref.get(provisions), 1);
        const winner = first!.state === "RESERVED" ? offers[0] : offers[1];
        const loser = winner === offers[0] ? offers[1] : offers[0];
        const replay = yield* store.reserve(
          { ...winner, leaseId: "different" },
          resourceAuthority,
          host,
        );
        assert.equal(replay.state, "REPLAYED");
        if (replay.state === "REPLAYED") assert.equal(replay.lease.id, winner.leaseId);
        assert.deepEqual(
          yield* store.reserve(
            { ...winner, request: { ...winner.request, phase: "other" } },
            resourceAuthority,
            host,
          ),
          { state: "BLOCKED", reason: "IDEMPOTENCY_CONFLICT" },
        );
        assert.deepEqual(
          yield* sql`SELECT lease_id AS lease, state, json_extract(lease_json, '$.capacity.ramMiB') AS ram FROM slp_resource_reservations WHERE state != 'RELEASED'`,
          [{ lease: winner.leaseId, state: "PROVISIONING", ram: 256 }],
        );
        assert.deepEqual(yield* sql`SELECT operation_key AS key FROM slp_resource_queue`, [
          { key: loser.request.operationKey },
        ]);
      }).pipe(Effect.provide(Sqlite.layerFromPath(path.join(root, "statev2.sqlite"))));
    }),
  ).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("M15-T03 a strict offer with no probe leaves zero reservations", () =>
  provideDatabase(
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      const store = makeSlpResourceReservations(sql, "epoch:1");
      const offer = resourceOffer("strict");
      const decision = yield* store.reserve(
        {
          ...offer,
          request: {
            ...offer.request,
            requirements: { ...offer.request.requirements, profile: "PROCESS" },
          },
        },
        resourceAuthority,
        host,
      );
      assert.deepEqual(decision, { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" });
      assert.deepEqual(yield* sql`SELECT lease_id FROM slp_resource_reservations`, []);
      assert.deepEqual(yield* sql`SELECT intent_id FROM slp_dispatch_intents`, []);
    }),
  ),
);

it.effect("M15-T04 restart and expiry hold capacity until exact owned drain evidence", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-m15-restart-" });
      const db = path.join(root, "statev2.sqlite");
      const offer = resourceOffer("before-restart");
      const contender = resourceOffer("after-restart");
      const oldHandle = yield* Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient;
        const store = makeSlpResourceReservations(sql, "epoch:1");
        const reserved = yield* store.reserve(offer, resourceAuthority, host);
        if (reserved.state !== "RESERVED") throw new Error("Expected the initial lease");
        const handle = leaseHandle(reserved.lease);
        assert.equal(
          (yield* store.beginProvisioning(offer.scope, handle, resourceAuthority))?.state,
          "PROVISIONING",
        );
        assert.equal(
          (yield* store.activate(offer.scope, resourceReadback(handle), resourceAuthority)).state,
          "ACTIVE",
        );
        yield* TestClock.adjust(Duration.millis(50));
        assert.equal((yield* store.renew(offer.scope, handle, resourceAuthority))?.expiry, 150);
        return handle;
      }).pipe(Effect.provide(Sqlite.layerFromPath(db)));
      yield* TestClock.setTime(49);
      yield* Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient;
        const store = makeSlpResourceReservations(sql, "epoch:2");
        const [recovering] = yield* store.recover();
        assert.equal(recovering?.lease.state, "QUARANTINED");
        assert.deepEqual(yield* store.reserve(contender, resourceAuthority, host), {
          state: "BLOCKED",
          reason: "BLOCKED_ENVIRONMENT",
        });
        yield* TestClock.setTime(151);
        assert.equal((yield* store.reserve(contender, resourceAuthority, host)).state, "QUEUED");
        assert.deepEqual(
          yield* store.activate(offer.scope, resourceReadback(oldHandle), resourceAuthority),
          {
            state: "BLOCKED",
            reason: "STALE_GENERATION",
          },
        );
        const fenced = yield* store.fence(offer.scope, oldHandle.leaseId);
        assert.equal(fenced?.state, "QUARANTINED");
        assert.equal(fenced?.fencingToken, oldHandle.fencingToken + 1);
        const proof = drainProof(leaseHandle(fenced!));
        assert.equal(
          yield* store.release({ ...offer.scope, projectId: "foreign" }, proof),
          undefined,
        );
        assert.equal(
          (yield* store.release(offer.scope, drainProof(oldHandle)))?.state,
          "QUARANTINED",
        );
        assert.equal((yield* store.reserve(contender, resourceAuthority, host)).state, "QUEUED");
        assert.equal((yield* store.release(offer.scope, proof))?.state, "RELEASED");
        assert.deepEqual(
          yield* sql`
          SELECT json_extract(lease_json, '$.drainEvidence.digest') AS digest
          FROM slp_resource_reservations WHERE lease_id = ${oldHandle.leaseId}
        `,
          [{ digest: resourceDigest }],
        );
        assert.equal((yield* store.reserve(contender, resourceAuthority, host)).state, "RESERVED");
      }).pipe(Effect.provide(Sqlite.layerFromPath(db)));
    }),
  ).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("M15-T09 Stop during provisioning fences a late readback in the W01 transaction", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      yield* f.createHistoricalMission();
      const offer = resourceOffer("");
      const decision = yield* f.reservations.reserve(offer, resourceAuthority, host);
      if (decision.state !== "RESERVED") throw new Error("Expected a reservation");
      const handle = leaseHandle(decision.lease);
      yield* f.reservations.beginProvisioning(offer.scope, handle, resourceAuthority);
      yield* f.uow.commit(command("slp.mission.stop"), actor);
      assert.deepEqual(
        yield* f.reservations.activate(offer.scope, resourceReadback(handle), resourceAuthority),
        {
          state: "BLOCKED",
          reason: "STALE_GENERATION",
        },
      );
      const fenced = yield* f.reservations.fence(offer.scope, handle.leaseId);
      assert.equal(fenced?.state, "DRAINING");
      assert.equal(
        (yield* f.reservations.release(offer.scope, drainProof(leaseHandle(fenced!))))?.state,
        "RELEASED",
      );
      assert.deepEqual(yield* f.sql`SELECT intent_id FROM slp_dispatch_intents`, []);
      assert.deepEqual(yield* Ref.get(f.admitted), []);
    }),
  ),
);

it.effect("M15-T10 an exclusive lane keeps ownership until the artifact is retained", () =>
  provideDatabase(
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      const store = makeSlpResourceReservations(sql, "epoch:1");
      const first = resourceOffer("exclusive");
      const offer = {
        ...first,
        request: {
          ...first.request,
          requirements: { ...first.request.requirements, hostExclusive: true },
        },
      };
      const spareHost = {
        ...host,
        capacity: { ...leaseCapacity, ramMiB: 1024, cpuUnits: 4, pids: 32 },
      };
      const independent = resourceOffer("independent");
      const contender = resourceOffer("maintenance");
      const decision = yield* store.reserve(offer, resourceAuthority, spareHost);
      if (decision.state !== "RESERVED") throw new Error("Expected the exclusive lane");
      assert.equal((yield* store.reserve(contender, resourceAuthority, spareHost)).state, "QUEUED");
      assert.equal(
        (yield* store.reserve(independent, resourceAuthority, {
          ...spareHost,
          hostId: "other-host",
        })).state,
        "RESERVED",
      );
      const fenced = (yield* store.fence(offer.scope, decision.lease.id))!;
      const proof = drainProof(leaseHandle(fenced));
      assert.equal(
        (yield* store.release(offer.scope, { ...proof, artifactsRetained: false }))?.state,
        "QUARANTINED",
      );
      assert.equal((yield* store.reserve(contender, resourceAuthority, spareHost)).state, "QUEUED");
      assert.equal((yield* store.release(offer.scope, proof))?.state, "RELEASED");
      assert.equal(
        (yield* store.reserve(resourceOffer("newcomer"), resourceAuthority, spareHost)).state,
        "QUEUED",
      );
      assert.equal(
        (yield* store.reserve(contender, resourceAuthority, spareHost)).state,
        "RESERVED",
      );
    }),
  ),
);

it.effect(
  "M15-T09 the existing send gate refuses a fenced reservation without a Mission Stop",
  () =>
    provideDatabase(
      Effect.gen(function* () {
        const f = yield* makeFixture;
        const receipt = yield* f.queued();
        const source = yield* f.makeSource();
        yield* withWorker(
          source,
          Effect.gen(function* () {
            const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
            assert.equal(yield* worker.drain(), 1);
          }),
        );
        const intent = yield* f.intents.get(receipt.intentIds[0]!);
        assert.equal(intent?.state, "ACCEPTED");
        const offer = resourceOffer("");
        yield* f.reservations.fence(offer.scope, offer.leaseId);
        const calls = yield* Ref.make(0);
        const result = yield* Effect.exit(
          f.gate.send(
            {
              ownership: "slp",
              threadId: intent!.threadId,
              messageId: intent!.messageId!,
            },
            Ref.update(calls, (count) => count + 1),
          ),
        );
        assert.isTrue(Exit.isFailure(result));
        assert.equal(yield* Ref.get(calls), 0);
      }),
    ),
);

it.effect("M15-T09 dispatcher refuses a fenced resource after acceptance planning", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const receipt = yield* f.queued();
      const offer = resourceOffer("");
      yield* f.reservations.fence(offer.scope, offer.leaseId);
      const source = yield* f.makeSource();
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 1);
        }),
      );
      const intent = yield* f.intents.get(receipt.intentIds[0]!);
      assert.equal(intent?.state, "CANCELLED");
      assert.deepEqual(yield* Ref.get(f.admitted), []);
      assert.deepEqual(yield* f.uow.commit(command("slp.task.assign"), actor), receipt);
    }),
  ),
);

it.effect("M15 unavailable persisted authority keeps admission uncertain with zero sends", () =>
  provideDatabase(
    Effect.gen(function* () {
      const f = yield* makeFixture;
      const receipt = yield* f.queued();
      const source = yield* f.makeSource();
      yield* f.sql`ALTER TABLE slp_resource_reservations RENAME TO unavailable_fixture_reservations`;
      yield* withWorker(
        source,
        Effect.gen(function* () {
          const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
          assert.equal(yield* worker.drain(), 1);
        }),
      );
      const intent = yield* f.intents.get(receipt.intentIds[0]!);
      assert.equal(intent?.state, "UNCERTAIN");
      assert.deepEqual(yield* Ref.get(f.admitted), []);
    }),
  ),
);
