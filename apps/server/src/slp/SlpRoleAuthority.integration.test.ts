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
  ProviderInstanceId,
  ThreadId,
  decodeSlpCommand,
  SlpRoleInstruction,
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
const setup = Effect.gen(function* () {
  const sql = yield* SqlClient;
  yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,scripts_json,created_at,updated_at)
    VALUES(${projectId},'R1 project','/fixture','[]','2026-01-01','2026-01-01')`;
  const bindings = makeSlpRuntimeBindings(sql);
  const gate = yield* makeSlpNativeSendGate(bindings, () => Effect.succeed(true));
  const reservations = makeSlpResourceReservations(sql, "epoch:r1", gate.withMission);
  const intents = makeSlpIntentStore(sql, { serverEpoch: "epoch:r1" });
  const roleStore = makeSlpRoleAuthority(sql);
  const uow = makeSlpCommandUow(sql, intents, bindings, gate, reservations);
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
      const { sql, ui, uow, roleStore } = yield* setup;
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
      assert.equal((yield* ui.readMission(target)).authority?.startPlan.ownsExecution, true);
      assert.isFalse(yield* roleStore.releaseExecution(target, stopped.generation));
      for (const [ordinal, run] of ["run:one", "run:two"].entries()) {
        // T3 projection fixture supplies terminal readback for both previously queued native turns.
        yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json)
          VALUES(${run},${credential.threadId},${ordinal + 1},'codex','completed','now','now','{}')`;
      }
      assert.isTrue(yield* roleStore.releaseExecution(target, stopped.generation));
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
