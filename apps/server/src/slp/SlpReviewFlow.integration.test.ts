import { assert, it } from "@effect/vitest";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir, userInfo } from "node:os";
import * as Effect from "effect/Effect";
import { SqlClient } from "effect/sql/SqlClient";
import { ProviderInstanceId } from "@t3tools/contracts";
import * as Sqlite from "../persistence/Sqlite.ts";
import { seedPreR1Mission } from "./preR1Mission.testkit.ts";
import { slpProofDigest } from "./domain/missions/MissionProof.ts";
import { makeSlpCommandUow } from "./persistence/SlpCommandUow.ts";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { makeSlpStageProducer } from "./integrations/SlpStageProducer.ts";
import { makeSlpMissionCommunication } from "./persistence/SlpMissionCommunication.ts";
import { makeSlpRoleAuthority } from "./persistence/SlpRoleAuthority.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";
import { makeSlpIntentStore } from "./persistence/SlpIntentStore.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { initialAssignmentPreparationPhase } from "./domain/allocations/ResourceAdmission.ts";

const projectId = "p", missionId = "m", generation = 0;
const scope = {projectId,missionId,generation};
const target = {...scope,taskId:"stage",attemptId:"first"};
const mission = {...scope,taskId:null,attemptId:null};
const envelope = (operationKey:string,expectedVersion:number) => ({
  schemaVersion:1 as const, commandId:operationKey,correlationId:operationKey,operationKey,expectedVersion,
});
const provider = ProviderInstanceId.make("fixture");
const credential = (threadId:string) => ({threadId,providerInstanceId:provider,providerSessionId:"mcp-"+threadId});
const git = (cwd:string,...args:string[]) => execFileSync("git",["-c","user.name=R1 Fixture","-c","user.email=fixture@example.invalid",
  "-c","core.autocrlf=false","-c","commit.gpgsign=false",...args],{cwd,encoding:"utf8",windowsHide:true,stdio:["ignore","pipe","pipe"]}).trim();
const artifact = (repo:string,baseCommit:string,commit:string) => {
  const patch = execFileSync("git",["diff","--binary","--full-index","--no-ext-diff","--no-color",baseCommit,commit,"--"],{cwd:repo});
  const manifest = {schemaVersion:1 as const,baseCommit,commit,tree:git(repo,"rev-parse",commit+"^{tree}"),patchDigest:slpProofDigest(patch)};
  return {manifest,patch,digest:slpProofDigest(JSON.stringify(manifest))};
};
const codexShell = process.platform === "win32" ? join(userInfo().homedir, ".cache", "codex-runtimes",
  "codex-primary-runtime", "dependencies", "native", "powershell", "pwsh.exe") : undefined;
const providerDisplay = (command: string) => codexShell
  ? '"' + codexShell + '" -Command "' + command + '"'
  : "/bin/sh -c '" + command.replaceAll("'", "'\\''") + "'";
const shell = (cwd:string,command:string, bundled: boolean) => {
  const windows = process.platform === "win32";
  const executable = bundled && codexShell && existsSync(codexShell) ? codexShell : windows ? "powershell.exe" : "/bin/sh";
  const args = windows ? (bundled ? ["-Command", command] : ["-NoProfile", "-NonInteractive", "-Command", command]) : ["-c", command];
  const result = spawnSync(executable, args, {cwd,encoding:"utf8",timeout:15_000,windowsHide:true});
  if (result.error || result.status === null) throw result.error ?? new Error("No shell exit status");
  return {exitCode:result.status,output:result.stdout+result.stderr};
};

