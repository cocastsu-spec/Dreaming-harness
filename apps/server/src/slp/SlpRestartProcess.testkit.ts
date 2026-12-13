// @effect-diagnostics nodeBuiltinImport:off -- this worker exercises a real process boundary with a private database.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, realpathSync, writeFileSync, appendFileSync } from "node:fs";
import path from "node:path";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import { AuthOrchestrationOperateScope, AuthOrchestrationReadScope, AuthSessionId, RunId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { SqlClient } from "effect/sql/SqlClient";
import * as ServerConfig from "../config.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import { makeSlpAuthenticatedHandler, parseSlpProjectEnrollment, slpPrincipalId } from "./SlpAuthenticatedHandler.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { classifySlpNativeSnapshot, makeSlpRestart } from "./integrations/SlpRestart.ts";
import { makeSlpRunbox } from "./integrations/runboxes/SlpRunbox.ts";
import { makeSlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";

const [phase, cut, dirname] = process.argv.slice(2);
assert.ok(dirname && (phase === "write" || phase === "reopen") && (cut === "review" || cut === "running"));
const root = realpathSync(dirname);
assert.ok(path.basename(root).startsWith("slp-initial-assignment-"));
const db = realpathSync(path.join(root, "restart.sqlite"));
const environmentId = "environment:fixture";
const epoch = "epoch:process-" + process.pid;
const layers = Layer.mergeAll(NodeSqliteClient.layer({ filename: db }), GitVcsDriver.layer).pipe(
  Layer.provide(ServerConfig.layerTest(root, { prefix: "slp-restart-config-" })),
  Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);

const result = await Effect.runPromise(Effect.gen(function* () {
  const sql = yield* SqlClient;
  const [source] = yield* sql<{
    bindingId: string; thread: string; run: string; message: string; engineer: string; projectId: string;
    missionId: string; assignment: string; workspaceRef: string; workspace: string; instance: string;
    taskId: string; lease: string; attemptId: string; digest: string;
  }>`SELECT i.binding_id AS bindingId,i.thread_id AS thread,i.native_run_id AS run,i.message_id AS message,
    i.project_id AS projectId,i.mission_id AS missionId,a.engineer_id AS engineer,a.assignment_id AS assignment,
    a.workspace_ref AS workspaceRef,a.task_id AS taskId,a.attempt_id AS attemptId,
    json_extract(i.frozen_json,'$.input.launch.workspace.worktreePath') AS workspace,
    json_extract(i.frozen_json,'$.input.model.instanceId') AS instance,
    json_extract(i.frozen_json,'$.plan.resourceLeaseRef') AS lease,
    json_extract(i.frozen_json,'$.plan.effectiveProfileRef') AS digest
    FROM slp_dispatch_intents i JOIN slp_runtime_bindings b USING(binding_id)
    JOIN slp_assignments a USING(assignment_id) WHERE i.state='ACCEPTED' AND i.action='start'`;
  assert.ok(source?.run && source.workspace);
  const dirty = path.join(source.workspace, "unfinished.txt");
  const target = { projectId: source.projectId, missionId: source.missionId, generation: 0, taskId: null, attemptId: null };
  const at = "2026-01-01T00:01:00Z";
  const nativeThread = "native:fixture-thread";
  const nativeTurn = "native:fixture-turn";
  const native = path.join(root, "native-turn.json");
  const snapshot = (active: boolean) => ({ id: nativeThread, cwd: source.workspace, status: { type: active ? "active" : "idle" },
    turns: [{ id: nativeTurn, status: active ? "inProgress" : "completed" }] });
  const bytes = () => createHash("sha256").update(readFileSync(dirty)).digest("hex");
  const terminal = { id: source.run, threadId: source.thread, userMessageId: source.message, status: "completed", completedAt: at };
  if (phase === "write") {
    // The native and review projections are declared fixtures. Actual Git, owner-issued intent, lease and grant came from the parent.
    writeFileSync(dirty, "untracked cutpoint bytes");
    writeFileSync(native, JSON.stringify(snapshot(cut === "running")));
    yield* sql`INSERT INTO orchestration_v2_projection_threads
      (thread_id,project_id,title,default_provider,runtime_mode,interaction_mode,created_at,updated_at,payload_json)
      VALUES(${source.thread},${source.projectId},'restart','codex','approval-required','default',${at},${at},${JSON.stringify({ worktreePath: source.workspace })})`;
    yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
      VALUES(${source.run},${source.thread},1,'codex',${cut === "running" ? "running" : "completed"},${at},${cut === "running" ? null : at},
        ${JSON.stringify(cut === "running" ? { ...terminal, status: "running", completedAt: null } : terminal)})`;
    yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
      VALUES('run:lead','thread:lead',1,'codex','completed',${at},${at},'{}')`;
    yield* sql`INSERT INTO slp_turn_slots VALUES(${source.projectId},${source.missionId},0,${source.engineer},${source.thread},
      ${source.message},${source.run},'mcp:fixture','provider:fixture',${source.instance},${source.bindingId},
      ${cut === "running" ? "ENQUEUED" : "RELEASED"},1000)`;
    yield* sql`UPDATE slp_message_permits SET enqueue_state='ENQUEUED' WHERE binding_id=${source.bindingId}`;
    if (cut === "review") yield* sql`UPDATE slp_tasks SET status='REVIEWING' WHERE task_id=${source.taskId}`;
    return { pid: process.pid, workspace: source.workspace, digest: bytes() };
  }
  const bindings = makeSlpRuntimeBindings(sql);
  const gate = yield* makeSlpNativeSendGate(bindings);
  const reservations = makeSlpResourceReservations(sql, epoch, gate.withMission);
  const intents = makeSlpIntentStore(sql, { serverEpoch: epoch, bindings });
  const runbox = yield* makeSlpRunbox(reservations, gate, yield* GitVcsDriver.GitVcsDriver, path.join(root, "runboxes"));
  const lifecycle = makeSlpRestart(sql, epoch);
  let interruptCount = 0;
  const observe: Parameters<typeof lifecycle.startup>[2] = (owner, interrupt) => Effect.sync(() => {
    assert.equal(owner.threadId, source.thread);
    assert.equal(owner.messageId, source.message);
    assert.equal(owner.runId, source.run);
    assert.equal(owner.providerSessionId, "provider:fixture");
    assert.equal(owner.providerInstanceId, source.instance);
    const before = classifySlpNativeSnapshot(JSON.parse(readFileSync(native, "utf8")), nativeThread, nativeTurn, owner.workspace);
    if (interrupt && before === "running") {
      interruptCount++;
      writeFileSync(native, JSON.stringify(snapshot(false)));
      return "idle";
    }
    return before;
  });
  yield* lifecycle.startup(yield* reservations.recover(), runbox, observe, environmentId);
  const [packet] = yield* sql<{ frozenJson:string }>`SELECT frozen_json AS frozenJson FROM slp_dispatch_intents
    WHERE binding_id=${source.bindingId} AND action='start'`;
  const oldResources = makeSlpResourceReservations(sql,"epoch:initial-assignment",gate.withMission);
  const permit = { ...JSON.parse(packet!.frozenJson).plan, projectId: source.projectId, missionId: source.missionId,
    generation:0, bindingId:source.bindingId, environmentId };
  assert.equal(yield* oldResources.canDispatch(permit), false);
  const uow = makeSlpCommandUow(sql, intents, bindings, gate, reservations, undefined, undefined, undefined,
    undefined, undefined, undefined, undefined, {
      refreshRecovery: (scope) => lifecycle.refresh(scope, environmentId, runbox, observe).pipe(Effect.orDie),
      read: () => Effect.succeed({}), execute: () => Effect.die("Unexpected command owner"),
    });
  const session = {sessionId: AuthSessionId.make("session:assignment"), subject: "assignment-fixture",
    method: "dpop-access-token" as const, proofKeyThumbprint: "assignment-lead", scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope]};
  const ui = makeSlpAuthenticatedHandler(session, uow, () => Effect.succeed(true),
    parseSlpProjectEnrollment(JSON.stringify([{projectId:source.projectId,principalId:slpPrincipalId(session)}])), new Set(), environmentId);
  const view = yield* ui.readMission(target);
  assert.ok(view.recovery);
  assert.deepEqual(view.recovery.allowedActions, cut === "review" ? ["resume", "stop"] : ["stop"]);
  const action = cut === "review" ? "slp.mission.resume" : "slp.mission.stop";
  const command = { schemaVersion: 1, target, action, expectedVersion: view.mission.version,
    correlationId: "trace:restart", commandId: "command:restart", operationKey: "operation:restart",
    payload: cut === "review" ? { reason: "resume exact work", recoveryRef: view.recovery.recoveryRef } : { reason: "stop after restart" } };
  const receipt = yield* ui.commit(command);
  assert.deepEqual(yield* ui.commit(command), receipt);
  if (cut === "review") {
    assert.equal(receipt.generation, 0);
    const current = yield* ui.readMission(target);
    assert.equal(current.tasks.find((t) => t.taskId === source.taskId)?.status, "REVIEWING");
    assert.ok(!current.recovery);
    assert.equal(yield* reservations.canDispatch(permit), true);
    assert.equal(yield* oldResources.canDispatch(permit), false);
    assert.deepEqual((yield* sql`SELECT assignment_id AS id,workspace_ref AS workspace,active FROM slp_assignments`).map((row) => ({ ...row })),
      [{ id: source.assignment, workspace: source.workspaceRef, active: 1 }]);
    assert.deepEqual((yield* sql`SELECT state,server_epoch AS epoch FROM slp_resource_reservations WHERE lease_id=${source.lease}`).map((row) => ({ ...row })), [{state:"ACTIVE",epoch}]);
  } else {
    assert.equal(receipt.generation, 1);
    assert.equal((yield* ui.readMission(target)).mission.status, "STOPPING");
    const stop = yield* intents.claim("restart:stop", "normal");
    assert.equal(stop?.intent.runId, source.run);
    assert.equal(stop?.intent.action, "stop");
    assert.ok(stop && (yield* intents.settle(stop, { state: "ACCEPTED", receiptRef:"native:interrupt",runId:RunId.make(source.run) })));
    yield* lifecycle.maintain(environmentId, runbox, observe, reservations);
    assert.equal(interruptCount, 1);
    assert.equal((yield* ui.readMission(target)).mission.status, "STOPPING");
    yield* sql`UPDATE orchestration_v2_projection_runs SET status='completed',completed_at=${at},payload_json=${JSON.stringify(terminal)} WHERE run_id=${source.run}`;
    yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id=${source.run}`;
    yield* lifecycle.maintain(environmentId, runbox, observe, reservations);
    const current = yield* ui.readMission(target);
    assert.equal(current.mission.status, "STOPPED");
    assert.equal(current.authority?.startPlan.ownsExecution, false);
  }
  const [starts] = yield* sql<{ count: number }>`SELECT count(*) AS count FROM slp_dispatch_attempts a JOIN slp_dispatch_intents i USING(intent_id)
    WHERE i.action='start'`;
  return { pid: process.pid, workspace: source.workspace, digest: bytes(), starts: starts!.count, action, interruptCount };
}).pipe(Effect.scoped, Effect.provide(layers)));
process.stdout.write(JSON.stringify(result));
appendFileSync(path.join(root,"process-receipts.jsonl"),JSON.stringify({ cut, phase, ...result })+"\n");
