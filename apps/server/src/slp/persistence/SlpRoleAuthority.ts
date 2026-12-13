// @effect-diagnostics-next-line nodeBuiltinImport:off -- Hash exact UTF-8 instruction bytes and issue opaque actor IDs.
import { createHash, randomUUID } from "node:crypto";
import {
  SLP_AUTHORITY_CONTRACT_VERSION,
  SLP_MAX_REVIEW_ROUNDS,
  type SlpMissionReadback,
  SlpCommandError,
  type SlpCommand,
  type SlpLaunchManifest,
  type SlpMissionAuthority,
  type SlpNativeRole,
  type SlpPromptUpdate,
  type SlpPromptVersion,
  type SlpRole,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";

export const slpRoleDefaults: Record<SlpNativeRole, string> = {
  Lead: "Read the operator objective. Use t3_slp_read and t3_slp_commit to plan a task graph with measurable criteria and dependency pins. Assign up to two Engineers to independent worktrees. Request independent review, route findings back to the same Engineer, and accept only current proof. Assign integration and verify the merged result. Escalate when blocked.",
  Engineer:
    "Read your task contract, owned paths, worktree and criteria. Change only that worktree. Send scoped messages when blocked. Test the change and hand back the exact commit, changed paths, evidence and limitations. Continue the same assignment from review findings.",
  Reviewer:
    "Read the pinned contract and immutable candidate in the independent checkout. Look for counterexamples and run independent checks. Report expected and actual behavior, evidence, findings and decision for that exact commit. Do not edit the candidate.",
  Supervisor:
    "Read the scoped incident, evidence and messages. Identify the cause of stalled progress or ownership conflicts. Send the Lead a concise recommendation with a concrete next action. Respect current grants, the Stop fence and the task scope.",
};
export const slpInstructionDigest = (text: string) =>
  "sha256:" + createHash("sha256").update(text, "utf8").digest("hex");

type Scope = { readonly projectId: string; readonly missionId: string };
type Target = Scope & {
  readonly generation: number;
  readonly taskId: string | null;
  readonly attemptId: string | null;
};
export interface SlpNativeCredential {
  readonly threadId: string;
  readonly providerInstanceId: string;
  readonly providerSessionId: string;
}
const deny = (code: SlpCommandError["code"], detail?: string) =>
  new SlpCommandError(detail === undefined ? { code } : { code, detail });

export function slpRoleCanAct(action: SlpCommand["action"], role: SlpRole): boolean {
  switch (action) {
    case "slp.mission.create":
    case "slp.task.stop":
    case "slp.mission.stop":
    case "slp.worker.pause":
    case "slp.mission.resume":
      return role === "Human";
    case "slp.task.handback":
      return role === "Engineer";
    case "slp.review.record":
      return role === "Reviewer";
    case "slp.supervisor.request":
    case "slp.message.send":
      return ["Human", "Lead", "Engineer", "Reviewer", "Supervisor"].includes(role);
    case "slp.graph.update":
    case "slp.task.assign":
    case "slp.review.request":
    case "slp.task.revise":
    case "slp.task.accept":
    case "slp.integration.assign":
    case "slp.mission.complete":
      return role === "Lead";
  }
}

export function makeSlpRoleAuthority(sql: SqlClient) {
  const inMission = ({ projectId, missionId }: Scope) =>
    sql`project_id=${projectId} AND mission_id=${missionId}`;
  const protocol = (scope: Scope) =>
    sql<{ version: 0 | 1 }>`
    SELECT COALESCE(p.protocol_version, 0) AS version FROM slp_missions m
    LEFT JOIN slp_mission_start_plans p USING(project_id, mission_id)
    WHERE m.project_id=${scope.projectId} AND m.mission_id=${scope.missionId}`.pipe(
      Effect.map(([row]) => row?.version),
    );
  const exists = (scope: Scope) => protocol(scope).pipe(Effect.map((version) => version === 1));
  const enroll = (projectId: string, principalId: string, bootstrap: boolean) => sql`
    INSERT INTO slp_project_operators(project_id,principal_id,bootstrapped) VALUES (${projectId},${principalId},${bootstrap ? 1 : 0})
    ON CONFLICT(project_id,principal_id) DO UPDATE SET bootstrapped=1 WHERE excluded.bootstrapped=1 AND bootstrapped=0`;
  const enrolled = (projectId: string, principalId: string) =>
    sql`
    SELECT 1 FROM slp_project_operators WHERE project_id=${projectId} AND principal_id=${principalId}`.pipe(
      Effect.map((rows) => rows.length === 1),
    );
  const ensureDefaults = Effect.fn("SlpRoleAuthority.ensureDefaults")(function* (
    projectId: string,
  ) {
    for (const [role, text] of Object.entries(slpRoleDefaults)) {
      yield* sql`INSERT INTO slp_role_prompts(project_id,role,version,instruction,digest)
        VALUES(${projectId},${role},1,${text},${slpInstructionDigest(text)}) ON CONFLICT DO NOTHING`;
    }
  });
  const readPrompts = Effect.fn("SlpRoleAuthority.readPrompts")(function* (projectId: string) {
    yield* ensureDefaults(projectId);
    const templates =
      yield* sql<SlpPromptVersion>`SELECT role,version,instruction,digest FROM slp_role_prompts p
      WHERE project_id=${projectId} AND version=(SELECT MAX(version) FROM slp_role_prompts
        WHERE project_id=p.project_id AND role=p.role) ORDER BY role`;
    return { projectId, templates };
  });
  const savePrompt = Effect.fn("SlpRoleAuthority.savePrompt")(function* (
    input: SlpPromptUpdate,
    editor: string,
  ) {
    const { projectId, role, expectedVersion, operationKey, instruction } = input;
    const digest = slpInstructionDigest(instruction);
    yield* ensureDefaults(projectId);
    const [previous] = yield* sql<SlpPromptVersion & { expected: number }>`
      SELECT role,version,instruction,digest,expected_version AS expected FROM slp_role_prompts
      WHERE project_id=${projectId} AND editor_id=${editor} AND operation_key=${operationKey}`;
    if (previous) {
      if (
        previous.role !== role ||
        previous.expected !== expectedVersion ||
        previous.instruction !== instruction
      )
        return yield* deny("IDEMPOTENCY_CONFLICT");
      return { role, version: previous.version, digest, instruction };
    }
    const [saved] = yield* sql<SlpPromptVersion>`INSERT INTO slp_role_prompts
      (project_id,role,version,instruction,digest,editor_id,operation_key,expected_version)
      SELECT ${projectId},${role},${expectedVersion + 1},${instruction},${digest},${editor},${operationKey},${expectedVersion}
      WHERE (SELECT MAX(version) FROM slp_role_prompts WHERE project_id=${projectId} AND role=${role})=${expectedVersion}
      ON CONFLICT DO NOTHING RETURNING role,version,instruction,digest`;
    if (!saved) return yield* deny("VERSION_CONFLICT");
    return saved;
  });
  const create = Effect.fn("SlpRoleAuthority.create")(function* (
    scope: Scope,
    operationId: string,
    environmentId?: string,
    requestedProfileId?: string,
  ) {
    const { projectId, missionId } = scope;
    const [policy] = yield* sql<{
      revision: number;
      policyJson: string;
    }>`SELECT revision,policy_json AS policyJson
      FROM slp_account_policies WHERE project_id=${projectId} AND environment_id=${environmentId ?? null}`;
    if (requestedProfileId) {
      const [allowed] =
        yield* sql`SELECT 1 FROM json_each(${policy?.policyJson ?? "{}"},'$.orderedIds')
        WHERE value=${requestedProfileId} AND NOT EXISTS(SELECT 1 FROM json_each(${policy?.policyJson ?? "{}"},'$.excludedIds')
          WHERE value=${requestedProfileId})`;
      if (!allowed)
        return yield* deny(
          "RESOURCE_UNAVAILABLE",
          "Selected profile is outside the current project account policy.",
        );
    }
    yield* sql`INSERT INTO slp_mission_start_plans(project_id,mission_id,operation_id,environment_id,requested_profile_id,policy_revision,policy_json)
      VALUES(${projectId},${missionId},${operationId},${environmentId ?? null},${requestedProfileId ?? null},${policy?.revision ?? null},${policy?.policyJson ?? null})`;
    const { templates } = yield* readPrompts(projectId);
    for (const { role, version } of templates) {
      yield* sql`INSERT INTO slp_mission_prompt_pins VALUES(${projectId},${missionId},${role},${version})`;
      for (const ordinal of role === "Engineer" ? [1, 2] : [1]) {
        yield* sql`INSERT INTO slp_role_actors(actor_id,project_id,mission_id,role,ordinal,generation,planned_operation_id)
          VALUES(${"slp:actor:" + randomUUID()},${projectId},${missionId},${role},${ordinal},0,${role === "Lead" ? operationId : null})`;
      }
    }
  });
  const actorIs = (scope: Scope, actorId: string, role: SlpNativeRole) =>
    sql`
    SELECT 1 FROM slp_role_actors WHERE ${inMission(scope)} AND actor_id=${actorId} AND role=${role} AND revoked=0`.pipe(
      Effect.map((rows) => rows.length === 1),
    );

  // Only admission owners call this after selecting an actor and freezing the dispatch plan.
  const planThread = Effect.fn("SlpRoleAuthority.planThread")(function* (
    target: Target,
    actorId: string,
    operationId: string,
    assignmentId: string | null,
    threadId: string,
    providerInstanceId: string,
  ) {
    const lead = yield* actorIs(target, actorId, "Lead");
    if (lead) {
      const [admitted] =
        yield* sql`UPDATE slp_mission_start_plans SET execution_owner=1 WHERE ${inMission(target)}
        AND (execution_owner=1 OR NOT EXISTS(SELECT 1 FROM slp_mission_start_plans WHERE execution_owner=1))
        RETURNING operation_id`;
      if (!admitted) return yield* deny("RESOURCE_UNAVAILABLE", "Another Mission owns execution.");
    } else {
      const [active] =
        yield* sql`SELECT 1 FROM slp_mission_start_plans WHERE ${inMission(target)} AND execution_owner=1`;
      if (!active) return yield* deny("SCOPE_DENIED");
    }
    const [planned] =
      yield* sql`UPDATE slp_role_actors SET thread_id=${threadId}, provider_instance_id=${providerInstanceId},
      task_id=${target.taskId}, attempt_id=${target.attemptId},assignment_id=${assignmentId},planned_operation_id=${operationId}
      WHERE ${inMission(target)} AND actor_id=${actorId} AND generation=${target.generation} AND revoked=0
      AND ((role='Lead' AND ${target.taskId} IS NULL AND ${assignmentId} IS NULL AND EXISTS(
          SELECT 1 FROM slp_mission_start_plans p WHERE p.project_id=${target.projectId} AND p.mission_id=${target.missionId}
          AND p.operation_id=${operationId}))
        OR (role='Supervisor' AND ${assignmentId} IS NULL AND EXISTS(
          SELECT 1 FROM slp_operations o WHERE o.project_id=${target.projectId} AND o.mission_id=${target.missionId}
          AND o.operation_id=${operationId} AND o.action='slp.supervisor.request' AND json_extract(o.receipt_json,'$.generation')=${target.generation}
          AND json_extract(o.receipt_json,'$.actor.taskId') IS ${target.taskId}
          AND json_extract(o.receipt_json,'$.actor.attemptId') IS ${target.attemptId})
          AND (planned_operation_id=${operationId} OR NOT EXISTS(SELECT 1 FROM slp_role_launches l
            WHERE l.actor_id=slp_role_actors.actor_id AND l.planned_operation_id=${operationId}))
          AND (thread_id IS NULL OR planned_operation_id=${operationId})
          AND (${target.taskId} IS NULL OR EXISTS(SELECT 1 FROM slp_tasks t WHERE t.project_id=${target.projectId}
            AND t.mission_id=${target.missionId} AND t.task_id=${target.taskId} AND t.current_attempt_id=${target.attemptId})))
        OR (role='Engineer' AND EXISTS(SELECT 1 FROM slp_assignments a WHERE a.assignment_id=${assignmentId}
          AND a.project_id=${target.projectId} AND a.mission_id=${target.missionId} AND a.generation=${target.generation}
          AND a.engineer_id=${actorId} AND a.task_id=${target.taskId} AND a.attempt_id=${target.attemptId} AND a.active=1))
        OR (role='Reviewer' AND EXISTS(SELECT 1 FROM slp_mission_review_attempts r WHERE r.review_id=${operationId}
          AND r.project_id=${target.projectId} AND r.mission_id=${target.missionId} AND r.task_id=${target.taskId}
          AND r.attempt_id=${target.attemptId} AND r.assignment_id=${assignmentId} AND r.reviewer_id=${actorId}
          AND r.engineer_id<>${actorId} AND r.review_decision_json IS NULL)))
      AND (thread_id IS NULL OR (thread_id=${threadId} AND provider_instance_id=${providerInstanceId}
        AND assignment_id IS ${assignmentId} AND task_id IS ${target.taskId}))
      AND EXISTS(SELECT 1 FROM slp_missions WHERE ${inMission(target)} AND generation=${target.generation} AND status IN ('DRAFT','RUNNING'))
      RETURNING actor_id`;
    if (!planned) return yield* deny("SCOPE_DENIED");
  });
  // Call after lifecycle owners have reconciled native terminal evidence and completed lease cleanup.
  const releaseExecution = Effect.fn("SlpRoleAuthority.releaseExecution")(function* (
    scope: Scope,
    fencedGeneration: number,
  ) {
    const [released] = yield* sql`UPDATE slp_mission_start_plans SET execution_owner=0
      WHERE ${inMission(scope)} AND execution_owner=1
        AND EXISTS(SELECT 1 FROM slp_missions WHERE ${inMission(scope)} AND generation=${fencedGeneration} AND status='STOPPED')
        AND NOT EXISTS(SELECT 1 FROM slp_resource_reservations WHERE ${inMission(scope)} AND state<>'RELEASED')
        AND NOT EXISTS(SELECT 1 FROM slp_turn_slots WHERE ${inMission(scope)} AND state<>'RELEASED')
        AND NOT EXISTS(SELECT 1 FROM slp_dispatch_intents WHERE ${inMission(scope)} AND (
state IN ('PREPARED','FORWARDED','UNCERTAIN') OR (action='stop' AND state<>'ACCEPTED' AND NOT (
              state='CANCELLED' AND source_intent_id IS NULL AND native_receipt_ref IS NULL AND reconcile_only=0
              AND NOT EXISTS(SELECT 1 FROM slp_dispatch_attempts past WHERE past.intent_id=slp_dispatch_intents.intent_id AND past.state IN ('ACCEPTED','UNCERTAIN'))
              AND EXISTS(SELECT 1 FROM slp_operations pause WHERE pause.operation_id=slp_dispatch_intents.operation_id AND pause.action='slp.worker.pause')))))
        AND NOT EXISTS(SELECT 1 FROM slp_role_launches l JOIN slp_role_actors a USING(actor_id)
          LEFT JOIN orchestration_v2_projection_runs r ON r.run_id=l.run_id AND r.thread_id=l.thread_id
          WHERE a.project_id=${scope.projectId} AND a.mission_id=${scope.missionId}
            AND (r.completed_at IS NULL OR r.status NOT IN ('completed','interrupted','failed','cancelled')))
      RETURNING operation_id`;
    return released !== undefined;
  });
  // A completed assignment may free its role for the integration task; revisions keep the binding.
  const retireThread = Effect.fn("SlpRoleAuthority.retireThread")(function* (
    scope: Scope,
    actorId: string,
    threadId: string,
    generation: number,
    completedIncident?: { readonly operationId: string; readonly runId: string },
  ) {
    // Without an explicit receipt, terminal evidence must identify one unambiguous incident on this thread.
    const incident = completedIncident
      ? sql`a.planned_operation_id=${completedIncident.operationId} AND l.run_id=${completedIncident.runId}`
      : sql`NOT EXISTS(SELECT 1 FROM slp_role_launches prior WHERE prior.actor_id=a.actor_id
          AND prior.thread_id=a.thread_id AND prior.planned_operation_id<>a.planned_operation_id)`;
    const [retired] =
      yield* sql`UPDATE slp_role_actors AS a SET thread_id=NULL,provider_session_id=NULL,provider_instance_id=NULL,
      task_id=NULL,attempt_id=NULL,assignment_id=NULL,planned_operation_id=NULL
      WHERE ${inMission(scope)} AND actor_id=${actorId} AND thread_id=${threadId} AND generation=${generation}
        AND role IN ('Engineer','Reviewer','Supervisor') AND EXISTS(SELECT 1 FROM slp_missions m
          WHERE m.project_id=a.project_id AND m.mission_id=a.mission_id AND m.generation=a.generation)
        AND ((role='Engineer' AND EXISTS(SELECT 1 FROM slp_tasks t WHERE t.project_id=a.project_id AND t.mission_id=a.mission_id
          AND t.task_id=a.task_id AND t.current_attempt_id=a.attempt_id AND t.status IN ('ACCEPTED','STOPPED')))
          OR (role='Reviewer' AND EXISTS(SELECT 1 FROM slp_mission_review_attempts r
            WHERE r.review_id=a.planned_operation_id AND r.review_decision_json IS NOT NULL))
          OR (role='Supervisor' AND EXISTS(SELECT 1 FROM slp_role_launches l WHERE l.actor_id=a.actor_id
            AND l.thread_id=a.thread_id AND l.planned_operation_id=a.planned_operation_id AND ${incident})))
        AND EXISTS(SELECT 1 FROM slp_role_launches l WHERE l.actor_id=a.actor_id AND l.thread_id=a.thread_id)
        AND NOT EXISTS(SELECT 1 FROM slp_role_launches l LEFT JOIN orchestration_v2_projection_runs r
          ON r.run_id=l.run_id AND r.thread_id=l.thread_id WHERE l.actor_id=a.actor_id AND l.thread_id=a.thread_id
          AND (r.completed_at IS NULL OR r.status NOT IN ('completed','interrupted','failed','cancelled')))
        AND NOT EXISTS(SELECT 1 FROM slp_turn_slots s WHERE s.thread_id=a.thread_id AND s.state<>'RELEASED')
        AND NOT EXISTS(SELECT 1 FROM orchestration_v2_projection_runs r WHERE r.thread_id=a.thread_id
          AND (r.completed_at IS NULL OR r.status NOT IN ('completed','interrupted','failed','cancelled')))
        AND NOT EXISTS(SELECT 1 FROM slp_dispatch_intents i LEFT JOIN slp_message_permits p ON p.intent_id=i.intent_id
          WHERE i.thread_id=a.thread_id AND (i.state IN ('PREPARED','FORWARDED','UNCERTAIN') OR
            (i.action IN ('start','continue') AND i.state='ACCEPTED' AND p.enqueue_state IS NOT 'ENQUEUED')))
      RETURNING actor_id`;
    if (!retired) return yield* deny("ATTEMPT_ADMISSION_PENDING");
  });
  const resolveCredential = Effect.fn("SlpRoleAuthority.resolveCredential")(function* (
    c: SlpNativeCredential,
    scope: Scope,
    taskId: string | null,
    attemptId?: string | null,
  ) {
    const [actor] = yield* sql<{
      actorId: string;
      role: SlpNativeRole;
      generation: number;
      taskId: string | null;
      attemptId: string | null;
    }>`
      SELECT a.actor_id AS actorId,a.role,a.generation,a.task_id AS taskId,a.attempt_id AS attemptId FROM slp_role_actors a
      JOIN slp_missions m USING(project_id,mission_id,generation)
      WHERE a.project_id=${scope.projectId} AND a.mission_id=${scope.missionId} AND a.thread_id=${c.threadId}
      AND a.provider_instance_id=${c.providerInstanceId} AND a.provider_session_id=${c.providerSessionId}
      AND EXISTS(SELECT 1 FROM slp_mission_start_plans start WHERE start.project_id=a.project_id AND start.mission_id=a.mission_id AND execution_owner=1)
      AND a.revoked=0 AND m.status IN ('DRAFT','RUNNING')
      AND (a.task_id IS NULL OR (a.task_id=${taskId} AND EXISTS (
        SELECT 1 FROM slp_tasks t WHERE t.project_id=a.project_id AND t.mission_id=a.mission_id AND t.task_id=a.task_id
          AND t.current_attempt_id=a.attempt_id AND t.status<>'STOPPED')))
      AND (a.assignment_id IS NULL OR EXISTS(SELECT 1 FROM slp_assignments s WHERE s.assignment_id=a.assignment_id
        AND s.project_id=a.project_id AND s.mission_id=a.mission_id AND s.generation=a.generation AND s.active=1
        AND s.task_id=a.task_id AND s.attempt_id=a.attempt_id))
      AND (a.role<>'Reviewer' OR EXISTS(SELECT 1 FROM slp_mission_review_attempts r WHERE r.review_id=a.planned_operation_id
        AND r.project_id=a.project_id AND r.mission_id=a.mission_id AND r.task_id=a.task_id AND r.attempt_id=a.attempt_id
        AND r.reviewer_id=a.actor_id AND r.engineer_id<>a.actor_id))
      AND NOT EXISTS(SELECT 1 FROM slp_runtime_bindings b WHERE b.thread_id=a.thread_id AND b.revoked<>0)`;
    if (
      !actor ||
      (actor.taskId !== null && attemptId !== undefined && actor.attemptId !== attemptId)
    )
      return yield* deny("SCOPE_DENIED");
    return actor;
  });
  const instruction = Effect.fn("SlpRoleAuthority.instruction")(function* (threadId: string) {
    const [row] = yield* sql<
      SlpPromptVersion & { actorId: string; generation: number; providerInstanceId: string }
    >`
      SELECT a.actor_id AS actorId,a.role,a.generation,a.provider_instance_id AS providerInstanceId,
        p.version,p.instruction,p.digest FROM slp_role_actors a
      JOIN slp_mission_prompt_pins pin USING(project_id,mission_id,role)
      JOIN slp_role_prompts p ON p.project_id=pin.project_id AND p.role=pin.role AND p.version=pin.version
      WHERE a.thread_id=${threadId}`;
    if (row && row.digest !== slpInstructionDigest(row.instruction))
      return yield* deny("STORE_ERROR");
    return row;
  });
  // A reused native thread for a different incident must present a newly issued MCP session.
  const currentSession = (providerSessionId: string) => sql`(role<>'Supervisor' OR NOT EXISTS(
    SELECT 1 FROM slp_role_launches l WHERE l.actor_id=slp_role_actors.actor_id
      AND l.provider_session_id=${providerSessionId} AND l.planned_operation_id<>slp_role_actors.planned_operation_id))`;
  const checkLaunch = Effect.fn("SlpRoleAuthority.checkLaunch")(function* (
    credential: SlpNativeCredential,
  ) {
    const [authorized] = yield* sql`SELECT 1 FROM slp_role_actors
      WHERE thread_id=${credential.threadId} AND provider_instance_id=${credential.providerInstanceId}
        AND revoked=0 AND ${currentSession(credential.providerSessionId)}`;
    if (!authorized) return yield* deny("SCOPE_DENIED");
  });
  const bindLaunch = Effect.fn("SlpRoleAuthority.bindLaunch")(function* (
    c: SlpNativeCredential,
    runId: string,
    digest: string,
    mode: SlpLaunchManifest["injectionMode"],
  ) {
    const pin = yield* instruction(c.threadId);
    if (!pin || pin.digest !== digest || pin.providerInstanceId !== c.providerInstanceId)
      return yield* deny("SCOPE_DENIED");
    const [bound] = yield* sql`UPDATE slp_role_actors SET provider_session_id=${c.providerSessionId}
      WHERE actor_id=${pin.actorId} AND revoked=0
        AND ${currentSession(c.providerSessionId)}
        AND EXISTS(SELECT 1 FROM slp_missions m
        WHERE m.project_id=slp_role_actors.project_id AND m.mission_id=slp_role_actors.mission_id
        AND m.generation=slp_role_actors.generation AND m.status IN ('DRAFT','RUNNING')) RETURNING actor_id`;
    if (!bound) return yield* deny("STALE_GENERATION");
    yield* sql`INSERT INTO slp_role_launches(actor_id,run_id,thread_id,generation,version,digest,injection_mode,planned_operation_id,provider_session_id)
      SELECT actor_id,${runId},thread_id,generation,${pin.version},${digest},${mode},planned_operation_id,provider_session_id
      FROM slp_role_actors WHERE actor_id=${pin.actorId}`;
  });
  const blockedReviews = (scope: Scope, taskId: string | null) =>
    sql<{
      incidentId: string;
      generation: number;
      taskId: string;
      reviewId: string;
    }>`SELECT l.task_lineage_id || ':review-limit' AS incidentId,m.generation,l.task_id AS taskId,r.review_id AS reviewId
    FROM slp_task_lineages l JOIN slp_tasks t USING(project_id,mission_id,task_id)
    JOIN slp_missions m USING(project_id,mission_id)
    JOIN slp_mission_review_attempts r ON r.project_id=l.project_id AND r.mission_id=l.mission_id
      AND r.task_id=l.task_id AND r.attempt_id=t.current_attempt_id
    WHERE l.project_id=${scope.projectId} AND l.mission_id=${scope.missionId} AND t.status='BLOCKED'
      AND l.review_rounds=${SLP_MAX_REVIEW_ROUNDS} AND r.review_id IS NOT NULL AND (${taskId} IS NULL OR t.task_id=${taskId})
    ORDER BY l.task_id`.pipe(
      Effect.map(
        (rows) =>
          rows.map(({ reviewId, ...row }) => ({
            ...row,
            reason: "Six review rounds consumed. An operator decision is required.",
            state: "NEEDS_OPERATOR" as const,
            evidenceRefs: [reviewId],
            recommendation: null,
          })) satisfies NonNullable<SlpMissionReadback["incidents"]>,
      ),
    );
  const read = Effect.fn("SlpRoleAuthority.read")(function* (
    scope: Scope,
    operatorId: string,
    actorId?: string,
  ) {
    const participants = yield* sql<SlpMissionAuthority["participants"][number]>`
      SELECT actor_id AS actorId,role,ordinal FROM slp_role_actors WHERE ${inMission(scope)} AND revoked=0 ORDER BY role,ordinal`;
    const own = actorId === undefined ? sql`1=1` : sql`actor_id=${actorId}`;
    const actors = yield* sql<SlpMissionAuthority["actors"][number]>`
      SELECT actor_id AS actorId,role,ordinal,generation,thread_id AS threadId,task_id AS taskId,
      attempt_id AS attemptId,assignment_id AS assignmentId,planned_operation_id AS plannedOperationId FROM slp_role_actors
      WHERE ${inMission(scope)} AND ${own} ORDER BY role,ordinal`;
    const promptPins =
      yield* sql<SlpPromptVersion>`SELECT p.role,p.version,p.instruction,p.digest FROM slp_mission_prompt_pins m
      JOIN slp_role_prompts p USING(project_id,role,version) WHERE m.project_id=${scope.projectId} AND m.mission_id=${scope.missionId}
      AND EXISTS (SELECT 1 FROM slp_role_actors a WHERE a.project_id=m.project_id AND a.mission_id=m.mission_id AND a.role=m.role AND ${own})
      ORDER BY p.role`;
    const launches =
      yield* sql<SlpLaunchManifest>`SELECT a.role,actor_id AS actorId,l.version,l.digest,l.thread_id AS threadId,l.run_id AS runId,
      l.generation,l.injection_mode AS injectionMode FROM slp_role_launches l JOIN slp_role_actors a USING(actor_id)
      WHERE a.project_id=${scope.projectId} AND a.mission_id=${scope.missionId} AND ${own} ORDER BY l.rowid`;
    const lineages = yield* sql<
      SlpMissionAuthority["lineages"][number]
    >`SELECT task_id AS taskId,task_lineage_id AS taskLineageId,
      review_rounds AS reviewRounds FROM slp_task_lineages l WHERE ${inMission(scope)}
      AND (${actorId ?? null} IS NULL OR EXISTS (SELECT 1 FROM slp_role_actors a WHERE a.actor_id=${actorId ?? null} AND a.task_id=l.task_id))
      ORDER BY task_id`;
    const [plan] = yield* sql<{
      operationId: string;
      requestedProfileId: string | null;
      policyRevision: number | null;
      executionOwner: number;
    }>`
      SELECT operation_id AS operationId,requested_profile_id AS requestedProfileId,policy_revision AS policyRevision,
      execution_owner AS executionOwner FROM slp_mission_start_plans WHERE ${inMission(scope)}`;
    if (!plan) return yield* deny("STORE_ERROR");
    const { executionOwner, ...fields } = plan;
    return {
      contractVersion: SLP_AUTHORITY_CONTRACT_VERSION,
      operatorId,
      participants,
      actors,
      promptPins,
      launches,
      lineages,
      startPlan: { ...fields, ownsExecution: executionOwner === 1 },
    } satisfies SlpMissionAuthority;
  });
  return {
    protocol,
    exists,
    enroll,
    enrolled,
    readPrompts,
    savePrompt,
    create,
    actorIs,
    resolveCredential,
    releaseExecution,
    retireThread,
    blockedReviews,
    instruction,
    bindLaunch: (...args: Parameters<typeof bindLaunch>) =>
      sql.withTransaction(bindLaunch(...args)),
    checkLaunch,
    read,
    planThread: (...args: Parameters<typeof planThread>) =>
      sql.withTransaction(planThread(...args)),
  };
}
