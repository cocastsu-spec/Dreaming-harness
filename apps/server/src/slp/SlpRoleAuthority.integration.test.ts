import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, it } from "@effect/vitest";
import {
  AuthAccessWriteScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthAdministrativeClientScopes,
  AuthSessionId,
  EnvironmentId,
  CommandId,
  RuntimeRequestId,
  type OrchestrationV2Command,
  ProviderInstanceId,
  ThreadId,
  decodeSlpCommand,
  SlpRoleInstruction,
  SlpMissionReadback,
  type SlpRoleCommand,
  type SlpNativeRole,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import { HttpServer } from "effect/http";
import * as NetAddress from "effect/net/NetAddress";
import * as Schema from "effect/Schema";
import { SqlClient } from "effect/sql/SqlClient";
import { ServerEnvironment } from "../environment/ServerEnvironment.ts";
import { McpInvocationContext } from "../mcp/McpInvocationContext.ts";
import * as McpSessions from "../mcp/McpSessionRegistry.ts";
import { HandlersLayer } from "../mcp/McpToolAccess.ts";
import { liveThreadShell } from "../mcp/McpToolAccess.testkit.ts";
import { domainLayer } from "../mcp/toolkits/slp/handlers.ts";
import { SlpDomainToolkit } from "../mcp/toolkits/slp/tools.ts";
import { ThreadManagementService } from "../orchestration-v2/ThreadManagementService.ts";
import * as Sqlite from "../persistence/Sqlite.ts";
import { makeSlpAuthenticatedHandler } from "./SlpAuthenticatedHandler.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { SlpCommandUow, makeSlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRoleAuthority, slpInstructionDigest } from "./persistence/SlpRoleAuthority.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";

const projectId = "project:r1";
const target = {
  projectId,
  missionId: "mission:first",
  generation: 0,
  taskId: null,
  attemptId: null,
};
const create = (missionId: string) => ({
  schemaVersion: 1,
  commandId: "command:create",
  correlationId: "correlation:create",
  operationKey: missionId + ":create",
  expectedVersion: 0,
  action: "slp.mission.create",
  target: { ...target, missionId },
  payload: { objective: "Make a fixture.", scope: "Project files" },
});
const session = {
  sessionId: AuthSessionId.make("session:admin"),
  subject: "administrative-bootstrap",
  method: "browser-session-cookie" as const,
  scopes: AuthAdministrativeClientScopes,
};
const roles: SlpNativeRole[] = ["Lead", "Engineer", "Reviewer", "Supervisor"];
const makeSetup = (extensions?: Parameters<typeof makeSlpCommandUow>[12]) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,scripts_json,created_at,updated_at)
    VALUES(${projectId},'R1 project','/fixture','[]','2026-01-01','2026-01-01')`;
    const bindings = makeSlpRuntimeBindings(sql);
    const gate = yield* makeSlpNativeSendGate(bindings, () => Effect.succeed(true));
    const reservations = makeSlpResourceReservations(sql, "epoch:r1", gate.withMission);
    const intents = makeSlpIntentStore(sql, { serverEpoch: "epoch:r1" });
    const roleStore = makeSlpRoleAuthority(sql);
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
      extensions,
    );
    const ui = makeSlpAuthenticatedHandler(
      session,
      uow,
      () => Effect.succeed(true),
      new Set(),
      new Set(),
      "environment:r1",
    );
    return { sql, gate, uow, ui, roleStore };
  });
const setup = makeSetup();

it.effect(
  "retires a terminal Supervisor and admits a second scoped incident on a fresh credential",
  () =>
    Effect.gen(function* () {
      let scopedRecovery: NonNullable<SlpMissionReadback["recovery"]> | null = {
        recoveryRef: "recovery:first",
        allowedActions: ["resume"],
        reason: "Interrupted native task",
      };
      let resumeCalls = 0;
      let plannedResponses = 0;
      const { sql, roleStore, uow, ui } = yield* makeSetup({
        planResponse: () =>
          Effect.sync(() => {
            plannedResponses++;
          }),
        execute: (command: SlpRoleCommand) =>
          Effect.sync(() => {
            if (command.action === "slp.mission.resume") {
              resumeCalls++;
              scopedRecovery = null;
            }
            return [];
          }),
        read: (read) =>
          Effect.succeed({
            runtimeUpdates: { participants: [], tasks: [] },
            recovery:
              read.missionId === target.missionId && read.generation === 0 ? scopedRecovery : null,
          }),
      });
      const receipt = yield* ui.commit(create(target.missionId));
      const read = Schema.decodeUnknownSync(SlpMissionReadback)(yield* ui.readMission(target));
      const roster = read.authority!;
      assert.deepEqual(
        (yield* ui.listMissions({ projectId })).missions.map((m) => m.missionId),
        [target.missionId],
      );
      assert.isTrue(read.runtime!.participants.every((p) => p.updatedAt !== null));
      const otherOperator = makeSlpAuthenticatedHandler(
        { ...session, sessionId: AuthSessionId.make("different-admin") },
        uow,
        () => Effect.succeed(true),
        new Set(),
        new Set(),
        "environment:r1",
      );
      assert.isEmpty((yield* otherOperator.listMissions({ projectId })).missions);
      const lead = roster.actors.find((a) => a.role === "Lead")!;
      const supervisor = roster.actors.find((a) => a.role === "Supervisor")!;
      const pin = roster.promptPins.find((p) => p.role === "Supervisor")!;
      const alpha = { ...target, taskId: "task:a", attemptId: "attempt:a" };
      const beta = { ...target, taskId: "task:b", attemptId: "attempt:b" };
      const credential = {
        threadId: "thread:supervisor",
        providerSessionId: "mcp:one",
        providerInstanceId: "codex",
      };
      yield* roleStore.planThread(
        target,
        lead.actorId,
        receipt.operationId,
        null,
        "thread:lead",
        "codex",
      );
      for (const t of [alpha, beta]) {
        yield* sql`INSERT INTO slp_tasks(project_id,mission_id,task_id,current_attempt_id,status)
        VALUES(${projectId},${t.missionId},${t.taskId},${t.attemptId},'ASSIGNED')`;
      }
      const request = (t: typeof alpha, v: number) =>
        ui.commit({
          ...create(t.missionId),
          action: "slp.supervisor.request",
          target: t,
          expectedVersion: v,
          operationKey: t.taskId,
          payload: { reason: "An ownership conflict", evidenceRefs: [] },
        });
      const response = {
        type: "runtime-request.respond",
        threadId: ThreadId.make("thread:lead"),
        requestId: RuntimeRequestId.make("request:x"),
        commandId: CommandId.make("cmd:response"),
      } satisfies Extract<OrchestrationV2Command, { type: "runtime-request.respond" }>;
      assert.equal((yield* Effect.flip(otherOperator.planResponse(response))).code, "SCOPE_DENIED");
      assert.equal(plannedResponses, 0);
      yield* ui.planResponse(response);
      yield* ui.planResponse({ ...response, threadId: ThreadId.make("unrelated-t3-thread") });
      assert.equal(plannedResponses, 1);
      const first = yield* request(alpha, 1);
      const second = yield* request(beta, 2);
      const plan = (t: typeof alpha | typeof target, op: string) =>
        roleStore.planThread(t, supervisor.actorId, op, null, credential.threadId, "codex");
      const retire = () =>
        roleStore.retireThread(target, supervisor.actorId, credential.threadId, 0);
      const bind = (sessionId: string, run: string) =>
        sql.withTransaction(
          roleStore.bindLaunch(
            { ...credential, providerSessionId: sessionId },
            run,
            pin.digest,
            "codex.turn/start.additionalContext.application",
          ),
        );
      const call = (sessionId: string, t: typeof alpha) =>
        uow.nativeContext(
          {
            credential: { ...credential, providerSessionId: sessionId },
            live: Effect.succeed(true),
          },
          t,
        );
      assert.isTrue((yield* Effect.flip(plan(beta, first.operationId))) instanceof Error);
      assert.isTrue((yield* Effect.flip(plan(target, first.operationId))) instanceof Error);
      const changedAttempt = { ...alpha, attemptId: "attempt:replacement" };
      yield* sql`UPDATE slp_tasks SET current_attempt_id=${changedAttempt.attemptId} WHERE project_id=${projectId} AND mission_id=${alpha.missionId} AND task_id=${alpha.taskId}`;
      assert.isTrue((yield* Effect.flip(plan(changedAttempt, first.operationId))) instanceof Error);
      yield* sql`UPDATE slp_tasks SET current_attempt_id=${alpha.attemptId} WHERE project_id=${projectId} AND mission_id=${alpha.missionId} AND task_id=${alpha.taskId}`;
      yield* plan(alpha, first.operationId);
      yield* bind("mcp:one", "run:first");
      assert.equal((yield* call("mcp:one", alpha)).principalId, supervisor.actorId);
      assert.equal((yield* Effect.flip(retire()))._tag, "SlpCommandError");
      assert.isTrue((yield* Effect.flip(plan(beta, second.operationId))) instanceof Error);
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
      VALUES('run:first',${credential.threadId},1,'codex','completed','now','now','{}')`;
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,payload_json)
      VALUES('run:pending',${credential.threadId},2,'codex','running','now','{}')`;
      assert.equal((yield* Effect.flip(retire()))._tag, "SlpCommandError");
      yield* sql`UPDATE orchestration_v2_projection_runs SET status='completed',completed_at='now' WHERE run_id='run:pending'`;
      yield* retire();
      assert.equal((yield* Effect.flip(call("mcp:one", alpha))).code, "SCOPE_DENIED");
      assert.isTrue((yield* Effect.flip(plan(alpha, first.operationId))) instanceof Error);
      yield* plan(beta, second.operationId);
      assert.equal((yield* Effect.flip(retire()))._tag, "SlpCommandError");
      assert.equal((yield* Effect.flip(roleStore.checkLaunch(credential)))._tag, "SlpCommandError");
      assert.isTrue((yield* Effect.flip(bind("mcp:one", "run:stale"))) instanceof Error);
      yield* bind("mcp:two", "run:second");
      assert.equal((yield* Effect.flip(call("mcp:one", beta))).code, "SCOPE_DENIED");
      const secondActor = yield* call("mcp:two", beta);
      assert.equal(secondActor.principalId, supervisor.actorId);
      assert.equal((yield* uow.readMission(beta, secondActor)).recovery, undefined);
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
        VALUES('run:second',${credential.threadId},3,'codex','completed','now','now','{}')`;
      const end = (operationId: string, runId: string) =>
        roleStore.retireThread(target, supervisor.actorId, credential.threadId, 0, {
          operationId,
          runId,
        });
      assert.equal(
        (yield* Effect.flip(end(first.operationId, "run:first")))._tag,
        "SlpCommandError",
      );
      assert.equal(
        (yield* Effect.flip(end(second.operationId, "run:first")))._tag,
        "SlpCommandError",
      );
      assert.equal((yield* Effect.flip(retire()))._tag, "SlpCommandError");
      yield* end(second.operationId, "run:second");
      assert.equal((yield* Effect.flip(call("mcp:two", beta))).code, "SCOPE_DENIED");
      assert.equal((yield* ui.readMission(beta)).recovery, undefined);

      const recovery = Schema.decodeUnknownSync(SlpMissionReadback)(
        yield* ui.readMission(target),
      ).recovery!;
      assert.deepEqual(recovery.allowedActions, ["resume"]);
      const resume = {
        ...create(target.missionId),
        expectedVersion: 3,
        action: "slp.mission.resume",
        operationKey: "resume",
        payload: { reason: "Continue from terminal proof", recoveryRef: recovery.recoveryRef },
      };
      assert.equal(
        (yield* Effect.flip(
          ui.commit({ ...resume, payload: { ...resume.payload, recoveryRef: "recovery:wrong" } }),
        )).code,
        "STALE_EVIDENCE",
      );
      const foreign = { ...target, missionId: "mission:another" };
      yield* ui.commit(create(foreign.missionId));
      assert.equal((yield* ui.readMission(foreign)).recovery, null);
      assert.equal(
        (yield* Effect.flip(
          ui.commit({
            ...resume,
            target: foreign,
            operationKey: "other:resume",
            expectedVersion: 1,
          }),
        )).code,
        "STALE_EVIDENCE",
      );
      scopedRecovery = { ...recovery, allowedActions: ["stop"] };
      assert.equal((yield* Effect.flip(ui.commit(resume))).code, "STALE_EVIDENCE");
      scopedRecovery = recovery;
      const resumed = yield* ui.commit(resume);
      assert.deepEqual(yield* ui.commit(resume), resumed);
      assert.equal(resumeCalls, 1);
      assert.equal((yield* ui.readMission(target)).recovery, null);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "binds native MCP commands to the exact server-issued caller across credential revocation",
  () =>
    Effect.gen(function* () {
      const { uow, ui, roleStore } = yield* setup;
      const environmentId = EnvironmentId.make("environment:r1");
      const threadId = ThreadId.make("thread:native");
      const instanceId = ProviderInstanceId.make("codex");
      const registry = yield* McpSessions.__testing.make({ now: () => 1000 }).pipe(
        Effect.provideService(
          HttpServer.HttpServer,
          HttpServer.HttpServer.of({
            address: NetAddress.inetAddressFromIpStringUnsafe("127.0.0.1", 43123),
            serve: (() => Effect.void) as HttpServer.HttpServer["Service"]["serve"],
          }),
        ),
        Effect.provideService(
          ServerEnvironment,
          ServerEnvironment.of({
            getEnvironmentId: Effect.succeed(environmentId),
            getDescriptor: Effect.die("unused"),
          }),
        ),
        Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      );
      const issued = yield* registry.issue({ threadId, providerInstanceId: instanceId });
      const invocation = yield* registry.resolve(
        issued.config.authorizationHeader.slice("Bearer ".length),
      );
      assert.isDefined(invocation);
      const created = yield* ui.commit(create(target.missionId));
      const roster = (yield* ui.readMission(target)).authority!;
      const actor = roster.actors.find((a) => a.role === "Lead")!;
      const pin = roster.promptPins.find((p) => p.role === "Lead")!;
      yield* roleStore.planThread(
        target,
        actor.actorId,
        created.operationId,
        null,
        threadId,
        instanceId,
      );
      yield* roleStore.bindLaunch(
        invocation!.thread,
        "run:lead",
        pin.digest,
        "codex.turn/start.additionalContext.application",
      );
      const params = decodeSlpCommand({
        ...create(target.missionId),
        action: "slp.graph.update",
        expectedVersion: 1,
        operationKey: "mcp:graph",
        payload: {
          projectId,
          missionId: target.missionId,
          graphVersion: 1,
          tasks: [
            {
              projectId,
              missionId: target.missionId,
              taskId: "task:a",
              contractVersion: 1,
              criterionVersion: 1,
              criteriaIds: ["c"],
              dependencies: [],
            },
          ],
          requiredTasks: ["task:a"],
          criteria: [{ id: "c", oracleRef: "run-test", expectedBehavior: "passes" }],
          integrationCriteria: [],
        },
      });
      const services = Layer.mergeAll(
        Layer.succeed(McpInvocationContext, invocation!),
        Layer.succeed(SlpCommandUow, uow),
        Layer.succeed(McpSessions.McpSessionRegistry, registry),
        Layer.mock(ThreadManagementService)({
          getThreadShell: () => Effect.succeed(liveThreadShell(threadId)),
        }),
      );
      const call = Effect.gen(function* () {
        const toolkit = yield* SlpDomainToolkit;
        const results = yield* toolkit
          .handle("t3_slp_commit", { command: params })
          .pipe(Stream.unwrap, Stream.runCollect);
        return results.at(-1)?.result;
      }).pipe(Effect.provide(HandlersLayer.layer(domainLayer).pipe(Layer.provideMerge(services))));
      const committed = yield* call;
      assert.isTrue(!!committed && "version" in committed && committed.version === 2);
      assert.deepEqual(yield* call, committed);
      yield* registry.revokeProviderSession(invocation!.thread.providerSessionId);
      // A previously resolved scope can race revocation before the SQL write.
      const rejected = yield* call;
      assert.isTrue(!!rejected && "code" in rejected && rejected.code === "capability_denied");
      assert.equal((yield* ui.readMission(target)).mission.version, 2);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);

it.effect(
  "pins four role instructions, replays saves and retains the exact old bytes across reconnect",
  () =>
    Effect.gen(function* () {
      let recoveryStopAllowed = false;
      const { sql, ui, uow, roleStore } = yield* makeSetup({
        execute: () => Effect.succeed([]),
        read: (scope) => Effect.succeed({
          recovery: scope.generation === 1 && recoveryStopAllowed
            ? { recoveryRef: "recovery:fence", reason: "Inspect stopped work", allowedActions: ["stop"] }
            : null,
        }),
      });
      const local = yield* ui.readIdentity({ projectId });
      assert.isTrue(local.isEnrolled);
      const reconnected = makeSlpAuthenticatedHandler(
        { ...session, scopes: [AuthOrchestrationReadScope] },
        uow,
        () => Effect.succeed(true),
        new Set(),
        new Set(),
        "environment:r1",
      );
      assert.isTrue((yield* reconnected.readIdentity({ projectId })).isEnrolled);
      assert.equal(
        (yield* Effect.flip(reconnected.commit(create("mission:read-only")))).code,
        "SCOPE_DENIED",
      );
      const scoped = makeSlpAuthenticatedHandler(
        {
          ...session,
          sessionId: AuthSessionId.make("session:paired"),
          subject: "one-time-token",
          scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope, AuthAccessWriteScope],
        },
        uow,
        () => Effect.succeed(true),
        new Set(),
        new Set(),
        "environment:r1",
      );
      assert.isFalse((yield* scoped.readIdentity({ projectId })).isEnrolled);
      assert.equal(
        (yield* Effect.flip(scoped.commit(create("mission:guest")))).code,
        "SCOPE_DENIED",
      );
      const config = yield* ui.readPromptConfig({ projectId });
      assert.lengthOf(config.templates, 4);
      const marker = "\u{1f642}".repeat(999);
      for (const role of roles) {
        const instruction = role === "Lead" ? marker + "END!" : "role-" + role;
        const update = {
          role,
          projectId,
          expectedVersion: 1,
          operationKey: "edit:" + role,
          instruction,
        };
        const saved = yield* ui.savePrompt(update);
        assert.equal(saved.digest, slpInstructionDigest(instruction));
        assert.deepEqual(yield* ui.savePrompt(update), saved);
        assert.equal(
          (yield* Effect.flip(ui.savePrompt({ ...update, instruction: "different" }))).code,
          "IDEMPOTENCY_CONFLICT",
        );
      }
      const tooLarge = marker + "12345";
      assert.isFalse(Schema.is(SlpRoleInstruction)(tooLarge));
      assert.equal(
        (yield* Effect.flip(
          ui.savePrompt({
            projectId,
            role: "Lead",
            expectedVersion: 2,
            operationKey: "long",
            instruction: tooLarge,
          }),
        )).code,
        "VALIDATION_ERROR",
      );
      const created = yield* ui.commit(create(target.missionId));
      assert.deepEqual(yield* ui.commit(create(target.missionId)), created);
      yield* ui.savePrompt({
        projectId,
        role: "Lead",
        expectedVersion: 2,
        operationKey: "edit:new",
        instruction: "new mission marker",
      });
      yield* ui.commit(create("mission:second"));
      const first = (yield* ui.readMission(target)).authority!;
      const second = (yield* ui.readMission({ ...target, missionId: "mission:second" })).authority!;
      assert.equal(first.promptPins.find((p) => p.role === "Lead")?.version, 2);
      assert.equal(second.promptPins.find((p) => p.role === "Lead")?.version, 3);
      assert.equal(
        first.actors.find((a) => a.role === "Lead")?.plannedOperationId,
        created.operationId,
      );
      assert.equal(first.startPlan.ownsExecution, false);
      const lead = first.actors.find((a) => a.role === "Lead")!;
      const credential = {
        threadId: "thread:lead",
        providerSessionId: "session:one",
        providerInstanceId: "codex",
      };
      yield* roleStore.planThread(
        target,
        lead.actorId,
        created.operationId,
        null,
        credential.threadId,
        "codex",
      );
      const secondLead = second.actors.find((a) => a.role === "Lead")!;
      const other = { ...target, missionId: "mission:second" };
      assert.isTrue(
        (yield* Effect.flip(
          roleStore.planThread(
            other,
            secondLead.actorId,
            second.startPlan.operationId,
            null,
            "thread:other",
            "codex",
          ),
        )) instanceof Error,
      );
      const reconstructed = makeSlpRoleAuthority(sql);
      const pin = yield* reconstructed.instruction(credential.threadId);
      assert.equal(pin?.instruction, marker + "END!");
      yield* sql.withTransaction(
        reconstructed.bindLaunch(
          credential,
          "run:one",
          pin!.digest,
          "codex.turn/start.additionalContext.application",
        ),
      );
      const caller = { credential, live: Effect.succeed(true) };
      const leadContext = yield* uow.nativeContext(caller, target);
      const graph = {
        projectId,
        missionId: target.missionId,
        graphVersion: 1,
        tasks: [
          {
            projectId,
            missionId: target.missionId,
            taskId: "task:one",
            contractVersion: 1,
            criterionVersion: 1,
            criteriaIds: ["c"],
            dependencies: [],
          },
        ],
        criteria: [{ id: "c", oracleRef: "check", expectedBehavior: "passes" }],
        requiredTasks: ["task:one"],
        integrationCriteria: [],
      };
      const command = {
        ...create(target.missionId),
        action: "slp.graph.update",
        expectedVersion: 1,
        operationKey: "graph",
        payload: graph,
      };
      assert.equal((yield* Effect.flip(ui.commit(command))).code, "ROLE_DENIED");
      assert.equal(
        (yield* Effect.flip(uow.commit(command, { ...leadContext, role: "Reviewer" }))).code,
        "ROLE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(
          uow.nativeContext(
            { ...caller, credential: { ...credential, providerSessionId: "wrong" } },
            target,
          ),
        )).code,
        "SCOPE_DENIED",
      );
      assert.equal(
        (yield* Effect.flip(
          uow.nativeContext(
            { ...caller, credential: { ...credential, providerInstanceId: "wrong" } },
            target,
          ),
        )).code,
        "SCOPE_DENIED",
      );
      assert.equal((yield* Effect.flip(uow.nativeContext(caller, other))).code, "SCOPE_DENIED");
      assert.equal(
        (yield* Effect.flip(
          uow.commit(command, {
            ...leadContext,
            native: { ...caller, live: Effect.succeed(false) },
          }),
        )).code,
        "SCOPE_DENIED",
      );
      const receipt = yield* uow.commit(command, leadContext);
      assert.deepEqual(receipt.actor, {
        actorId: lead.actorId,
        role: "Lead",
        taskId: null,
        attemptId: null,
        ...credential,
      });
      assert.deepEqual(
        yield* uow.commit({ ...command, commandId: "reconnect" }, leadContext),
        receipt,
      );
      const snapshot = yield* uow.readMission(target, leadContext);
      assert.lengthOf(snapshot.authority!.lineages, 1);
      assert.equal(snapshot.authority!.launches[0]?.digest, pin!.digest);
      const badRecipient = {
        ...command,
        action: "slp.message.send",
        expectedVersion: 2,
        operationKey: "send",
        payload: { recipientId: secondLead.actorId, text: "peer data" },
      };
      assert.equal(
        (yield* Effect.flip(uow.commit(badRecipient, leadContext))).code,
        "SCOPE_DENIED",
      );
      const revoked = { ...credential, providerSessionId: "session:rotated" };
      yield* sql.withTransaction(
        reconstructed.bindLaunch(
          revoked,
          "run:two",
          pin!.digest,
          "codex.turn/start.additionalContext.application",
        ),
      );
      assert.equal((yield* Effect.flip(uow.commit(command, leadContext))).code, "SCOPE_DENIED");
      const renewed = yield* uow.nativeContext({ ...caller, credential: revoked }, target);
      assert.deepEqual(yield* uow.commit(command, renewed), receipt);
      assert.lengthOf(
        yield* sql`SELECT 1 FROM slp_operations WHERE mission_id=${target.missionId}`,
        2,
      );
      const stopped = yield* ui.commit({
        ...command,
        action: "slp.mission.stop",
        expectedVersion: 2,
        operationKey: "stop",
        payload: { reason: "Operator stop" },
      });
      assert.equal(stopped.generation, 1);
      assert.equal((yield* ui.readMission(target)).mission.status, "STOPPING");
      const recoveryStop = {
        ...command, target: { ...target, generation: stopped.generation },
        action: "slp.mission.stop", operationKey: "stop-after-recovery", expectedVersion: stopped.version,
        payload: { reason: "Reconcile this fence" },
      };
      assert.equal((yield* Effect.flip(ui.commit(recoveryStop))).code, "STALE_EVIDENCE");
      assert.equal((yield* ui.readMission(target)).authority?.startPlan.ownsExecution, true);
      assert.isFalse(yield* roleStore.releaseExecution(target, stopped.generation));
      for (const [ordinal, run] of ["run:one", "run:two"].entries()) {
        // T3 projection fixture supplies terminal readback for both previously queued native turns.
        yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
          VALUES(${run},${credential.threadId},${ordinal + 1},'codex','completed','now','now','{}')`;
      }
      // A queued native send can outlive its process before a launch manifest or T3 run is visible.
      yield* sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,role_actor_id,environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
        VALUES('binding:lead',${projectId},${target.missionId},${lead.actorId},'environment:r1',${credential.threadId},0,1,'grant','lease')`;
      yield* sql`INSERT INTO slp_turn_slots VALUES(${projectId},${target.missionId},0,${lead.actorId},
        ${credential.threadId},'msg:uncertain','run:uncertain','mcp-session','t3-session','codex','binding:lead','ENQUEUING',1000)`;
      assert.isFalse(yield* roleStore.releaseExecution(target, stopped.generation));
      yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id='run:uncertain'`;
      recoveryStopAllowed = true;
      assert.equal((yield* Effect.flip(ui.commit({ ...recoveryStop, expectedVersion: stopped.version - 1 }))).code,
        "VERSION_CONFLICT");
      const reconciled = yield* ui.commit(recoveryStop);
      assert.deepEqual(yield* ui.commit(recoveryStop), reconciled);
      assert.equal(reconciled.version, stopped.version + 1);
      assert.equal(reconciled.generation, stopped.generation);
      assert.deepEqual(reconciled.intentIds, []);
      assert.equal((yield* ui.readMission(target)).mission.status, "STOPPED");
      assert.isFalse((yield* ui.readMission(target)).authority!.startPlan.ownsExecution);
      yield* roleStore.planThread(
        other,
        secondLead.actorId,
        second.startPlan.operationId,
        null,
        "thread:other",
        "codex",
      );
      assert.equal((yield* ui.readMission(other)).authority?.startPlan.ownsExecution, true);
      assert.isEmpty(yield* sql`PRAGMA foreign_key_check`);
    }).pipe(Effect.provide(Sqlite.layerMemory)),
);
