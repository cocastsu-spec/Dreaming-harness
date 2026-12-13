import { assert, it } from "@effect/vitest";
import { fileURLToPath } from "node:url";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  AuthAccessWriteScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSessionId,
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  RunId,
  ThreadId,
  type SlpEvidencePublication,
} from "@t3tools/contracts";
import { seedPreR1Mission } from "./preR1Mission.testkit.ts";
import { makeSlpRoleAuthority } from "./persistence/SlpRoleAuthority.ts";
import { finishSlpMissionDrain } from "./persistence/SlpMissionDrain.ts";
import { decodeSlpCommand, decodeSlpPrepareAssignmentInput } from "@t3tools/contracts";
import type { ProviderInstance } from "@t3tools/provider-core/server/driver";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import * as Scope from "effect/Scope";
import * as Schedule from "effect/Schedule";
import * as SqlClient from "effect/sql/SqlClient";
import * as Stream from "effect/Stream";

import * as ServerConfig from "../config.ts";
import { ServerEnvironment } from "../environment/ServerEnvironment.ts";
import { ProviderInstanceRegistry } from "../provider/ProviderInstanceRegistry.ts";
import { HostResources } from "../resourceTelemetry/HostResources.ts";
import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as CommandReceipts from "../orchestration-v2/CommandReceiptStore.ts";
import * as Outbox from "../orchestration-v2/EffectOutbox.ts";
import { ThreadLaunchService } from "../orchestration-v2/ThreadLaunchService.ts";
import { ThreadManagementService } from "../orchestration-v2/ThreadManagementService.ts";
import { WorkflowAgents } from "../workflows/WorkflowAgents.ts";
import { CodexProviderCapabilitiesV2 } from "../orchestration-v2/Adapters/CodexAdapterV2.ts";
import migrateAccounts from "../persistence/Migrations/123_SlpAccountGrants.ts";
import * as Sqlite from "../persistence/Sqlite.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import {
  makeSlpAuthenticatedHandler,
  parseSlpProjectEnrollment,
  slpPrincipalId,
} from "./SlpAuthenticatedHandler.ts";
import { slpProofDigest, type SlpArtifactCapture } from "./domain/missions/MissionProof.ts";
import { createEvidenceBundle } from "./evidence/EvidenceBundle.ts";
import { makeSlpAccountAuthority } from "./integrations/accounts/SlpAccountAuthority.ts";
import { makeSlpAssignmentPreparation } from "./integrations/SlpAssignmentPreparation.ts";
import {
  makeSlpDispatchWorkSource,
  makeSlpPreparedAssignmentResolver,
  makeRoleRetirement,
  makeSlpStopReconciler,
  layer as dispatchLayer,
  SlpDispatchWorkSource,
} from "./integrations/SlpDispatchWorkSource.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import {
  makeSlpRunbox,
  SlpRunboxError,
  type SlpRunbox,
} from "./integrations/runboxes/SlpRunbox.ts";
import { makeSlpAccountGrants } from "./persistence/SlpAccountGrants.ts";
import {
  makeSlpCommandUow,
  type SlpAuthenticatedContext,
  SlpCommandUow,
  type SlpForwardPlan,
} from "./persistence/SlpCommandUow.ts";
import { makeSlpIntentStore, type SlpAdmissionTarget } from "./persistence/SlpIntentStore.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";

const scope = { projectId: "project:review-fixture", missionId: "mission:review-fixture" };
const actor = (
  role: SlpAuthenticatedContext["role"],
  principalId: string,
): SlpAuthenticatedContext => ({
  ...scope,
  role,
  principalId,
  stableOperationOwnerId: principalId,
});
const lead = actor("Lead", "principal:lead");
const engineer = actor("Engineer", "principal:engineer");
const reviewer = actor("Reviewer", "principal:reviewer");
const controller = actor("TestController", "principal:controller");
const taskA = "task:a";
const attempt1 = "attempt:one";
const attempt2 = "attempt:two";
const taskB = "task:b";
const commit1 = "a".repeat(40);
const commit2 = "b".repeat(40);
const digest = (digit: string) => "sha256:" + digit.repeat(64);
const fixtureArtifact = (commit: string) => {
  const patch = Buffer.from(`fixture patch ${commit}`);
  return {
    manifest: {
      schemaVersion: 1 as const,
      baseCommit: commit1,
      commit,
      tree: commit,
      patchDigest: slpProofDigest(patch),
    },
    patch,
  };
};
const receipt1 = slpProofDigest(JSON.stringify(fixtureArtifact(commit1).manifest));
const receipt2 = slpProofDigest(JSON.stringify(fixtureArtifact(commit2).manifest));
const criterion = "criterion:task";
const integration = "criterion:integration";
const evidence = {
  evidenceRef: "evidence:unpublished",
  environmentRef: "environment:fixture",
  command: "fixture-test",
};
const checkoutRef = "checkout:independent";
const outputsRef = "outputs:reviewer";
const checkoutCwd = "C:/fixtures/independent review checkout";

function publication(
  subject: SlpEvidencePublication["subject"],
  commit: string,
  packageDigest: string,
) {
  const artifact = (id: string, bytes: Uint8Array, mediaType: string) => ({
    id,
    producer: controller.principalId,
    bytes,
    mediaType,
    digest: slpProofDigest(bytes),
    redactionChecked: true,
  });
  const artifacts = [artifact(outputsRef, Buffer.from("fixture test completed"), "text/plain")];
  if (subject.kind === "task-review")
    artifacts.push(
      artifact(
        checkoutRef,
        Buffer.from(JSON.stringify({ ...scope, generation: 0, ...subject, cwd: checkoutCwd })),
        "application/json",
      ),
    );
  const bundle = createEvidenceBundle(
    { principalId: controller.principalId, role: "TEST_CONTROLLER" },
    [],
    {
      schemaVersion: 1,
      executionId: "execution:fixture",
      caseId: subject.criterionId,
      requirementIds: ["M01-R03"],
      scope: "D1",
      verdict: "PASS",
      capabilityState: "SUPPORTED",
      candidateCommit: commit,
      packageDigest,
      specDigest: digest("c"),
      fixtureDigest: digest("d"),
      oracleVersion: "fixture:one",
      environment: {
        os: "fixture",
        architecture: "fixture",
        hostAlias: evidence.environmentRef,
        backend: "fixture",
        backendVersion: "1",
        imageDigest: null,
        runtimeVersions: [],
        toolchainManifestDigest: digest("e"),
        permissionManifestDigest: digest("f"),
      },
      resourceLeaseId: null,
      dependencyModes: [{ dependency: "checkout", mode: "LOCAL_FIXTURE", version: commit }],
      actions: [{ argv: [evidence.command], cwd: checkoutCwd, exitCode: 0 }],
      expected: "Fixture succeeds",
      actual: "Fixture succeeded",
      independentOracle: "fixture test",
      startedAt: "2026-01-01T00:00:00Z",
      endedAt: "2026-01-01T00:00:01Z",
      blocker: null,
      limitations: [],
    },
    artifacts,
  );
  return {
    ...scope,
    generation: 0,
    subject,
    bundleDigest: bundle.digest,
    bundleBase64: bundle.bytes.toString("base64"),
  };
}
const task = (
  taskId: string,
  dependencies: readonly { taskId: string; contractVersion: number }[] = [],
) => ({
  ...scope,
  taskId,
  contractVersion: 1,
  criterionVersion: 2,
  criteriaIds: [criterion],
  dependencies,
});
const graph = (tasks = [task(taskA)], integrations = [integration], graphVersion = 1) => ({
  ...scope,
  graphVersion,
  tasks,
  requiredTasks: [tasks.at(-1)!.taskId],
  criteria: [
    { id: criterion, oracleRef: "oracle:task", expectedBehavior: "Task meets the contract" },
    { id: integration, oracleRef: "oracle:integration", expectedBehavior: "Tasks work together" },
  ],
  integrationCriteria: integrations,
});

function command<Payload>(
  action: string,
  expectedVersion: number,
  payload: Payload,
  taskId: string | null = null,
  attemptId: string | null = null,
  operationKey = `${action}:${expectedVersion}`,
  generation = 0,
) {
  return {
    schemaVersion: 1,
    commandId: `command:${operationKey}`,
    correlationId: `corr:${operationKey}`,
    operationKey,
    expectedVersion,
    action,
    target: { ...scope, taskId, attemptId, generation },
    payload,
  };
}
const assign = (taskId: string, attemptId: string, version: number) =>
  command(
    "slp.task.assign",
    version,
    {
      assignmentId: `assignment:${taskId}`,
      engineerId: engineer.principalId,
      workspaceRef: `workspace:${taskId}`,
    },
    taskId,
    attemptId,
  );
const handback = (
  taskId: string,
  attemptId: string,
  version: number,
  artifactDigest = receipt1,
  commit = commit1,
) =>
  command(
    "slp.task.handback",
    version,
    { commit, artifactDigest, evidence: [evidence] },
    taskId,
    attemptId,
  );
const requestReview = (
  taskId: string,
  attemptId: string,
  version: number,
  artifactDigest = receipt1,
) =>
  command(
    "slp.review.request",
    version,
    { reviewerId: reviewer.principalId, artifactDigest },
    taskId,
    attemptId,
  );
const decide = (
  taskId: string,
  attemptId: string,
  version: number,
  reviewId: string,
  artifactDigest = receipt1,
  reviewedCommit = commit1,
  evidenceRef = evidence.evidenceRef,
) =>
  command(
    "slp.review.record",
    version,
    {
      reviewId,
      artifactDigest,
      reviewedCommit,
      criterionVersion: 2,
      checkoutRef,
      outputsRef,
      verdict: "PASS",
      findings: [],
      criterionEvidence: [{ ...evidence, evidenceRef, criterionId: criterion, verdict: "PASS" }],
    },
    taskId,
    attemptId,
  );
const recordVerifiedReview = Effect.fn("test.recordVerifiedReview")(function* (
  uow: SlpCommandUow["Service"],
  taskId: string,
  attemptId: string,
  version: number,
  reviewId: string,
  artifactDigest = receipt1,
  commit = commit1,
) {
  const input = publication(
    {
      kind: "task-review",
      taskId,
      attemptId,
      reviewId,
      criterionId: criterion,
      checkoutRef,
      outputsRef,
    },
    commit,
    artifactDigest,
  );
  const { evidenceRef } = yield* uow.publishEvidence(input, controller);
  return yield* uow.commit(
    decide(taskId, attemptId, version, reviewId, artifactDigest, commit, evidenceRef),
    reviewer,
  );
});
const accept = (
  taskId: string,
  attemptId: string,
  version: number,
  reviewId: string,
  artifactDigest = receipt1,
) => command("slp.task.accept", version, { reviewId, artifactDigest }, taskId, attemptId);
const revise = (taskId: string, version: number) =>
  command(
    "slp.task.revise",
    version,
    { newAttemptId: attempt2, artifactDigest: receipt1, reason: "Request corrections" },
    taskId,
    attempt1,
  );

function forwardPlan(taskId: string): SlpForwardPlan {
  return {
    bindingId: `binding:${taskId}`,
    environmentId: "environment:fixture",
    grantRevision: 1,
    accountUseGrantRef: "grant:fixture",
    resourceLeaseRef: `lease:${taskId}`,
    requestedProfileRef: "profile:fixture",
    effectiveProfileRef: digest("e"),
    workspaceBase: "refs/heads/main",
    input: {
      origin: { runId: "run:fixture", workflow: "slp", step: "assign" },
      title: "Fixture",
      prompt: "Fixture",
      outputSchema: undefined,
      model: { instanceId: "codex", model: "fixture" },
      project: scope.projectId,
      environment: "environment:fixture",
      thread: undefined,
      launch: {
        workspace: { type: "worktree", baseRef: "refs/heads/main" },
        runtimeMode: "full-access",
        interactionMode: "default",
      },
    },
  };
}

const fixture = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const bindings = makeSlpRuntimeBindings(sql);
  const gate = yield* makeSlpNativeSendGate(bindings, () => Effect.succeed(true));
  const reservations = makeSlpResourceReservations(sql, "epoch:review", gate.withMission);
  const intents = makeSlpIntentStore(sql, { serverEpoch: "epoch:review" });
  // This fixture supplies the resource decision. The W01/W02A regression composes the real lease store.
  const capture: SlpArtifactCapture = ({ commit }) =>
    Effect.succeed(commit === commit1 || commit === commit2 ? fixtureArtifact(commit) : undefined);
  const make = (
    captureArtifact = capture,
    verifyHead?: Parameters<typeof makeSlpCommandUow>[11],
    extensions?: Parameters<typeof makeSlpCommandUow>[12],
  ) =>
    makeSlpCommandUow(
      sql,
      intents,
      bindings,
      gate,
      { ...reservations, bindInTransaction: () => Effect.succeed(true) },
      () => Effect.void,
      () => Effect.succeed(commit1),
      captureArtifact,
      undefined,
      undefined,
      undefined,
      verifyHead,
      extensions,
    );
  const uow = make();
  yield* sql.withTransaction(
    seedPreR1Mission(sql, scope.projectId, scope.missionId, lead.principalId),
  );
  return { sql, uow, make, gate, intents };
});

