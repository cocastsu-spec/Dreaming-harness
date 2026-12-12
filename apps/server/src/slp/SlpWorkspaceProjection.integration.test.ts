import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqlite from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import { SqlClient } from "effect/sql/SqlClient";
import { runMigrations } from "../persistence/Migrations.ts";
import { layerFromPath, layerMemory } from "../persistence/Sqlite.ts";
import { makeSlpRoleAuthority } from "./persistence/SlpRoleAuthority.ts";
import { makeSlpWorkspaceProjection } from "./persistence/SlpWorkspaceProjection.ts";
import { slpProofDigest } from "./domain/missions/MissionProof.ts";
import { seedPreR1Mission } from "./preR1Mission.testkit.ts";

it.effect("publishes only the proven staging branch, candidate and ordered accepted heads", () =>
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
    const baseCommit = "a".repeat(40);
    const committed = "b".repeat(40);
    const patch = Buffer.from("immutable integration patch");
    const artifact = {
      schemaVersion: 1 as const,
      baseCommit,
      commit: committed,
      tree: "c".repeat(40),
      patchDigest: slpProofDigest(patch),
    };
    const digest = slpProofDigest(JSON.stringify(artifact));
    const pinFor = (taskId: string) => {
      const commit = ({ one: "1", two: "2", optional: "3", stage: "b" } as Record<string, string>)[
        taskId
      ]!.repeat(40);
      return {
        taskId,
        attemptId: "first",
        contractVersion: 1,
        criterionVersion: 1,
        acceptedCommit: commit,
        artifactDigest: slpProofDigest(JSON.stringify({ ...artifact, commit })),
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
      const snapshot = { ...artifact, commit: pin.acceptedCommit };
      const reviewId = "review:" + taskId;
      yield* op(reviewId);
      yield* sql`INSERT INTO slp_tasks VALUES('p','m',${taskId},'first','ACCEPTED')`;
      yield* sql`INSERT INTO slp_attempts VALUES('p','m',${taskId},'first')`;
      yield* sql`INSERT INTO slp_assignments VALUES(${"assignment:" + taskId},'p','m',${taskId},'first',${writer},${"ws:" + taskId},0,1)`;
      yield* sql`INSERT INTO slp_mission_review_attempts(project_id,mission_id,task_id,attempt_id,graph_version,base_commit,contract_version,criterion_version,assignment_id,engineer_id,workspace_ref,dependencies_json,handback_json,artifact_patch,review_id,review_decision_json,acceptance_json)
      VALUES('p','m',${taskId},'first',${graphVersion},${baseCommit},1,1,${"assignment:" + taskId},${writer},${"ws:" + taskId},'[]',
      ${JSON.stringify({ commit: pin.acceptedCommit, artifact: snapshot, artifactDigest: pin.artifactDigest })},${patch},${reviewId},
      ${JSON.stringify({ verdict: "PASS", reviewId, reviewedCommit: pin.acceptedCommit, artifactDigest: pin.artifactDigest, applied: true })},
      ${JSON.stringify({ reviewId, acceptedCommit: pin.acceptedCommit, artifactDigest: pin.artifactDigest })})`;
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
    const workspace = {
      type: "existing_worktree",
      branch: "staging",
      worktreePath: "/fixture/stage",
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
    for (const invalid of [
      { ...result, branch: "main" },
      { ...result, acceptedHeads: [...acceptedHeads].reverse() },
      { ...result, commit: baseCommit },
    ]) {
      assert.isTrue(
        (yield* Effect.flip(projection.saveIntegration(target, invalid, "complete"))) instanceof
          Error,
      );
      assert.isUndefined(yield* projection.integration(target));
    }
    const rejected = Effect.fn(function* (candidate: typeof result = result) {
      const error = yield* Effect.flip(projection.saveIntegration(target, candidate, "complete"));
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
    yield* sql`UPDATE slp_mission_review_attempts SET acceptance_json=json_set(acceptance_json,'$.acceptedCommit',${committed}) WHERE task_id='optional'`;
    yield* rejected();
    yield* sql`UPDATE slp_mission_review_attempts SET acceptance_json=json_set(acceptance_json,'$.acceptedCommit',${pinFor("optional").acceptedCommit}) WHERE task_id='optional'`;
    yield* sql`UPDATE orchestration_v2_projection_provider_threads SET provider_session_id='unrelated-session' WHERE provider_thread_id='pt'`;
    yield* rejected();
    yield* sql`UPDATE orchestration_v2_projection_provider_threads SET provider_session_id='provider-session' WHERE provider_thread_id='pt'`;
    const incomplete = [pinFor("one")];
    // Simulate an incomplete older producer. Agreement between an incomplete plan and a result cannot authorize publication.
    yield* sql`UPDATE slp_integration_plans SET accepted_heads_json=${JSON.stringify(incomplete)}`;
    assert.isTrue(
      (yield* Effect.flip(
        projection.saveIntegration(target, { ...result, acceptedHeads: incomplete }, "complete"),
      )) instanceof Error,
    );
    yield* sql`UPDATE slp_integration_plans SET accepted_heads_json=${JSON.stringify(acceptedHeads)}`;
    for (const pins of [
      [pinFor("one"), pinFor("stage")],
      [pinFor("one"), { ...pinFor("two"), acceptedCommit: committed }, pinFor("stage")],
      [...manifest.requiredTasks, pinFor("optional")],
    ]) {
      yield* sql`UPDATE slp_mission_completions SET manifest_json=${JSON.stringify({ ...manifest, requiredTasks: pins })}`;
      assert.isTrue(
        (yield* Effect.flip(projection.saveIntegration(target, result, "complete"))) instanceof
          Error,
      );
      assert.isUndefined(yield* projection.integration(target));
    }
    yield* sql`UPDATE slp_mission_completions SET manifest_json=${JSON.stringify(manifest)}`;
    yield* projection.saveIntegration(target, result, "complete");
    assert.deepEqual(yield* projection.integration(target), result);

    // Replay the fixture with a requested revision and its reviewed follow-up as the final attempt.
    yield* sql`DELETE FROM slp_integration_results`;
    yield* sql`INSERT INTO slp_attempts VALUES('p','m','stage','revised')`;
    yield* sql`UPDATE slp_assignments SET attempt_id='revised' WHERE assignment_id='assignment:stage'`;
    yield* sql`UPDATE slp_tasks SET current_attempt_id='revised' WHERE task_id='stage'`;
    yield* sql`INSERT INTO slp_operations VALUES('revise','p','m','owner','slp.task.revise','revise','hash',${receipt("revise", "slp.task.revise", "i2", "first")})`;
    yield* op("review:revised");
    const revisedCommit = "d".repeat(40);
    const revisedArtifact = { ...artifact, commit: revisedCommit };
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
        ${JSON.stringify({ reviewId: revisedReview, acceptedCommit: revisedCommit, artifactDigest: revisedDigest })})`;
    yield* sql`UPDATE slp_mission_review_attempts SET acceptance_json=NULL,review_decision_json=json_set(review_decision_json,'$.verdict','REQUEST_CHANGES')
      WHERE task_id='stage' AND attempt_id='first'`;
    yield* sql`UPDATE slp_mission_completions SET manifest_json=${JSON.stringify({ ...manifest, requiredTasks: [pinFor("one"), pinFor("two"), revisedPin] })}`;
    yield* rejected(revisedResult);
    yield* recordTurn("i2", "revise", 2, "i");
    yield* sql`UPDATE slp_mission_review_attempts SET previous_attempt_id=NULL WHERE task_id='stage' AND attempt_id='revised'`;
    yield* rejected(revisedResult);
    yield* sql`UPDATE slp_mission_review_attempts SET previous_attempt_id='first' WHERE task_id='stage' AND attempt_id='revised'`;
    yield* projection.saveIntegration(target, revisedResult, "complete");
    assert.deepEqual(yield* projection.integration(target), revisedResult);
  }).pipe(Effect.provide(layerMemory)),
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
