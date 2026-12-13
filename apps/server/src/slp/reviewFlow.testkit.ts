import { assert } from "@effect/vitest";
import { execFileSync } from "node:child_process";
import { decodeSlpCommand } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";
import type { CapturedSlpArtifact } from "./domain/missions/MissionProof.ts";
import { makeSlpStageProducer } from "./integrations/SlpStageProducer.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { makeSlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpMissionCommunication } from "./persistence/SlpMissionCommunication.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRoleAuthority } from "./persistence/SlpRoleAuthority.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";

// Resume the public corrected-handback path on a copy of the exact Git history fixture.
// The continuation's T3 projection is a local fixture. Submission, recovery and delivery are real owners.
export const checkCorrectedHandback = Effect.fn("test.checkCorrectedHandback")(function* (
  writer: string, cwd: string, commit: string, artifact: CapturedSlpArtifact,
  terminal: "completed" | "interrupted" | "head-drift",
) {
  const sql = yield* SqlClient;
  const target = { projectId:"p",missionId:"m",generation:0,taskId:"stage",attemptId:"revised" };
  const roles = makeSlpRoleAuthority(sql);
  const bindings = makeSlpRuntimeBindings(sql);
  const gate = yield* makeSlpNativeSendGate(bindings);
  const intents = makeSlpIntentStore(sql,{serverEpoch:"epoch",bindings});
  const reservations = makeSlpResourceReservations(sql,"epoch",gate.withMission);
  const verify = (input: {commit:string}) => Effect.sync(() =>
    execFileSync("git",["rev-parse","HEAD"],{cwd,encoding:"utf8"}).trim() === input.commit);
  const stage = makeSlpStageProducer(sql,gate,verify,intents,bindings);
  const communication = makeSlpMissionCommunication(sql,stage);
  const uow = makeSlpCommandUow(sql,intents,bindings,gate,reservations,undefined,undefined,
    () => Effect.succeed(artifact),undefined,undefined,undefined,verify,communication);
  // Isolate S14 on an ordinary source revision, while retaining the real previous review/turn chain.
  yield* sql`DELETE FROM slp_integration_plans`;
  yield* sql`UPDATE slp_mission_review_attempts SET handback_json=NULL,review_id=NULL,review_request_json=NULL,
    review_decision_json=NULL,acceptance_json=NULL,artifact_patch=NULL WHERE task_id='stage' AND attempt_id='revised'`;
  yield* sql`UPDATE slp_tasks SET status='ASSIGNED' WHERE task_id='stage'`;
  yield* sql`UPDATE slp_turn_slots SET state='ENQUEUED' WHERE run_id='run:i2'`;
  yield* sql`UPDATE orchestration_v2_projection_runs SET status='running',completed_at=NULL WHERE run_id='run:i2'`;
  yield* sql`UPDATE orchestration_v2_projection_provider_turns SET status='running',completed_at=NULL WHERE provider_turn_id='turn:i2'`;
  yield* sql`DELETE FROM slp_role_launches WHERE run_id='run:i2'`;
  yield* roles.planThread(target,writer,"revise","assignment:stage","thread","instance");
  const credential = {threadId:"thread",providerInstanceId:"instance",providerSessionId:"mcp-session"};
  const instruction = yield* roles.instruction("thread");
  yield* roles.bindLaunch(credential,"run:i2",instruction!.digest,"codex.turn/start.additionalContext.application");
  const actor = yield* uow.nativeContext({credential,live:Effect.succeed(true)},target);
  const command = decodeSlpCommand({schemaVersion:1,commandId:"resubmit",correlationId:"resubmit",operationKey:"resubmit",
    expectedVersion:1,action:"slp.task.handback",target,payload:{commit,changedPaths:["revision"],limitations:[],
      evidence:[{command:"git diff",environmentRef:"fixture",evidenceRef:"native:fixture"}]}});
  const receipt = yield* uow.commit(command,actor);
  assert.deepEqual(yield* uow.commit(command,actor),receipt);
  const state = () => sql<{state:string;status:string;handback:string|null}>`SELECT h.state,t.status,r.handback_json AS handback
    FROM slp_pending_handbacks h JOIN slp_tasks t USING(project_id,mission_id,task_id)
    JOIN slp_mission_review_attempts r USING(project_id,mission_id,task_id,attempt_id)`;
  const wake = () => sql`SELECT 1 FROM slp_role_work WHERE operation_id=${receipt.operationId} AND kind='handback'`;
  assert.deepEqual(yield* state(),[{state:"PENDING",status:"WAITING_FOR_TERMINAL",handback:null}]);
  yield* stage.afterTerminal!(target,[{runId:"run:i"}]);
  assert.isEmpty(yield* wake());
  yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id='run:i2'`;
  yield* sql`UPDATE orchestration_v2_projection_runs SET status=${terminal === "interrupted" ? terminal : "completed"},
    completed_at='now' WHERE run_id='run:i2'`;
  yield* sql`UPDATE orchestration_v2_projection_provider_turns SET status=${terminal === "interrupted" ? terminal : "completed"},
    completed_at='now' WHERE provider_turn_id='turn:i2'`;
  if (terminal === "head-drift") execFileSync("git",["reset","--hard","HEAD~1"],{cwd});
  const fresh = makeSlpStageProducer(sql,gate,verify,intents,bindings);
  yield* fresh.scanPending!();
  yield* fresh.afterTerminal!(target,[{runId:"run:i2"}]);
  const [after] = yield* state();
  assert.ok(after);
  if (terminal === "completed") {
    assert.equal(after.state,"PROMOTED");
    assert.equal(after.status,"HANDBACK");
    assert.equal(JSON.parse(after.handback!).handbackId,receipt.operationId);
    assert.equal(JSON.parse(after.handback!).commit,commit);
    assert.lengthOf(yield* wake(),1);
  } else {
    assert.deepEqual(after,{state:"STALE",status:"RECOVERY_REQUIRED",handback:null});
    assert.isEmpty(yield* wake());
  }
});