it.live("admits the ordered stage, observes real Git and criterion commands and requires the assigned independent review", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    const temp = yield* Effect.acquireRelease(Effect.sync(()=>mkdtempSync(join(tmpdir(),"slp-native-criteria-"))),
      (path)=>Effect.sync(()=>rmSync(path,{recursive:true,force:true,maxRetries:4,retryDelay:100})));
    const repo = join(temp,"repo"), stagePath = join(temp,"staging"), reviewerPath = join(temp,"reviewer");
    mkdirSync(repo); git(repo,"init","-q","-b","main");
    git(repo,"config","user.name","R1 private fixture"); git(repo,"config","user.email","fixture@example.invalid");
    writeFileSync(join(repo,"check.cjs"),"const fs=require('node:fs'); const v=process.argv.slice(2).map(x=>fs.readFileSync(x,'utf8')).join(''); if (v!==process.argv.slice(2).join('') || (process.argv.length===4 && fs.existsSync('broken-link'))) { console.error('interaction mismatch'); process.exit(7) }; console.log(v);");
    git(repo,"add",".");git(repo,"commit","-qm","criteria"); const base=git(repo,"rev-parse","HEAD");
    const sources=["left","right"].map(id=>{
      const cwd=join(temp,id);git(repo,"worktree","add","-qb",id,cwd,base);
      writeFileSync(join(cwd,id),id);git(cwd,"add",id);git(cwd,"commit","-qm",id);
      const commit=git(cwd,"rev-parse","HEAD");const captured=artifact(repo,base,commit);
      return {id,cwd,commit,captured,pin:{taskId:id,attemptId:"first",contractVersion:1,criterionVersion:1,
        acceptedCommit:commit,artifactDigest:captured.digest}};
    });
    const ids = ["left","right","cross"];
    const graph = {projectId,missionId,graphVersion:1,requiredTasks:["left","right"],
      tasks:sources.map(({id})=>({projectId,missionId,taskId:id,contractVersion:1,criterionVersion:1,criteriaIds:[id],dependencies:[]})),
      integrationCriteria:["cross"], criteria:ids.map(id=>({id,expectedBehavior:"read "+id,
        oracleRef:JSON.stringify([process.execPath,"check.cjs",...(id==="cross"?["left","right"]:[id])])}))};
    const roles=makeSlpRoleAuthority(sql);
    const bindings=makeSlpRuntimeBindings(sql), gate=yield* makeSlpNativeSendGate(bindings);
    const intents=makeSlpIntentStore(sql,{serverEpoch:"epoch",bindings});
    const reservations=makeSlpResourceReservations(sql,"epoch",gate.withMission);
    const verify=(input:{commit:string})=>Effect.sync(()=>git(stagePath,"rev-parse","HEAD")===input.commit);
    const producer=makeSlpStageProducer(sql,gate,verify,intents,bindings);
    const communication=makeSlpMissionCommunication(sql,producer);
    yield* sql.withTransaction(Effect.gen(function*(){
      yield* seedPreR1Mission(sql,projectId,missionId,"operator");
      yield* roles.create(mission,"historical:m");
    }));
    yield* sql`INSERT INTO projection_projects(project_id,title,workspace_root,scripts_json,created_at,updated_at)
      VALUES('p','R1-05',${repo},'[]','now','now')`;
    yield* sql`UPDATE slp_missions SET status='RUNNING'`;
    const actorId=Effect.fn(function* (role:string) {
      const [row]=yield* sql<{id:string}>`SELECT actor_id AS id FROM slp_role_actors WHERE role=${role} ORDER BY ordinal`;
      return row!.id;
    });
    const leadId=yield* actorId("Lead"),writer=yield* actorId("Engineer"),reviewerId=yield* actorId("Reviewer");
    const launch=Effect.fn(function* (id:string,threadId:string,runId:string) {
      const pin=yield* roles.instruction(threadId);
      assert.equal(pin?.actorId,id);
      yield* roles.bindLaunch(credential(threadId),runId,pin!.digest,"codex.turn/start.additionalContext.application");
    });
    yield* roles.planThread(mission,leadId,"historical:m",null,"lead",provider);
    yield* launch(leadId,"lead","lead-run");
    yield* sql`INSERT INTO slp_resource_hosts VALUES('host',1,0)`;
    let preparations=0;
    const uow=makeSlpCommandUow(sql,intents,bindings,gate,reservations,undefined,undefined,
      ({baseCommit,commit})=>Effect.succeed({...artifact(repo,baseCommit,commit),workspaceRoot:repo}),
      ()=>Effect.succeed({environmentId:"env",resourceLeaseRef:"lease",accountUseGrantRef:"grant",grantRevision:1,
        requestedProfileRef:"WORKTREE",effectiveProfileRef:"manifest",workspaceBase:base,worktreePath:stagePath,branch:"staging",
        selection:{instanceId:provider,model:"fixture",runtimeMode:"approval-required",interactionMode:"default"}}),
      ({assignmentId})=>Effect.gen(function*(){
        preparations++;git(repo,"worktree","add","-qb","staging",stagePath,base);
        const lease={state:"ACTIVE",expiry:9999999999999,lastAuthorityAt:0,principal:writer,fencingToken:2,
          allocationEvidence:{manifestDigest:"manifest"},request:{phase:initialAssignmentPreparationPhase,
            jobId:assignmentId,taskId:target.taskId,attemptId:target.attemptId,baseCommit:base,accountGrantRef:{grantId:"grant",policyRevision:1}}};
        yield* sql`INSERT INTO slp_resource_reservations(lease_id,allocation_id,project_id,mission_id,mission_generation,environment_id,
          principal,operation_key,host_id,host_epoch,server_epoch,state,expiry,lease_json)
          VALUES('lease','alloc','p','m',0,'env',${writer},'prep','host',1,'epoch','ACTIVE',9999999999999,${JSON.stringify(lease)})`;
        return {state:"PREPARED",operationKey:"prep",workspaceRef:"ws:stage"} as const;
      }).pipe(Effect.orDie),undefined,verify,communication);
    const asNative=(threadId:string,t:typeof mission|typeof target)=>uow.nativeContext({credential:credential(threadId),live:Effect.succeed(true)},t);
    const lead=yield* asNative("lead",mission);
    yield* uow.commit({...envelope("graph",1),action:"slp.graph.update",target:mission,payload:graph},lead);
    // Previous source reviews are fixtures with real committed artifacts. Their original checkouts remain untouched.
    for (const {id,pin,captured} of sources) {
      const review="review:"+id;
      yield* sql`INSERT INTO slp_operations VALUES(${review},'p','m','fixture','fixture',${id},'hash','{}')`;
      yield* sql`INSERT INTO slp_tasks VALUES('p','m',${id},'first','ACCEPTED')`;
      yield* sql`INSERT INTO slp_attempts VALUES('p','m',${id},'first')`;
      yield* sql`INSERT INTO slp_assignments VALUES(${"assignment:"+id},'p','m',${id},'first',${writer},${"ws:"+id},0,1)`;
      yield* sql`INSERT INTO slp_mission_review_attempts(project_id,mission_id,task_id,attempt_id,graph_version,
        base_commit,contract_version,criterion_version,assignment_id,engineer_id,workspace_ref,dependencies_json,
        handback_json,artifact_patch,review_id,review_decision_json,acceptance_json)
        VALUES('p','m',${id},'first',1,${base},1,1,${"assignment:"+id},${writer},${"ws:"+id},'[]',
        ${JSON.stringify({commit:pin.acceptedCommit,artifact:captured.manifest,artifactDigest:captured.digest})},
        ${captured.patch},${review},${JSON.stringify({verdict:"PASS",reviewedCommit:pin.acceptedCommit,applied:true,artifactDigest:captured.digest})},
        ${JSON.stringify({...pin,projectId,missionId,acceptanceId:review,reviewId:review,dependencies:[]})})`;
    }
    const pins=sources.map(s=>s.pin).reverse();
    const assign={...envelope("integrate",2),target,action:"slp.integration.assign",payload:{engineerId:writer,criteriaIds:["cross"],acceptedHeads:pins}};
    const stale=yield* Effect.flip(uow.commit({...assign,payload:{...assign.payload,acceptedHeads:pins.slice(1)}},lead));
    assert.equal(stale.code,"STALE_EVIDENCE"); assert.equal(preparations,0);
    const admitted=yield* uow.commit(assign,lead);assert.deepEqual(yield* uow.commit(assign,lead),admitted);
    assert.equal(preparations,1);assert.lengthOf(admitted.intentIds,1);
    const [planned]=yield* sql<{thread:string;binding:string;id:string;message:string;command:string;assignment:string}>`
      SELECT i.thread_id AS thread,i.binding_id AS binding,i.intent_id AS id,i.message_id AS message,i.command_id AS command,b.assignment_id AS assignment
      FROM slp_dispatch_intents i JOIN slp_runtime_bindings b USING(binding_id) WHERE i.operation_id=${admitted.operationId}`;
    const [stageGraph]=yield* sql<{graph:string;op:string}>`SELECT graph_json AS graph,operation_id AS op FROM slp_mission_graphs WHERE graph_version=2`;
    assert.equal(stageGraph!.op,admitted.operationId);assert.equal(planned!.id,admitted.intentIds[0]);
    assert.deepEqual(JSON.parse(stageGraph!.graph).tasks.at(-1).criteriaIds,["left","right","cross"]);
    // Report actual local shell exits to a synthetic provider projection with durable IDs. No provider is started.
    const projectTurn=Effect.fn(function* (p:NonNullable<typeof planned>,actor:string,op:string,cwd:string,branch:string) {
      const {thread,id,message,command,binding}=p,run="run-"+id,pt="pt-"+id,turn="turn-"+id;
      const attempt="attempt-"+id,session="provider-"+id,now=new Date().toISOString();
      yield* sql`UPDATE slp_dispatch_intents SET state='ACCEPTED',native_run_id=${run},native_receipt_ref=${command},server_epoch='epoch' WHERE intent_id=${id}`;
      yield* sql`UPDATE slp_runtime_bindings SET native_run_id=${run} WHERE binding_id=${binding}`;
      yield* sql`UPDATE slp_message_permits SET enqueue_state='ENQUEUED' WHERE intent_id=${id}`;
      yield* sql`INSERT INTO orchestration_command_receipts(command_id,aggregate_kind,aggregate_id,command_type,accepted_at,result_sequence,status)
        VALUES(${command},'thread',${thread},'thread.create',${now},1,'accepted')`;
      yield* sql`INSERT INTO orchestration_v2_projection_threads(thread_id,project_id,title,default_provider,runtime_mode,interaction_mode,active_provider_thread_id,created_at,updated_at,payload_json,provider_instance_id)
        VALUES(${thread},'p','fixture','codex','approval-required','default',${pt},${now},${now},${JSON.stringify({branch,worktreePath:cwd})},${provider})`;
      yield* sql`INSERT INTO orchestration_v2_projection_provider_sessions(provider_session_id,thread_id,provider,status,updated_at,payload_json,provider_instance_id)
        VALUES(${session},${thread},'codex','ready',${now},'{}',${provider})`;
      yield* sql`INSERT INTO orchestration_v2_projection_provider_threads(provider_thread_id,thread_id,provider,provider_session_id,status,updated_at,payload_json,provider_instance_id)
        VALUES(${pt},${thread},'codex',${session},'running',${now},'{"nativeThreadRef":{"nativeId":"native","strength":"strong"}}',${provider})`;
      yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,provider_instance_id,provider_thread_id,status,requested_at,payload_json)
        VALUES(${run},${thread},1,'codex',${provider},${pt},'running',${now},${JSON.stringify({activeAttemptId:attempt,userMessageId:message})})`;
      yield* sql`INSERT INTO orchestration_v2_projection_messages(message_id,thread_id,run_id,role,streaming,created_at,updated_at,payload_json)
        VALUES(${message},${thread},${run},'user',0,${now},${now},'{}')`;
      yield* sql`INSERT INTO orchestration_v2_projection_run_attempts(attempt_id,thread_id,run_id,attempt_ordinal,root_node_id,provider,provider_thread_id,provider_turn_id,status,payload_json,provider_instance_id)
        VALUES(${attempt},${thread},${run},1,'n','codex',${pt},${turn},'running','{}',${provider})`;
      yield* sql`INSERT INTO orchestration_v2_projection_provider_turns(provider_turn_id,thread_id,provider_thread_id,node_id,run_attempt_id,ordinal,status,payload_json)
        VALUES(${turn},${thread},${pt},'n',${attempt},1,'running',${JSON.stringify({runAttemptId:attempt,nativeTurnRef:{strength:"strong",nativeId:turn}})})`;
      yield* launch(actor,thread,run);
      yield* sql`INSERT INTO slp_turn_slots VALUES('p','m',0,${actor},${thread},${message},${run},${credential(thread).providerSessionId},${session},${provider},${binding},'ENQUEUED',1)`;
      let ordinal=0;
      return { op, record: Effect.fn(function* (command:string, wrapped = false) {
        const {exitCode,output}=shell(cwd,command,wrapped); ordinal++;
        const stamp=new Date().toISOString();
        yield* sql`INSERT INTO orchestration_v2_projection_turn_items(turn_item_id,thread_id,run_id,provider_thread_id,provider_turn_id,ordinal,type,status,updated_at,payload_json)
          VALUES(${id+":"+ordinal},${thread},${run},${pt},${turn},${ordinal},'command_execution',${exitCode===0?"completed":"failed"},${stamp},
            ${JSON.stringify({input:wrapped?providerDisplay(command):command,output,exitCode,startedAt:stamp,completedAt:stamp})})`;
        const replaceInput = (input: string) => sql`UPDATE orchestration_v2_projection_turn_items
          SET payload_json=json_set(payload_json,'$.input',${input}) WHERE turn_item_id=${id+":"+ordinal}`;
        return {exitCode,output,replaceInput};
      }),finish:Effect.gen(function*(){
        yield* sql`UPDATE slp_turn_slots SET state='RELEASED' WHERE run_id=${run}`;
        yield* sql`UPDATE orchestration_v2_projection_runs SET status='completed',completed_at=${now} WHERE run_id=${run}`;
        yield* sql`UPDATE orchestration_v2_projection_run_attempts SET status='completed' WHERE attempt_id=${attempt}`;
        yield* sql`UPDATE orchestration_v2_projection_provider_turns SET status='completed',completed_at=${now} WHERE provider_turn_id=${turn}`;
        yield* sql`UPDATE orchestration_v2_projection_provider_threads SET status='idle' WHERE provider_thread_id=${pt}`;
      })};
    });
    const first=yield* projectTurn(planned!,writer,admitted.operationId,stagePath,"staging");
    const engineer=yield* asNative(planned!.thread,target);
    const firstMerge=yield* uow.stageMerge(target,engineer);
    assert.equal(firstMerge.state,"RUN_IN_NATIVE_SHELL");
    for (const pin of pins) {
      const todo=yield* uow.stageMerge(target,engineer);
      if (todo.state!=="RUN_IN_NATIVE_SHELL") throw new Error("Missing ordered merge");
      assert.equal(todo.source,pin.acceptedCommit);
      const observed=yield* first.record(todo.shellCommand,true);
      assert.equal(observed.exitCode,0,observed.output);
      if (todo.position === 1) {
        assert.equal(git(stagePath,"rev-parse","HEAD"),pin.acceptedCommit);
        for (const altered of [
          providerDisplay(todo.shellCommand + "; exit 0"),
          providerDisplay(todo.shellCommand.replace(pin.acceptedCommit,base)),
          providerDisplay(todo.shellCommand.replace(stagePath,repo)),
          '"C:\\unrelated\\pwsh.exe" -Command "' + todo.shellCommand + '"',
          providerDisplay(todo.shellCommand) + " trailing",
        ]) {
          yield* observed.replaceInput(altered);
          assert.deepEqual(yield* uow.stageMerge(target,engineer),todo);
        }
        yield* observed.replaceInput(providerDisplay(todo.shellCommand));
        const next = yield* uow.stageMerge(target,engineer);
        if (next.state !== "RUN_IN_NATIVE_SHELL") throw new Error("Missing second frozen source");
        assert.equal(next.position,2);
        assert.equal(next.source,pins[1]!.acceptedCommit);
      }
    }
    assert.equal((yield* uow.stageMerge(target,engineer)).state,"MERGES_ATTEMPTED");
    writeFileSync(join(stagePath,"broken-link"),"declared integration fault");
    git(stagePath,"add","broken-link");git(stagePath,"commit","-qm","declared bad interaction");
    const faultyCommit=git(stagePath,"rev-parse","HEAD");
    const badFacts=[];
    for (const criterionId of ids) {
      const input={target,kind:"stage-handback" as const,criterionId,candidateCommit:faultyCommit};
      const required=yield* uow.runCriterion(input,engineer);
      if(required.state!=="RUN_IN_NATIVE_SHELL") throw new Error("Missing negative criterion");
      const result=yield* first.record(required.shellCommand, criterionId === "cross");
      assert.equal(result.exitCode,criterionId==="cross"?7:0,result.output);
      const observed=yield* uow.runCriterion(input,engineer);
      if(observed.state!=="OBSERVED") throw new Error("Missing failed native observation");
      assert.equal(observed.criterionEvidence.verdict,criterionId==="cross"?"FAIL":"PASS");
      if(criterionId==="cross") assert.include(observed.actual,"interaction mismatch");
      const {evidenceRef,environmentRef,command}=observed.criterionEvidence;
      badFacts.push({evidenceRef,environmentRef,command});
    }
    const failed=yield* Effect.flip(uow.commit({...envelope("bad-handback",3),target,action:"slp.task.handback",
      payload:{commit:faultyCommit,evidence:badFacts,runInstructions:"node check.cjs left right"}},engineer));
    assert.equal(failed.code,"PROOF_REQUIRED");
    assert.isEmpty(yield* sql`SELECT 1 FROM slp_mission_completions`);
    assert.isEmpty(yield* sql`SELECT 1 FROM slp_integration_results`);
    git(stagePath,"rm","broken-link");git(stagePath,"commit","-qm","repair interaction");
    const commit=git(stagePath,"rev-parse","HEAD");
    assert.notEqual(commit,faultyCommit);
    const collected=Effect.fn(function* (actor:typeof engineer,turn:typeof first,kind:"stage-handback"|"task-review") {
      const facts=[];
      for (const criterionId of ids) {
        const input={target,kind,criterionId,...(kind==="stage-handback"?{candidateCommit:commit}:{})};
        const todo=yield* uow.runCriterion(input,actor);
        if(todo.state!=="RUN_IN_NATIVE_SHELL") throw new Error("Expected a fresh run");
        const wrapped = kind === "task-review" && criterionId === "cross";
        const observed=yield* turn.record(todo.shellCommand,wrapped);
        assert.equal(observed.exitCode,0,observed.output);
        if (wrapped) {
          for (const stale of [todo.shellCommand.replaceAll(commit,faultyCommit), todo.shellCommand + " "]) {
            yield* observed.replaceInput(providerDisplay(stale));
            assert.deepEqual(yield* uow.runCriterion(input,actor),todo);
          }
          yield* observed.replaceInput(providerDisplay(todo.shellCommand));
        }
        const result=yield* uow.runCriterion(input,actor);
        if(result.state!=="OBSERVED") throw new Error("Missing observed result");
        assert.equal(result.criterionEvidence.verdict,"PASS");
        facts.push(result);
      }
      return facts;
    });
    const checked=yield* collected(engineer,first,"stage-handback");
    const evidence=checked.map(({criterionEvidence:{environmentRef,command,evidenceRef}})=>({environmentRef,command,evidenceRef}));
    const handback={...envelope("handback",3),target,action:"slp.task.handback",payload:{
      commit,runInstructions:"node check.cjs left right",changedPaths:["left","right"],limitations:[],evidence}};
    assert.equal((yield* Effect.flip(uow.commit({...handback,payload:{...handback.payload,evidence:evidence.slice(1)}},engineer))).code,"PROOF_REQUIRED");
    yield* uow.commit(handback,engineer);yield* first.finish;
    const candidate=artifact(repo,base,commit);
    const requested=yield* uow.commit({...envelope("review",4),target,action:"slp.review.request",
      payload:{reviewerId,artifactDigest:candidate.digest}},lead);
    const [reviewWork]=yield* sql<{op:string;actor:string}>`SELECT operation_id AS op,actor_id AS actor FROM slp_role_work WHERE kind='review'`;
    assert.ok(reviewWork);assert.equal(reviewWork.op,requested.operationId);assert.equal(reviewWork.actor,reviewerId);
    git(repo,"worktree","add","-qb","reviewer",reviewerPath,commit);
    const reviewerThread="thread-reviewer",reviewerBinding="b-reviewer",reviewerIntent="i-reviewer";
    yield* roles.planThread(target,reviewerId,requested.operationId,planned!.assignment,reviewerThread,provider);
    const reviewPacket=JSON.stringify({environmentId:"env",plan:{effectiveProfileRef:"review-manifest"},
      input:{model:{instanceId:provider,model:"fixture"},launch:{runtimeMode:"approval-required",interactionMode:"default",
        workspace:{type:"existing_worktree",branch:"reviewer",worktreePath:reviewerPath}},
        prompt:JSON.stringify({checkout:{workspaceRef:"ws:reviewer",cwd:reviewerPath,branch:"reviewer",baseCommit:commit,manifestDigest:"review-manifest"},
          outputsPath:join(temp,"review-outputs"),reviewRequest:{reviewId:requested.operationId},handback:{artifactDigest:candidate.digest}})}});
    yield* sql`INSERT INTO slp_runtime_bindings(binding_id,project_id,mission_id,role_actor_id,environment_id,thread_id,generation,grant_revision,account_use_grant_ref,resource_lease_ref)
      VALUES(${reviewerBinding},'p','m',${reviewerId},'env',${reviewerThread},0,1,'rg','rl')`;
    yield* sql`INSERT INTO slp_dispatch_intents(intent_id,operation_id,binding_id,project_id,mission_id,generation,action,state,thread_id,command_id,message_id,frozen_json,forward_payload_digest,available_at)
      VALUES(${reviewerIntent},${requested.operationId},${reviewerBinding},'p','m',0,'start','PREPARED',${reviewerThread},'review-cmd','review-msg',${reviewPacket},${slpProofDigest(reviewPacket)},'now')`;
    yield* sql`INSERT INTO slp_message_permits VALUES(${reviewerThread},'review-msg',${reviewerIntent},${reviewerBinding},NULL)`;
    const second=yield* projectTurn({thread:reviewerThread,id:reviewerIntent,binding:reviewerBinding,command:"review-cmd",message:"review-msg",assignment:planned!.assignment},reviewerId,requested.operationId,reviewerPath,"reviewer");
    const reviewer=yield* asNative(reviewerThread,target);
    assert.equal((yield* Effect.flip(uow.runCriterion({target,kind:"task-review",criterionId:"cross"},engineer))).code,"SCOPE_DENIED");
    const results=yield* collected(reviewer,second,"task-review");
    const decision={...envelope("decide",5),target,action:"slp.review.record",payload:{
      reviewId:requested.operationId,artifactDigest:candidate.digest,reviewedCommit:commit,criterionVersion:1,
      checkoutRef:results[0]!.checkoutRef,outputsRef:results[0]!.outputsRef,verdict:"PASS",findings:[],
      criterionEvidence:results.map(r=>r.criterionEvidence)}};
    assert.equal((yield* Effect.flip(uow.commit({...decision,payload:{...decision.payload,checkoutRef:"ws:stage"}},reviewer))).code,"STALE_EVIDENCE");
    yield* uow.commit(decision,reviewer);
    yield* second.finish;
    yield* uow.commit({...envelope("accept",6),action:"slp.task.accept",target,payload:{
      reviewId:requested.operationId,artifactDigest:candidate.digest}},lead);
    const result=yield* uow.runCriterion({target,kind:"mission-integration",criterionId:"cross"},lead);
    if(result.state!=="OBSERVED") throw new Error("Missing published interaction");
    assert.equal(result.criterionEvidence.verdict,"PASS");
    assert.notEqual(result.criterionEvidence.evidenceRef,results.at(-1)!.criterionEvidence.evidenceRef);
    for (const s of sources) {
      assert.equal(git(s.cwd,"rev-parse","HEAD"),s.commit);assert.equal(git(s.cwd,"status","--porcelain"),"");
      assert.equal(readFileSync(join(s.cwd,s.id),"utf8"),s.id);
    }
    assert.isEmpty(yield* sql`PRAGMA foreign_key_check`);
  }).pipe(Effect.provide(Sqlite.layerMemory))
);
