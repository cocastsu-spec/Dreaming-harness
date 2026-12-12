import { assert, it } from "@effect/vitest";
import {
  AuthAdministrativeClientScopes,
  AuthSessionId,
  type SlpRoleCommand,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as TestClock from "effect/testing/TestClock";
import { SqlClient } from "effect/sql/SqlClient";

import * as Sqlite from "../persistence/Sqlite.ts";
import { makeSlpAuthenticatedHandler } from "./SlpAuthenticatedHandler.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { makeSlpRoleDispatch } from "./integrations/SlpRoleDispatch.ts";
import { makeSlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpMissionCommunication } from "./persistence/SlpMissionCommunication.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRoleAuthority } from "./persistence/SlpRoleAuthority.ts";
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
      withMission: gate.withMission,
      reconcile: () => Effect.void,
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
      bindPermit: () => Effect.succeed(false),
      bindLease: () => Effect.succeed(false),
    },
    Effect.void,
    { noProgressMs: 100, waitSlotMs: 60, retryMs: 75 },
  );
  return {
    sql,
    gate,
    roles,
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
      assert.isEmpty(yield* f.sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);
