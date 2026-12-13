import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as Layer from "effect/Layer";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as ServerConfig from "../config.ts";
import {
  makeSlpIntegrationGitVerifier,
  whileIntegrationGitProofHeld,
} from "./integrations/SlpGitArtifact.ts";
import { makeSlpCommandUow, SlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { decodeSlpCommand, EnvironmentId, ThreadId, ProviderInstanceId } from "@t3tools/contracts";
import { HttpServer } from "effect/http";
import * as NetAddress from "effect/net/NetAddress";
import { ServerEnvironment } from "../environment/ServerEnvironment.ts";
import { McpInvocationContext } from "../mcp/McpInvocationContext.ts";
import * as McpSessions from "../mcp/McpSessionRegistry.ts";
import { HandlersLayer } from "../mcp/McpToolAccess.ts";
import { liveThreadsLayer } from "../mcp/McpToolAccess.testkit.ts";
import { domainLayer } from "../mcp/toolkits/slp/handlers.ts";
import { SlpDomainToolkit } from "../mcp/toolkits/slp/tools.ts";
import { makeSlpMissionReviewStore } from "./persistence/SlpMissionReviewStore.ts";
import { makeSlpMissionProofStore } from "./persistence/SlpMissionProofStore.ts";
import { createEvidenceBundle } from "./evidence/EvidenceBundle.ts";
import * as NodeSqlite from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as Deferred from "effect/Deferred";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import { SqlClient } from "effect/sql/SqlClient";
import { runMigrations } from "../persistence/Migrations.ts";
import { layerFromPath, layerMemory } from "../persistence/Sqlite.ts";
import { makeSlpRoleAuthority } from "./persistence/SlpRoleAuthority.ts";
import { makeSlpStageProducer } from "./integrations/SlpStageProducer.ts";
import { checkCorrectedHandback } from "./reviewFlow.testkit.ts";
import { makeSlpWorkspaceProjection } from "./persistence/SlpWorkspaceProjection.ts";
import { slpProofDigest } from "./domain/missions/MissionProof.ts";
import { seedPreR1Mission } from "./preR1Mission.testkit.ts";

it.live("verifies staging history and atomically completes the Mission", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    const projection = makeSlpWorkspaceProjection(sql);
    const role = makeSlpRoleAuthority(sql);
    const target = { projectId: "p", missionId: "m", taskId: null, generation: 0 };
    yield* sql.withTransaction(
      Effect.gen(function* () {
        yield* seedPreR1Mission(sql, "p", "m", "human");
        yield* role.create(target, "historical:m");
      }),
    );
    const [engineer] = yield* sql<{
      id: string;
    }>`SELECT actor_id AS id FROM slp_role_actors WHERE role='Engineer' LIMIT 1`;
    const writer = engineer!.id;
    const fs = yield* FileSystem.FileSystem,
      path = yield* Path.Path,
      spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
    const temp = yield* fs.realPath(
      yield* fs.makeTempDirectoryScoped({ prefix: "slp-stage-proof-" }),
    );
    const repository = path.join(temp, "project"),
      worktree = path.join(temp, "stage"),
      source = path.join(temp, "source");
    yield* fs.makeDirectory(repository);
    const git = (cwd: string, ...args: string[]) =>
      spawner.string(
        ChildProcess.make(
          "git",
          [
            "-c",
            "user.name=SLP Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgsign=false",
            ...args,
          ],
          { cwd },
        ),
      );
    yield* git(repository, "init", "-q", "-b", "main");
    yield* git(repository, "commit", "--allow-empty", "-qm", "baseline");
    const baseCommit = (yield* git(repository, "rev-parse", "HEAD")).trim();
    yield* git(repository, "worktree", "add", "-qb", "source", source, baseCommit);
    const add = Effect.fn(function* (cwd: string, name: string) {
      yield* fs.writeFileString(path.join(cwd, name), name + "\n");
      yield* git(cwd, "add", "--", name);
      yield* git(cwd, "commit", "-qm", name);
      return (yield* git(cwd, "rev-parse", "HEAD")).trim();
    });
    const two = yield* add(source, "two"),
      one = yield* add(source, "one");
    yield* git(repository, "worktree", "add", "-qb", "staging", worktree, baseCommit);
    const unrelated = yield* add(worktree, "unrelated");
    yield* git(worktree, "reset", "--hard", two);
    const partial = yield* add(worktree, "partial");
    yield* git(worktree, "reset", "--hard", baseCommit);
    yield* git(worktree, "read-tree", "--reset", "-u", one);
    yield* git(worktree, "commit", "-qm", "same bytes without source parents");
    const equalFiles = (yield* git(worktree, "rev-parse", "HEAD")).trim();
    yield* git(worktree, "reset", "--hard", baseCommit);
    yield* git(worktree, "merge", "--no-ff", "-qm", "merge two", two);
    yield* git(worktree, "merge", "--no-ff", "-qm", "merge one", one);
    const committed = (yield* git(worktree, "rev-parse", "HEAD")).trim();
    const revisedCommit = yield* add(worktree, "revision");
    yield* git(worktree, "reset", "--hard", committed);
    const capture = Effect.fn(function* (commit: string) {
      const file = path.join(temp, "patch-" + commit);
      yield* git(
        worktree,
        "diff",
        "--binary",
        "--full-index",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--output=" + file,
        baseCommit,
        commit,
        "--",
      );
      const patch = yield* fs.readFile(file);
      const manifest = {
        schemaVersion: 1 as const,
        baseCommit,
        commit,
        tree: (yield* git(worktree, "rev-parse", commit + "^{tree}")).trim(),
        patchDigest: slpProofDigest(patch),
      };
      return { patch, manifest, digest: slpProofDigest(JSON.stringify(manifest)) };
    });
    const snapshots = new Map(
      (yield* Effect.forEach(
        [one, two, baseCommit, committed, revisedCommit, unrelated, partial, equalFiles],
        capture,
      )).map((s) => [s.manifest.commit, s]),
    );
    const artifact = snapshots.get(committed)!.manifest;
    const digest = slpProofDigest(JSON.stringify(artifact));
    const pinFor = (taskId: string) => {
      const commit = (
        { one, two, optional: baseCommit, stage: committed } as Record<string, string>
      )[taskId]!;
      return {
        taskId,
        attemptId: "first",
        contractVersion: 1,
        criterionVersion: 1,
        acceptedCommit: commit,
        artifactDigest: snapshots.get(commit)!.digest,
      };
    };
    // The accepted merge order differs from both the graph and the canonical completion manifest.
    const acceptedHeads = ["two", "one"].map(pinFor);
    const requiredTasks = ["one", "two"];
    const taskIds = [...requiredTasks, "optional"];
    const graph = {
      projectId: "p",
      missionId: "m",
      graphVersion: 1,
      requiredTasks,
      tasks: taskIds.map((taskId) => ({
        projectId: "p",
        missionId: "m",
        taskId,
        contractVersion: 1,
        criterionVersion: 1,
        criteriaIds: ["c"],
        dependencies: [],
      })),
      criteria: [{ id: "c", oracleRef: "check", expectedBehavior: "works" }],
      integrationCriteria: ["c"],
    };
    const op = (id: string) =>
      sql`INSERT INTO slp_operations VALUES(${id},'p','m','owner','fixture',${id},'hash','{}')`;
    yield* sql`INSERT INTO slp_mission_graphs VALUES('p','m',1,'historical:m',${JSON.stringify(graph)})`;
    const acceptTask = Effect.fn(function* (taskId: string, graphVersion: number) {
      const pin = pinFor(taskId);
      const { manifest: snapshot, patch } = snapshots.get(pin.acceptedCommit)!;
      const reviewId = "review:" + taskId;
      yield* op(reviewId);
      yield* sql`INSERT INTO slp_tasks VALUES('p','m',${taskId},'first','ACCEPTED')`;
      yield* sql`INSERT INTO slp_attempts VALUES('p','m',${taskId},'first')`;
      yield* sql`INSERT INTO slp_assignments VALUES(${"assignment:" + taskId},'p','m',${taskId},'first',${writer},${"ws:" + taskId},0,1)`;
      yield* sql`INSERT INTO slp_mission_review_attempts(project_id,mission_id,task_id,attempt_id,graph_version,base_commit,contract_version,criterion_version,assignment_id,engineer_id,workspace_ref,dependencies_json,handback_json,artifact_patch,review_id,review_decision_json,acceptance_json)
      VALUES('p','m',${taskId},'first',${graphVersion},${baseCommit},1,1,${"assignment:" + taskId},${writer},${"ws:" + taskId},'[]',
      ${JSON.stringify({ commit: pin.acceptedCommit, artifact: snapshot, artifactDigest: pin.artifactDigest })},${patch},${reviewId},
      ${JSON.stringify({ verdict: "PASS", reviewId, reviewedCommit: pin.acceptedCommit, artifactDigest: pin.artifactDigest, applied: true })},
      ${JSON.stringify({ ...pin, projectId: "p", missionId: "m", acceptanceId: reviewId, dependencies: [], reviewId })})`;
    });
    for (const taskId of taskIds) yield* acceptTask(taskId, 1);
    const [lead] = yield* sql<{
      id: string;
    }>`SELECT actor_id AS id FROM slp_role_actors WHERE role='Lead'`;
    const receipt = (operationId: string, action: string, intentId: string, attemptId: string) =>
      JSON.stringify({
        operationId,
        action,
        projectId: "p",
        missionId: "m",
        generation: 0,
        actor: { role: "Lead", actorId: lead!.id, taskId: "stage", attemptId },
        intentIds: [intentId],
      });
    yield* sql`INSERT INTO slp_operations VALUES('integration','p','m','owner','slp.integration.assign','integration','hash',${receipt("integration", "slp.integration.assign", "i", "first")})`;
    const assign = {
      schemaVersion: 1 as const,
      commandId: "cmd",
      operationKey: "key",
      correlationId: "cor",
      expectedVersion: 1,
      action: "slp.integration.assign" as const,
      target: { ...target, taskId: "stage", attemptId: "first" },
      payload: { engineerId: writer, criteriaIds: ["c"], acceptedHeads },
    };
    for (const heads of [
      [pinFor("one")],
      [...acceptedHeads, pinFor("optional")],
      [pinFor("one"), pinFor("optional")],
      [pinFor("one"), pinFor("one")],
      [pinFor("one"), pinFor("stage")],
      [pinFor("two"), { ...pinFor("one"), acceptedCommit: committed }],
    ]) {
      assert.isTrue(
        (yield* Effect.flip(
          projection.planIntegration(
            { ...assign, payload: { ...assign.payload, acceptedHeads: heads } },
            "integration",
          ),
        )) instanceof Error,
      );
      assert.isEmpty(yield* sql`SELECT 1 FROM slp_integration_plans`);
    }
    for (const taskId of taskIds) {
      assert.isTrue(
        (yield* Effect.flip(
          projection.planIntegration(
            { ...assign, target: { ...assign.target, taskId } },
            "integration",
          ),
        )) instanceof Error,
      );
      assert.isEmpty(yield* sql`SELECT 1 FROM slp_task_lineages WHERE task_id=${taskId}`);
    }
    assert.isTrue(
      (yield* Effect.flip(
        projection.planIntegration(
          {
            ...assign,
            target: { ...assign.target, taskId: "two" },
            payload: { ...assign.payload, acceptedHeads: [pinFor("one")] },
          },
          "integration",
        ),
      )) instanceof Error,
    );
    assert.isEmpty(yield* sql`SELECT 1 FROM slp_integration_plans`);
    yield* projection.planIntegration(assign, "integration");
    const stagedGraph = {
      ...graph,
      graphVersion: 2,
      requiredTasks: [...requiredTasks, "stage"],
      tasks: [...graph.tasks, { ...graph.tasks[0]!, taskId: "stage" }],
    };
    yield* sql`INSERT INTO slp_mission_graphs VALUES('p','m',2,'integration',${JSON.stringify(stagedGraph)})`;
    yield* acceptTask("stage", 2);
    yield* op("complete");
    const manifest = {
      projectId: "p",
      missionId: "m",
      schemaVersion: 1,
      graphVersion: 2,
      requiredTasks: stagedGraph.requiredTasks.map(pinFor),
    };
    yield* sql`INSERT INTO slp_mission_completions VALUES('p','m','complete','{}',${JSON.stringify(manifest)})`;
    yield* sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,assignment_id,environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
    VALUES('b','p','m','assignment:stage','env','thread',0,1,'grant','lease')`;
    yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,scripts_json,created_at,updated_at) VALUES('p','fixture',${repository},'[]','now','now')`;
    yield* sql`INSERT INTO slp_resource_hosts VALUES('host',1,0)`;
    yield* sql`INSERT INTO slp_resource_reservations(lease_id,allocation_id,project_id,mission_id,mission_generation,environment_id,principal,operation_key,host_id,host_epoch,server_epoch,state,expiry,lease_json,binding_id,assignment_id)
      VALUES('lease','alloc','p','m',0,'env',${writer},'resource','host',1,'epoch','ACTIVE',9999999999999,
      '{"id":"lease","state":"ACTIVE","expiry":9999999999999,"fencingToken":2,"allocationEvidence":{"manifestDigest":"manifest"}}','b','assignment:stage')`;
    const verifyGit = yield* makeSlpIntegrationGitVerifier;
    const workspace = {
      type: "existing_worktree",
      branch: "staging",
      worktreePath: worktree,
    };
    yield* sql`INSERT INTO orchestration_v2_projection_threads(thread_id,project_id,title,default_provider,runtime_mode,interaction_mode,active_provider_thread_id,created_at,updated_at,payload_json,provider_instance_id)
      VALUES('thread','p','stage','codex','approval-required','default','pt','now','now',${JSON.stringify(workspace)},'instance')`;
    yield* sql`INSERT INTO orchestration_v2_projection_provider_sessions(provider_session_id,thread_id,provider,status,updated_at,payload_json,provider_instance_id)
      VALUES('provider-session','thread','codex','ready','now','{}','instance')`;
    yield* sql`INSERT INTO orchestration_v2_projection_provider_threads(provider_thread_id,thread_id,provider,provider_session_id,status,updated_at,payload_json,provider_instance_id)
      VALUES('pt','thread','codex','provider-session','idle','now','{"nativeThreadRef":{"strength":"strong","nativeId":"native-thread"}}','instance')`;
    const recordTurn = Effect.fn(function* (
      intent: string,
      operation: string,
      ordinal: number,
      source: string | null,
    ) {
      const run = "run:" + intent,
        command = "cmd:" + intent,
        message = "msg:" + intent,
        turn = "turn:" + intent,
        attempt = "native-attempt:" + intent;
      const packet = JSON.stringify({
        environmentId: "env",
        input: source ? { thread: "thread" } : { launch: { workspace } },
        plan: {
          bindingId: "b",
          workspaceBase: baseCommit,
          ...(source
            ? {
                revision: {
                  sourceIntentId: source,
                  engineerId: writer,
                  assignmentId: "assignment:stage",
                  taskId: "stage",
                  workspaceRef: "ws:stage",
                  commit: committed,
                  nativeThreadId: "native-thread",
                },
              }
            : {}),
        },
      });
      yield* sql`INSERT INTO slp_dispatch_intents(intent_id,operation_id,binding_id,project_id,mission_id,generation,action,state,thread_id,command_id,message_id,source_intent_id,frozen_json,forward_payload_digest,available_at,native_receipt_ref,native_run_id)
        VALUES(${intent},${operation},'b','p','m',0,${source ? "continue" : "start"},'ACCEPTED','thread',${command},${message},${source},${packet},${slpProofDigest(packet)},'now',${command},${run})`;
      yield* sql`INSERT INTO slp_message_permits VALUES('thread',${message},${intent},'b','ENQUEUED')`;
      yield* sql`INSERT INTO orchestration_command_receipts(command_id,aggregate_kind,aggregate_id,command_type,accepted_at,result_sequence,status)
        VALUES(${command},'thread','thread',${source ? "message.dispatch" : "thread.create"},'now',${ordinal},'accepted')`;
      yield* sql`INSERT INTO slp_turn_slots VALUES('p','m',0,${writer},'thread',${message},${run},'mcp-session','provider-session','instance','b','RELEASED',1)`;
      yield* sql`INSERT INTO slp_role_launches VALUES(${writer},${run},'thread',0,1,'digest','developer',${operation},'mcp-session')`;
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,provider_instance_id,provider_thread_id,status,requested_at,completed_at,payload_json)
        VALUES(${run},'thread',${ordinal},'codex','instance','pt','completed','now','now',${JSON.stringify({ activeAttemptId: attempt, userMessageId: message })})`;
      yield* sql`INSERT INTO orchestration_v2_projection_messages(message_id,thread_id,run_id,role,streaming,created_at,updated_at,payload_json)
        VALUES(${message},'thread',${run},'user',0,'now','now','{}')`;
      yield* sql`INSERT INTO orchestration_v2_projection_run_attempts(attempt_id,thread_id,run_id,attempt_ordinal,root_node_id,provider,provider_thread_id,provider_turn_id,status,payload_json,provider_instance_id)
        VALUES(${attempt},'thread',${run},1,'node','codex','pt',${turn},'completed','{}','instance')`;
      yield* sql`INSERT INTO orchestration_v2_projection_provider_turns(provider_turn_id,thread_id,provider_thread_id,node_id,run_attempt_id,ordinal,status,completed_at,payload_json)
        VALUES(${turn},'thread','pt','node',${attempt},${ordinal},'completed','now',${JSON.stringify({ runAttemptId: attempt, nativeTurnRef: { strength: "strong", nativeId: turn } })})`;
      yield* sql`UPDATE slp_runtime_bindings SET native_run_id=${run} WHERE binding_id='b'`;
    });
    yield* recordTurn("i", "integration", 1, null);
    const result = {
      taskId: "stage",
      attemptId: "first",
      branch: "staging",
      baseCommit,
      commit: committed,
      artifactDigest: digest,
      acceptedHeads,
      runInstructions: "npm run dev",
    };
    const publish = Effect.fn(function* (candidate: typeof result, operation = "complete") {
      const snapshot = yield* sql.withTransaction(projection.integrationTarget(target, operation));
      const proof = yield* verifyGit(snapshot);
      yield* projection.saveIntegration(target, candidate, operation, proof);
    }, Effect.scoped);
    for (const invalid of [
      { ...result, branch: "main" },
      { ...result, acceptedHeads: [...acceptedHeads].reverse() },
      { ...result, commit: baseCommit },
    ]) {
      assert.isTrue((yield* Effect.flip(publish(invalid))) instanceof Error);
      assert.isUndefined(yield* projection.integration(target));
    }
    const rejected = Effect.fn(function* (candidate: typeof result = result) {
      const error = yield* Effect.flip(publish(candidate));
      assert.propertyVal(error, "code", "STALE_EVIDENCE");
      assert.isUndefined(yield* projection.integration(target));
    });
    for (const state of ["PREPARED", "REJECTED", "UNCERTAIN"]) {
      yield* sql`UPDATE slp_dispatch_intents SET state=${state} WHERE intent_id='i'`;
      yield* rejected();
    }
    yield* sql`UPDATE slp_dispatch_intents SET state='ACCEPTED' WHERE intent_id='i'`;
    yield* op("ordinary");
    yield* sql`UPDATE slp_dispatch_intents SET operation_id='ordinary' WHERE intent_id='i'`;
    yield* rejected();
    yield* sql`UPDATE slp_dispatch_intents SET operation_id='integration' WHERE intent_id='i'`;
    yield* sql`UPDATE orchestration_command_receipts SET status='rejected' WHERE command_id='cmd:i'`;
    yield* rejected();
    yield* sql`UPDATE orchestration_command_receipts SET status='accepted' WHERE command_id='cmd:i'`;
    yield* sql`UPDATE orchestration_v2_projection_threads SET payload_json=${JSON.stringify({ ...workspace, worktreePath: "/source" })}`;
    yield* rejected();
    yield* sql`UPDATE orchestration_v2_projection_threads SET payload_json=${JSON.stringify(workspace)}`;
    yield* sql`UPDATE slp_mission_review_attempts SET workspace_ref='ws:stage' WHERE task_id='one'`;
    yield* rejected();
    yield* sql`UPDATE slp_mission_review_attempts SET workspace_ref='ws:one' WHERE task_id='one'`;

    yield* sql`UPDATE orchestration_v2_projection_provider_threads SET provider_session_id='unrelated-session' WHERE provider_thread_id='pt'`;
    yield* rejected();
    yield* sql`UPDATE orchestration_v2_projection_provider_threads SET provider_session_id='provider-session' WHERE provider_thread_id='pt'`;
    const incomplete = [pinFor("one")];
    // Simulate an incomplete older producer. Agreement between an incomplete plan and a result cannot authorize publication.
    yield* sql`UPDATE slp_integration_plans SET accepted_heads_json=${JSON.stringify(incomplete)}`;
    assert.isTrue(
      (yield* Effect.flip(publish({ ...result, acceptedHeads: incomplete }))) instanceof Error,
    );
    yield* sql`UPDATE slp_integration_plans SET accepted_heads_json=${JSON.stringify(acceptedHeads)}`;
    for (const pins of [
      [pinFor("one"), pinFor("stage")],
      [pinFor("one"), { ...pinFor("two"), acceptedCommit: committed }, pinFor("stage")],
      [...manifest.requiredTasks, pinFor("optional")],
    ]) {
      yield* sql`UPDATE slp_mission_completions SET manifest_json=${JSON.stringify({ ...manifest, requiredTasks: pins })}`;
      assert.isTrue((yield* Effect.flip(publish(result))) instanceof Error);
      assert.isUndefined(yield* projection.integration(target));
    }
    yield* sql`UPDATE slp_mission_completions SET manifest_json=${JSON.stringify(manifest)}`;
    assert.propertyVal(
      yield* Effect.flip(projection.saveIntegration(target, result, "complete")),
      "code",
      "STALE_EVIDENCE",
    );
    const snapshot = yield* projection.integrationTarget(target, "complete");
    for (const variation of [
      { repository: worktree },
      { worktree: source },
      { branch: "source" },
      { worktree: path.join(temp, "missing") },
    ])
      assert.propertyVal(
        yield* Effect.flip(Effect.scoped(verifyGit({ ...snapshot, ...variation }))),
        "code",
        "STALE_EVIDENCE",
      );
    const locked = yield* Deferred.make<void>();
    const waiting = yield* Effect.scoped(
      Effect.gen(function* () {
        yield* verifyGit(snapshot);
        yield* Deferred.succeed(locked, undefined);
        yield* Effect.never;
      }),
    ).pipe(Effect.forkChild);
    yield* Deferred.await(locked).pipe(Effect.timeout("10 seconds"));
    assert.propertyVal(
      yield* Effect.flip(Effect.scoped(verifyGit(snapshot))),
      "code",
      "STALE_EVIDENCE",
    );
    yield* Fiber.interrupt(waiting);
    // A real prepared Git process exits on a malformed protocol command. Losing the fence must roll back SQLite.
    yield* Effect.scoped(
      Effect.gen(function* () {
        const terminate = yield* Deferred.make<void>(),
          written = yield* Deferred.make<void>();
        const driver = yield* GitVcsDriver.GitVcsDriver;
        const verifyWithFault = yield* makeSlpIntegrationGitVerifier.pipe(
          Effect.provideService(GitVcsDriver.GitVcsDriver, {
            ...driver,
            execute: (input) => {
              if (
                input.operation !== "slp.integration.holdHead" ||
                !input.stdin ||
                typeof input.stdin === "string"
              )
                return driver.execute(input);
              const crash = Stream.fromEffect(
                Deferred.await(terminate).pipe(Effect.as("invalid-fixture-command\n")),
              );
              return driver.execute({ ...input, stdin: Stream.merge(input.stdin, crash) });
            },
          }),
        );
        const proof = yield* verifyWithFault(snapshot);
        const transaction = yield* whileIntegrationGitProofHeld(
          proof,
          sql.withTransaction(
            Effect.gen(function* () {
              yield* op("in-flight");
              yield* Deferred.succeed(written, undefined);
              return yield* Effect.never;
            }),
          ),
        ).pipe(Effect.result, Effect.forkChild);
        yield* Deferred.await(written).pipe(Effect.timeout("10 seconds"));
        yield* Deferred.succeed(terminate, undefined);
        const failed = yield* Fiber.join(transaction).pipe(Effect.timeout("10 seconds"));
        assert.equal(failed._tag, "Failure");
        assert.isEmpty(yield* sql`SELECT 1 FROM slp_operations WHERE operation_id='in-flight'`);
      }),
    );
    // The interrupted and contending readers released the native reference transaction.
    const expired = yield* Effect.scoped(
      Effect.gen(function* () {
        const proof = yield* verifyGit(snapshot);
        assert.propertyVal(
          yield* Effect.flip(
            projection.saveIntegration(target, result, "complete", { receipt: proof.receipt }),
          ),
          "code",
          "STALE_EVIDENCE",
        );
        const run = yield* spawner.spawn(
          ChildProcess.make(
            "git",
            [
              "-c",
              "core.filesRefLockTimeout=0",
              "update-ref",
              "refs/heads/staging",
              two,
              committed,
            ],
            { cwd: worktree },
          ),
        );
        assert.notEqual(Number(yield* run.exitCode), 0);
        yield* sql`UPDATE slp_missions SET version=version+1 WHERE mission_id='m'`;
        assert.propertyVal(
          yield* Effect.flip(projection.saveIntegration(target, result, "complete", proof)),
          "code",
          "STALE_EVIDENCE",
        );
        yield* sql`UPDATE slp_missions SET version=version-1 WHERE mission_id='m'`;
        yield* sql`UPDATE slp_mission_review_attempts SET review_request_json='{}' WHERE task_id='stage' AND attempt_id='first'`;
        assert.propertyVal(
          yield* Effect.flip(projection.saveIntegration(target, result, "complete", proof)),
          "code",
          "STALE_EVIDENCE",
        );
        yield* sql`UPDATE slp_mission_review_attempts SET review_request_json=NULL WHERE task_id='stage' AND attempt_id='first'`;
        yield* op("foreign-operation");
        yield* sql`UPDATE slp_mission_completions SET operation_id='foreign-operation'`;
        assert.propertyVal(
          yield* Effect.flip(
            projection.saveIntegration(target, result, "foreign-operation", proof),
          ),
          "code",
          "STALE_EVIDENCE",
        );
        yield* sql`UPDATE slp_mission_completions SET operation_id='complete'`;
        return proof;
      }),
    );
    assert.propertyVal(
      yield* Effect.flip(projection.saveIntegration(target, result, "complete", expired)),
      "code",
      "STALE_EVIDENCE",
    );
    assert.isUndefined(yield* projection.integration(target));
    yield* publish(result);
    assert.deepEqual(yield* projection.integration(target), result);

    // Replay the fixture with a requested revision and its reviewed follow-up as the final attempt.
    yield* sql`DELETE FROM slp_integration_results`;
    yield* sql`INSERT INTO slp_attempts VALUES('p','m','stage','revised')`;
    yield* sql`UPDATE slp_assignments SET attempt_id='revised' WHERE assignment_id='assignment:stage'`;
    yield* sql`UPDATE slp_tasks SET current_attempt_id='revised' WHERE task_id='stage'`;
    yield* sql`INSERT INTO slp_operations VALUES('revise','p','m','owner','slp.task.revise','revise','hash',${receipt("revise", "slp.task.revise", "i2", "first")})`;
    yield* op("review:revised");
    const { manifest: revisedArtifact, patch } = snapshots.get(revisedCommit)!;
    const revisedDigest = slpProofDigest(JSON.stringify(revisedArtifact));
    const revisedResult = {
      ...result,
      attemptId: "revised",
      commit: revisedCommit,
      artifactDigest: revisedDigest,
    };
    const revisedPin = {
      ...pinFor("stage"),
      attemptId: "revised",
      acceptedCommit: revisedCommit,
      artifactDigest: revisedDigest,
    };
    const revisedReview = "review:revised";
    yield* sql`INSERT INTO slp_mission_review_attempts(project_id,mission_id,task_id,attempt_id,previous_attempt_id,graph_version,base_commit,
      contract_version,criterion_version,assignment_id,engineer_id,workspace_ref,dependencies_json,revision_json,handback_json,artifact_patch,review_id,review_decision_json,acceptance_json)
      VALUES('p','m','stage','revised','first',2,${baseCommit},1,1,'assignment:stage',${writer},'ws:stage','[]',
        ${JSON.stringify({ operationId: "revise", leadId: lead!.id })},
        ${JSON.stringify({ commit: revisedCommit, artifact: revisedArtifact, artifactDigest: revisedDigest })},${patch},${revisedReview},
        ${JSON.stringify({ verdict: "PASS", reviewId: revisedReview, reviewedCommit: revisedCommit, artifactDigest: revisedDigest, applied: true })},
        ${JSON.stringify({ ...revisedPin, projectId: "p", missionId: "m", acceptanceId: revisedReview, dependencies: [], reviewId: revisedReview })})`;
    yield* sql`UPDATE slp_mission_review_attempts SET acceptance_json=NULL,review_decision_json=json_set(review_decision_json,'$.verdict','REQUEST_CHANGES')
      WHERE task_id='stage' AND attempt_id='first'`;
    yield* sql`UPDATE slp_mission_completions SET manifest_json=${JSON.stringify({ ...manifest, requiredTasks: [pinFor("one"), pinFor("two"), revisedPin] })}`;
    yield* rejected(revisedResult);
    yield* recordTurn("i2", "revise", 2, "i");
    yield* sql`UPDATE slp_mission_review_attempts SET previous_attempt_id=NULL WHERE task_id='stage' AND attempt_id='revised'`;
    yield* rejected(revisedResult);
    yield* sql`UPDATE slp_mission_review_attempts SET previous_attempt_id='first' WHERE task_id='stage' AND attempt_id='revised'`;
    yield* git(worktree, "reset", "--hard", revisedCommit);
    yield* publish(revisedResult);
    assert.deepEqual(yield* projection.integration(target), revisedResult);
    yield* sql`DELETE FROM slp_integration_results`;
    yield* sql`DELETE FROM slp_mission_completions`;
    yield* sql`UPDATE slp_missions SET status='RUNNING' WHERE mission_id='m'`;
    const commandTarget = { ...target, attemptId: null };
    const registry = yield* McpSessions.__testing.make({ now: () => 1000 }).pipe(
      Effect.provideService(
        HttpServer.HttpServer,
        HttpServer.HttpServer.of({
          address: NetAddress.inetAddressFromIpStringUnsafe("127.0.0.1", 43123),
          serve: (() =>
            Effect.die(
              "fixture does not bind a socket",
            )) as HttpServer.HttpServer["Service"]["serve"],
        }),
      ),
      Effect.provideService(
        ServerEnvironment,
        ServerEnvironment.of({
          getEnvironmentId: Effect.succeed(EnvironmentId.make("env")),
          getDescriptor: Effect.die("unused"),
        }),
      ),
    );
    const issued = yield* registry.issue({
      threadId: ThreadId.make("thread:lead"),
      providerInstanceId: ProviderInstanceId.make("codex"),
    });
    const invocation = yield* registry.resolve(
      issued.config.authorizationHeader.slice("Bearer ".length),
    );
    if (!invocation) throw new Error("Missing issued fixture credential");
    const credential = invocation.thread;
    yield* role.planThread(
      commandTarget,
      lead!.id,
      "historical:m",
      null,
      credential.threadId,
      credential.providerInstanceId,
    );
    const [pin] = yield* sql<{
      digest: string;
    }>`SELECT p.digest FROM slp_mission_prompt_pins m JOIN slp_role_prompts p USING(project_id,role,version) WHERE m.role='Lead'`;
    yield* role.bindLaunch(
      credential,
      "lead-run",
      pin!.digest,
      "codex.turn/start.additionalContext.application",
    );
    const native = { credential, live: registry.isLiveThreadCaller(credential) };
    const runCompletion = Effect.fn(function* (
      name: string,
      candidateCommit: string,
      currentHead: string,
      outcome: "pass" | "refuse" | "drift",
    ) {
      const sql = yield* SqlClient;
      yield* sql`PRAGMA foreign_keys=ON`;
      const projection = makeSlpWorkspaceProjection(sql);
      if (name === "fast-forward") {
        yield* git(worktree, "reset", "--hard", baseCommit);
        for (const source of acceptedHeads)
          yield* git(worktree, "merge", "--ff-only", source.acceptedCommit);
        assert.equal((yield* git(worktree, "rev-parse", "HEAD")).trim(), currentHead);
      } else yield* git(worktree, "reset", "--hard", currentHead);
      const stage = snapshots.get(candidateCommit)!;
      const candidateArtifact = stage.manifest;
      const candidateResult = {
        ...revisedResult,
        commit: candidateCommit,
        artifactDigest: stage.digest,
      };
      const candidatePin = {
        ...revisedPin,
        acceptedCommit: candidateCommit,
        artifactDigest: stage.digest,
      };
      yield* sql`UPDATE slp_mission_review_attempts SET handback_json=${JSON.stringify({ commit: candidateCommit, artifact: candidateArtifact, artifactDigest: stage.digest, runInstructions: candidateResult.runInstructions })},
        artifact_patch=${stage.patch},acceptance_json=json_set(acceptance_json,'$.acceptedCommit',${candidateCommit},'$.artifactDigest',${stage.digest}),
        review_decision_json=json_set(review_decision_json,'$.reviewedCommit',${candidateCommit},'$.artifactDigest',${stage.digest})
        WHERE task_id='stage' AND attempt_id='revised'`;
      const bindings = makeSlpRuntimeBindings(sql),
        gate = yield* makeSlpNativeSendGate(bindings);
      const intents = makeSlpIntentStore(sql, { serverEpoch: "epoch", bindings });
      const reservations = makeSlpResourceReservations(sql, "epoch", gate.withMission);
      let captures = 0;
      let fault: "version" | "generation" | "pins" | "lease" | "attempt" | "head" | undefined;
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
        {
          execute: () => Effect.succeed([]),
          read: () => Effect.succeed({}),
          completionResult: makeSlpStageProducer(sql, gate, () => Effect.succeed(false), intents, bindings).completionResult,
        },
        undefined,
        (candidate) =>
          Effect.gen(function* () {
            captures++;
            assert.isFalse((yield* Effect.serviceOption(sql.transactionService))._tag === "Some");
            if (fault === "head")
              yield* git(worktree, "reset", "--hard", committed).pipe(Effect.orDie);
            const witness = yield* verifyGit(candidate);
            if (fault === "version")
              yield* sql`UPDATE slp_missions SET version=version+1 WHERE mission_id='m'`.pipe(
                Effect.orDie,
              );
            if (fault === "generation")
              yield* sql`UPDATE slp_missions SET generation=1 WHERE mission_id='m'`.pipe(
                Effect.orDie,
              );
            if (fault === "pins")
              yield* sql`UPDATE slp_integration_plans SET accepted_heads_json=${JSON.stringify([...acceptedHeads].reverse())}`.pipe(
                Effect.orDie,
              );
            if (fault === "lease")
              yield* sql`UPDATE slp_resource_reservations SET lease_json=json_set(lease_json,'$.fencingToken',9)`.pipe(
                Effect.orDie,
              );
            if (fault === "attempt")
              yield* sql`UPDATE slp_tasks SET current_attempt_id='first' WHERE task_id='stage'`.pipe(
                Effect.orDie,
              );
            return witness;
          }),
      );
      const bound = yield* uow.nativeContext(native, commandTarget);
      const completionPins = [pinFor("one"), candidatePin, pinFor("two")];
      const outputManifestDigest = slpProofDigest(
        JSON.stringify({ ...manifest, requiredTasks: completionPins }),
      );
      const controller = "controller",
        environmentRef = "fixture",
        command = "git status";
      const bundle = createEvidenceBundle(
        { principalId: controller, role: "TEST_CONTROLLER" },
        [],
        {
          schemaVersion: 1,
          executionId: "test",
          caseId: "c",
          requirementIds: ["R1-S15"],
          scope: "D1",
          verdict: "PASS",
          capabilityState: "SUPPORTED",
          candidateCommit: candidateCommit,
          packageDigest: outputManifestDigest,
          specDigest: digest,
          fixtureDigest: digest,
          oracleVersion: "fixture",
          environment: {
            os: "test",
            architecture: "test",
            hostAlias: environmentRef,
            backend: "fixture",
            backendVersion: "1",
            imageDigest: null,
            runtimeVersions: [],
            toolchainManifestDigest: digest,
            permissionManifestDigest: digest,
          },
          resourceLeaseId: null,
          dependencyModes: [{ dependency: "native", mode: "LOCAL_FIXTURE", version: "1" }],
          actions: [{ argv: ["git", "status"], cwd: worktree, exitCode: 0 }],
          expected: "fixture",
          actual: "fixture",
          independentOracle: "fixture",
          startedAt: "2026-01-01T00:00:00Z",
          endedAt: "2026-01-01T00:00:01Z",
          blocker: null,
          limitations: ["Native execution is a fixture."],
        },
        [
          {
            id: "output",
            producer: controller,
            bytes: Buffer.from("fixture"),
            mediaType: "text/plain",
            digest: slpProofDigest("fixture"),
            redactionChecked: true,
          },
        ],
      );
      const published = yield* makeSlpMissionProofStore(sql).record(
        controller,
        {
          ...target,
          subject: {
            kind: "mission-integration",
            graphVersion: 2,
            criterionId: "c",
            outputManifestDigest,
          },
          bundleBase64: bundle.bytes.toString("base64"),
          bundleDigest: bundle.digest,
        },
        bundle.bytes,
      );
      const complete = {
        schemaVersion: 1,
        commandId: "complete-cmd",
        operationKey: "finish",
        correlationId: "cor",
        expectedVersion: 1,
        action: "slp.mission.complete",
        target: commandTarget,
        payload: {
          graphVersion: 2,
          outputManifestDigest,
          requiredTasks: completionPins,
          integrationEvidence: [
            {
              criterionId: "c",
              verdict: "PASS",
              evidenceRef: published.evidenceRef,
              environmentRef,
              command,
            },
          ],
        },
      };
      const reviewed = yield* makeSlpMissionReviewStore(sql, intents, bindings).read(
        target,
        "human",
        "human",
        true,
      );
      assert.equal(reviewed.outputManifest?.digest, outputManifestDigest);
      const decodedComplete = decodeSlpCommand(complete);
      assert.equal(decodedComplete.action, "slp.mission.complete");
      const noPublication = Effect.fn(function* () {
        assert.isEmpty(
          yield* sql`SELECT 1 FROM slp_operations WHERE action='slp.mission.complete'`,
        );
        assert.isEmpty(yield* sql`SELECT 1 FROM slp_integration_results`);
        assert.isEmpty(yield* sql`SELECT 1 FROM slp_mission_completions`);
        assert.deepEqual(yield* sql`SELECT status FROM slp_missions`, [{ status: "RUNNING" }]);
      });
      if (outcome === "refuse") {
        assert.propertyVal(
          yield* Effect.flip(uow.commit(complete, bound)),
          "code",
          "STALE_EVIDENCE",
          name,
        );
        assert.equal(captures, 1);
        yield* noPublication();
        return;
      }
      const faults =
        outcome === "drift"
          ? (["version", "generation", "pins", "lease", "attempt", "head"] as const)
          : [];
      for (fault of faults) {
        const failed = yield* Effect.flip(uow.commit(complete, bound));
        const expected =
          fault === "attempt"
            ? ["PROOF_REQUIRED", "STALE_EVIDENCE"]
            : ["VERSION_CONFLICT", "SCOPE_DENIED", "STALE_GENERATION", "STALE_EVIDENCE"];
        assert.include(expected, failed.code, JSON.stringify({ fault, detail: failed.detail }));
        yield* noPublication();
        yield* sql`UPDATE slp_missions SET version=1,generation=0 WHERE mission_id='m'`;
        yield* sql`UPDATE slp_integration_plans SET accepted_heads_json=${JSON.stringify(acceptedHeads)}`;
        yield* sql`UPDATE slp_resource_reservations SET lease_json=json_set(lease_json,'$.fencingToken',2)`;
        yield* sql`UPDATE slp_tasks SET current_attempt_id='revised' WHERE task_id='stage'`;
        yield* git(worktree, "reset", "--hard", candidateCommit);
      }
      fault = undefined;
      const mcp = Effect.gen(function* () {
        const toolkit = yield* SlpDomainToolkit;
        const responses = yield* toolkit
          .handle("t3_slp_commit", { command: decodedComplete })
          .pipe(Stream.unwrap, Stream.runCollect);
        const receipt = responses.at(-1)?.result;
        if (!receipt || !("version" in receipt))
          throw new Error("MCP completion failed: " + JSON.stringify(receipt));
        return receipt;
      }).pipe(
        Effect.provide(
          HandlersLayer.layer(domainLayer).pipe(
            Layer.provideMerge(
              Layer.mergeAll(
                Layer.succeed(McpInvocationContext, invocation),
                Layer.succeed(SlpCommandUow, uow),
                Layer.succeed(McpSessions.McpSessionRegistry, registry),
                liveThreadsLayer,
              ),
            ),
          ),
        ),
      );
      const completed = yield* mcp;
      assert.deepEqual(yield* mcp, completed);
      assert.deepEqual(yield* uow.commit(complete, bound), completed);
      assert.equal(captures, faults.length + 1);
      if (decodedComplete.action !== "slp.mission.complete")
        throw new Error("Expected a completion command");
      assert.deepEqual(yield* uow.replayCompletion(decodedComplete, native), completed);
      assert.isUndefined(
        yield* uow.replayCompletion(decodedComplete, {
          ...native,
          credential: { ...credential, providerSessionId: "foreign" },
        }),
      );
      assert.propertyVal(
        yield* Effect.flip(
          uow.replayCompletion(
            {
              ...decodedComplete,
              payload: { ...decodedComplete.payload, requiredTasks: [...completionPins].reverse() },
            },
            native,
          ),
        ),
        "code",
        "IDEMPOTENCY_CONFLICT",
      );
      assert.deepEqual(yield* projection.integration(target), candidateResult);
      assert.lengthOf(
        yield* sql`SELECT 1 FROM slp_operations WHERE action='slp.mission.complete'`,
        1,
      );
      assert.lengthOf(yield* sql`SELECT 1 FROM slp_mission_completions`, 1);
      const [receiptRow] = yield* sql<{
        json: string;
      }>`SELECT git_receipt_json AS json FROM slp_integration_results`;
      const stored = JSON.parse(receiptRow!.json);
      assert.equal(stored.operationId, completed.operationId);
      assert.equal(stored.commit, candidateCommit);
      assert.equal(stored.git.head, candidateCommit);
      assert.equal(stored.git.tree, candidateArtifact.tree);
      assert.equal(stored.git.branchRef, "refs/heads/staging");
      assert.deepEqual(
        stored.git.verifiedSourceCommits,
        acceptedHeads.map((pin) => pin.acceptedCommit),
      );
      assert.equal(stored.attemptId, "revised");
      assert.deepEqual(stored.acceptedHeads, acceptedHeads);
    });
    // Each authenticated completion gets an identical pre-completion database and its own actual Git history.
    const baseline = path.join(temp, "accepted.sqlite");
    yield* sql`VACUUM INTO ${baseline}`;
    for (const terminal of ["completed","interrupted","head-drift"] as const) {
      const copy = path.join(temp, "corrected-" + terminal + ".sqlite");
      yield* fs.copyFile(baseline, copy);
      yield* git(worktree, "reset", "--hard", revisedCommit);
      yield* checkCorrectedHandback(writer, worktree, revisedCommit, snapshots.get(revisedCommit)!, terminal).pipe(
        Effect.provide(NodeSqlite.layer({ filename: copy })),
      );
    }
    for (const [name, candidate, current, outcome] of [
      ["explicit-merge", committed, committed, "pass"],
      ["fast-forward", one, one, "pass"],
      ["unmerged", unrelated, unrelated, "refuse"],
      ["partial", partial, partial, "refuse"],
      ["identical-files", equalFiles, equalFiles, "refuse"],
      ["obsolete-head", committed, revisedCommit, "refuse"],
      ["reviewed-revision", revisedCommit, revisedCommit, "drift"],
    ] as const) {
      const copy = path.join(temp, name + ".sqlite");
      yield* fs.copyFile(baseline, copy);
      yield* runCompletion(name, candidate, current, outcome).pipe(
        Effect.provide(NodeSqlite.layer({ filename: copy })),
      );
    }
    assert.equal((yield* git(source, "rev-parse", "HEAD")).trim(), one);
    assert.equal((yield* git(source, "status", "--porcelain")).trim(), "");
  }).pipe(
    Effect.provide(
      Layer.mergeAll(GitVcsDriver.layer, layerMemory).pipe(
        Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "slp-stage-config-" })),
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      ),
    ),
  ),
);

it.effect(
  "upgrades and reopens populated binding dependencies, and rolls back a late migration failure",
  () =>
    Effect.scoped(
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const root = yield* fs.makeTempDirectoryScoped({ prefix: "slp-135-" });
        const db = path.join(root, "statev2.sqlite");
        const open = NodeSqlite.layer({ filename: db });
        yield* Effect.gen(function* () {
          const sql = yield* SqlClient;
          yield* sql`PRAGMA foreign_keys=ON`;
          yield* runMigrations({ toMigrationInclusive: 134 });
          yield* sql.withTransaction(
            Effect.gen(function* () {
              yield* seedPreR1Mission(sql, "p", "m", "owner");
              yield* sql`INSERT INTO slp_tasks VALUES('p','m','t','a','ASSIGNED')`;
              yield* sql`INSERT INTO slp_attempts VALUES('p','m','t','a')`;
              yield* sql`INSERT INTO slp_assignments VALUES('as','p','m','t','a','eng','ws',0,1)`;
              yield* sql`INSERT INTO slp_runtime_bindings VALUES('b','p','m','as','env','th',0,1,'g','lease',NULL,0)`;
              yield* sql`INSERT INTO slp_resource_hosts VALUES('host',1,0)`;
              yield* sql`INSERT INTO slp_resource_reservations VALUES('lease','alloc','p','m',0,'env','eng','key','host',1,'epoch','ACTIVE',100,'{}','b','as')`;
              yield* sql`INSERT INTO slp_browser_surfaces(allocation_id,binding_id,host_id,storage_root_key,generation)
          VALUES('alloc','b','host','private',0)`;
              yield* sql`INSERT INTO slp_dispatch_intents(intent_id,operation_id,binding_id,project_id,mission_id,generation,action,state,thread_id,command_id,message_id,frozen_json,forward_payload_digest,available_at)
          VALUES('i','historical:m','b','p','m',0,'start','PREPARED','th','cmd','msg','{}','hash','now')`;
              yield* sql`INSERT INTO slp_message_permits VALUES('th','msg','i','b',NULL)`;
              yield* sql`INSERT INTO slp_dispatch_attempts VALUES('i',1,'epoch','worker','now','PREPARED')`;
            }),
          );
          // A colliding table forces failure after both owner tables have been swapped.
          yield* sql`CREATE TABLE slp_runtime_response_permits(fixture TEXT)`;
          const failed = yield* Effect.exit(runMigrations({ toMigrationInclusive: 135 }));
          assert.equal(failed._tag, "Failure");
          assert.lengthOf(yield* sql`SELECT 1 FROM slp_runtime_bindings WHERE binding_id='b'`, 1);
          assert.isEmpty(
            yield* sql`SELECT 1 FROM pragma_table_info('slp_runtime_bindings') WHERE name='role_actor_id'`,
          );
          assert.isEmpty(yield* sql`SELECT 1 FROM effect_sql_migrations WHERE migration_id=135`);
          assert.isEmpty(yield* sql`PRAGMA foreign_key_check`);
          yield* sql`DROP TABLE slp_runtime_response_permits`;
          yield* runMigrations({ toMigrationInclusive: 135 });
          const roles = makeSlpRoleAuthority(sql);
          for (const missionId of ["A", "B"]) {
            yield* sql.withTransaction(
              Effect.gen(function* () {
                yield* seedPreR1Mission(sql, "p", missionId, "human");
                yield* roles.create({ projectId: "p", missionId }, "historical:" + missionId);
              }),
            );
          }
          const leads = yield* sql<{
            mission: string;
            actor: string;
          }>`SELECT mission_id AS mission,actor_id AS actor FROM slp_role_actors
            WHERE role='Lead' AND mission_id IN ('A','B') ORDER BY mission_id`;
          const [first, second] = leads;
          assert.equal(first!.mission, "A");
          assert.equal(second!.mission, "B");
          const bind = (
            key: string,
            actor: string,
          ) => sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,role_actor_id,
            environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
            VALUES(${key},'p','B',${actor},'env',${"thread:" + key},0,1,'grant',${"lease:" + key})`;
          const reserve = (
            key: string,
            actor: string,
            bindingId: string,
          ) => sql`INSERT INTO slp_resource_reservations(
            lease_id,allocation_id,project_id,mission_id,mission_generation,environment_id,principal,operation_key,host_id,
            host_epoch,server_epoch,state,expiry,lease_json,binding_id,role_actor_id) VALUES(
            ${"lease:" + key},${"alloc:" + key},'p','B',0,'env',${actor},${key},'host',1,'epoch','ACTIVE',999,'{}',${bindingId},${actor})`;
          assert.isTrue((yield* Effect.flip(bind("cross", first!.actor))) instanceof Error);
          yield* bind("right", second!.actor);
          assert.isTrue(
            (yield* Effect.flip(reserve("cross", first!.actor, "right"))) instanceof Error,
          );
          yield* reserve("right", second!.actor, "right");
          assert.isEmpty(yield* sql`SELECT 1 FROM slp_tasks WHERE mission_id='B'`);
          yield* sql`INSERT INTO slp_turn_slots VALUES('p','B',0,${second!.actor},'thread:right','message','run:B',
            'mcp:B','provider:B','codex','right','ENQUEUED',1)`;
          const source = {
            run: "run:B",
            thread: "thread:right",
            session: "provider:B",
            instance: "codex",
            generation: 0,
          };
          const permit = (
            id: string,
            t: typeof source,
          ) => sql`INSERT INTO slp_runtime_response_permits VALUES(${t.thread},${"request:" + id},${t.run},
            ${t.session},${t.instance},${t.generation},'digest',${"cmd:" + id},'PLANNED',1)`;
          let i = 0;
          for (const mismatch of [
            { run: "other" },
            { thread: "other" },
            { session: "mcp:B" },
            { instance: "other" },
            { generation: 98 },
          ]) {
            assert.isTrue(
              (yield* Effect.flip(permit("mismatch" + i++, { ...source, ...mismatch }))) instanceof
                Error,
            );
          }
          yield* permit("right", source);
          assert.isTrue(
            (yield* Effect.flip(
              sql`UPDATE slp_runtime_response_permits SET generation=1 WHERE run_id='run:B'`,
            )) instanceof Error,
          );
          assert.isTrue(
            (yield* Effect.flip(
              sql`UPDATE slp_runtime_bindings SET role_actor_id=${first!.actor} WHERE binding_id='right'`,
            )) instanceof Error,
          );
          assert.isTrue(
            (yield* Effect.flip(
              sql`UPDATE slp_resource_reservations SET principal=${first!.actor},role_actor_id=${first!.actor} WHERE binding_id='right'`,
            )) instanceof Error,
          );
        }).pipe(Effect.provide(open));
        yield* Effect.gen(function* () {
          const sql = yield* SqlClient;
          assert.lengthOf(
            yield* sql`SELECT 1 FROM slp_dispatch_intents i JOIN slp_message_permits p USING(intent_id,binding_id)
        JOIN slp_dispatch_attempts a USING(intent_id) JOIN slp_runtime_bindings b USING(binding_id)
        JOIN slp_browser_surfaces f USING(binding_id) JOIN slp_resource_reservations r ON r.allocation_id=f.allocation_id AND r.lease_id=b.resource_lease_ref
        WHERE i.intent_id='i' AND b.assignment_id='as' AND r.assignment_id='as' AND r.state='ACTIVE'`,
            1,
          );
          assert.deepEqual(
            yield* sql`SELECT b.assignment_id AS assignment,r.assignment_id AS reservation,s.mcp_session_id AS mcp,
            p.provider_session_id AS provider,p.generation FROM slp_runtime_response_permits p JOIN slp_turn_slots s USING(run_id,thread_id,provider_session_id,provider_instance_id,generation)
            JOIN slp_runtime_bindings b USING(binding_id) JOIN slp_resource_reservations r ON r.binding_id=b.binding_id AND r.role_actor_id=b.role_actor_id
            WHERE s.actor_id=b.role_actor_id AND p.command_id='cmd:right'`,
            [
              {
                assignment: null,
                reservation: null,
                mcp: "mcp:B",
                provider: "provider:B",
                generation: 0,
              },
            ],
          );
          assert.isEmpty(
            yield* sql`SELECT 1 FROM slp_runtime_response_permits WHERE command_id<>'cmd:right'`,
          );
          assert.lengthOf(
            yield* sql`SELECT 1 FROM effect_sql_migrations WHERE migration_id=135`,
            1,
          );
          assert.isEmpty(yield* sql`PRAGMA foreign_key_check`);
        }).pipe(Effect.provide(layerFromPath(db)));
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
);