it.effect(
  "R1 consumes the sixth lineage review exactly once and blocks revision or graph replacement",
  () =>
    Effect.gen(function* () {
      const { sql, make, gate, intents } = yield* fixture;
      let waiting = false;
      const uow = make(undefined, undefined, {
        execute: () => Effect.succeed([]),
        read: () =>
          Effect.succeed({
            incidents: waiting
              ? [
                  {
                    incidentId: "incident:capacity",
                    generation: 0,
                    taskId: null,
                    reason: "Supervisor awaits slot",
                    state: "WAITING_FOR_CAPACITY",
                    evidenceRefs: [],
                    recommendation: null,
                  },
                ]
              : [],
          }),
      });
      yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,scripts_json,created_at,updated_at)
      VALUES (${scope.projectId},'R1 project','/fixture','[]','now','now')`;
      const target = {
        ...scope,
        missionId: "mission:r1-review",
        taskId: null,
        attemptId: null,
        generation: 0,
      };
      const ui = makeSlpAuthenticatedHandler(
        {
          sessionId: AuthSessionId.make("session:operator"),
          method: "bearer-access-token",
          subject: "desktop-bootstrap",
          verifiedDesktopBootstrap: true,
          scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope, AuthAccessWriteScope],
        },
        uow,
        () => Effect.succeed(true),
        new Set(),
        new Set(),
        "environment:fixture",
      );
      const created = yield* ui.commit({
        ...command("slp.mission.create", 0, { objective: "Review fixture", scope: "One file" }),
        target,
      });
      const roster = (yield* ui.readMission(target)).authority!;
      const roleStore = makeSlpRoleAuthority(sql);
      const id = (role: "Lead" | "Engineer" | "Reviewer") =>
        roster.actors.find((a) => a.role === role)!.actorId;
      const digestFor = (role: "Lead" | "Engineer" | "Reviewer") =>
        roster.promptPins.find((p) => p.role === role)!.digest;
      const load = (
        role: "Lead" | "Engineer" | "Reviewer",
        threadId: string,
        taskTarget: typeof target | typeof taskTargetA,
      ) =>
        Effect.gen(function* () {
          const credential = {
            threadId,
            providerInstanceId: "codex",
            providerSessionId: "session:" + role,
          };
          if (role !== "Engineer")
            yield* sql.withTransaction(
              roleStore.bindLaunch(
                credential,
                "run:" + role,
                digestFor(role),
                "codex.turn/start.additionalContext.application",
              ),
            );
          return yield* uow.nativeContext({ credential, live: Effect.succeed(true) }, taskTarget);
        });
      const taskTargetA = { ...target, taskId: taskA, attemptId: attempt1 };
      yield* roleStore.planThread(
        target,
        id("Lead"),
        created.operationId,
        null,
        "thread:lead",
        "codex",
      );
      const boundLead = yield* load("Lead", "thread:lead", target);
      yield* sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,role_actor_id,environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
        VALUES('lead-binding',${scope.projectId},${target.missionId},${id("Lead")},'environment:fixture','thread:lead',0,1,'lead-grant','lead-lease')`;
      const leadSlot = (
        actor: string,
        message: string,
      ) => sql`INSERT INTO slp_turn_slots VALUES(${scope.projectId},${target.missionId},0,${actor},'thread:lead',${message},
        ${"run:" + message},'session:Lead','t3:lead','codex','lead-binding','ENQUEUING',1000)`;
      assert.isTrue((yield* Effect.flip(leadSlot(id("Reviewer"), "wrong-lead"))) instanceof Error);
      yield* leadSlot(id("Lead"), "lead");
      const leadRuntime = (yield* ui.readMission(target)).runtime!;
      assert.deepEqual(
        leadRuntime.holders.map((h) => h.actorId),
        [id("Lead")],
      );
      assert.equal(
        leadRuntime.participants.find((a) => a.actorId === id("Lead"))?.status,
        "ENQUEUING",
      );
      assert.isTrue(
        (yield* Effect.flip(
          sql`UPDATE slp_turn_slots SET actor_id=${id("Reviewer")} WHERE binding_id='lead-binding'`,
        )) instanceof Error,
      );
      const rollback = yield* Effect.flip(
        sql.withTransaction(
          Effect.gen(function* () {
            // Read a pre-existing crossed row independently of the current writer constraint.
            yield* sql`DROP TRIGGER slp_slot_owner_insert`;
            yield* leadSlot(id("Reviewer"), "wrong-lead");
            const recovered = (yield* ui.readMission(target)).runtime!;
            assert.deepEqual(
              recovered.holders.map((h) => h.actorId),
              [id("Lead")],
            );
            assert.equal(
              recovered.participants.find((p) => p.actorId === id("Reviewer"))?.status,
              "UNASSIGNED",
            );
            assert.lengthOf(yield* sql`SELECT 1 FROM slp_turn_slots WHERE state='ENQUEUING'`, 2);
            return yield* Effect.fail("rollback-fixture");
          }),
        ),
      );
      assert.equal(rollback, "rollback-fixture");
      yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE binding_id='lead-binding'`;
      const pinnedGraph = {
        ...graph(),
        missionId: target.missionId,
        tasks: [
          { ...task(taskA), missionId: target.missionId },
          { ...task(taskB), missionId: target.missionId, criteriaIds: ["criterion:unrelated"] },
        ],
        criteria: [
          ...graph().criteria,
          {
            id: "criterion:unrelated",
            expectedBehavior: "Other task private rule",
            oracleRef: "oracle:other",
          },
        ],
      };
      yield* uow.commit({ ...command("slp.graph.update", 1, pinnedGraph), target }, boundLead);
      const assignTask = assign(taskA, attempt1, 2);
      const assigned = yield* uow.commit(
        {
          ...assignTask,
          target: taskTargetA,
          payload: { ...assignTask.payload, engineerId: id("Engineer") },
        },
        boundLead,
        forwardPlan(taskA),
      );
      const binding = (yield* intents.get(assigned.intentIds[0]!))!;
      const claimed = yield* intents.claim("worker:fixture", "normal");
      assert.isDefined(claimed);
      const queued: string[] = [];
      const enqueue = Effect.sync(() => queued.push("wire"));
      // SLP runtime producer fixture: the real owner joins the slot, binding, grant and T3 run.
      yield* sql`INSERT INTO slp_account_policies VALUES(${scope.projectId},'environment:fixture',1,'{"maxConcurrent":2}')`;
      yield* sql`INSERT INTO slp_account_grants VALUES('grant:fixture',${scope.projectId},${target.missionId},'environment:fixture',0,${id("Engineer")},'codex',1,9999999999999,NULL,
        '{"effective":{"instanceId":"codex","model":"fixture","runtimeMode":"approval-required","interactionMode":"default"}}')`;
      yield* sql`INSERT INTO slp_resource_hosts VALUES('test-host',1,0)`;
      yield* sql`INSERT INTO slp_resource_reservations(lease_id,allocation_id,project_id,mission_id,mission_generation,
        environment_id,principal,operation_key,host_id,host_epoch,server_epoch,state,expiry,lease_json,binding_id,assignment_id)
        VALUES(${binding.plan!.resourceLeaseRef},'allocation',${scope.projectId},${target.missionId},0,'environment:fixture',
        ${id("Engineer")},'prepare','test-host',1,'epoch:review','ACTIVE',9999999999999,'{}',${binding.bindingId},${"assignment:"+taskA})`;
      const sendTarget = {
        ownership: "slp" as const,
        threadId: binding.threadId,
        messageId: binding.messageId!,
      };
      assert.isTrue((yield* Effect.flip(gate.send(sendTarget, enqueue))) instanceof Error);
      const launch = {
        runId: "run:Engineer",
        nativeSessionId:"provider-session",
        providerSessionId: "session:Engineer",
        providerInstanceId: "codex",
        instruction: roster.promptPins.find((p) => p.role === "Engineer")!.instruction,
        injectionMode: "codex.turn/start.additionalContext.application" as const,
      };
      assert.isTrue(
        (yield* Effect.flip(
          gate.send({ ...sendTarget, launch: { ...launch, instruction: "peer text" } }, enqueue),
        )) instanceof Error,
      );
      assert.deepEqual(queued, []);
      yield* gate.send({ ...sendTarget, launch }, enqueue);
      assert.deepEqual(queued, ["wire"]);
      const boundEngineer = yield* load("Engineer", binding.threadId, taskTargetA);
      const checkContract = (role: typeof boundEngineer) =>
        Effect.gen(function* () {
          const view = yield* uow.readMission(taskTargetA, role);
          assert.equal(view.graph, null);
          assert.deepEqual(view.taskContract, {
            taskId: taskA,
            attemptId: attempt1,
            graphVersion: 1,
            contractVersion: 1,
            criterionVersion: 2,
            criteria: [
              {
                id: criterion,
                oracleRef: "oracle:task",
                expectedBehavior: "Task meets the contract",
              },
            ],
            dependencies: [],
          });
          assert.isFalse(JSON.stringify(view).includes("Other task private rule"));
        });
      yield* checkContract(boundEngineer);
      yield* sql`UPDATE slp_runtime_bindings SET native_run_id='run:Engineer' WHERE binding_id=${binding.bindingId}`;
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,payload_json)
        VALUES('run:Engineer',${binding.threadId},1,'codex','running','now','{}')`;
      assert.isTrue(
        (yield* Effect.flip(sql`INSERT INTO slp_turn_slots VALUES(${scope.projectId},${target.missionId},0,${id("Reviewer")},${binding.threadId},'wrong-engineer',
        'run:wrong','session:Reviewer','provider-session','codex',${binding.bindingId},'ENQUEUING',1000)`)) instanceof
          Error,
      );
      assert.isTrue(
        (yield* Effect.flip(
          sql`UPDATE slp_turn_slots SET actor_id=${id("Reviewer")} WHERE run_id='run:Engineer'`,
        )) instanceof Error,
      );
      assert.isTrue(
        (yield* Effect.flip(
          sql`UPDATE slp_assignments SET engineer_id=${id("Reviewer")} WHERE assignment_id=${"assignment:" + taskA}`,
        )) instanceof Error,
      );
      // Current affiliation can disappear while the physical slot is still reconciling.
      yield* sql`UPDATE slp_role_actors SET thread_id=NULL WHERE actor_id=${id("Engineer")}`;
      const unresolved = (yield* ui.readMission(target)).runtime!;
      assert.isEmpty(unresolved.holders);
      assert.isEmpty(unresolved.pausableWorkers);
      assert.isFalse(unresolved.participants.some((a) => a.status === "ENQUEUING"));
      assert.lengthOf(yield* sql`SELECT 1 FROM slp_turn_slots WHERE state=\'ENQUEUED\'`, 1);
      yield* sql`UPDATE slp_role_actors SET thread_id=${binding.threadId} WHERE actor_id=${id("Engineer")}`;
      let runtime = (yield* ui.readMission(target)).runtime!;
      assert.deepEqual(
        runtime.holders.map((h) => h.actorId),
        [id("Engineer")],
      );
      assert.equal(runtime.holders[0]?.effective?.runtimeMode, "approval-required");
      assert.equal(runtime.holders[0]?.effective?.model, "fixture");
      assert.isEmpty(runtime.pausableWorkers);
      const pause = {
        ...command("slp.worker.pause", 3, {
          assignmentId: "assignment:" + taskA,
          runId: "run:Engineer",
          reason: "operator pause",
        }),
        target: taskTargetA,
      };
      assert.equal((yield* Effect.flip(ui.commit(pause))).code, "SCOPE_DENIED");
      assert.lengthOf(yield* sql`SELECT 1 FROM slp_turn_slots WHERE run_id='run:Engineer' AND state='ENQUEUED'`,1);
      waiting = true;
      runtime = (yield* ui.readMission(target)).runtime!;
      assert.deepEqual(runtime.pausableWorkers, [
        {
          actorId: id("Engineer"),
          threadId: binding.threadId,
          runId: RunId.make("run:Engineer"),
          generation: 0,
          taskId: taskA,
          attemptId: attempt1,
          assignmentId: "assignment:" + taskA,
        },
      ]);
      assert.isEmpty((yield* uow.readMission(taskTargetA, boundEngineer)).runtime!.pausableWorkers);
      yield* sql`UPDATE orchestration_v2_projection_runs SET status='completed',completed_at='now' WHERE run_id='run:Engineer'`;
      assert.equal((yield* Effect.flip(ui.commit(pause))).code, "SCOPE_DENIED");
      yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id='run:Engineer'`;
      waiting = false;
      const artifact = { ...handback(taskA, attempt1, 3), target: taskTargetA };
      yield* uow.commit(artifact, boundEngineer);
      const diffInput = { ...taskTargetA, commit: commit1, artifactDigest: receipt1 };
      const diff = yield* ui.readAttemptDiff(diffInput);
      assert.deepEqual(Buffer.from(diff.patchBase64, "base64"), fixtureArtifact(commit1).patch);
      assert.equal(diff.patchDigest, fixtureArtifact(commit1).manifest.patchDigest);
      assert.equal(
        (yield* Effect.flip(ui.readAttemptDiff({ ...diffInput, artifactDigest: receipt2 }))).code,
        "STALE_EVIDENCE",
      );
      assert.equal(
        (yield* Effect.flip(ui.readAttemptDiff({ ...diffInput, offset: diff.byteLength + 1 })))
          .code,
        "VALIDATION_ERROR",
      );
      assert.equal(
        (yield* ui.readAttemptDiff({ ...diffInput, offset: diff.byteLength })).patchBase64,
        "",
      );
      // Seed five consumed previews; the concurrent sixth and its entire decision use domain commands.
      yield* sql`UPDATE slp_task_lineages SET review_rounds=5 WHERE mission_id=${target.missionId}`;
      const req = {
        ...requestReview(taskA, attempt1, 4),
        target: taskTargetA,
        payload: { reviewerId: id("Reviewer"), artifactDigest: receipt1 },
      };
      const rounds = yield* Effect.all(
        ["a", "b"].map((key) =>
          uow.commit({ ...req, operationKey: key }, boundLead).pipe(Effect.result),
        ),
        { concurrency: 2 },
      );
      const successes = rounds.filter((r) => r._tag === "Success");
      assert.lengthOf(successes, 1);
      const reviewId = successes[0]!.success.operationId;
      const start = yield* ui.readMission(target);
      assert.equal(start.authority!.lineages[0]?.reviewRounds, 6);
      assert.equal(start.attempts[0]?.review?.previewIndex, 6);
      const record = {
        ...decide(taskA, attempt1, 5, reviewId),
        target: taskTargetA,
        payload: {
          ...(decide(taskA, attempt1, 5, reviewId).payload as object),
          verdict: "REQUEST_CHANGES",
          criterionEvidence: [],
          findings: [
            {
              findingId: "finding:six",
              criterionId: criterion,
              evidenceRef: "evidence:defect",
              severity: "BLOCKING",
              status: "OPEN",
              summary: "Fixture behavior differs from the pinned criterion.",
            },
          ],
        },
      };
      yield* roleStore.planThread(
        taskTargetA,
        id("Reviewer"),
        reviewId,
        "assignment:" + taskA,
        "thread:reviewer",
        "codex",
      );
      const boundReviewer = yield* load("Reviewer", "thread:reviewer", taskTargetA);
      yield* checkContract(boundReviewer);
      assert.equal((yield* Effect.flip(uow.commit(record, boundEngineer))).code, "ROLE_DENIED");
      yield* uow.commit(record, boundReviewer);
      const sixth = (yield* ui.readMission(target)).attempts[0]!.review!;
      assert.equal(sixth.decision?.findings[0]?.findingId, "finding:six");
      assert.equal((yield* ui.readMission(target)).tasks[0]?.status, "BLOCKED");
      const revision = revise(taskA, 6);
      assert.equal(
        (yield* Effect.flip(uow.commit({ ...revision, target: taskTargetA }, boundLead))).code,
        "REVIEW_LIMIT",
      );
      const replace = {
        ...pinnedGraph,
        graphVersion: 2,
        tasks: pinnedGraph.tasks.map((t) =>
          t.taskId === taskA ? { ...t, taskId: "replacement" } : t,
        ),
        requiredTasks: ["replacement"],
      };
      assert.equal(
        (yield* Effect.flip(
          uow.commit({ ...command("slp.graph.update", 6, replace), target }, boundLead),
        )).code,
        "VERSION_CONFLICT",
      );
      const final = yield* uow.readMission(target, boundLead);
      assert.deepEqual(final.authority!.lineages, start.authority!.lineages);
      assert.deepEqual(final.incidents?.[0]?.evidenceRefs, [reviewId]);
      assert.equal(
        (yield* Effect.flip(roleStore.retireThread(target, id("Reviewer"), "thread:reviewer", 0)))
          ._tag,
        "SlpCommandError",
      );
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
      VALUES('run:Reviewer','thread:reviewer',1,'codex','completed','now','now','{}')`;
      yield* roleStore.retireThread(target, id("Reviewer"), "thread:reviewer", 0);
      assert.equal(
        (yield* Effect.flip(uow.readMission(taskTargetA, boundReviewer))).code,
        "SCOPE_DENIED",
      );
      assert.isTrue(yield* gate.ownsThread(ThreadId.make("thread:reviewer")));
      // Accepted journal and T3 terminal fixtures. Physical retention itself is covered by SlpRunbox integration.
      const physical: string[] = [];
      const retire = makeRoleRetirement(
        sql,
        gate,
        {
          stop: (owner, leaseId) =>
            Effect.sync(() => {
              physical.push(leaseId);
              assert.strictEqual(owner.authority.principal, id("Engineer"));
              return { lease: { state: "RELEASED" }, dirtyRetained: true } as Effect.Success<
                ReturnType<SlpRunbox["Service"]["stop"]>
              >;
            }),
        },
        "environment:fixture",
      );
      yield* sql`UPDATE slp_tasks SET status='ACCEPTED' WHERE project_id=${scope.projectId} AND mission_id=${target.missionId} AND task_id=${taskA}`;
      yield* sql`UPDATE slp_mission_review_attempts SET acceptance_json='{"fixture":"accepted"}'
        WHERE project_id=${scope.projectId} AND mission_id=${target.missionId} AND task_id=${taskA}`;
      const retireEngineer = () => retire(target, id("Engineer"), binding.threadId, 0);
      assert.isFalse(yield* retire(target, id("Reviewer"), binding.threadId, 0));
      assert.isFalse(yield* retireEngineer());
      assert.isEmpty(physical);
      yield* sql`UPDATE orchestration_v2_projection_runs SET status='completed',completed_at='now' WHERE run_id='run:Engineer'`;
      yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id='run:Engineer'`;
      yield* intents.settle(claimed!, {
        state: "ACCEPTED",
        runId: RunId.make("run:Engineer"),
        receiptRef: "native:fixture",
      });
      const [lineage] = yield* sql<{
        id: string;
      }>`SELECT task_lineage_id AS id FROM slp_task_lineages
        WHERE project_id=${scope.projectId} AND mission_id=${target.missionId} AND task_id=${taskA}`;
      yield* sql`INSERT INTO slp_integration_plans VALUES(${scope.projectId},${target.missionId},${taskA},${attempt1},
        ${id("Engineer")},${reviewId},${lineage!.id},1,0,'[]')`;
      assert.isFalse(yield* retireEngineer()); // Staging result not published.
      yield* sql`DELETE FROM slp_integration_plans WHERE operation_id=${reviewId}`;
      assert.isTrue(yield* retireEngineer());
      assert.deepEqual(physical, [binding.plan!.resourceLeaseRef]);
      assert.lengthOf(
        yield* sql`SELECT 1 FROM slp_mission_review_attempts WHERE assignment_id=${"assignment:" + taskA}
        AND acceptance_json IS NOT NULL AND artifact_patch IS NOT NULL`,
        1,
      );
      assert.lengthOf(
        yield* sql`SELECT 1 FROM slp_assignments WHERE assignment_id=${"assignment:" + taskA}`,
        1,
      );
      assert.isUndefined(yield* roleStore.instruction(binding.threadId));

      assert.lengthOf(
        yield* sql`SELECT 1 FROM slp_dispatch_intents WHERE mission_id=${target.missionId}`,
        1,
      );
      assert.isEmpty(yield* sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "M01-T02 and T04 bind independent review to the exact attempt and preserve the Engineer across revision",
  () =>
    Effect.gen(function* () {
      const { uow, make, sql } = yield* fixture;
      yield* uow.commit(command("slp.graph.update", 1, graph()), lead);
      yield* uow.commit(assign(taskA, attempt1, 2), lead, forwardPlan(taskA));
      assert.equal(
        (yield* Effect.flip(
          uow.commit(handback(taskA, attempt1, 3), actor("Engineer", "principal:other")),
        )).code,
        "ROLE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(
          uow.commit(handback(taskA, attempt1, 3, receipt1, "f".repeat(40)), engineer),
        )).code,
        "PROOF_REQUIRED",
      );
      const firstHandback = handback(taskA, attempt1, 3);
      yield* sql`
        INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json, created_at, updated_at)
        VALUES (${scope.projectId}, 'Fixture project', '/fixture/current', '[]', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')
      `;
      const movedProject = make(() =>
        Effect.succeed({ ...fixtureArtifact(commit1), workspaceRoot: "/stale/root" }),
      );
      assert.equal(
        (yield* Effect.flip(movedProject.commit(firstHandback, engineer))).code,
        "SCOPE_DENIED",
      );
      const submitted = yield* uow.commit(firstHandback, engineer);
      assert.deepEqual(
        yield* make(() => Effect.die("Replay must skip Git capture")).commit(
          firstHandback,
          engineer,
        ),
        submitted,
      );
      assert.equal(
        (yield* Effect.flip(
          uow.commit(
            command(
              "slp.review.request",
              4,
              {
                reviewerId: engineer.principalId,
                artifactDigest: receipt1,
              },
              taskA,
              attempt1,
            ),
            lead,
          ),
        )).code,
        "ROLE_DENIED",
      );
      const old = yield* uow.commit(requestReview(taskA, attempt1, 4), lead);
      yield* uow.commit(revise(taskA, 5), lead);
      yield* uow.commit(handback(taskA, attempt2, 6, receipt2, commit2), engineer);
      const current = yield* uow.commit(requestReview(taskA, attempt2, 7, receipt2), lead);
      yield* recordVerifiedReview(uow, taskA, attempt1, 8, old.operationId);
      assert.equal(
        (yield* Effect.flip(
          uow.commit(accept(taskA, attempt2, 9, old.operationId, receipt1), lead),
        )).code,
        "STALE_EVIDENCE",
      );
      assert.equal(
        (yield* Effect.flip(
          uow.commit(decide(taskA, attempt2, 9, current.operationId, receipt2, commit1), reviewer),
        )).code,
        "STALE_EVIDENCE",
      );
      assert.equal(
        (yield* Effect.flip(
          uow.commit(decide(taskA, attempt2, 9, current.operationId, receipt2, commit2), reviewer),
        )).code,
        "PROOF_REQUIRED",
      );
      const proof = publication(
        {
          kind: "task-review",
          taskId: taskA,
          attemptId: attempt2,
          reviewId: current.operationId,
          criterionId: criterion,
          checkoutRef,
          outputsRef,
        },
        commit2,
        receipt2,
      );
      assert.equal((yield* Effect.flip(uow.publishEvidence(proof, engineer))).code, "ROLE_DENIED");
      assert.equal(
        (yield* Effect.flip(uow.publishEvidence({ ...proof, generation: 1 }, controller))).code,
        "STALE_GENERATION",
      );
      assert.equal(
        (yield* Effect.flip(
          uow.publishEvidence({ ...proof, bundleDigest: digest("0") }, controller),
        )).code,
        "PROOF_REQUIRED",
      );
      assert.equal(
        (yield* Effect.flip(
          uow.publishEvidence(
            { ...proof, subject: { ...proof.subject, outputsRef: "outputs:other" } },
            controller,
          ),
        )).code,
        "PROOF_REQUIRED",
      );
      yield* recordVerifiedReview(uow, taskA, attempt2, 9, current.operationId, receipt2, commit2);
      assert.equal(
        (yield* Effect.flip(
          uow.commit(accept(taskA, attempt2, 10, current.operationId, receipt2), engineer),
        )).code,
        "ROLE_DENIED",
      );
      yield* uow.commit(accept(taskA, attempt2, 10, current.operationId, receipt2), lead);
      const snapshot = yield* uow.readMission({ ...scope, taskId: taskA }, lead);
      assert.equal(snapshot.tasks[0]?.status, "ACCEPTED");
      const [first, second] = snapshot.attempts;
      assert.equal(first?.engineerId, engineer.principalId);
      assert.equal(second?.engineerId, first?.engineerId);
      assert.equal(second?.workspaceRef, first?.workspaceRef);
      assert.equal(second?.previousAttemptId, first?.attemptId);
      assert.equal(first?.review?.decision?.applied, false);
      assert.equal(first?.review?.previewIndex, 1);
      assert.equal(second?.review?.previewIndex, 2);
      assert.equal(second?.acceptance?.acceptedCommit, commit2);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "D03 routes F1 from rejected H1 to the original Engineer and accepts only verified H2",
  () =>
    Effect.gen(function* () {
      const { sql, uow, make } = yield* fixture;
      const target = { ...scope, taskId: taskA };
      yield* uow.commit(command("slp.graph.update", 1, graph()), lead);
      yield* uow.commit(assign(taskA, attempt1, 2), lead, forwardPlan(taskA));
      yield* uow.commit(handback(taskA, attempt1, 3), engineer);
      const first = yield* uow.commit(requestReview(taskA, attempt1, 4), lead);
      const findings = [
        {
          findingId: "F1",
          criterionId: criterion,
          evidenceRef: "fixture:empty-input",
          severity: "BLOCKING",
          status: "OPEN",
          summary: "H1 drops an empty input.",
        },
      ] as const;
      const changes = command(
        "slp.review.record",
        5,
        {
          reviewId: first.operationId,
          reviewedCommit: commit1,
          artifactDigest: receipt1,
          criterionVersion: 2,
          checkoutRef,
          outputsRef,
          verdict: "REQUEST_CHANGES",
          findings,
          criterionEvidence: [
            {
              ...evidence,
              criterionId: criterion,
              verdict: "FAIL",
              evidenceRef: "fixture:empty-input",
            },
          ],
        },
        taskA,
        attempt1,
      );
      assert.equal(
        (yield* Effect.flip(uow.commit(changes, actor("Reviewer", engineer.principalId)))).code,
        "ROLE_DENIED",
      );
      const recorded = yield* uow.commit(changes, reviewer);
      assert.deepEqual(yield* uow.commit(changes, reviewer), recorded);
      const rejected = yield* uow.readMission(target, engineer);
      assert.equal(rejected.tasks[0]?.status, "REVISION_REQUIRED");
      assert.deepEqual(rejected.attempts[0]?.review?.decision?.findings, findings);
      assert.equal(rejected.graph, null);
      assert.equal(
        (yield* Effect.flip(uow.readMission({ ...scope, taskId: null }, engineer))).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(uow.commit(accept(taskA, attempt1, 6, first.operationId), lead))).code,
        "PROOF_REQUIRED",
      );
      const revision = command(
        "slp.task.revise",
        6,
        {
          reason: "F1: preserve an empty input.",
          artifactDigest: receipt1,
          newAttemptId: attempt2,
        },
        taskA,
        attempt1,
      );
      // A record-only command must stay safe. A request to resume cannot invent a native thread.
      const resume = {
        ...revision,
        operationKey: "resume:unproven",
        payload: { newAttemptId: attempt2, artifactDigest: receipt1, reason: "Correct F1", resumeThread: true },
      };
      assert.equal((yield* Effect.flip(uow.commit(resume, lead))).code, "STALE_EVIDENCE");
      const unchanged = yield* uow.readMission(target, engineer);
      assert.equal(unchanged.mission.version, 6);
      assert.equal(unchanged.tasks[0]?.currentAttemptId, attempt1);
      assert.equal(unchanged.attempts.length, 1);
      const routed = yield* uow.commit(revision, lead);
      assert.deepEqual(routed.intentIds, []);
      assert.deepEqual(yield* uow.commit(revision, lead), routed);
      const revised = yield* uow.readMission(target, engineer);
      const [h1, h2] = revised.attempts;
      assert.equal(revised.tasks[0]?.currentAttemptId, attempt2);
      assert.equal(h2?.previousAttemptId, attempt1);
      assert.equal(h2?.revision?.reason, "F1: preserve an empty input.");
      assert.equal(h2?.engineerId, engineer.principalId);
      assert.equal(h2?.workspaceRef, h1?.workspaceRef);
      assert.equal(h2?.assignmentId, h1?.assignmentId);
      assert.equal(h2?.handback, null);
      assert.equal(h2?.review, null);
      yield* uow.commit(handback(taskA, attempt2, 7, receipt2, commit2), engineer);
      const next = yield* uow.commit(requestReview(taskA, attempt2, 8, receipt2), lead);
      assert.notEqual(next.operationId, first.operationId);
      assert.equal(
        (yield* Effect.flip(
          uow.commit(decide(taskA, attempt2, 9, next.operationId, receipt2, commit1), reviewer),
        )).code,
        "STALE_EVIDENCE",
      );
      yield* recordVerifiedReview(uow, taskA, attempt2, 9, next.operationId, receipt2, commit2);
      const final = accept(taskA, attempt2, 10, next.operationId, receipt2);
      assert.equal((yield* Effect.flip(uow.commit(final, engineer))).code, "ROLE_DENIED");
      yield* sql`
        INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json, created_at, updated_at)
        VALUES (${scope.projectId}, 'Review fixture', '/fixture/assignment', '[]', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')
      `;
      let head = "f".repeat(40);
      let checks = 0;
      const guarded = make(undefined, (input) => Effect.sync(() => {
        checks++;
        assert.equal(input.attemptId, attempt2);
        assert.equal(input.assignmentId, h2?.assignmentId);
        assert.equal(input.workspaceRef, h2?.workspaceRef);
        assert.equal(input.repository, "/fixture/assignment");
        assert.equal(input.engineerId, engineer.principalId);
        assert.equal(input.commit, commit2);
        return head === input.commit;
      }));
      const owner = { ...lead, requireActiveProject: true as const };
      assert.equal((yield* Effect.flip(guarded.commit(final, owner))).code, "STALE_EVIDENCE");
      const pending = yield* guarded.readMission(target, owner);
      assert.equal(pending.mission.version, 10);
      assert.equal(pending.attempts[1]?.acceptance, null);
      head = commit2;
      const accepted = yield* guarded.commit(final, owner);
      head = "f".repeat(40);
      assert.deepEqual(yield* guarded.commit(final, owner), accepted);
      assert.equal(checks, 2);
      const done = yield* uow.readMission(target, lead);
      assert.equal(done.mission.version, 11);
      assert.equal(done.tasks[0]?.status, "ACCEPTED");
      assert.equal(done.attempts[0]?.acceptance, null);
      assert.deepEqual(done.attempts[0]?.review?.decision?.findings, findings);
      assert.equal(done.attempts[1]?.review?.decision?.applied, true);
      assert.equal(done.attempts[1]?.acceptance?.acceptedCommit, commit2);
      assert.equal(done.attempts[1]?.acceptance?.artifactDigest, receipt2);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "revision fences a queued old attempt while a claimed attempt waits for reconciliation",
  () =>
    Effect.gen(function* () {
      const { sql, uow, intents, gate } = yield* fixture;
      const unrelatedTask = "task:unrelated";
      yield* uow.commit(
        command("slp.graph.update", 1, graph([task(taskA), task(taskB), task(unrelatedTask)])),
        lead,
      );
      const start = yield* uow.commit(assign(taskA, attempt1, 2), lead, forwardPlan(taskA));
      const original = (yield* intents.get(start.intentIds[0]!))!;
      const claimed = (yield* intents.claim("worker:early", "normal"))!;
      assert.equal(claimed.intent.intentId, original.intentId);
      yield* uow.commit(handback(taskA, attempt1, 3), engineer);
      assert.equal(
        (yield* Effect.flip(uow.commit(revise(taskA, 4), lead))).code,
        "ATTEMPT_ADMISSION_PENDING",
      );
      const prompt = {
        ownership: "slp" as const,
        threadId: original.threadId,
        messageId: original.messageId!,
      };
      let sent = 0;
      yield* gate.send(
        prompt,
        Effect.sync(() => {
          sent++;
        }),
      );
      yield* intents.settle(claimed, {
        state: "ACCEPTED",
        receiptRef: "receipt:fixture",
        runId: RunId.make("run:checked"),
      });
      yield* uow.commit(revise(taskA, 4), lead);
      yield* Effect.flip(
        gate.send(
          prompt,
          Effect.sync(() => {
            sent++;
          }),
        ),
      );
      assert.equal(sent, 1);
      const queued = yield* uow.commit(assign(taskB, attempt1, 5), lead, forwardPlan(taskB));
      yield* uow.commit(handback(taskB, attempt1, 6), engineer);
      const unrelated = yield* uow.commit(
        assign(unrelatedTask, attempt1, 7),
        lead,
        forwardPlan(unrelatedTask),
      );
      const ready = yield* Deferred.make<void>();
      const late = yield* Effect.forkChild(
        Deferred.await(ready).pipe(Effect.andThen(intents.claim("worker:late", "normal"))),
      );
      yield* uow.commit(revise(taskB, 8), lead);
      yield* Deferred.succeed(ready, undefined);
      assert.equal((yield* intents.get(queued.intentIds[0]!))?.state, "CANCELLED");
      assert.equal((yield* Fiber.join(late))?.intent.intentId, unrelated.intentIds[0]);
      const [cancelled] = yield* sql<{ claims: number }>`
        SELECT claim_attempt AS claims FROM slp_dispatch_intents WHERE intent_id = ${queued.intentIds[0]!}
      `;
      assert.equal(cancelled?.claims, 0);
      assert.equal(yield* intents.claim("worker:another", "normal"), undefined);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "M01-T03 and T05 serialize assignment, replay the same receipt and hold a dependent task",
  () =>
    Effect.gen(function* () {
      const { sql, uow, make } = yield* fixture;
      const cyclic = graph([
        task(taskA, [{ taskId: taskB, contractVersion: 1 }]),
        task(taskB, [{ taskId: taskA, contractVersion: 1 }]),
      ]);
      assert.equal(
        (yield* Effect.flip(uow.commit(command("slp.graph.update", 1, cyclic), lead))).code,
        "INVALID_GRAPH",
      );
      yield* uow.commit(
        command(
          "slp.graph.update",
          1,
          graph([task(taskA), task(taskB, [{ taskId: taskA, contractVersion: 1 }])]),
        ),
        lead,
      );
      assert.equal(
        (yield* Effect.flip(uow.commit(assign(taskB, attempt1, 2), lead, forwardPlan(taskB)))).code,
        "DEPENDENCY_BLOCKED",
      );
      const assignment = assign(taskA, attempt1, 2);
      const raced = yield* Effect.all(
        [
          uow.commit(assignment, lead, forwardPlan(taskA)).pipe(Effect.result),
          uow
            .commit({ ...assignment, operationKey: "op:contender" }, lead, forwardPlan(taskA))
            .pipe(Effect.result),
        ],
        { concurrency: 2 },
      );
      const winnerIndex = raced.findIndex((result) => result._tag === "Success");
      assert.oneOf(winnerIndex, [0, 1]);
      assert.equal(raced.filter((result) => result._tag === "Success").length, 1);
      const winningCall =
        winnerIndex === 0 ? assignment : { ...assignment, operationKey: "op:contender" };
      const replay = yield* make().commit({ ...winningCall, commandId: "command:retry" }, lead);
      assert.equal(replay.intentIds.length, 1);
      const [totals] = yield* sql<{ assignments: number; intents: number }>`
      SELECT (SELECT COUNT(*) FROM slp_assignments) AS assignments,
             (SELECT COUNT(*) FROM slp_dispatch_intents) AS intents
    `;
      assert.deepEqual(totals, { assignments: 1, intents: 1 });
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect("M01-T07 rechecks frozen dependency pins after the accepted ancestor reopens", () =>
  Effect.gen(function* () {
    const { uow } = yield* fixture;
    yield* uow.commit(
      command(
        "slp.graph.update",
        1,
        graph([task(taskA), task(taskB, [{ taskId: taskA, contractVersion: 1 }])]),
      ),
      lead,
    );
    yield* uow.commit(assign(taskA, attempt1, 2), lead, forwardPlan(taskA));
    yield* uow.commit(handback(taskA, attempt1, 3), engineer);
    const ancestor = yield* uow.commit(requestReview(taskA, attempt1, 4), lead);
    yield* recordVerifiedReview(uow, taskA, attempt1, 5, ancestor.operationId);
    yield* uow.commit(accept(taskA, attempt1, 6, ancestor.operationId), lead);
    yield* uow.commit(assign(taskB, attempt1, 7), lead, forwardPlan(taskB));
    yield* uow.commit(handback(taskB, attempt1, 8, receipt2, commit2), engineer);
    const child = yield* uow.commit(requestReview(taskB, attempt1, 9, receipt2), lead);
    yield* recordVerifiedReview(uow, taskB, attempt1, 10, child.operationId, receipt2, commit2);
    yield* uow.commit(revise(taskA, 11), lead);
    assert.equal(
      (yield* Effect.flip(
        uow.commit(accept(taskB, attempt1, 12, child.operationId, receipt2), lead),
      )).code,
      "DEPENDENCY_BLOCKED",
    );
    yield* uow.commit(handback(taskA, attempt2, 12, receipt2, commit2), engineer);
    const replacedAncestor = yield* uow.commit(requestReview(taskA, attempt2, 13, receipt2), lead);
    yield* recordVerifiedReview(
      uow,
      taskA,
      attempt2,
      14,
      replacedAncestor.operationId,
      receipt2,
      commit2,
    );
    yield* uow.commit(accept(taskA, attempt2, 15, replacedAncestor.operationId, receipt2), lead);
    const stale = yield* Effect.flip(
      uow.commit(accept(taskB, attempt1, 16, child.operationId, receipt2), lead),
    );
    assert.equal(stale.code, "DEPENDENCY_BLOCKED");
    assert.equal(stale.detail, "STALE_DEPENDENCY: task:a");
  }).pipe(Effect.provide(Sqlite.layerMemory)),
);

for (const integrationIds of [[integration], []]) {
  it.effect(
    `M01-T08 completes with explicit integration contract ${JSON.stringify(integrationIds)}`,
    () =>
      Effect.gen(function* () {
        const { uow, intents } = yield* fixture;
        const optional = "task:optional";
        const queued = "task:queued";
        yield* uow.commit(
          command(
            "slp.graph.update",
            1,
            graph([task(optional), task(queued), task(taskA)], integrationIds),
          ),
          lead,
        );
        yield* uow.commit(assign(taskA, attempt1, 2), lead, forwardPlan(taskA));
        const opposite = integrationIds.length > 0 ? [] : [integration];
        const change = yield* Effect.flip(
          uow.commit(command("slp.graph.update", 3, graph([task(taskA)], opposite, 2)), lead),
        );
        assert.equal(change.detail, "Mission completion criteria are frozen after assignment.");
        yield* uow.commit(handback(taskA, attempt1, 3), engineer);
        const requested = yield* uow.commit(requestReview(taskA, attempt1, 4), lead);
        yield* recordVerifiedReview(uow, taskA, attempt1, 5, requested.operationId);
        yield* uow.commit(accept(taskA, attempt1, 6, requested.operationId), lead);
        const finished = (yield* intents.claim("worker:fixture", "normal"))!;
        yield* intents.settle(finished, {
          state: "REJECTED",
          reason: "Fixture task used committed Git proof",
        });
        yield* uow.commit(assign(optional, attempt1, 7), lead, forwardPlan(optional));
        const running = (yield* intents.claim("worker:fixture", "normal"))!;
        const runId = RunId.make("run:optional");
        yield* intents.settle(running, {
          state: "ACCEPTED",
          receiptRef: "receipt:optional",
          runId,
        });
        const queuedAssignment = yield* uow.commit(
          assign(queued, attempt1, 8),
          lead,
          forwardPlan(queued),
        );
        const { outputManifest } = yield* uow.readMission({ ...scope, taskId: null }, lead);
        assert.isNotNull(outputManifest);
        const completion = {
          graphVersion: 1,
          outputManifestDigest: outputManifest!.digest,
          requiredTasks: outputManifest!.manifest.requiredTasks,
        };
        const integrationEvidence = [];
        if (integrationIds.length > 0) {
          assert.equal(
            (yield* Effect.flip(
              uow.commit(
                command("slp.mission.complete", 9, {
                  ...completion,
                  integrationEvidence: [],
                }),
                lead,
              ),
            )).code,
            "PROOF_REQUIRED",
          );
          const input = publication(
            {
              kind: "mission-integration",
              graphVersion: 1,
              criterionId: integration,
              outputManifestDigest: completion.outputManifestDigest,
            },
            commit1,
            completion.outputManifestDigest,
          );
          const proof = yield* uow.publishEvidence(input, controller);
          assert.deepEqual(yield* uow.publishEvidence(input, controller), proof);
          integrationEvidence.push({
            ...evidence,
            evidenceRef: proof.evidenceRef,
            criterionId: integration,
            verdict: "PASS",
          });
        }
        const complete = command("slp.mission.complete", 9, { ...completion, integrationEvidence });
        const completed = yield* uow.commit(complete, lead);
        assert.deepEqual(yield* uow.commit(complete, lead), completed);
        assert.equal(completed.generation, 1);
        assert.equal((yield* intents.get(queuedAssignment.intentIds[0]!))?.state, "CANCELLED");
        const stop = command(
          "slp.mission.stop",
          10,
          { reason: "After completion" },
          null,
          null,
          "stop:late",
          1,
        );
        assert.equal((yield* Effect.flip(uow.commit(stop, lead))).code, "MISSION_CLOSED");
        const snapshot = yield* uow.readMission({ ...scope, taskId: null }, lead);
        assert.equal(snapshot.mission.status, "COMPLETED");
        assert.equal(snapshot.completion?.acceptanceId, completed.operationId);
        assert.deepEqual(snapshot.completionDrain, [
          {
            intentId: completed.intentIds[0]!,
            state: "PREPARED",
            targetRunId: runId,
            nativeReceiptRef: null,
            nativeRunId: runId,
          },
        ]);
        assert.equal((yield* intents.get(completed.intentIds[0]!))?.runId, runId);
      }).pipe(Effect.provide(Sqlite.layerMemory)),
  );
}

it.effect(
  "an enrolled authenticated principal owns its SQLite Mission and replays only through its proven successor",
  () =>
    Effect.gen(function* () {
      const { sql, uow } = yield* fixture;
      const { makeSlpAuthenticatedHandler, parseSlpProjectEnrollment, slpPrincipalId } =
        yield* Effect.promise(() => import("./SlpAuthenticatedHandler.ts"));
      const owner = {
        sessionId: AuthSessionId.make("session:one"),
        subject: "one-time-token",
        method: "dpop-access-token" as const,
        proofKeyThumbprint: "proven-key",
        scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
      };
      const successor = { ...owner, sessionId: AuthSessionId.make("session:two") };
      const stranger = { ...successor, proofKeyThumbprint: "unrelated-key" };
      const leads = parseSlpProjectEnrollment(
        JSON.stringify([{ projectId: scope.projectId, principalId: slpPrincipalId(owner) }]),
      );
      const makeHandler = (session = owner, projectLeads = leads) =>
        makeSlpAuthenticatedHandler(
          session,
          uow,
          () => Effect.succeed(true),
          projectLeads,
          new Set(),
        );
      const target = { ...scope, missionId: "mission:owner-transport", taskId: null };
      const input = {
        ...command(
          "slp.mission.create",
          0,
          { objective: "Transport fixture", scope: "test" },
          null,
          null,
          "key:transport",
        ),
        target: { ...target, generation: 0, attemptId: null },
      };
      assert.equal((yield* Effect.flip(makeHandler().commit(input))).code, "SCOPE_DENIED");
      yield* sql`
      INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json, created_at, updated_at)
      VALUES (${scope.projectId}, 'Fixture project', '/fixture/root', '[]', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')
    `;
      const accepted = yield* makeHandler().commit(input);
      assert.deepEqual(
        yield* makeHandler(successor).commit({ ...input, commandId: "command:replay" }),
        accepted,
      );
      assert.equal(
        (yield* makeHandler(successor).readMission(target)).mission.missionId,
        target.missionId,
      );
      assert.equal((yield* Effect.flip(makeHandler(stranger).commit(input))).code, "SCOPE_DENIED");
      assert.equal(
        (yield* Effect.flip(makeHandler(owner, new Set()).commit(input))).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(makeHandler(owner, new Set()).readMission(target))).code,
        "SCOPE_DENIED",
      );
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "preserves authenticated historic owner, Engineer and Reviewer operations without crossing into an R1 Mission",
  () =>
    Effect.gen(function* () {
      const { uow, sql } = yield* fixture;
      yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,scripts_json,created_at,updated_at)
      VALUES(${scope.projectId},'Historic project','/fixture','[]','now','now')`;
      const session = (key: string) => ({
        sessionId: AuthSessionId.make("session:" + key),
        subject: "one-time-token",
        method: "dpop-access-token" as const,
        proofKeyThumbprint: key,
        scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
      });
      const operatorSession = session("historic-owner");
      const engineerSession = session("historic-engineer");
      const reviewerSession = session("historic-reviewer");
      const ownerId = slpPrincipalId(operatorSession),
        engineerId = slpPrincipalId(engineerSession),
        reviewerId = slpPrincipalId(reviewerSession);
      const enrollment = parseSlpProjectEnrollment(
        JSON.stringify([{ projectId: scope.projectId, principalId: ownerId }]),
      );
      const handler = (caller: ReturnType<typeof session>) =>
        makeSlpAuthenticatedHandler(caller, uow, () => Effect.succeed(true), enrollment, new Set());
      const ownerUi = handler(operatorSession),
        engUi = handler(engineerSession),
        reviewerUi = handler(reviewerSession);
      const historical = { ...scope, missionId: "mission:legacy-public" };
      yield* sql.withTransaction(
        seedPreR1Mission(sql, scope.projectId, historical.missionId, ownerId),
      );
      const missionTarget = { ...historical, generation: 0, taskId: null, attemptId: null };
      const taskTarget = { ...missionTarget, taskId: taskA, attemptId: attempt1 };
      const legacyGraph = {
        ...graph(),
        ...historical,
        tasks: graph().tasks.map((t) => ({ ...t, ...historical })),
      };
      const updated = yield* ownerUi.commit({
        ...command("slp.graph.update", 1, legacyGraph),
        target: missionTarget,
      });
      assert.equal(updated.version, 2);
      const prepare = {
        target: taskTarget,
        expectedVersion: 2,
        assignmentId: "assignment:" + taskA,
        engineerId,
      };
      assert.equal((yield* ownerUi.prepareAssignment(prepare)).state, "RETRYABLE");
      assert.equal((yield* Effect.flip(engUi.prepareAssignment(prepare))).code, "SCOPE_DENIED");
      const assignment = assign(taskA, attempt1, 2);
      yield* uow.commit(
        { ...assignment, target: taskTarget, payload: { ...assignment.payload, engineerId } },
        actor("Lead", ownerId),
        forwardPlan(taskA),
      );
      assert.equal((yield* engUi.readMission(taskTarget)).attempts[0]?.engineerId, engineerId);
      assert.equal((yield* Effect.flip(reviewerUi.readMission(taskTarget))).code, "SCOPE_DENIED");
      yield* engUi.commit({ ...handback(taskA, attempt1, 3), target: taskTarget });
      const request = yield* ownerUi.commit({
        ...requestReview(taskA, attempt1, 4),
        target: taskTarget,
        payload: { reviewerId, artifactDigest: receipt1 },
      });
      assert.equal(
        (yield* reviewerUi.readMission(taskTarget)).attempts[0]?.review?.reviewerId,
        reviewerId,
      );
      const decision = decide(taskA, attempt1, 5, request.operationId);
      const record = {
        ...decision,
        target: taskTarget,
        payload: {
          ...decision.payload,
          verdict: "REQUEST_CHANGES",
          findings: [],
          criterionEvidence: [],
        },
      };
      assert.equal((yield* Effect.flip(engUi.commit(record))).code, "ROLE_DENIED");
      yield* reviewerUi.commit(record);
      const fresh = { ...missionTarget, missionId: "mission:r1-public" };
      yield* ownerUi.commit({
        ...command("slp.mission.create", 0, { objective: "New R1 Mission", scope: "fixture" }),
        target: fresh,
      });
      const forged = { ...command("slp.graph.update", 1, legacyGraph), target: fresh };
      assert.equal((yield* Effect.flip(ownerUi.commit(forged))).code, "ROLE_DENIED");
      assert.equal(
        (yield* Effect.flip(ownerUi.commit({ ...forged, protocolVersion: 0 }))).code,
        "VALIDATION_ERROR",
      );
      assert.equal(
        (yield* Effect.flip(engUi.readMission({ ...fresh, taskId: taskA }))).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(
          ownerUi.prepareAssignment({
            ...prepare,
            target: { ...taskTarget, missionId: fresh.missionId },
          }),
        )).code,
        "ROLE_DENIED",
      );
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

const checkManagedAssignment = (stopBeforeClaim: boolean, cut?: "review" | "running" | "pause" | "composition") =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const git = yield* GitVcsDriver.GitVcsDriver;
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
    const sql = yield* SqlClient.SqlClient;
    // The source branch uses the owner's migration directly until integration registers it.
    const [accountMigration] = yield* sql`
      SELECT 1 FROM effect_sql_migrations WHERE migration_id = 123 AND name = 'SlpAccountGrants'
    `;
    if (accountMigration === undefined) yield* migrateAccounts;
    const root = yield* fs.makeTempDirectoryScoped({ prefix: "slp-initial-assignment-" });
    const repository = path.join(yield* fs.realPath(root), "fixture repo");
    yield* fs.makeDirectory(repository);
    const runGit = (cwd: string, args: readonly string[]) =>
      spawner.string(ChildProcess.make("git", args, { cwd }));
    const identity = [
      "-c",
      "user.name=Assignment Fixture",
      "-c",
      "user.email=fixture@example.invalid",
    ];
    yield* runGit(repository, ["init", "-q"]);
    yield* runGit(repository, [...identity, "commit", "--allow-empty", "-qm", "baseline"]);
    const baseCommit = (yield* runGit(repository, ["rev-parse", "HEAD"])).trim();
    const environmentId = "environment:fixture";
    const instanceId = ProviderInstanceId.make("codex-fixture");
    const driver = ProviderDriverKind.make("codex");
    const selection = { instanceId, model: "gpt-fixture" };
    yield* sql`
      INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json, default_model_selection_json, created_at, updated_at)
      VALUES (${scope.projectId}, 'Fixture project', ${repository}, '[]', ${JSON.stringify(selection)}, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')
    `;
    let accountAvailable = false;
    let probes = 0;
    let snapshotTimeOffset = 0;
    let preparationTime = yield* Clock.currentTimeMillis;
    const liveClock = yield* Clock.Clock;
    const preparationClock: Clock.Clock = {
      currentTimeMillisUnsafe: () => preparationTime,
      currentTimeMillis: Effect.sync(() => preparationTime),
      currentTimeNanosUnsafe: () => BigInt(preparationTime) * 1_000_000n,
      currentTimeNanos: Effect.sync(() => BigInt(preparationTime) * 1_000_000n),
      monotonicTimeNanosUnsafe: () => liveClock.monotonicTimeNanosUnsafe(),
      monotonicTimeNanos: liveClock.monotonicTimeNanos,
      sleep: (duration) => liveClock.sleep(duration),
    };
    const instance = {
      instanceId,
      driverKind: driver,
      enabled: true,
      snapshot: {
        get refresh() { return this.getSnapshot; },
        getSnapshot: Effect.sync(() => {
          probes++;
          preparationTime++;
          const checkedAt = new Date(preparationTime + snapshotTimeOffset).toISOString();
          return {
            instanceId,
            driver,
            installed: true,
            enabled: true,
            status: "ready",
            version: "1.0.0-fixture",
            checkedAt,
            slashCommands: [],
            skills: [],
            auth: accountAvailable
              ? { status: "authenticated", workspaceId: "fixture-identity" }
              : { status: "unauthenticated" },
            models: [
              { slug: selection.model, name: "Fixture model", isCustom: false, capabilities: null },
            ],
            usageLimits: {
              checkedAt,
              windows: [{ id: "weekly", kind: "weekly", label: "Fixture", usedPercent: 5 }],
            },
          };
        }),
      },
      orchestrationAdapter: {
        instanceId,
        driver,
        getCapabilities: () => Effect.succeed(CodexProviderCapabilitiesV2),
      },
    } as unknown as ProviderInstance;
    if (cut === "composition") {
      accountAvailable = true;
      let forwards = 0;
      return yield* Effect.scoped(Effect.gen(function* () {
      const services = yield* Layer.build(dispatchLayer.pipe(Layer.provide(Layer.mergeAll(
        ProjectStore.layer, ProjectionStore.layer, Outbox.layer, CommandReceipts.layer,
        Layer.mock(ServerEnvironment)({getEnvironmentId: Effect.succeed(EnvironmentId.make(environmentId))}),
        Layer.mock(ProviderInstanceRegistry)({
          getInstance: (id) => Effect.succeed(id === instanceId ? instance : undefined),
          listInstances: Effect.succeed([instance]),
        }),
        Layer.mock(HostResources)({read: Effect.map(Clock.currentTimeMillis,(sampledAt) => ({
          sampledAt,cpuCount:4,cpuUtilization:0,availableMemoryBytes:2**30,totalMemoryBytes:2**30,
        }))}),
        Layer.mock(WorkflowAgents)({start: () => Effect.sync(() => { forwards++; throw new Error("Engineer started after Stop"); })}),
        Layer.mock(ThreadManagementService)({}), Layer.mock(ThreadLaunchService)({}),
      ))));
      const commands = Context.get(services, SlpCommandUow);
      const worker = Context.get(services, SlpDispatchWorkSource);
      const session = {sessionId:AuthSessionId.make("fixture:operator"),subject:"composition",method:"dpop-access-token" as const,
        proofKeyThumbprint:"composition-proof",scopes:[AuthOrchestrationReadScope,AuthOrchestrationOperateScope]};
      const ui = makeSlpAuthenticatedHandler(session,commands,() => Effect.succeed(true),
        parseSlpProjectEnrollment(JSON.stringify([{projectId:scope.projectId,principalId:slpPrincipalId(session)}])),new Set(),environmentId);
      const roles = makeSlpRoleAuthority(sql);
      const policyScope = {...scope,environmentId,generation:0};
      assert.isTrue(yield* makeSlpAccountGrants(sql).setPolicy({scope:policyScope,revision:1,orderedIds:[instanceId],
        excludedIds:[],allowedModels:[selection.model],maxConcurrent:1},null));
      const prepareMission = (suffix:string) => Effect.gen(function* () {
        const missionId = "mission:composed-" + suffix;
        const mt = {projectId:scope.projectId,missionId,taskId:null,attemptId:null,generation:0};
        const make = yield* ui.commit({...command("slp.mission.create",0,{objective:"Compose the owner",scope:"fixture"}),
          target:mt,operationKey:"create:"+suffix});
        const plan = (yield* ui.readMission(mt)).authority!;
        const leadRole = plan.actors.find((a) => a.role === "Lead")!;
        const engineerRole = plan.actors.find((a) => a.role === "Engineer")!;
        const cred = {threadId:"thread:composed-"+suffix,providerInstanceId:instanceId,providerSessionId:"session:composed-"+suffix};
        yield* roles.planThread(mt,leadRole.actorId,make.operationId,null,cred.threadId,instanceId);
        yield* roles.bindLaunch(cred,"run:composed-"+suffix,plan.promptPins.find((p)=>p.role==="Lead")!.digest,
          "codex.turn/start.additionalContext.application");
        const lead = yield* commands.nativeContext({credential:cred,live:Effect.succeed(true)},mt);
        const spec = graph([task(taskA)]);
        const revision = yield* commands.commit({...command("slp.graph.update",1,spec),operationKey:"graph:"+suffix,target:mt,
          payload:{...spec,missionId,tasks:spec.tasks.map((t)=>({...t,missionId}))}},lead);
        const tt={...mt,taskId:taskA,attemptId:attempt1};
        const assignmentId="assignment:composed-"+suffix;
        const ready=yield* commands.prepareAssignment({target:tt,expectedVersion:revision.version,assignmentId,engineerId:engineerRole.actorId},lead);
        if (ready.state!=="PREPARED") throw new Error("Composition preparation failed: "+JSON.stringify(ready));
        return { mt,tt,ready,assignmentId,engineer:engineerRole.actorId,lead,cred };
      });
      const one=yield* prepareMission("first");
      const assigned=yield* commands.commit({...command("slp.task.assign",2,{assignmentId:one.assignmentId,
        engineerId:one.engineer,workspaceRef:one.ready.workspaceRef}),operationKey:one.ready.operationKey,target:one.tt},one.lead);
      const intent=yield* makeSlpIntentStore(sql,{serverEpoch:"inspection"}).get(assigned.intentIds[0]!);
      const checkout=intent?.input?.launch?.workspace;
      if (checkout?.type!=="existing_worktree") throw new Error("No frozen prepared checkout");
      const dirty=path.join(checkout.worktreePath,"unfinished.txt");
      yield* fs.writeFileString(dirty,"composition bytes");
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
        VALUES('run:composed-first',${one.cred.threadId},1,'codex','completed','now','now','{}')`;
      const gate=yield* Deferred.make<void>();
      const blocked=yield* Effect.forkChild(Deferred.await(gate).pipe(Effect.andThen(worker.claim("test:worker","normal")),
        Effect.flatMap((claimed)=>claimed ? worker.execute(claimed):Effect.void)));
      const stop={...command("slp.mission.stop",3,{reason:"Stop before worker claim"}),target:one.mt};
      const receipt=yield* ui.commit(stop);
      assert.deepEqual(yield* ui.commit(stop),receipt);
      yield* Deferred.succeed(gate,undefined);
      yield* Fiber.join(blocked);
      // The production reconciler is asynchronous. Await its durable terminal transition.
      yield* Effect.gen(function* () {
        const current=yield* ui.readMission(one.mt);
        if (current.mission.status!=="STOPPED") return yield* Effect.fail("still draining");
        assert.equal(current.tasks[0]?.status,"STOPPED");
        assert.isFalse(current.authority!.startPlan.ownsExecution);
      }).pipe(Effect.retry({times:100,schedule:Schedule.spaced("50 millis")}));
      assert.equal(forwards,0);
      assert.equal((yield* makeSlpIntentStore(sql,{serverEpoch:"inspection"}).get(assigned.intentIds[0]!))?.state,"CANCELLED");
      assert.deepEqual(yield* sql`SELECT state FROM slp_resource_reservations WHERE binding_id=${intent!.bindingId}`,[{state:"RELEASED"}]);
      assert.equal(yield* fs.readFileString(dirty),"composition bytes");
      assert.equal((yield* prepareMission("second")).ready.state,"PREPARED");
      }));
    }
    const accounts = yield* makeSlpAccountAuthority(
      sql,
      {
        getInstance: (id) => Effect.succeed(id === instanceId ? instance : undefined),
        listInstances: Effect.succeed([instance]),
        listUnavailable: Effect.succeed([]),
        streamChanges: Stream.empty,
        subscribeChanges: Effect.die("Registry subscription is outside fixture scope"),
      },
      environmentId,
    );
    const bindings = makeSlpRuntimeBindings(sql);
    const gate = yield* makeSlpNativeSendGate(bindings);
    const grants = makeSlpAccountGrants(sql);
    const reservations = makeSlpResourceReservations(
      sql,
      "epoch:initial-assignment",
      gate.withMission,
      accounts.reservationGrant,
    );
    const intents = makeSlpIntentStore(sql, { serverEpoch: "epoch:initial-assignment", bindings });
    let moveProjectDuringDrain = false;
    const runbox = yield* makeSlpRunbox(reservations, gate, {
      ...git,
      statusDetailsLocal: (...args) =>
        git.statusDetailsLocal(...args).pipe(
          Effect.tap(() => moveProjectDuringDrain
            ? sql`UPDATE projection_projects SET workspace_root = 'changed' WHERE project_id = ${scope.projectId}`.pipe(Effect.orDie, Effect.asVoid)
            : Effect.void),
        ),
    }, path.join(root, "runboxes"));
    let allowCapacity = true;
    let loseProvisionResponse = false;
    const prepare = yield* makeSlpAssignmentPreparation(
      accounts.management(reservations, gate),
      reservations,
      {
        ...runbox,
        provision: (owner, leaseId) =>
          runbox
            .provision(owner, leaseId)
            .pipe(
              Effect.flatMap((manifest) =>
                loseProvisionResponse
                  ? Effect.fail(new SlpRunboxError({ reason: "OUTCOME_UNCERTAIN" }))
                  : Effect.succeed(manifest),
              ),
            ),
      },
      git,
      environmentId,
      Effect.map(Clock.currentTimeMillis, (sampledAt) => ({
        sampledAt,
        cpuCount: 4,
        cpuUtilization: 0,
        availableMemoryBytes: 2 ** 30,
        totalMemoryBytes: 2 ** 30,
      })),
      Effect.sync(() => (allowCapacity ? 1024 : 0)),
    );
    const resolve = makeSlpPreparedAssignmentResolver(runbox, grants, environmentId);
    let resolutions = 0;
    const uow = makeSlpCommandUow(
      sql,
      intents,
      bindings,
      gate,
      reservations,
      undefined,
      undefined,
      undefined,
      (input) =>
        Effect.sync(() => {
          resolutions++;
        }).pipe(Effect.andThen(resolve(input))),
      (input, project) =>
        prepare(input, project).pipe(Effect.provideService(Clock.Clock, preparationClock)),
      (intentId) => runbox.reconcileStop(intentId, environmentId).pipe(Effect.orDie, Effect.asVoid),
      undefined,
      cut === "pause" ? {
        execute: () => Effect.die("Pause belongs to its lifecycle owner"),
        read: () => Effect.succeed({ incidents: [{
          incidentId: "incident:pause", generation: 0, taskId: null, reason: "Two turns are busy",
          state: "WAITING_FOR_CAPACITY", evidenceRefs: [], recommendation: null,
        }] }),
      } : undefined,
    );
    const owner = {
      sessionId: AuthSessionId.make("session:assignment"),
      subject: "assignment-fixture",
      method: "dpop-access-token" as const,
      proofKeyThumbprint: "assignment-lead",
      scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
    };
    const stranger = { ...owner, proofKeyThumbprint: "other-lead" };
    const leads = parseSlpProjectEnrollment(
      JSON.stringify(
        [owner, stranger].map((session) => ({
          projectId: scope.projectId,
          principalId: slpPrincipalId(session),
        })),
      ),
    );
    const operator = makeSlpAuthenticatedHandler(
      owner,
      uow,
      () => Effect.succeed(true),
      leads,
      new Set(),
      environmentId,
    );
    const created = yield* operator.commit(
      command("slp.mission.create", 0, {
        objective: "Implement the fixture task",
        scope: "Only change fixture files",
      }),
    );
    const target = { ...scope, taskId: null, attemptId: null, generation: 0 };
    const authority = (yield* operator.readMission(target)).authority!;
    const nativeLead = authority.actors.find((a) => a.role === "Lead")!;
    const engineers = authority.actors.filter((a) => a.role === "Engineer");
    const engineer = { principalId: engineers[0]!.actorId };
    const credential = {
      threadId: "thread:lead",
      providerSessionId: "session:lead",
      providerInstanceId: instanceId,
    };
    const roles = makeSlpRoleAuthority(sql);
    yield* roles.planThread(
      target,
      nativeLead.actorId,
      created.operationId,
      null,
      credential.threadId,
      instanceId,
    );
    // This integration covers the assignment owner. The Lead's native credential and prior enqueue are fixtures.
    yield* roles.bindLaunch(
      credential,
      "run:lead",
      authority.promptPins.find((p) => p.role === "Lead")!.digest,
      "codex.turn/start.additionalContext.application",
    );
    const handler = (caller = owner) => {
      const authenticated = {
        credential:
          caller === owner ? credential : { ...credential, providerSessionId: "session:foreign" },
        live: Effect.succeed(true),
      };
      return {
        commit: (raw: unknown) =>
          Effect.gen(function* () {
            const input = decodeSlpCommand(raw);
            return yield* uow.commit(input, yield* uow.nativeContext(authenticated, input.target));
          }),
        prepareAssignment: (raw: unknown) =>
          Effect.gen(function* () {
            const input = decodeSlpPrepareAssignmentInput(raw);
            return yield* uow.prepareAssignment(
              input,
              yield* uow.nativeContext(authenticated, input.target),
            );
          }),
      };
    };
    const blockedTask = "task:blocked";
    yield* handler().commit(
      command(
        "slp.graph.update",
        1,
        graph([
          task(taskA),
          task(taskB),
          task(blockedTask, [{ taskId: taskA, contractVersion: 1 }]),
        ]),
      ),
    );
    const allocationScope = { ...scope, environmentId, generation: 0 };
    assert.isTrue(
      yield* grants.setPolicy(
        {
          scope: allocationScope,
          revision: 1,
          orderedIds: [instanceId],
          excludedIds: [],
          allowedModels: [selection.model],
          maxConcurrent: 1,
        },
        null,
      ),
    );
    const preparation = (taskId: string) => ({
      target: { ...scope, generation: 0, taskId, attemptId: attempt1 },
      expectedVersion: 2,
      assignmentId: `assignment:${taskId}`,
      engineerId: engineer.principalId,
    });
    const preparationA = preparation(taskA);
    assert.equal(
      (yield* Effect.flip(handler(stranger).prepareAssignment(preparationA))).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(handler().prepareAssignment({ ...preparationA, expectedVersion: 1 })))
        .code,
      "VERSION_CONFLICT",
    );
    assert.equal(
      (yield* Effect.flip(handler().prepareAssignment(preparation("task:unknown")))).code,
      "INVALID_GRAPH",
    );
    assert.equal(
      (yield* Effect.flip(handler().prepareAssignment(preparation(blockedTask)))).code,
      "DEPENDENCY_BLOCKED",
    );
    assert.equal(probes, 0);
    assert.deepEqual(yield* handler().prepareAssignment(preparationA), {
      state: "RETRYABLE",
      reason: "ACCOUNT_UNAVAILABLE",
    });
    accountAvailable = true;
    const resourceUnavailable = { state: "RETRYABLE", reason: "RESOURCE_UNAVAILABLE" } as const;
    const grantRows = sql`SELECT revoked_at IS NOT NULL AS revoked FROM slp_account_grants`;
    const emptyRepository = path.join(root, "empty repo");
    yield* fs.makeDirectory(emptyRepository);
    yield* runGit(emptyRepository, ["init", "-q"]);
    yield* sql`UPDATE projection_projects SET workspace_root = ${emptyRepository} WHERE project_id = ${scope.projectId}`;
    const previousProbes = probes;
    for (let attempt = 0; attempt < 2; attempt++) {
      assert.deepEqual(yield* handler().prepareAssignment(preparationA), resourceUnavailable);
    }
    assert.equal(probes, previousProbes);
    assert.isEmpty(yield* grantRows);
    yield* sql`UPDATE projection_projects SET workspace_root = ${repository} WHERE project_id = ${scope.projectId}`;
    allowCapacity = false;
    snapshotTimeOffset = 1;
    assert.deepEqual(yield* handler().prepareAssignment(preparationA), {
      state: "RETRYABLE",
      reason: "ACCOUNT_UNAVAILABLE",
    });
    snapshotTimeOffset = 0;
    for (let attempt = 0; attempt < 2; attempt++) {
      assert.deepEqual(yield* handler().prepareAssignment(preparationA), resourceUnavailable);
    }
    assert.isEmpty(yield* grantRows);
    assert.isEmpty(yield* sql`SELECT lease_id FROM slp_resource_reservations`);
    assert.isEmpty(yield* sql`SELECT operation_key FROM slp_resource_queue`);
    allowCapacity = true;
    loseProvisionResponse = true;
    const preparationB = preparation(taskB);
    const uncertain = { state: "RETRYABLE", reason: "OUTCOME_UNCERTAIN" } as const;
    assert.deepEqual(yield* handler().prepareAssignment(preparationB), uncertain);
    assert.deepEqual(yield* handler().prepareAssignment(preparationB), uncertain);
    const runboxes = path.join(root, "runboxes");
    const [partial] = yield* fs.readDirectory(runboxes);
    if (!partial) throw new Error("Expected the partial allocation to be retained");
    assert.isTrue(yield* fs.exists(path.join(runboxes, partial, "src")));
    assert.deepEqual(
      yield* sql`SELECT state, binding_id AS binding FROM slp_resource_reservations`,
      [{ state: "RELEASED", binding: null }],
    );
    assert.deepEqual(yield* grantRows, [{ revoked: 1 }]);
    loseProvisionResponse = false;
    const [preparedRef, duplicateRef] = yield* Effect.all(
      [handler().prepareAssignment(preparationA), handler().prepareAssignment(preparationA)],
      { concurrency: 2 },
    );
    if (preparedRef.state !== "PREPARED") throw new Error("Fixture could not prepare a worktree");
    assert.deepEqual(duplicateRef, preparedRef);
    assert.lengthOf(
      yield* sql`SELECT grant_id FROM slp_account_grants WHERE revoked_at IS NULL`,
      1,
    );
    const savedProbes = probes;
    assert.deepEqual(yield* handler().prepareAssignment(preparationA), preparedRef);
    assert.deepEqual(
      yield* handler().prepareAssignment({
        ...preparationA,
        target: { ...preparationA.target, attemptId: attempt2 },
        assignmentId: "assignment:competing",
        engineerId: engineers[1]!.actorId,
      }),
      { state: "RETRYABLE", reason: "RESOURCE_UNAVAILABLE" },
    );
    assert.deepEqual(
      yield* handler().prepareAssignment({
        ...preparationB,
        assignmentId: preparationA.assignmentId,
      }),
      { state: "RETRYABLE", reason: "RESOURCE_UNAVAILABLE" },
    );
    assert.equal(probes, savedProbes);
    const prepared = (yield* runbox.resolveAssignment({
      scope: allocationScope,
      repository,
      workspaceRef: preparedRef.workspaceRef,
      engineerId: engineer.principalId,
      taskId: taskA,
      attemptId: attempt1,
    }))?.manifest;
    if (prepared === undefined) throw new Error("Could not verify the prepared worktree");
    assert.equal(
      (yield* runGit(prepared.paths.workspace, ["rev-parse", "HEAD"])).trim(),
      baseCommit,
    );
    const requested = assign(taskA, attempt1, 2);
    const input = {
      ...requested,
      operationKey: preparedRef.operationKey,
      payload: {
        ...requested.payload,
        engineerId: engineer.principalId,
        workspaceRef: preparedRef.workspaceRef,
      },
    };
    const counts = sql`
      SELECT (SELECT COUNT(*) FROM slp_assignments) AS assignments,
        (SELECT COUNT(*) FROM slp_operations) AS operations,
        (SELECT COUNT(*) FROM slp_runtime_bindings) AS bindings,
        (SELECT COUNT(*) FROM slp_dispatch_intents) AS intents
    `;
    const before = yield* counts;
    let forwarded: SlpAdmissionTarget | undefined;
    const firstPoll = yield* Deferred.make<void>();
    const resumePoll = yield* Deferred.make<void>();
    const released = yield* Deferred.make<void>();
    const reconcileStop = makeSlpStopReconciler(
      {
        ...runbox,
        reconcileStop: (stopId, env) =>
          runbox.reconcileStop(stopId, env).pipe(
            Effect.tap((done) =>
              done
                ? Deferred.succeed(released, undefined).pipe(Effect.asVoid)
                : Deferred.succeed(firstPoll, undefined).pipe(Effect.andThen(Deferred.await(resumePoll))),
            ),
          ),
      },
      environmentId,
      yield* Scope.Scope,
    );
    const source = yield* makeSlpDispatchWorkSource(
      intents,
      gate,
      {
        lookup: () =>
          Effect.succeed(
            forwarded
              ? {
                  kind: "accepted",
                  receiptRef: "native:fixture",
                  runId: RunId.make("run:fixture"),
                }
              : { kind: "absent" },
          ),
        forward: (target) =>
          Effect.sync(() => {
            forwarded = target;
          }),
      },
      reservations,
      { authorize: () => Effect.succeed("intact") },
      reconcileStop,
    );
    assert.equal((yield* Effect.flip(handler(stranger).commit(input))).code, "SCOPE_DENIED");
    assert.equal(
      (yield* Effect.flip(handler().commit({ ...input, expectedVersion: 1 }))).code,
      "VERSION_CONFLICT",
    );
    assert.equal(
      (yield* Effect.flip(
        handler().commit({
          ...input,
          target: { ...input.target, taskId: "task:unknown" },
        }),
      )).code,
      "INVALID_GRAPH",
    );
    for (const invalid of [
      requested,
      { ...input, operationKey: "key:unrelated" },
      { ...input, payload: { ...input.payload, assignmentId: "assignment:unrelated" } },
      { ...input, payload: { ...input.payload, engineerId: "principal:unrelated" } },
      { ...input, target: { ...input.target, attemptId: attempt2 } },
    ]) {
      assert.equal((yield* Effect.flip(handler().commit(invalid))).code, "RESOURCE_UNAVAILABLE");
    }
    yield* runGit(prepared.paths.workspace, [
      ...identity,
      "commit",
      "--allow-empty",
      "-qm",
      "advanced",
    ]);
    const head = (yield* runGit(prepared.paths.workspace, ["rev-parse", "HEAD"])).trim();
    const reviewHead = {
      ...allocationScope,
      repository,
      workspaceRef: preparedRef.workspaceRef,
      assignmentId: preparationA.assignmentId,
      engineerId: engineer.principalId,
      taskId: taskA,
      baseCommit,
      commit: head,
    };
    assert.isTrue(yield* runbox.verifyReviewHead(reviewHead));
    const stagingOwner = {
      ...reviewHead,
      attemptId: attempt1,
      worktree: prepared.paths.workspace,
      branch: prepared.branch,
      ...prepared.handle,
      manifestDigest: prepared.manifestDigest,
    };
    assert.isTrue(yield* runbox.verifyIntegrationWorkspace(stagingOwner));
    for (const changed of [
      { worktree: repository },
      { branch: "foreign" },
      { repository: prepared.paths.workspace },
      { leaseId: "foreign" },
      { fencingToken: prepared.handle.fencingToken + 1 },
      { attemptId: "foreign" },
      { manifestDigest: "foreign" },
    ])
      assert.isFalse(yield* runbox.verifyIntegrationWorkspace({ ...stagingOwner, ...changed }));
    assert.isFalse(yield* runbox.verifyReviewHead({ ...reviewHead, assignmentId: "other" }));
    assert.isFalse(yield* runbox.verifyReviewHead({ ...reviewHead, engineerId: "other" }));
    assert.isFalse(yield* runbox.verifyReviewHead({ ...reviewHead, commit: baseCommit }));
    yield* runGit(prepared.paths.workspace, [...identity, "commit", "--allow-empty", "-qm", "H3"]);
    assert.isFalse(yield* runbox.verifyReviewHead(reviewHead));
    assert.equal((yield* Effect.flip(handler().commit(input))).code, "RESOURCE_UNAVAILABLE");
    yield* runGit(prepared.paths.workspace, ["reset", "--keep", baseCommit]);
    const manifestPath = path.join(prepared.paths.root, "manifest.json");
    const manifest = yield* fs.readFileString(manifestPath);
    yield* fs.writeFileString(manifestPath, "{}");
    assert.equal((yield* Effect.flip(handler().commit(input))).code, "RESOURCE_UNAVAILABLE");
    assert.deepEqual(yield* counts, before);
    assert.isUndefined(yield* source.claim("worker:fixture", "normal"));
    assert.isUndefined(forwarded);
    yield* fs.writeFileString(manifestPath, manifest);
    const receipt = yield* handler().commit(input);
    if (stopBeforeClaim) {
      const startId = receipt.intentIds[0]!;
      assert.equal((yield* intents.get(startId))?.state, "PREPARED");
      const kept = path.join(prepared.paths.workspace, "unfinished.txt");
      yield* fs.writeFileString(kept, "private unfinished work");
      const commandToStop = command("slp.mission.stop", receipt.version, { reason: "Before claim" });
      const stopped = yield* operator.commit(commandToStop);
      assert.deepEqual(yield* operator.commit(commandToStop), stopped);
      assert.isUndefined(yield* source.claim("worker:released-barrier", "normal"));
      assert.isUndefined(forwarded);
      assert.equal((yield* intents.get(startId))?.state, "CANCELLED");
      assert.deepEqual(yield* sql`SELECT state FROM slp_resource_reservations WHERE binding_id IS NOT NULL`, [{ state: "RELEASED" }]);
      const view = yield* operator.readMission(target);
      assert.equal(view.tasks.find((item) => item.taskId === taskA)?.status, "STOPPED");
      assert.equal(view.mission.status, "STOPPING");
      // The prior Lead launch is a fixture. Its terminal projection gates global ownership separately.
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
        VALUES('run:lead',${credential.threadId},1,'codex','completed','now','now','{}')`;
      assert.isTrue(yield* finishSlpMissionDrain(sql, { ...target, generation: stopped.generation }));
      assert.equal((yield* operator.readMission(target)).mission.status, "STOPPED");
      assert.isFalse((yield* operator.readMission(target)).authority!.startPlan.ownsExecution);
      assert.equal(yield* fs.readFileString(kept), "private unfinished work");
      assert.equal(yield* fs.readFileString(manifestPath), manifest);
      return;
    }
    const claim = yield* source.claim("worker:fixture", "normal");
    if (claim === undefined) throw new Error("Assignment did not create a dispatch intent");
    assert.equal(receipt.intentIds[0], claim.intent.intentId);
    yield* source.execute(claim);
    if (cut === "pause") {
      const { threadId, bindingId, messageId } = claim.intent;
      const run = RunId.make("run:fixture");
      yield* roles.bindLaunch({ threadId, providerInstanceId: instanceId, providerSessionId: "mcp:engineer" }, run,
        authority.promptPins.find((p) => p.role === "Engineer")!.digest, "codex.turn/start.additionalContext.application");
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,payload_json)
        VALUES(${run},${threadId},1,'codex','running','now','{}')`;
      yield* sql`INSERT INTO slp_turn_slots VALUES(${scope.projectId},${scope.missionId},0,${engineer.principalId},${threadId},
        ${messageId},${run},'mcp:engineer','provider:engineer',${instanceId},${bindingId},'ENQUEUED',1000)`;
      // 136 belongs to orchestration. This standalone fixture supplies its incident read columns only.
      yield* sql`CREATE TEMP TABLE slp_supervisor_incidents(operation_id TEXT,project_id TEXT,mission_id TEXT,
        generation INTEGER,state TEXT,recommendation_id TEXT)`;
      yield* sql`INSERT INTO slp_supervisor_incidents VALUES('incident:pause',${scope.projectId},${scope.missionId},0,'WAITING_FOR_CAPACITY',NULL)`;
      const payload = { assignmentId: preparationA.assignmentId, runId: run, reason: "Make capacity" };
      const pause = command("slp.worker.pause", receipt.version, payload, taskA, attempt1);
      assert.equal((yield* Effect.flip(operator.commit({ ...pause,target: { ...pause.target, generation: 1 } }))).code, "STALE_GENERATION");
      assert.equal((yield* Effect.flip(operator.commit({ ...pause,payload: { ...payload, runId: "run:foreign" } }))).code, "SCOPE_DENIED");
      const paused = yield* operator.commit(pause);
      assert.deepEqual(yield* operator.commit(pause), paused);
      const work = yield* intents.claim("worker:pause", "normal");
      assert.ok(work);
      assert.equal(work.intent.intentId, paused.intentIds[0]);
      assert.isTrue(yield* intents.canForward(work));
      yield* sql`UPDATE slp_supervisor_incidents SET state='RESOLVED'`;
      assert.isFalse(yield* intents.canForward(work));
      let interrupted = 0;
      const pauseWorker = yield* makeSlpDispatchWorkSource(intents, gate, {
        lookup: (input) => Effect.succeed(interrupted ? {kind:"accepted",receiptRef:"native:pause",runId:run} : {kind:"absent"}),
        forward: (input) => Effect.sync(() => {
          assert.equal(input.threadId, threadId); assert.equal(input.runId, run); interrupted++;
        }),
      }, reservations, { authorize: () => Effect.succeed("intact") });
      yield* pauseWorker.execute(work);
      assert.equal(interrupted, 0);
      assert.equal((yield* intents.get(work.intent.intentId))?.state, "CANCELLED");
      yield* sql`UPDATE slp_supervisor_incidents SET state='WAITING_FOR_CAPACITY'`;
      const second = yield* operator.commit({ ...pause, expectedVersion:paused.version, operationKey:"pause:next" });
      const active = yield* intents.claim("worker:second", "normal");
      assert.ok(active);
      yield* pauseWorker.execute(active);
      assert.equal(interrupted, 1);
      assert.equal((yield* intents.get(second.intentIds[0]!))?.state, "ACCEPTED");
      const view = yield* operator.readMission(target);
      assert.equal(view.runtime?.holders[0]?.runId, run);
      assert.deepEqual(yield* sql`SELECT active,workspace_ref AS workspace FROM slp_assignments`, [{ active:1, workspace:prepared.workspaceRef }]);
      yield* sql`UPDATE orchestration_v2_projection_runs SET status='interrupted',completed_at='now' WHERE run_id=${run}`;
      yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id=${run}`;
      assert.equal((yield* operator.readMission(target)).runtime?.participants.find((p) => p.actorId === engineer.principalId)?.status, "PAUSED");
      const stopped = yield* operator.commit(command("slp.mission.stop",second.version,{reason:"Finish after Pause"}));
      assert.lengthOf(stopped.intentIds,1);
      assert.equal((yield* intents.get(stopped.intentIds[0]!))?.sourceIntentId,claim.intent.intentId);
      return;
    }
    if (cut) {
      const database = path.join(root, "restart.sqlite");
      yield* sql`VACUUM INTO ${database}`;
      const worker = fileURLToPath(new URL("./SlpRestartProcess.testkit.ts", import.meta.url));
      const run = (phase: "write" | "reopen") =>
        Effect.tryPromise(async () => (await promisify(execFile)(process.execPath, [worker, phase, cut, root], {
          cwd: process.cwd(), timeout: 45_000, windowsHide: true,
        })).stdout);
      const original = JSON.parse((yield* run("write")).trim());
      const resumed = JSON.parse((yield* run("reopen")).trim());
      assert.notEqual(original.pid, resumed.pid);
      assert.equal(original.digest, resumed.digest);
      assert.equal(original.workspace, resumed.workspace);
      assert.equal(resumed.action, cut === "review" ? "slp.mission.resume" : "slp.mission.stop");
      assert.equal(resumed.starts, 1);
      return;
    }
    const native = yield* Effect.sync(() => forwarded);
    assert.deepEqual(native?.input?.launch, {
      workspace: {
        type: "existing_worktree",
        worktreePath: prepared.paths.workspace,
        branch: prepared.branch,
      },
      runtimeMode: "approval-required",
      interactionMode: "default",
    });
    assert.equal(native?.input?.model?.model, selection.model);
    assert.match(native?.input?.prompt ?? "", /Implement the fixture task/);
    assert.match(native?.input?.prompt ?? "", /Only change fixture files/);
    assert.match(native?.input?.prompt ?? "", /Task meets the contract/);
    assert.notMatch(native?.input?.prompt ?? "", /Tasks work together/);
    assert.equal(native?.plan?.workspaceBase, baseCommit);
    assert.equal(native?.plan?.effectiveProfileRef, prepared.manifestDigest);
    yield* fs.writeFileString(manifestPath, "{}");
    const savedResolutions = resolutions;
    assert.deepEqual(
      yield* handler().commit({ ...input, commandId: "command:prepared-replay" }),
      receipt,
    );
    assert.equal(resolutions, savedResolutions);
    assert.deepEqual(yield* counts, [{ assignments: 1, operations: 3, bindings: 1, intents: 1 }]);
    assert.equal(
      (yield* Effect.flip(
        handler().prepareAssignment({
          ...preparationA,
          target: { ...preparationA.target, attemptId: attempt2 },
          expectedVersion: 3,
        }),
      )).code,
      "VERSION_CONFLICT",
    );
    yield* operator.commit(command("slp.mission.stop", 3, { reason: "Fixture stopped" }));
    assert.equal(
      (yield* Effect.flip(handler().prepareAssignment(preparationB))).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(
        handler().prepareAssignment({
          ...preparationB,
          expectedVersion: 4,
          target: { ...preparationB.target, generation: 1 },
        }),
      )).code,
      "SCOPE_DENIED",
    );
    assert.equal(probes, savedProbes);
    assert.lengthOf(yield* fs.readDirectory(runboxes), 2);

    const stopClaim = yield* source.claim("worker:fixture", "normal");
    if (stopClaim?.intent.action !== "stop") throw new Error("Expected a scoped Stop");
    const stopId = stopClaim.intent.intentId;
    const threadId = claim.intent.threadId;
    const runId = "run:fixture";
    const completedAt = "2026-01-01T00:01:00Z";
    const terminal = JSON.stringify({
      id: runId, threadId, userMessageId: claim.intent.messageId, status: "interrupted", completedAt,
    });
    yield* sql`
      INSERT INTO orchestration_v2_projection_threads
        (thread_id, project_id, title, default_provider, runtime_mode, interaction_mode, created_at, updated_at, payload_json)
      VALUES (${threadId}, ${scope.projectId}, 'fixture', 'codex', 'approval-required', 'default', 'now', 'now', '{}')
    `;
    yield* sql`
      INSERT INTO orchestration_v2_projection_runs
        (run_id, thread_id, ordinal, provider, status, requested_at, completed_at, payload_json)
      VALUES (${runId}, ${threadId}, 1, 'codex', 'interrupted', 'now', ${completedAt}, ${terminal})
    `;
    // Hold the scheduler after its first miss so the denial checks cannot race the retry.
    yield* sql`UPDATE orchestration_v2_projection_runs SET status = 'running', completed_at = NULL`;
    yield* source.execute(stopClaim);
    yield* Deferred.await(firstPoll).pipe(Effect.timeout("3 seconds"));
    yield* sql`UPDATE orchestration_v2_projection_runs SET status = 'interrupted', completed_at = ${completedAt}`;
    const candidate = reservations.terminalAssignment(stopId, environmentId);
    assert.isDefined(yield* candidate);
    assert.isUndefined(yield* makeSlpResourceReservations(sql, "restarted").terminalAssignment(stopId, environmentId));
    assert.isUndefined(yield* reservations.terminalAssignment(stopId, "other-environment"));
    yield* sql`UPDATE slp_runtime_bindings SET revoked = 0`;
    assert.isUndefined(yield* candidate);
    yield* sql`UPDATE slp_runtime_bindings SET revoked = 1`;
    yield* sql`
      INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,assignment_id,environment_id,thread_id,generation,
        grant_revision,account_use_grant_ref,resource_lease_ref,native_run_id,revoked)
      SELECT 'other', project_id, mission_id, assignment_id, environment_id, 'thread:other', generation,
        grant_revision, account_use_grant_ref, 'lease:other', NULL, 0 FROM slp_runtime_bindings
    `;
    assert.isUndefined(yield* candidate);
    yield* sql`UPDATE slp_runtime_bindings SET account_use_grant_ref = 'grant:other',
      resource_lease_ref = ${prepared.handle.leaseId} WHERE binding_id = 'other'`;
    assert.isUndefined(yield* candidate);
    yield* sql`DELETE FROM slp_runtime_bindings WHERE binding_id = 'other'`;
    yield* sql`UPDATE slp_dispatch_intents SET state = 'UNCERTAIN' WHERE action = 'start'`;
    assert.isUndefined(yield* candidate);
    yield* sql`UPDATE slp_dispatch_intents SET state = 'ACCEPTED' WHERE action = 'start'`;
    yield* sql`UPDATE orchestration_v2_projection_runs SET payload_json = json_set(payload_json, '$.userMessageId', 'wrong')`;
    assert.isUndefined(yield* candidate);
    yield* sql`UPDATE orchestration_v2_projection_runs SET payload_json = ${terminal}`;
    yield* sql`
      INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider, status, requested_at, payload_json)
      VALUES ('run:live', ${threadId}, 2, 'codex', 'running', 'now', '{}')
    `;
    assert.isUndefined(yield* candidate);
    yield* sql`DELETE FROM orchestration_v2_projection_runs WHERE run_id = 'run:live'`;
    // The owner manifest was deliberately damaged above. No grant or lease may be released.
    assert.equal((yield* Effect.exit(runbox.reconcileStop(stopId, environmentId)))._tag, "Failure");
    assert.isDefined(yield* candidate);
    yield* fs.writeFileString(manifestPath, manifest);
    const recoveredRunbox = yield* makeSlpRunbox(reservations, gate, git, path.join(root, "runboxes"));
    const oldOwner = {
      scope: allocationScope, repository,
      authority: { principal: engineer.principalId, hostEpoch: prepared.handle.hostEpoch, jobGeneration: 0, authorityRevision: 1 },
    };
    assert.isFalse(yield* recoveredRunbox.rehydrateAssignment(oldOwner, prepared.handle.leaseId, "workspace:foreign"));
    assert.isTrue(yield* recoveredRunbox.rehydrateAssignment(oldOwner, prepared.handle.leaseId, prepared.workspaceRef));
    assert.equal((yield* recoveredRunbox.inspect(oldOwner, prepared.handle.leaseId)).manifest?.manifestDigest,
      prepared.manifestDigest);
    moveProjectDuringDrain = true;
    assert.equal((yield* Effect.exit(runbox.reconcileStop(stopId, environmentId)))._tag, "Failure");
    moveProjectDuringDrain = false;
    assert.deepEqual(yield* sql`SELECT workspace_root FROM projection_projects WHERE project_id = ${scope.projectId}`, [{ workspace_root: "changed" }]);
    assert.lengthOf(yield* sql`SELECT grant_id FROM slp_account_grants WHERE revoked_at IS NULL`, 1);
    yield* sql`UPDATE projection_projects SET workspace_root = ${repository} WHERE project_id = ${scope.projectId}`;
    yield* fs.writeFileString(path.join(prepared.paths.artifacts, "retained"), "result");
    assert.deepEqual(yield* sql`SELECT state FROM slp_resource_reservations WHERE binding_id IS NOT NULL`, [{ state: "DRAINING" }]);
    yield* Deferred.succeed(resumePoll, undefined);
    yield* Deferred.await(released).pipe(Effect.timeout("15 seconds"));
    assert.deepEqual(yield* sql`SELECT state FROM slp_resource_reservations WHERE binding_id IS NOT NULL`, [{ state: "RELEASED" }]);
    assert.isEmpty(yield* sql`SELECT grant_id FROM slp_account_grants WHERE revoked_at IS NULL`);
    assert.equal(yield* fs.readFileString(path.join(prepared.paths.artifacts, "retained")), "result");
    assert.isFalse(yield* runbox.reconcileStop(stopId, environmentId));
  }).pipe(
    Effect.provide(
      Layer.mergeAll(GitVcsDriver.layer, Sqlite.layerMemory).pipe(
        Layer.provideMerge(ServerConfig.layerTest(process.cwd(), { prefix: "slp-assignment-config-" })),
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      ),
    ),
  );

it.live("prepares and assigns a real WORKTREE through authenticated SLP commands", () =>
  checkManagedAssignment(false));

it.live("drains a bound PREPARED Engineer when the operator stops before the worker claim", () =>
  checkManagedAssignment(true));

for (const cut of ["review", "running"] as const) {
  it.live(`reopens a real SQLite owner in a second process at the ${cut} cutpoint`, () =>
    checkManagedAssignment(false, cut));
}
it.live("pauses just the current Engineer turn and preserves ordinary Mission Stop", () =>
  checkManagedAssignment(false, "pause"));
it.live("drains a PREPARED Engineer in the production dispatch composition before the next Mission prepares", () =>
  checkManagedAssignment(false, "composition"));
