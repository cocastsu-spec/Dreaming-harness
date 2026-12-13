import { assert, it } from "@effect/vitest";
import {
  AuthAdministrativeClientScopes,
  AuthSessionId,
  ThreadId,
  type SlpRoleCommand,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as TestClock from "effect/testing/TestClock";
import { SqlClient } from "effect/sql/SqlClient";

import * as Sqlite from "../persistence/Sqlite.ts";
import { makeSlpAuthenticatedHandler } from "./SlpAuthenticatedHandler.ts";
import { makeSlpNativeSendGate, makeSlpThreadRetention } from "./integrations/SlpNativeSendGate.ts";
import { makeSlpRoleDispatch } from "./integrations/SlpRoleDispatch.ts";
import { makeSlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpAccountGrants } from "./persistence/SlpAccountGrants.ts";
import { makeSlpMissionCommunication, slpCommunicationError } from "./persistence/SlpMissionCommunication.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRoleAuthority, slpInstructionDigest } from "./persistence/SlpRoleAuthority.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";
import { makeSlpSupervisorRules } from "./persistence/SlpSupervisorRules.ts";

const projectId = "project:orchestration";
const target = {
  projectId,
  missionId: "mission:one",
  generation: 0,
  taskId: null,
  attemptId: null,
};
const envelope = (key: string, version: number) => ({
  schemaVersion: 1 as const,
  commandId: "command:" + key,
  correlationId: "correlation:" + key,
  operationKey: key,
  expectedVersion: version,
});
const create = (missionId: string) => ({
  ...envelope("create-" + missionId, 0),
  action: "slp.mission.create",
  target: { ...target, missionId },
  payload: {
    objective: "Implement the two independent functions named by the operator.",
    scope: "Use the selected project.",
  },
});

const setup = Effect.gen(function* () {
  yield* TestClock.setTime(1_000);
  const sql = yield* SqlClient;
  yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,default_model_selection_json,scripts_json,created_at,updated_at)
    VALUES(${projectId},'Fixture','/fixture','{"instanceId":"codex","model":"fixture"}','[]','now','now')`;
  const bindings = makeSlpRuntimeBindings(sql);
  const grants = makeSlpAccountGrants(sql);
  const policy = {
    scope: { projectId, environmentId: "env" },
    revision: 1,
    orderedIds: ["codex"],
    excludedIds: [],
    allowedModels: ["fixture"],
    maxConcurrent: 2,
  };
  assert.isTrue(yield* grants.setPolicy(policy, null));
  const gate = yield* makeSlpNativeSendGate(bindings, () => Effect.succeed(true));
  const intents = makeSlpIntentStore(sql, { serverEpoch: "test-epoch", bindings });
  const reservations = makeSlpResourceReservations(sql, "test-epoch", gate.withMission);
  const roles = makeSlpRoleAuthority(sql);
  const communication = makeSlpMissionCommunication(sql);
  const uow = makeSlpCommandUow(
    sql,
    intents,
    bindings,
    gate,
    reservations,
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    { ...communication },
  );
  const ui = makeSlpAuthenticatedHandler(
    {
      sessionId: AuthSessionId.make("session:owner"),
      subject: "administrative-bootstrap",
      method: "browser-session-cookie",
      scopes: AuthAdministrativeClientScopes,
    },
    uow,
    () => Effect.succeed(true),
    new Set(),
    new Set(),
    "env",
  );
  const started = yield* ui.commit(create(target.missionId));
  const view = yield* ui.readMission(target);
  const actor = (role: string, ordinal = 1) =>
    view.authority!.actors.find((a) => a.role === role && a.ordinal === ordinal)!.actorId;
  const receipt = (
    key: string,
    version: number,
    recipientId: string,
    text: string,
  ): SlpRoleCommand => ({
    ...envelope(key, version),
    action: "slp.message.send",
    target,
    payload: { recipientId, text },
  });
  let prepares = 0;
  let occupied = false;
  const dispatch = makeSlpRoleDispatch(
    sql,
    intents,
    communication,
    {
      environmentId: "env",
      selectProfile: () => Effect.succeed("codex"),
      withMission: gate.withMission,
      reconcile: () => Effect.succeed([]),
      slots: () =>
        Effect.succeed(
          occupied
            ? [
                { actorId: "a", threadId: "occupied:a" },
                { actorId: "b", threadId: "occupied:b" },
              ]
            : [],
        ),
      prepare: () =>
        Effect.sync(() => {
          prepares++;
          return { state: "RETRYABLE" as const, reason: "ACCOUNT_UNAVAILABLE" };
        }),
      retire: () => Effect.succeed(false),
      bindPermit: (intent, owner) =>
        typeof owner === "string" ? bindings.plan(intent, owner) : Effect.succeed(false),
      bindLease: () => Effect.succeed(false),
    },
    Effect.void,
    { noProgressMs: 100, waitSlotMs: 60, retryMs: 75 },
  );
  return {
    sql,
    gate,
    roles,
    bindings,
    intents,
    grants,
    uow,
    ui,
    actor,
    receipt,
    dispatch,
    communication,
    started,
    prepares: () => prepares,
    setFull: () => {
      occupied = true;
    },
  };
});

it.effect(
  "queues the real create operation and claims one execution owner before any resource preparation",
  () =>
    Effect.gen(function* () {
      const f = yield* setup;
      const [work] = yield* f.sql<{
        id: string;
      }>`SELECT operation_id AS id FROM slp_role_work WHERE kind='lead'`;
      assert.equal(work?.id, f.started.operationId);
      yield* f.ui.commit(create("mission:two"));
      yield* f.dispatch.step();
      const one = yield* f.ui.readMission(target);
      const two = yield* f.ui.readMission({ ...target, missionId: "mission:two" });
      assert.isTrue(one.authority!.startPlan.ownsExecution);
      assert.isFalse(two.authority!.startPlan.ownsExecution);
      assert.equal(f.prepares(), 1);
      assert.equal(
        one.runtime!.participants.find((p) => p.actorId === f.actor("Lead"))?.waitingReason,
        "ACCOUNT_UNAVAILABLE",
      );
      yield* f.ui.commit(create(target.missionId));
      yield* f.dispatch.step();
      assert.equal(f.prepares(), 1);
      assert.isEmpty(yield* f.sql`SELECT * FROM slp_dispatch_intents`);
      assert.isEmpty(yield* f.sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "persists and deduplicates a scoped inbox send without waiting for a recipient or a model slot",
  () =>
    Effect.gen(function* () {
      const f = yield* setup;
      const engineer = f.actor("Engineer");
      const send = f.receipt("peer", 1, engineer, "Use the exact UTF-8 marker 東京.");
      const first = yield* f.ui.commit(send);
      assert.deepEqual(yield* f.ui.commit(send), first);
      const forged = yield* Effect.flip(
        f.ui.commit(f.receipt("foreign", 2, "foreign:actor", "message")),
      );
      assert.equal(forged.code, "SCOPE_DENIED");
      assert.equal(
        (yield* Effect.flip(
          f.ui.commit({ ...send, payload: { recipientId: engineer, text: "different" } }),
        )).code,
        "IDEMPOTENCY_CONFLICT",
      );
      const view = yield* f.ui.readMission(target);
      assert.equal(view.messages!.length, 1);
      const [message] = view.messages!;
      assert.equal(message!.messageId, first.operationId);
      assert.equal(message!.senderId, first.actor!.actorId);
      assert.equal(message!.text, "Use the exact UTF-8 marker 東京.");
      assert.equal(message!.state, "SENT");
      assert.isNull(message!.deliveryReceipt);
      assert.lengthOf(yield* f.sql`SELECT * FROM slp_role_work WHERE kind='message'`, 1);
      assert.isEmpty(yield* f.sql`SELECT * FROM slp_message_permits`);
      const stale = {
        ...f.receipt("stale", 2, engineer, "message"),
        target: { ...target, generation: 1 },
      };
      assert.equal((yield* Effect.flip(f.ui.commit(stale))).code, "STALE_GENERATION");
      assert.isEmpty(yield* f.sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "selects an eligible profile outside the transaction and rolls back the Lead permit if its lease binding fails",
  () =>
    Effect.gen(function* () {
      const f = yield* setup;
      const actorId = f.actor("Lead");
      const defaultModel = JSON.stringify({ instanceId: "different-default", model: "fixture" });
      yield* f.sql`UPDATE projection_projects SET default_model_selection_json=${defaultModel} WHERE project_id=${projectId}`;
      const accountIdentity = slpInstructionDigest("fixture account identity");
      const selection = {
        instanceId: "codex",
        model: "fixture",
        runtimeMode: "approval-required" as const,
        interactionMode: "default" as const,
      };
      assert.isTrue(
        yield* f.grants.issue({
          ...target,
          environmentId: "env",
          principal: actorId,
          grantId: "grant:lead",
          accountId: "codex",
          identityRef: accountIdentity,
          policyRevision: 1,
          expiresAt: 100_000,
          driver: "codex",
          requested: selection,
          effective: selection,
        }),
      );
      let leaseReady = false;
      let startPlans = 0;
      let changeDefaultDuringSelection = true;
      const dispatch = makeSlpRoleDispatch(
        f.sql,
        f.intents,
        f.communication,
        {
          environmentId: "env",
          withMission: f.gate.withMission,
          selectProfile: (scope, model) =>
            Effect.gen(function* () {
              assert.equal(scope.roleActorId, actorId);
              assert.equal(model, defaultModel);
              assert.isTrue(Option.isNone(yield* Effect.serviceOption(f.sql.transactionService)));
              if (changeDefaultDuringSelection) {
                changeDefaultDuringSelection = false;
                yield* f.sql`UPDATE projection_projects SET default_model_selection_json=NULL WHERE project_id=${projectId}`;
              }
              return "codex";
            }).pipe(Effect.orDie),
          reconcile: () => Effect.succeed([]),
          slots: () => Effect.succeed([]),
          prepare: ({ roleActorId, plannedOperationId, target: logical }) =>
            Effect.gen(function* () {
              assert.equal(roleActorId, actorId);
              assert.equal(plannedOperationId, f.started.operationId);
              assert.isNull(logical.taskId);
              assert.isNull(logical.attemptId);
              assert.isTrue((yield* f.ui.readMission(target)).authority!.startPlan.ownsExecution);
              startPlans++;
              return {
                state: "PREPARED" as const,
                lease: {
                  id: "lease:lead",
                  request: {
                    accountGrantRef: {
                      accountId: accountIdentity,
                      grantId: "grant:lead",
                      policyRevision: 1,
                      permissionGeneration: 0,
                    },
                    requirements: { profile: "WORKTREE" },
                  },
                },
                manifest: {
                  workspaceRef: "fixture:lead-worktree",
                  baseCommit: "b".repeat(40),
                  branch: "fixture-lead",
                  manifestDigest: "manifest:lead",
                  paths: { workspace: "/fixture/lead", artifacts: "/fixture/outputs" },
                },
              };
            }),
          retire: () => Effect.succeed(false),
          // Runtime fixture implements the 135 role-only binding boundary. SLP commits the intent on the actual owner store.
          bindPermit: (intent, owner) =>
            Effect.gen(function* () {
              if (typeof owner === "string" || owner.roleActorId !== actorId || !intent.messageId)
                return false;
              yield* f.sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,role_actor_id,environment_id,thread_id,
          generation,grant_revision,account_use_grant_ref,resource_lease_ref)
          VALUES(${intent.bindingId},${projectId},${target.missionId},${actorId},'env',${intent.threadId},0,1,'grant:lead','lease:lead')`;
              yield* f.sql`INSERT INTO slp_message_permits(thread_id,message_id,intent_id,binding_id) VALUES(${intent.threadId},${intent.messageId},${intent.intentId},${intent.bindingId})`;
              return true;
            }),
          bindLease: () => Effect.succeed(leaseReady),
        },
        Effect.void,
        { noProgressMs: 100, waitSlotMs: 60, retryMs: 75 },
      );
      yield* dispatch.step();
      assert.equal(startPlans, 0);
      assert.isFalse((yield* f.ui.readMission(target)).authority!.startPlan.ownsExecution);
      yield* f.sql`UPDATE projection_projects SET default_model_selection_json=${defaultModel} WHERE project_id=${projectId}`;
      yield* TestClock.setTime(1_075);
      yield* dispatch.step();
      assert.isEmpty(
        yield* f.sql`SELECT binding_id FROM slp_runtime_bindings WHERE role_actor_id=${actorId}`,
      );
      assert.isEmpty(yield* f.sql`SELECT * FROM slp_message_permits`);
      assert.isEmpty(yield* f.sql`SELECT intent_id FROM slp_dispatch_intents`);
      leaseReady = true;
      yield* TestClock.setTime(1_150);
      const worker = dispatch.schedule({
        claim: f.intents.claim,
        nextClaimableAt: f.intents.nextClaimableAt(),
      });
      assert.isUndefined(yield* worker.claim("worker:recovery", "recovery"));
      assert.isTrue(Option.isSome(yield* worker.nextClaimableAt));
      const claimed = yield* worker.claim("worker:1", "normal");
      assert.equal(claimed?.intent.operationId, f.started.operationId);
      const [work] = yield* f.sql<{
        id: string;
      }>`SELECT intent_id AS id FROM slp_role_work WHERE operation_id=${f.started.operationId}`;
      const intent = yield* f.intents.get(work!.id);
      const retain = yield* makeSlpThreadRetention;
      const threads = new Set([ThreadId.make(intent!.threadId)]);
      assert.isTrue(yield* retain(threads));
      assert.isFalse(yield* retain(new Set([ThreadId.make("foreign-thread")])));
      assert.isTrue(yield* f.intents.canForward(claimed!));
      assert.equal(intent?.action, "start");
      const instructions = JSON.parse(intent!.input!.prompt).nextAction;
      assert.include(instructions, "Inspect the repository");
      assert.notInclude(instructions, "feature.test.mjs");
      assert.deepEqual(JSON.parse(intent!.input!.prompt).readTarget, {
        projectId,
        missionId: target.missionId,
        taskId: null,
      });
      assert.equal(
        JSON.parse(intent!.input!.prompt).objective,
        create(target.missionId).payload.objective,
      );
      assert.deepEqual(intent!.input!.launch?.workspace, {
        type: "existing_worktree",
        branch: "fixture-lead",
        worktreePath: "/fixture/lead",
      });
      assert.deepEqual(intent!.input!.model, { instanceId: "codex", model: "fixture" });
      assert.lengthOf(yield* f.sql`SELECT * FROM slp_message_permits`, 1);
      assert.isEmpty(yield* f.sql`SELECT assignment_id FROM slp_assignments`);
      yield* dispatch.step();
      assert.equal(startPlans, 2);
      assert.lengthOf(yield* f.sql`SELECT intent_id FROM slp_dispatch_intents`, 1);
      yield* f.sql`UPDATE slp_role_actors SET revoked=1 WHERE actor_id=${actorId}`;
      assert.isFalse(yield* retain(threads));
      assert.isFalse(yield* f.intents.canForward(claimed!));
      assert.isEmpty(yield* f.sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect("routes a fresh staging task to its producer and requires its own initial dispatch", () =>
  Effect.gen(function* () {
    const f = yield* setup;
    yield* f.dispatch.step();
    const leadThread = (yield* f.ui.readMission(target)).authority!.actors.find(
      (a) => a.role === "Lead",
    )!.threadId!;
    const credential = {
      threadId: leadThread,
      providerInstanceId: "codex",
      providerSessionId: "mcp:stage-lead",
    };
    const pin = yield* f.roles.instruction(leadThread);
    yield* f.roles.bindLaunch(
      credential,
      "run:lead",
      pin!.digest,
      "codex.turn/start.additionalContext.application",
    );
    const actor = yield* f.uow.nativeContext({ credential, live: Effect.succeed(true) }, target);
    const stage = { ...target, taskId: "integration", attemptId: "attempt:integration" };
    const input: SlpRoleCommand = {
      ...envelope("integrate", 1),
      target: stage,
      action: "slp.integration.assign",
      payload: {
        engineerId: f.actor("Engineer"),
        criteriaIds: ["cross-component"],
        acceptedHeads: [],
      },
    };
    let calls = 0;
    const subject = makeSlpMissionCommunication(f.sql, {
      assignInTransaction: (_command, _actor, op) =>
        Effect.gen(function* () {
          calls++;
          assert.equal(op, "op:stage");
          assert.equal(_actor.principalId, actor.principalId);
          assert.isTrue(Option.isSome(yield* Effect.serviceOption(f.sql.transactionService)));
          yield* f.sql`INSERT INTO slp_tasks VALUES(${projectId},${stage.missionId},${stage.taskId},${stage.attemptId},'ASSIGNED')`;
          return ["unrelated:dispatch"];
        }).pipe(Effect.mapError(slpCommunicationError)),
      completionResult: () =>
        Effect.succeed({
          taskId: stage.taskId,
          attemptId: stage.attemptId,
          commit: "b".repeat(40),
          branch: "staging",
          baseCommit: "a".repeat(40),
          artifactDigest: slpInstructionDigest("candidate"),
          runInstructions: "node demo.js",
          acceptedHeads: [],
        }),
    });
    const outside = yield* Effect.flip(subject.execute(input, actor, "op:stage"));
    assert.equal(outside.code, "TRANSACTION_SCOPE");
    const incomplete = yield* Effect.flip(
      f.sql.withTransaction(subject.execute(input, actor, "op:stage")),
    );
    assert.equal(calls, 1);
    assert.isTrue("code" in incomplete && incomplete.code === "PROOF_REQUIRED");
    assert.isEmpty(yield* f.sql`SELECT 1 FROM slp_tasks WHERE task_id=${stage.taskId}`);
    assert.equal(
      (yield* subject.completionResult!(stage, "op:completion")).runInstructions,
      "node demo.js",
    );
  }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "prepares the assigned Reviewer at the requested commit with a distinct workspace and outputs",
  () =>
    Effect.gen(function* () {
      const f = yield* setup;
      yield* f.dispatch.step();
      const task = { ...target, taskId: "task:review", attemptId: "attempt:review" };
      const reviewer = f.actor("Reviewer"),
        author = f.actor("Engineer"),
        commit = "b".repeat(40),
        artifactDigest = slpInstructionDigest("artifact");
      const operationId = "op:review",
        assignment = "assignment:author",
        sourceWorkspace = "workspace:author";
      const request = {
        ...envelope("review", 3),
        action: "slp.review.request" as const,
        target: task,
        payload: { reviewerId: reviewer, artifactDigest },
      };
      const handback = { commit, artifactDigest, handbackId: "op:handback" };
      const pinned = {
        reviewId: operationId,
        reviewerId: reviewer,
        reviewedCommit: commit,
        artifactDigest,
        criterionVersion: 1,
        dependencies: [],
      };
      // Scoped, accepted UoW state at the review-request boundary. The review queue and dispatch are real.
      yield* f.sql.withTransaction(
        Effect.gen(function* () {
          yield* f.sql`INSERT INTO slp_operations(operation_id,project_id,mission_id,stable_owner_id,action,operation_key,business_payload_hash,receipt_json)
      VALUES(${operationId},${projectId},${task.missionId},${f.actor("Lead")},'slp.review.request','review','fixture','{}')`;
          yield* f.sql`INSERT INTO slp_mission_graphs VALUES(${projectId},${task.missionId},1,${f.started.operationId},'{}')`;
          yield* f.sql`INSERT INTO slp_tasks VALUES(${projectId},${task.missionId},${task.taskId},${task.attemptId},'REVIEWING')`;
          yield* f.sql`INSERT INTO slp_attempts VALUES(${projectId},${task.missionId},${task.taskId},${task.attemptId})`;
          yield* f.sql`INSERT INTO slp_assignments VALUES(${assignment},${projectId},${task.missionId},${task.taskId},${task.attemptId},${author},${sourceWorkspace},0,1)`;
          yield* f.sql`INSERT INTO slp_mission_review_attempts(project_id,mission_id,task_id,attempt_id,graph_version,base_commit,contract_version,criterion_version,
      assignment_id,engineer_id,workspace_ref,dependencies_json,handback_json,review_id,reviewer_id,review_request_json)
      VALUES(${projectId},${task.missionId},${task.taskId},${task.attemptId},1,${"a".repeat(40)},1,1,
        ${assignment},${author},${sourceWorkspace},'[]',${JSON.stringify(handback)},${operationId},${reviewer},${JSON.stringify(pinned)})`;
          yield* f.communication.afterOperation(request, operationId);
        }),
      );
      const identity = slpInstructionDigest("reviewer account");
      const model = {
        instanceId: "codex",
        model: "fixture",
        runtimeMode: "approval-required" as const,
        interactionMode: "default" as const,
      };
      assert.isTrue(
        yield* f.grants.issue({
          ...target,
          environmentId: "env",
          principal: reviewer,
          grantId: "grant:review",
          accountId: "codex",
          identityRef: identity,
          policyRevision: 1,
          expiresAt: 100_000,
          driver: "codex",
          requested: model,
          effective: model,
        }),
      );
      let workspace = sourceWorkspace;
      const dispatch = makeSlpRoleDispatch(
        f.sql,
        f.intents,
        f.communication,
        {
          environmentId: "env",
          withMission: f.gate.withMission,
          selectProfile: () => Effect.succeed("codex"),
          reconcile: () => Effect.succeed([]),
          slots: () => Effect.succeed([]),
          prepare: (input) =>
            Effect.sync(() => {
              assert.equal(input.roleActorId, reviewer);
              assert.deepEqual(input.target, task);
              assert.equal(input.plannedOperationId, operationId);
              assert.equal(input.baseCommit, commit);
              return {
                state: "PREPARED" as const,
                lease: {
                  id: "lease:review",
                  request: {
                    accountGrantRef: {
                      accountId: identity,
                      grantId: "grant:review",
                      policyRevision: 1,
                      permissionGeneration: 0,
                    },
                    requirements: { profile: "WORKTREE" },
                  },
                },
                manifest: {
                  workspaceRef: workspace,
                  baseCommit: commit,
                  branch: "review",
                  manifestDigest: "manifest:review",
                  paths: { workspace: "/review/candidate", artifacts: "/review/checks" },
                },
              };
            }),
          retire: () => Effect.succeed(false),
          bindLease: () => Effect.succeed(true),
          bindPermit: (intent, owner) =>
            Effect.gen(function* () {
              if (typeof owner === "string" || owner.roleActorId !== reviewer || !intent.messageId)
                return false;
              yield* f.sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,role_actor_id,environment_id,thread_id,generation,grant_revision,
        account_use_grant_ref,resource_lease_ref) VALUES(${intent.bindingId},${projectId},${task.missionId},${reviewer},'env',${intent.threadId},0,1,'grant:review','lease:review')`;
              yield* f.sql`INSERT INTO slp_message_permits(thread_id,message_id,intent_id,binding_id) VALUES(${intent.threadId},${intent.messageId},${intent.intentId},${intent.bindingId})`;
              return true;
            }),
        },
        Effect.void,
        { noProgressMs: 100, waitSlotMs: 60, retryMs: 75 },
      );
      yield* dispatch.step();
      assert.isEmpty(
        yield* f.sql`SELECT 1 FROM slp_dispatch_intents WHERE operation_id=${operationId}`,
      );
      workspace = "workspace:reviewer";
      yield* TestClock.setTime(1_075);
      // The Lead's previously deferred preparation may also become eligible; isolate this fixture's fake provider to the Reviewer.
      yield* f.sql`UPDATE slp_role_work SET due_at=100000 WHERE kind='lead'`;
      yield* dispatch.step();
      const [row] = yield* f.sql<{
        id: string;
      }>`SELECT intent_id AS id FROM slp_role_work WHERE operation_id=${operationId}`;
      const intent = yield* f.intents.get(row!.id);
      assert.equal(intent?.input?.launch?.workspace?.type, "existing_worktree");
      const input = JSON.parse(intent!.input!.prompt);
      assert.equal(input.checkout.workspaceRef, workspace);
      assert.equal(input.checkout.baseCommit, commit);
      assert.equal(input.checkout.cwd, "/review/candidate");
      assert.equal(input.outputsPath, "/review/checks");
      assert.deepEqual(input.reviewRequest, pinned);
      assert.deepEqual(input.handback, handback);
      assert.isEmpty(yield* f.sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect("wakes an idle recipient on release and proves the exact dispatched peer message", () =>
  Effect.gen(function* () {
    const f = yield* setup;
    yield* f.dispatch.step();
    const engineer = f.actor("Engineer");
    const task = { ...target, taskId: "task:peer", attemptId: "attempt:peer" };
    const thread = "thread:peer";
    const credential = {
      threadId: thread,
      providerInstanceId: "codex",
      providerSessionId: "peer:mcp",
    };
    // Local projection fixture for an Engineer's existing native assignment; the new peer delivery goes through the producer.
    yield* f.sql`INSERT INTO slp_tasks VALUES(${projectId},${target.missionId},${task.taskId},${task.attemptId},'ASSIGNED')`;
    yield* f.sql`INSERT INTO slp_attempts VALUES(${projectId},${target.missionId},${task.taskId},${task.attemptId})`;
    yield* f.sql`INSERT INTO slp_assignments VALUES('assignment:peer',${projectId},${target.missionId},${task.taskId},${task.attemptId},${engineer},'workspace:peer',0,1)`;
    yield* f.roles.planThread(
      task,
      engineer,
      f.started.operationId,
      "assignment:peer",
      thread,
      "codex",
    );
    const pin = yield* f.roles.instruction(thread);
    yield* f.roles.bindLaunch(
      credential,
      "run:prior",
      pin!.digest,
      "codex.turn/start.additionalContext.application",
    );
    const plan = {
      bindingId: "binding:peer",
      environmentId: "env",
      grantRevision: 1,
      accountUseGrantRef: "grant:peer",
      resourceLeaseRef: "lease:peer",
      requestedProfileRef: "WORKTREE",
      effectiveProfileRef: "manifest:peer",
      workspaceBase: "b".repeat(40),
    };
    const packet = JSON.stringify({
      input: { model: { instanceId: "codex", model: "fixture" } },
      plan,
      environmentId: "env",
    });
    yield* f.sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,assignment_id,environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
      VALUES(${plan.bindingId},${projectId},${target.missionId},'assignment:peer','env',${thread},0,1,${plan.accountUseGrantRef},${plan.resourceLeaseRef})`;
    yield* f.sql`INSERT INTO slp_dispatch_intents(intent_id,operation_id,binding_id,project_id,mission_id,generation,action,state,thread_id,command_id,message_id,frozen_json,forward_payload_digest,available_at,native_receipt_ref,native_run_id)
      VALUES('intent:prior',${f.started.operationId},${plan.bindingId},${projectId},${target.missionId},0,'start','ACCEPTED',${thread},'cmd:prior','msg:prior',${packet},${slpInstructionDigest(packet)},'now','cmd:prior','run:prior')`;
    yield* f.sql`INSERT INTO slp_message_permits VALUES(${thread},'msg:prior','intent:prior',${plan.bindingId},'ENQUEUED')`;
    yield* f.sql`INSERT INTO slp_turn_slots VALUES(${projectId},${target.missionId},0,${engineer},${thread},'msg:prior','run:prior','peer:mcp','peer:provider','codex',${plan.bindingId},'ENQUEUED',1000)`;
    yield* f.sql`INSERT INTO orchestration_v2_projection_threads(thread_id,project_id,title,default_provider,runtime_mode,interaction_mode,active_provider_thread_id,created_at,updated_at,payload_json,provider_instance_id)
      VALUES(${thread},${projectId},'Peer','codex','approval-required','default','pt:peer','now','now','{}','codex')`;
    yield* f.sql`INSERT INTO orchestration_v2_projection_provider_threads(provider_thread_id,thread_id,provider,provider_session_id,status,updated_at,payload_json,provider_instance_id)
      VALUES('pt:peer',${thread},'codex','peer:provider','idle','now','{"nativeThreadRef":{"strength":"strong","nativeId":"native:peer"}}','codex')`;
    yield* f.sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,provider_instance_id,provider_thread_id,status,requested_at,completed_at,payload_json)
      VALUES('run:prior',${thread},1,'codex','codex','pt:peer','completed','now','now','{"userMessageId":"msg:prior"}')`;

    const leadThread = (yield* f.ui.readMission(target)).authority!.actors.find(
      (a) => a.role === "Lead",
    )!.threadId!;
    const leadCredential = {
      threadId: leadThread,
      providerInstanceId: "codex",
      providerSessionId: "lead:mcp",
    };
    const leadPin = yield* f.roles.instruction(leadThread);
    yield* f.roles.bindLaunch(
      leadCredential,
      "run:lead",
      leadPin!.digest,
      "codex.turn/start.additionalContext.application",
    );
    const lead = yield* f.uow.nativeContext(
      { credential: leadCredential, live: Effect.succeed(true) },
      target,
    );
    const send = f.receipt("native-peer", 1, engineer, "Keep the unsorted input unchanged: 東京.");
    const receipt = yield* f.uow.commit(send, lead);
    assert.equal(receipt.actor?.actorId, f.actor("Lead"));
    assert.deepEqual(yield* f.uow.commit(send, lead), receipt);
    yield* f.dispatch.step();
    const queued = () =>
      f.sql<{
        id: string | null;
        due: number;
      }>`SELECT intent_id AS id,due_at AS due FROM slp_role_work WHERE operation_id=${receipt.operationId}`;
    assert.isNull((yield* queued())[0]!.id);
    yield* f.dispatch.onSlotsReleased(target, [{ runId: "run:prior" }]);
    assert.isAbove((yield* queued())[0]!.due, 1000);
    yield* f.sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id='run:prior'`;
    yield* f.dispatch.onSlotsReleased({ ...target, missionId: "foreign" }, [
      { runId: "run:prior" },
    ]);
    assert.isAbove((yield* queued())[0]!.due, 1000);
    yield* f.dispatch.onSlotsReleased(target, [{ runId: "run:prior" }]);
    assert.equal((yield* queued())[0]!.due, 1000);
    yield* f.dispatch.step();
    const intent = yield* f.intents.get((yield* queued())[0]!.id!);
    assert.equal(intent?.action, "continue");
    assert.equal(intent?.threadId, thread);
    assert.equal(intent?.sourceIntentId, "intent:prior");
    const prompt = intent!.input!.prompt;
    assert.equal(JSON.parse(prompt).message.text, "Keep the unsorted input unchanged: 東京.");
    const msg = intent!.messageId!;
    assert.isTrue(yield* f.bindings.recordEnqueue(intent!.threadId, msg, "ENQUEUING"));
    assert.isTrue(yield* f.bindings.recordEnqueue(intent!.threadId, msg, "ENQUEUED"));
    // Supply only receipt facts from the simulated T3 owner. The scheduler produced the prompt and dispatch identity.
    const run = "run:delivery";
    yield* f.sql`UPDATE slp_dispatch_intents SET state='ACCEPTED',native_run_id=${run},native_receipt_ref=command_id WHERE intent_id=${intent!.intentId}`;
    yield* f.sql`INSERT INTO orchestration_command_receipts(command_id,aggregate_kind,aggregate_id,command_type,accepted_at,result_sequence,status)
      VALUES(${intent!.commandId},'thread',${thread},'message.dispatch','now',2,'accepted')`;
    yield* f.sql`INSERT INTO slp_turn_slots VALUES(${projectId},${target.missionId},0,${engineer},${thread},${msg},${run},'peer:mcp','peer:provider','codex',${plan.bindingId},'ENQUEUED',1000)`;
    yield* f.roles.bindLaunch(
      credential,
      run,
      pin!.digest,
      "codex.turn/start.additionalContext.application",
    );
    yield* f.sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,provider_instance_id,provider_thread_id,status,requested_at,payload_json)
      VALUES(${run},${thread},2,'codex','codex','pt:peer','running','now',${JSON.stringify({ userMessageId: msg })})`;
    yield* f.sql`INSERT INTO orchestration_v2_projection_messages(message_id,thread_id,run_id,role,streaming,created_at,updated_at,payload_json)
      VALUES(${msg},${thread},${run},'user',0,'now','now','{"text":"unrelated content"}')`;
    assert.equal((yield* f.ui.readMission(target)).messages![0]!.state, "SENT");
    yield* f.sql`UPDATE orchestration_v2_projection_messages SET payload_json=${JSON.stringify({ text: prompt })} WHERE message_id=${msg}`;
    const [delivered] = (yield* f.ui.readMission(target)).messages!;
    assert.equal(delivered!.state, "DELIVERED");
    assert.equal(delivered!.deliveryReceipt, intent!.commandId);
    assert.isEmpty(yield* f.sql`PRAGMA foreign_key_check`);
  }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "deduplicates explicit Supervisor requests by incident, times out at two slots and keeps commands responsive",
  () =>
    Effect.gen(function* () {
      const f = yield* setup;
      yield* f.dispatch.step();
      const request = (key: string, version: number) => ({
        ...envelope(key, version),
        action: "slp.supervisor.request",
        target,
        payload: {
          reason: "Investigate the missing result",
          evidenceRefs: [f.started.operationId],
        },
      });
      const receipt = yield* f.ui.commit(request("one", 1));
      yield* f.ui.commit(request("duplicate-event", 2));
      const unknown = {
        ...request("foreign-proof", 3),
        payload: { reason: "Check another project", evidenceRefs: ["unrelated:proof"] },
      };
      assert.equal((yield* Effect.flip(f.ui.commit(unknown))).code, "SCOPE_DENIED");
      f.setFull();
      yield* f.dispatch.step();
      assert.equal((yield* f.ui.readMission(target)).incidents![0]!.state, "OPEN");
      yield* TestClock.setTime(1_060);
      yield* f.dispatch.step();
      const view = yield* f.ui.readMission(target);
      assert.lengthOf(view.incidents!, 1);
      assert.equal(view.incidents![0]!.incidentId, receipt.operationId);
      assert.equal(view.incidents![0]!.state, "WAITING_FOR_CAPACITY");
      assert.equal(
        view.runtime!.participants.find((item) => item.actorId === f.actor("Supervisor"))
          ?.waitingReason,
        "SUPERVISOR_WAITING_FOR_CAPACITY",
      );
      assert.equal(f.prepares(), 1);
      yield* f.ui.commit(f.receipt("while-full", 3, f.actor("Lead"), "Read this when free."));
      assert.lengthOf((yield* f.ui.readMission(target)).messages!, 1);
      assert.isEmpty(yield* f.sql`SELECT * FROM slp_dispatch_intents`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "computes automatic incidents from owned native progress and ignores a pending human request",
  () =>
    Effect.gen(function* () {
      const f = yield* setup;
      yield* f.dispatch.step();
      const engineer = f.actor("Engineer");
      const task = { ...target, taskId: "task:a", attemptId: "attempt:a" };
      const thread = "thread:a";
      // Fixture projections represent an actual assigned, enqueued but idle native turn.
      yield* f.sql`UPDATE slp_missions SET status='RUNNING' WHERE project_id=${projectId} AND mission_id=${target.missionId}`;
      yield* f.sql`INSERT INTO slp_tasks VALUES(${projectId},${target.missionId},${task.taskId},${task.attemptId},'ASSIGNED')`;
      yield* f.sql`INSERT INTO slp_attempts VALUES(${projectId},${target.missionId},${task.taskId},${task.attemptId})`;
      yield* f.sql`INSERT INTO slp_assignments VALUES('assignment:a',${projectId},${target.missionId},${task.taskId},${task.attemptId},${engineer},'workspace:a',0,1)`;
      yield* f.roles.planThread(
        task,
        engineer,
        f.started.operationId,
        "assignment:a",
        thread,
        "codex",
      );
      yield* f.sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,assignment_id,environment_id,thread_id,generation,
      grant_revision,account_use_grant_ref,resource_lease_ref) VALUES('binding:a',${projectId},${target.missionId},'assignment:a','env',${thread},0,1,'grant','lease')`;
      yield* f.sql`INSERT INTO slp_turn_slots VALUES(${projectId},${target.missionId},0,${engineer},${thread},'message:a','run:a','mcp:a','session:a','codex','binding:a','ENQUEUED',1000)`;
      yield* f.sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,payload_json)
      VALUES('run:a',${thread},1,'codex','running','1970-01-01T00:00:01Z','{}')`;
      const rules = makeSlpSupervisorRules(f.sql, f.communication, f.gate.withMission, 100);
      assert.isFalse(yield* rules.admitOne());
      yield* TestClock.setTime(1_101);
      yield* f.sql`INSERT INTO orchestration_v2_projection_runtime_requests(runtime_request_id,thread_id,node_id,kind,status,created_at,payload_json)
      VALUES('request:a',${thread},'node:a','approval','pending','now','{}')`;
      assert.isFalse(yield* rules.admitOne());
      yield* f.sql`UPDATE orchestration_v2_projection_runtime_requests SET status='resolved' WHERE runtime_request_id='request:a'`;
      assert.isTrue(yield* rules.admitOne());
      assert.isFalse(yield* rules.admitOne());
      const view = yield* f.ui.readMission(target);
      assert.lengthOf(view.incidents!, 1);
      assert.deepEqual(view.incidents![0]!.evidenceRefs, ["run:a"]);
      assert.equal(view.incidents![0]!.taskId, task.taskId);
      const [trigger] = yield* f.sql<{
        actor: string;
        thread: string | null;
      }>`SELECT json_extract(receipt_json,'$.actor.role') AS actor,
      json_extract(receipt_json,'$.actor.threadId') AS thread FROM slp_operations WHERE operation_id=${view.incidents![0]!.incidentId}`;
      assert.equal(trigger!.actor, "Adapter");
      assert.isNull(trigger!.thread);
      // Three historic automatic sends count across worker recreation, including a send with an unknown outcome.
      const supervisor = f.actor("Supervisor");
      for (const index of [1, 2, 3]) {
        const [incident] = yield* f.sql<{
          id: string;
        }>`SELECT operation_id AS id FROM slp_supervisor_incidents ORDER BY rowid DESC LIMIT 1`;
        const binding = "previous-supervisor:" + index;
        const intent = "previous-start:" + index;
        const roleThread = "previous-thread:" + index;
        yield* f.sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,role_actor_id,environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
          VALUES(${binding},${projectId},${target.missionId},${supervisor},'env',${roleThread},0,1,'grant','lease')`;
        yield* f.sql`INSERT INTO slp_dispatch_intents(intent_id,operation_id,binding_id,project_id,mission_id,generation,action,state,thread_id,command_id,frozen_json,forward_payload_digest,available_at)
          VALUES(${intent},${incident!.id},${binding},${projectId},${target.missionId},0,'start',${index === 3 ? "UNCERTAIN" : "ACCEPTED"},${roleThread},${"cmd:" + index},'{}',${slpInstructionDigest("{}")},'now')`;
        yield* f.sql`UPDATE slp_role_work SET intent_id=${intent} WHERE operation_id=${incident!.id}`;
        yield* f.sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE binding_id='binding:a'`;
        const run = "run:again:" + index;
        yield* f.sql`INSERT INTO slp_turn_slots VALUES(${projectId},${target.missionId},0,${engineer},${thread},${"message:" + index},${run},'mcp:a','session:a','codex','binding:a','ENQUEUED',1000)`;
        yield* f.sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,payload_json)
          VALUES(${run},${thread},${index + 1},'codex','running','1970-01-01T00:00:01Z','{}')`;
        assert.isTrue(yield* rules.admitOne());
      }
      // The first step can service the Lead's due retry, the second services the newly opened fourth incident.
      yield* f.dispatch.step();
      yield* f.dispatch.step();
      const [last] = yield* f.sql<{
        state: string;
        id: string | null;
      }>`SELECT i.state,w.intent_id AS id FROM slp_supervisor_incidents i
        JOIN slp_role_work w USING(operation_id) ORDER BY i.rowid DESC LIMIT 1`;
      assert.equal(last!.state, "NEEDS_OPERATOR");
      assert.isNull(last!.id);
      assert.isFalse(yield* rules.admitOne());
      assert.isEmpty(yield* f.sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);
