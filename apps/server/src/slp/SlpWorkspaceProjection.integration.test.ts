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
    const requiredTasks = ["one", "two", "stage"];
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
    for (const taskId of taskIds) {
      const pin = pinFor(taskId);
      const snapshot = { ...artifact, commit: pin.acceptedCommit };
      const reviewId = "review:" + taskId;
      yield* op(reviewId);
      yield* sql`INSERT INTO slp_tasks VALUES('p','m',${taskId},'first','ACCEPTED')`;
      yield* sql`INSERT INTO slp_attempts VALUES('p','m',${taskId},'first')`;
      yield* sql`INSERT INTO slp_assignments VALUES(${"assignment:" + taskId},'p','m',${taskId},'first',${writer},'ws',0,1)`;
      yield* sql`INSERT INTO slp_mission_review_attempts(project_id,mission_id,task_id,attempt_id,graph_version,base_commit,contract_version,criterion_version,assignment_id,engineer_id,workspace_ref,dependencies_json,handback_json,artifact_patch,review_id,review_decision_json,acceptance_json)
      VALUES('p','m',${taskId},'first',1,${baseCommit},1,1,${"assignment:" + taskId},${writer},'ws','[]',
      ${JSON.stringify({ commit: pin.acceptedCommit, artifact: snapshot, artifactDigest: pin.artifactDigest })},${patch},${reviewId},
      ${JSON.stringify({ verdict: "PASS", reviewId, reviewedCommit: pin.acceptedCommit, artifactDigest: pin.artifactDigest, applied: true })},
      ${JSON.stringify({ reviewId, acceptedCommit: pin.acceptedCommit, artifactDigest: pin.artifactDigest })})`;
    }
    yield* op("integration");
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
    yield* projection.planIntegration(assign, "integration");
    yield* op("complete");
    const manifest = {
      projectId: "p",
      missionId: "m",
      schemaVersion: 1,
      graphVersion: 1,
      requiredTasks: requiredTasks.map(pinFor),
    };
    yield* sql`INSERT INTO slp_mission_completions VALUES('p','m','complete','{}',${JSON.stringify(manifest)})`;
    yield* sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,assignment_id,environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
    VALUES('b','p','m','assignment:stage','env','thread',0,1,'grant','lease')`;
    const packet = JSON.stringify({ input: { launch: { workspace: { branch: "staging" } } } });
    yield* sql`INSERT INTO slp_dispatch_intents(intent_id,operation_id,binding_id,project_id,mission_id,generation,action,state,thread_id,command_id,frozen_json,forward_payload_digest,available_at)
    VALUES('i','integration','b','p','m',0,'start','ACCEPTED','thread','cmd',${packet},${slpProofDigest(packet)},'now')`;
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
