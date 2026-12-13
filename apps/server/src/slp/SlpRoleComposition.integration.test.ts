import { assert, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  AuthAdministrativeClientScopes,
  AuthSessionId,
  CommandId,
  EnvironmentId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderThreadId,
  RunAttemptId,
  RunId,
  ThreadId,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2Run,
  type SlpCommand,
} from "@t3tools/contracts";
import type { ProviderInstance } from "@t3tools/provider-core/server/driver";
import * as Clock from "effect/Clock";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import { SqlClient } from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";

import * as Config from "../config.ts";
import { ServerEnvironment } from "../environment/ServerEnvironment.ts";
import { liveThreadShell } from "../mcp/McpToolAccess.testkit.ts";
import { CodexProviderCapabilitiesV2 } from "../orchestration-v2/Adapters/CodexAdapterV2.ts";
import * as Receipts from "../orchestration-v2/CommandReceiptStore.ts";
import * as Outbox from "../orchestration-v2/EffectOutbox.ts";
import * as Projects from "../orchestration-v2/ProjectStore.ts";
import { ProjectionStoreV2 } from "../orchestration-v2/ProjectionStore.ts";
import { ThreadLaunchService } from "../orchestration-v2/ThreadLaunchService.ts";
import { ThreadManagementService } from "../orchestration-v2/ThreadManagementService.ts";
import * as Sqlite from "../persistence/Sqlite.ts";
import { ProviderInstanceRegistry } from "../provider/ProviderInstanceRegistry.ts";
import { HostResources } from "../resourceTelemetry/HostResources.ts";
import * as Git from "../vcs/GitVcsDriver.ts";
import { workflowAgentIds } from "../workflows/WorkflowAgentThreads.ts";
import { WorkflowAgents } from "../workflows/WorkflowAgents.ts";
import { makeSlpAuthenticatedHandler } from "./SlpAuthenticatedHandler.ts";
import * as Work from "./integrations/SlpDispatchWorkSource.ts";
import { SlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { SlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpAccountGrants } from "./persistence/SlpAccountGrants.ts";

const projectId = ProjectId.make("p:composition");
const missionId = "m:composition";
const target = { projectId, missionId, generation: 0, taskId: null, attemptId: null };
const instanceId = ProviderInstanceId.make("codex-fixture");
const driver = ProviderDriverKind.make("codex");
const model = { instanceId, model: "model-fixture" };
const environmentId = EnvironmentId.make("env:fixture");
const envelope = (key: string, expectedVersion: number) => ({
  schemaVersion: 1 as const,
  commandId: key,
  correlationId: key,
  operationKey: key,
  expectedVersion,
});
const sharedSession = "fixture-provider-session";
type Recorded = {
  input: Parameters<WorkflowAgents["Service"]["start"]>[0];
  thread: ThreadId;
  run: OrchestrationV2Run;
  message: OrchestrationV2ConversationMessage;
  cwd: string;
};

it.effect(
  "starts the real Mission layer from the operator and resumes queued work on terminal events",
  () =>
    Effect.gen(function* () {
      const sql = yield* SqlClient;
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const config = yield* Config.ServerConfig;
      const repo = path.join(config.baseDir, "fixture-source");
      yield* fs.makeDirectory(repo);
      const spawn = yield* ChildProcessSpawner.ChildProcessSpawner;
      const git = (cwd: string, args: readonly string[]) =>
        spawn.string(ChildProcess.make("git", args, { cwd }));
      yield* git(repo, ["init", "-q"]);
      yield* git(repo, [
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "--allow-empty",
        "-qm",
        "initial",
      ]);
      yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,default_model_selection_json,scripts_json,created_at,updated_at)
    VALUES(${projectId},'Fixture',${repo},${JSON.stringify(model)},'[]','now','now')`;
      const grants = makeSlpAccountGrants(sql);
      assert.isTrue(
        yield* grants.setPolicy(
          {
            scope: { projectId, environmentId },
            revision: 1,
            orderedIds: [instanceId],
            excludedIds: [],
            allowedModels: [model.model],
            maxConcurrent: 2,
          },
          null,
        ),
      );

      const records: Recorded[] = [];
      let accountAvailable = true;
      // Only account observation and T3's provider transport/readback are simulated. All SLP launch ownership is supplied by its production layer.
      const snapshot = Effect.map(Clock.currentTimeMillis, (now) => {
        const checkedAt = new Date(now).toISOString();
        return {
          instanceId,
          driver,
          installed: true,
          enabled: true,
          status: "ready",
          version: "local-fixture",
          checkedAt,
          slashCommands: [],
          skills: [],
          auth: accountAvailable
            ? { status: "authenticated", workspaceId: "local-fixture" }
            : { status: "unauthenticated" },
          models: [{ slug: model.model, name: "Fixture", isCustom: false, capabilities: null }],
          usageLimits: {
            checkedAt,
            windows: [{ id: "weekly", kind: "weekly", label: "Fixture", usedPercent: 1 }],
          },
        };
      });
      const instance = {
        instanceId,
        driverKind: driver,
        enabled: true,
        continuationIdentity: { driverKind: driver, continuationKey: "codex:home:" + repo },
        snapshot: { getSnapshot: snapshot, refresh: snapshot },
        orchestrationAdapter: {
          instanceId,
          driver,
          getCapabilities: () => Effect.succeed(CodexProviderCapabilitiesV2),
        },
      } as unknown as ProviderInstance;
      const receipts = yield* Receipts.CommandReceiptStoreV2;
      const deps = Layer.mergeAll(
        Layer.mock(ServerEnvironment)({ getEnvironmentId: Effect.succeed(environmentId) }),
        Layer.mock(HostResources)({
          read: Effect.map(Clock.currentTimeMillis, (sampledAt) => ({
            sampledAt,
            cpuCount: 8,
            cpuUtilization: 0,
            totalMemoryBytes: 2 ** 34,
            availableMemoryBytes: 2 ** 33,
          })),
        }),
        Layer.mock(ProviderInstanceRegistry)({
          getInstance: (id) => Effect.succeed(id === instanceId ? instance : undefined),
          listInstances: Effect.succeed([instance]),
        }),
        Layer.mock(ThreadLaunchService)({}),
        Layer.mock(ThreadManagementService)({}),
        Layer.mock(ProjectionStoreV2)({
          getThreadShell: (id) =>
            Effect.succeed(
              records.some((r) => r.thread === id) ? { ...liveThreadShell(id), projectId } : null,
            ),
          getMessagesById: (id, ids) =>
            Effect.succeed(
              new Map(
                records
                  .filter((r) => r.thread === id && ids.includes(r.message.id))
                  .map((r) => [r.message.id, r.message]),
              ),
            ),
          getRun: (id, runId) =>
            Effect.succeed(records.find((r) => r.thread === id && r.run.id === runId)?.run),
        }),
        Layer.mock(WorkflowAgents)({
          start: (input) =>
            Effect.gen(function* () {
              const { commandId, messageId, threadId: fresh } = workflowAgentIds(input.key);
              const thread = input.thread === undefined ? fresh : ThreadId.make(input.thread);
              const ordinal = records.filter((r) => r.thread === thread).length + 1;
              const id = RunId.make("run:" + records.length);
              const pt = ProviderThreadId.make("pt:" + thread),
                attempt = RunAttemptId.make("attempt:" + id);
              const now = yield* DateTime.now;
              const workspace = input.launch?.workspace;
              const cwd =
                workspace?.type === "existing_worktree"
                  ? workspace.worktreePath
                  : records.find((r) => r.thread === thread)?.cwd;
              if (!cwd) return yield* Effect.die("Missing bound fixture workspace");
              const run: OrchestrationV2Run = {
                id,
                threadId: thread,
                ordinal,
                providerInstanceId: instanceId,
                modelSelection: model,
                providerThreadId: pt,
                userMessageId: messageId,
                rootNodeId: null,
                activeAttemptId: attempt,
                status: "running",
                requestedAt: now,
                startedAt: now,
                completedAt: null,
                checkpointId: null,
                contextHandoffId: null,
              };
              const message: OrchestrationV2ConversationMessage = {
                id: messageId,
                threadId: thread,
                runId: id,
                nodeId: null,
                role: "user",
                text: input.prompt,
                attachments: [],
                streaming: false,
                createdAt: now,
                updatedAt: now,
                createdBy: "user",
                creationSource: "server",
              };
              const iso = DateTime.formatIso(now);
              if (!input.thread) {
                yield* sql`INSERT INTO orchestration_v2_projection_threads(thread_id,project_id,title,default_provider,runtime_mode,interaction_mode,active_provider_thread_id,created_at,updated_at,payload_json,provider_instance_id)
          VALUES(${thread},${projectId},'Fixture','codex','approval-required','default',${pt},${iso},${iso},${JSON.stringify({ worktreePath: cwd, branch: workspace?.type === "existing_worktree" ? workspace.branch : null })},${instanceId})`;
                yield* sql`INSERT INTO orchestration_v2_projection_provider_threads(provider_thread_id,thread_id,provider,provider_session_id,status,updated_at,payload_json,provider_instance_id)
          VALUES(${pt},${thread},'codex',${sharedSession},'running',${iso},${JSON.stringify({ nativeThreadRef: { strength: "strong", nativeId: "native:" + thread } })},${instanceId})`;
              }
              yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,provider_instance_id,provider_thread_id,status,requested_at,payload_json)
        VALUES(${id},${thread},${ordinal},'codex',${instanceId},${pt},'running',${iso},${JSON.stringify({ activeAttemptId: attempt, userMessageId: messageId })})`;
              yield* sql`INSERT INTO orchestration_v2_projection_messages(message_id,thread_id,run_id,role,streaming,created_at,updated_at,payload_json)
        VALUES(${messageId},${thread},${id},'user',0,${iso},${iso},${JSON.stringify({ text: input.prompt })})`;
              yield* sql`INSERT INTO orchestration_v2_projection_run_attempts(attempt_id,thread_id,run_id,attempt_ordinal,root_node_id,provider,provider_instance_id,provider_thread_id,provider_turn_id,status,payload_json)
        VALUES(${attempt},${thread},${id},1,'fixture-node','codex',${instanceId},${pt},${"turn:" + id},'running','{}')`;
              yield* sql`INSERT INTO orchestration_v2_projection_provider_turns(provider_turn_id,thread_id,provider_thread_id,node_id,run_attempt_id,ordinal,status,started_at,payload_json)
        VALUES(${"turn:" + id},${thread},${pt},'fixture-node',${attempt},${ordinal},'running',${iso},${JSON.stringify({ runAttemptId: attempt, nativeTurnRef: { strength: "strong", nativeId: "turn:" + id } })})`;
              yield* receipts.upsert({
                commandId,
                threadId: thread,
                commandType: input.thread ? "message.dispatch" : "thread.create",
                acceptedAt: now,
                resultSequence: records.length + 1,
                status: "accepted",
                error: null,
              });
              if (!input.thread)
                yield* receipts.upsert({
                  commandId: CommandId.make(commandId + ":initial-message"),
                  threadId: thread,
                  commandType: "message.dispatch",
                  acceptedAt: now,
                  resultSequence: records.length + 1,
                  status: "accepted",
                  error: null,
                });
              records.push({ input, thread, run, message, cwd });
              return { threadId: thread, turnId: id };
            }).pipe(Effect.orDie),
        }),
      );
      const application = Work.layer.pipe(Layer.provide(deps));
      const use = Effect.gen(function* () {
        const source = yield* Work.SlpDispatchWorkSource;
        const uow = yield* SlpCommandUow;
        const gate = yield* SlpNativeSendGate;
        const ui = makeSlpAuthenticatedHandler(
          {
            sessionId: AuthSessionId.make("operator:composition"),
            subject: "administrative-bootstrap",
            method: "browser-session-cookie",
            scopes: AuthAdministrativeClientScopes,
          },
          uow,
          () => Effect.succeed(true),
          new Set(),
          new Set(),
          environmentId,
        );
        const view = () => ui.readMission(target);
        const create = {
          ...envelope("start", 0),
          action: "slp.mission.create",
          target,
          payload: {
            objective: "Implement two independent functions.",
            scope: "Fixture source only.",
          },
        };
        const start = yield* ui.commit(create);
        const dispatch = Effect.fn(function* () {
          const before = records.length;
          let claim = yield* source.claim("worker:composition", "normal");
          // A different role can advance its waiting deadline first. Drive only already-due work like EffectWorker.
          for (let i = 0; !claim && i < 4; i++) {
            const next = yield* source.nextClaimableAt;
            if (
              Option.isNone(next) ||
              DateTime.toEpochMillis(next.value) > (yield* Clock.currentTimeMillis)
            )
              break;
            claim = yield* source.claim("worker:composition", "normal");
          }
          if (!claim)
            return yield* Effect.die(
              "No claim: " +
                JSON.stringify({
                  now: yield* Clock.currentTimeMillis,
                  work: yield* sql`SELECT kind,waiting,cancelled,due_at,intent_id FROM slp_role_work`,
                  slots: yield* sql`SELECT run_id,state FROM slp_turn_slots`,
                }),
            );
          yield* source.execute(claim);
          assert.equal(
            records.length,
            before + 1,
            JSON.stringify(
              yield* sql`SELECT state,last_error FROM slp_dispatch_intents WHERE intent_id=${claim.intent.intentId}`,
            ),
          );
          const r = records[before]!;
          const pinned = yield* gate.instruction(r.thread);
          if (!pinned) return yield* Effect.die("Missing pinned role");
          yield* gate.send(
            {
              ownership: "slp",
              threadId: r.thread,
              messageId: r.message.id,
              selection: { ...model, runtimeMode: "approval-required", interactionMode: "default" },
              launch: {
                providerInstanceId: instanceId,
                providerSessionId: "mcp:" + r.thread,
                nativeSessionId: sharedSession,
                runId: r.run.id,
                instruction: pinned.instruction,
                injectionMode: "codex.turn/start.additionalContext.application",
              },
            },
            Effect.void,
          );
          return r;
        });
        const finish = (r: Recorded) =>
          Effect.gen(function* () {
            yield* sql`UPDATE orchestration_v2_projection_runs SET status='completed',completed_at='now' WHERE run_id=${r.run.id}`;
            yield* sql`UPDATE orchestration_v2_projection_run_attempts SET status='completed' WHERE run_id=${r.run.id}`;
            yield* sql`UPDATE orchestration_v2_projection_provider_turns SET status='completed',completed_at='now' WHERE provider_turn_id=${"turn:" + r.run.id}`;
          });
        const caller = (r: Recorded, t: SlpCommand["target"]) =>
          uow.nativeContext(
            {
              credential: {
                threadId: r.thread,
                providerSessionId: "mcp:" + r.thread,
                providerInstanceId: instanceId,
              },
              live: Effect.succeed(true),
            },
            t,
          );
        const commit = (r: Recorded, c: SlpCommand) =>
          Effect.gen(function* () {
            return yield* uow.commit(c, yield* caller(r, c.target));
          });
        const lead = yield* dispatch();
        assert.equal(JSON.parse(lead.input.prompt).objective, create.payload.objective);
        assert.equal(
          JSON.parse(lead.input.prompt).actorId,
          (yield* view()).authority!.actors.find((a) => a.role === "Lead")!.actorId,
        );
        assert.deepEqual(yield* ui.commit(create), start);
        const engineers = (yield* view()).authority!.actors.filter((a) => a.role === "Engineer");
        const tasks = ["first", "second"].map((taskId) => ({
          projectId,
          missionId,
          taskId,
          contractVersion: 1,
          criterionVersion: 1,
          criteriaIds: ["unit"],
          dependencies: [],
        }));
        const graph = yield* commit(lead, {
          ...envelope("graph", 1),
          target,
          action: "slp.graph.update",
          payload: {
            projectId,
            missionId,
            graphVersion: 1,
            tasks,
            requiredTasks: ["first", "second"],
            criteria: [
              {
                id: "unit",
                oracleRef: '["node","--test","unit.mjs"]',
                expectedBehavior: "The function passes",
              },
              {
                id: "together",
                oracleRef: '["node","--test","both.mjs"]',
                expectedBehavior: "Both functions pass together",
              },
            ],
            integrationCriteria: ["together"],
          },
        });
        assert.equal(graph.actor?.threadId, lead.thread);
        const taskTarget = (n: number) => ({
          ...target,
          taskId: tasks[n]!.taskId,
          attemptId: "attempt:" + n,
        });
        for (const [n, engineer] of engineers.entries()) {
          const t = taskTarget(n),
            expectedVersion = (yield* view()).mission.version,
            assignmentId = "assignment:" + n;
          const prepared = yield* uow.prepareAssignment(
            { target: t, engineerId: engineer.actorId, expectedVersion, assignmentId },
            yield* caller(lead, t),
          );
          if (prepared.state !== "PREPARED")
            return yield* Effect.die("Failed Engineer preparation: " + prepared.reason);
          const assigned = yield* commit(lead, {
            ...envelope(prepared.operationKey, expectedVersion),
            action: "slp.task.assign",
            target: t,
            payload: {
              engineerId: engineer.actorId,
              assignmentId,
              workspaceRef: prepared.workspaceRef,
            },
          });
          assert.equal(assigned.actor?.threadId, lead.thread);
        }
        yield* finish(lead);
        const a = yield* dispatch(),
          b = yield* dispatch();
        assert.notEqual(a.cwd, b.cwd);
        assert.notEqual(a.thread, b.thread);
        assert.equal((yield* view()).runtime!.holders.length, 2);
        assert.equal(
          (yield* git(a.cwd, ["rev-parse", "--show-toplevel"])).trim().replaceAll("\\", "/"),
          a.cwd.replaceAll("\\", "/"),
        );
        const ta = JSON.parse(a.input.prompt).target as SlpCommand["target"];
        const idB = JSON.parse(b.input.prompt).engineerId as string;
        const peer = {
          ...envelope("peer", (yield* view()).mission.version),
          action: "slp.message.send" as const,
          target: ta,
          payload: { recipientId: idB, text: "Preserve marker B: 東京." },
        };
        const original = yield* commit(a, peer);
        assert.deepEqual(yield* commit(a, peer), original);
        const incident = {
          ...envelope("supervisor", (yield* view()).mission.version),
          action: "slp.supervisor.request" as const,
          target,
          payload: { reason: "Clarify shared output", evidenceRefs: [graph.operationId] },
        };
        yield* ui.commit(incident);
        assert.isUndefined(yield* source.claim("worker:composition", "normal"));
        assert.isUndefined(yield* source.claim("worker:composition", "normal"));
        yield* TestClock.adjust("61 seconds");
        assert.isUndefined(yield* source.claim("worker:composition", "normal"));
        assert.isUndefined(yield* source.claim("worker:composition", "normal"));
        assert.equal((yield* view()).incidents![0]!.state, "WAITING_FOR_CAPACITY");
        assert.equal((yield* view()).messages![0]!.state, "SENT");
        yield* finish(a);
        yield* TestClock.adjust("16 seconds");
        const supervisor = yield* dispatch();
        assert.equal(JSON.parse(supervisor.input.prompt).role, "Supervisor");
        assert.equal((yield* view()).runtime!.holders.length, 2);
        yield* finish(b);
        yield* TestClock.adjust("16 seconds");
        const continuation = yield* dispatch();
        assert.equal(continuation.thread, b.thread);
        assert.equal(JSON.parse(continuation.input.prompt).message.text, peer.payload.text);
        assert.equal((yield* view()).messages![0]!.state, "DELIVERED");
        assert.equal(records.length, 5);
        assert.isEmpty(yield* sql`PRAGMA foreign_key_check`);
      });
      yield* use.pipe(Effect.provide(application));
      // Recreate the production service scope over the same private database. An unavailable provider cannot prove quiescence.
      accountAvailable = false;
      yield* Effect.gen(function* () {
        const uow = yield* SlpCommandUow;
        const ui = makeSlpAuthenticatedHandler(
          {
            sessionId: AuthSessionId.make("operator:composition"),
            subject: "administrative-bootstrap",
            method: "browser-session-cookie",
            scopes: AuthAdministrativeClientScopes,
          },
          uow,
          () => Effect.succeed(true),
          new Set(),
          new Set(),
          environmentId,
        );
        const restored = yield* ui.readMission(target);
        assert.isTrue(restored.authority!.startPlan.ownsExecution);
        assert.equal(restored.messages![0]!.state, "DELIVERED");
        assert.deepEqual(restored.recovery?.allowedActions, ["stop"]);
        assert.isUndefined(
          yield* (yield* Work.SlpDispatchWorkSource).claim("worker:restart", "normal"),
        );
        assert.equal(records.length, 5);
      }).pipe(Effect.provide(Layer.fresh(application)));
    }).pipe(
      Effect.provide(
        Layer.mergeAll(Git.layer, Receipts.layer, Projects.layer, Outbox.layer).pipe(
          Layer.provideMerge(Sqlite.layerMemory),
          Layer.provideMerge(Config.layerTest(process.cwd(), { prefix: "slp-composition-" })),
          Layer.provideMerge(Layer.merge(NodeServices.layer, NodeCrypto.layer)),
        ),
      ),
    ),
);
