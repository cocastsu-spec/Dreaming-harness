import {
  SlpCommandError,
  SlpEffectiveExecution,
  SlpIntegrationResult,
  SlpMissionList,
  SlpMissionOutputManifest,
  SlpMissionRuntime,
  type SlpAttemptDiffTarget,
  type SlpMissionReadback,
  type SlpRoleCommand,
  type SlpMissionReadTarget,
  type SlpMissionAuthority,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";
import { mismatchedPin } from "../domain/missions/MissionGraph.ts";
import { slpProofDigest } from "../domain/missions/MissionProof.ts";

type Snapshot = SlpMissionReadback;
type Attempt = Snapshot["attempts"][number];
type Effective = NonNullable<SlpMissionRuntime["holders"][number]["effective"]>;
const deny = (code: SlpCommandError["code"]) => new SlpCommandError({ code });
const parseEffective = Schema.decodeUnknownEffect(Schema.fromJsonString(SlpEffectiveExecution));
const parseResult = Schema.decodeUnknownEffect(Schema.fromJsonString(SlpIntegrationResult));
export function makeSlpWorkspaceProjection(
  sql: SqlClient,
  accountLabel: (id: string) => Effect.Effect<string | null> = () => Effect.succeed(null),
) {
  const list = Effect.fn("SlpWorkspaceProjection.list")(function* (
    projectId: string,
    ownerId: string,
    includeLegacy: boolean,
  ) {
    const missions = yield* sql<
      (typeof SlpMissionList.Type)["missions"][number]
    >`SELECT m.mission_id AS missionId,m.objective,
      CASE WHEN c.operation_id IS NOT NULL THEN 'COMPLETED' ELSE m.status END AS status,m.version,m.generation,
      (SELECT occurred_at FROM slp_events e WHERE e.project_id=m.project_id AND e.mission_id=m.mission_id ORDER BY sequence DESC LIMIT 1) AS updatedAt
      FROM slp_missions m LEFT JOIN slp_mission_completions c USING(project_id,mission_id)
      WHERE m.project_id=${projectId} AND m.stable_owner_id=${ownerId}
      AND (${includeLegacy ? 1 : 0} OR EXISTS(SELECT 1 FROM slp_mission_start_plans p WHERE p.project_id=m.project_id AND p.mission_id=m.mission_id))
      ORDER BY updatedAt DESC,m.mission_id`;
    return { missions };
  });
  const diff = Effect.fn("SlpWorkspaceProjection.diff")(function* (
    target: SlpAttemptDiffTarget,
    attempt: Attempt | undefined,
  ) {
    const handback = attempt?.handback;
    if (
      !handback ||
      handback.commit !== target.commit ||
      handback.artifact.commit !== target.commit ||
      handback.artifactDigest !== target.artifactDigest ||
      slpProofDigest(JSON.stringify(handback.artifact)) !== target.artifactDigest
    )
      return yield* deny("STALE_EVIDENCE");
    const [retained] = yield* sql<{
      patch: Uint8Array | null;
    }>`SELECT artifact_patch AS patch FROM slp_mission_review_attempts
      WHERE project_id=${target.projectId} AND mission_id=${target.missionId} AND task_id=${target.taskId} AND attempt_id=${target.attemptId}`;
    if (!retained?.patch || slpProofDigest(retained.patch) !== handback.artifact.patchDigest)
      return yield* deny("STALE_EVIDENCE");
    const offset = target.offset ?? 0;
    const byteLength = retained.patch.length;
    if (!Number.isSafeInteger(offset) || offset < 0 || offset > byteLength)
      return yield* deny("VALIDATION_ERROR");
    const end = Math.min(byteLength, offset + 96 * 1024);
    return {
      commit: handback.commit,
      baseCommit: handback.artifact.baseCommit,
      artifactDigest: target.artifactDigest,
      patchDigest: handback.artifact.patchDigest,
      offset,
      byteLength,
      nextOffset: end < byteLength ? end : null,
      patchBase64: Buffer.from(retained.patch.subarray(offset, end)).toString("base64"),
    };
  });
  const runtime = Effect.fn("SlpWorkspaceProjection.runtime")(function* (
    target: SlpMissionReadTarget,
    view: Snapshot,
    authority: SlpMissionAuthority,
    updates?: Pick<SlpMissionRuntime, "participants" | "tasks">,
  ) {
    const { projectId, missionId } = target;
    const held = yield* sql<{
      actorId: string;
      threadId: string;
      runId: SlpMissionRuntime["holders"][number]["runId"];
      generation: number;
      state: "ENQUEUING" | "ENQUEUED";
      updatedAt: string;
      effectiveJson: string | null;
      canPause: number;
    }>`
      SELECT s.actor_id AS actorId,s.thread_id AS threadId,s.run_id AS runId,s.generation,s.state,
      strftime('%Y-%m-%dT%H:%M:%fZ',s.updated_at/1000.0,'unixepoch') AS updatedAt,
      CASE WHEN g.grant_id IS NOT NULL THEN json_object('providerInstanceId',s.provider_instance_id,'model',json_extract(g.grant_json,'$.effective.model'),
        'runtimeMode',json_extract(g.grant_json,'$.effective.runtimeMode'),'interactionMode',json_extract(g.grant_json,'$.effective.interactionMode'),
        'accountId',g.account_id,'accountLabel',NULL,'workspaceMode',CASE WHEN json_extract(r.lease_json,'$.allocationEvidence.profile')='WORKTREE' THEN 'local-worktree' END)
        END AS effectiveJson,
      (b.revoked=0 AND a.revoked=0 AND a.role='Engineer' AND b.native_run_id=s.run_id AND
        s.state='ENQUEUED' AND n.status='running' AND n.completed_at IS NULL AND w.active=1 AND w.generation=s.generation
        AND w.engineer_id=a.actor_id AND w.task_id=a.task_id AND w.attempt_id=a.attempt_id AND t.current_attempt_id=a.attempt_id
        AND m.generation=s.generation AND m.status='RUNNING' AND p.execution_owner=1) AS canPause
      FROM slp_turn_slots s JOIN slp_role_actors a ON a.actor_id=s.actor_id AND a.project_id=s.project_id AND a.mission_id=s.mission_id
      JOIN slp_missions m ON m.project_id=s.project_id AND m.mission_id=s.mission_id
      LEFT JOIN slp_mission_start_plans p ON p.project_id=s.project_id AND p.mission_id=s.mission_id
      LEFT JOIN slp_runtime_bindings b ON b.binding_id=s.binding_id AND b.thread_id=s.thread_id AND b.project_id=s.project_id
        AND b.mission_id=s.mission_id AND b.generation=s.generation AND (b.role_actor_id IS NULL OR b.role_actor_id=s.actor_id)
      LEFT JOIN slp_assignments w ON w.assignment_id=b.assignment_id AND w.assignment_id=a.assignment_id
        AND w.project_id=b.project_id AND w.mission_id=b.mission_id
      LEFT JOIN slp_tasks t ON t.project_id=w.project_id AND t.mission_id=w.mission_id AND t.task_id=w.task_id
      LEFT JOIN orchestration_v2_projection_runs n ON n.run_id=s.run_id AND n.thread_id=s.thread_id
      LEFT JOIN slp_account_grants g ON g.grant_id=b.account_use_grant_ref AND g.environment_id=b.environment_id
        AND g.project_id=s.project_id AND g.mission_id=s.mission_id AND g.generation=s.generation AND g.principal=s.actor_id
        AND json_extract(g.grant_json,'$.effective.instanceId')=s.provider_instance_id
      LEFT JOIN slp_resource_reservations r ON r.lease_id=b.resource_lease_ref AND r.binding_id=b.binding_id AND r.principal=s.actor_id
      WHERE s.project_id=${projectId} AND s.mission_id=${missionId} AND s.state<>'RELEASED'
      ORDER BY s.updated_at,s.run_id`;
    const holders: SlpMissionRuntime["holders"][number][] = [];
    const pausableWorkers: SlpMissionRuntime["pausableWorkers"][number][] = [];
    for (const row of held) {
      const a = authority.actors.find(
        (a) => a.actorId === row.actorId && (target.taskId === null || a.taskId === target.taskId),
      );
      if (!a) continue;
      const { effectiveJson, canPause, ...slot } = row;
      const same = a.threadId === row.threadId && a.generation === row.generation;
      const selection: Effective | null =
        effectiveJson === null ? null : yield* parseEffective(effectiveJson);
      const effective = selection
        ? { ...selection, accountLabel: yield* accountLabel(selection.accountId) }
        : null;
      holders.push({
        ...slot,
        effective,
        taskId: same ? a.taskId : null,
        attemptId: same ? a.attemptId : null,
        assignmentId: same ? a.assignmentId : null,
      });
      if (
        same &&
        canPause === 1 &&
        a.taskId &&
        a.attemptId &&
        a.assignmentId &&
        view.incidents?.some(
          (i) => i.generation === row.generation && i.state === "WAITING_FOR_CAPACITY",
        )
      )
        pausableWorkers.push({
          actorId: a.actorId,
          threadId: row.threadId,
          runId: row.runId,
          generation: row.generation,
          taskId: a.taskId,
          attemptId: a.attemptId,
          assignmentId: a.assignmentId,
        });
    }
    const events = yield* sql<{ kind: "actor" | "task" | "mission"; id: string; at: string }>`
      WITH changes AS (SELECT json_extract(o.receipt_json,'$.actor.actorId') AS actorId,json_extract(o.receipt_json,'$.actor.taskId') AS taskId,
        e.occurred_at AS at,e.action FROM slp_events e JOIN slp_operations o ON o.operation_id=e.operation_id
        WHERE e.project_id=${projectId} AND e.mission_id=${missionId})
      SELECT 'actor' AS kind,actorId AS id,MAX(at) AS at FROM changes WHERE actorId IS NOT NULL GROUP BY actorId
      UNION ALL SELECT 'task',taskId,MAX(at) FROM changes WHERE taskId IS NOT NULL GROUP BY taskId
      UNION ALL SELECT 'mission','',at FROM changes WHERE action='slp.mission.create'`;
    const createdAt = events.find((e) => e.kind === "mission")?.at ?? null;
    const participants = authority.actors
      .filter((a) => target.taskId === null || a.taskId === target.taskId)
      .map((a) => {
        const update = updates?.participants.find((item) => item.actorId === a.actorId);
        if (update) return update;
        const slot = holders.find((s) => s.actorId === a.actorId);
        return {
          actorId: a.actorId,
          status:
            slot?.state ?? (a.threadId ? "BOUND" : a.plannedOperationId ? "PLANNED" : "UNASSIGNED"),
          waitingReason: null,
          updatedAt:
            slot?.updatedAt ??
            events.find((e) => e.kind === "actor" && e.id === a.actorId)?.at ??
            createdAt,
        };
      });
    const tasks = view.tasks.map(
      (t) =>
        updates?.tasks.find((item) => item.taskId === t.taskId) ?? {
          taskId: t.taskId,
          status: t.status,
          waitingReason: null,
          updatedAt: events.find((e) => e.kind === "task" && e.id === t.taskId)?.at ?? null,
        },
    );
    return { participants, tasks, holders, pausableWorkers } satisfies SlpMissionRuntime;
  });
  const planIntegration = Effect.fn("SlpWorkspaceProjection.planIntegration")(function* (
    command: Extract<SlpRoleCommand, { action: "slp.integration.assign" }>,
    operationId: string,
  ) {
    const { target, payload } = command;
    yield* checkHeads(target, target.taskId, payload.acceptedHeads);
    const [inserted] =
      yield* sql`INSERT INTO slp_integration_plans VALUES(${target.projectId},${target.missionId},${target.taskId},${target.attemptId},
      ${payload.engineerId},${operationId},${JSON.stringify(payload.acceptedHeads)}) ON CONFLICT DO NOTHING RETURNING task_id`;
    if (!inserted) return yield* deny("VERSION_CONFLICT");
  });
  const saveIntegration = Effect.fn("SlpWorkspaceProjection.saveIntegration")(function* (
    target: SlpMissionReadTarget,
    result: SlpIntegrationResult,
    operationId: string,
  ) {
    // Completion has already verified the review, dependency and integration evidence in this transaction.
    const [row] = yield* sql<{
      packet: string;
      packetDigest: string;
      patch: Uint8Array;
      handback: string;
      reviewId: string;
      decision: string;
      acceptance: string;
      manifest: string;
      orderedHeads: string;
    }>`SELECT plan.accepted_heads_json AS orderedHeads,c.manifest_json AS manifest,i.frozen_json AS packet,i.forward_payload_digest AS packetDigest,
      r.artifact_patch AS patch,r.handback_json AS handback,r.review_id AS reviewId,r.review_decision_json AS decision,r.acceptance_json AS acceptance FROM slp_mission_review_attempts r JOIN slp_tasks t USING(project_id,mission_id,task_id)
      JOIN slp_mission_completions c USING(project_id,mission_id)
      JOIN slp_integration_plans plan ON plan.project_id=r.project_id AND plan.mission_id=r.mission_id AND plan.task_id=r.task_id AND plan.engineer_id=r.engineer_id
      JOIN slp_dispatch_intents i ON i.project_id=r.project_id AND i.mission_id=r.mission_id AND i.action='start'
      JOIN slp_runtime_bindings b ON b.binding_id=i.binding_id AND b.assignment_id=r.assignment_id
      WHERE json_extract(i.frozen_json,'$.input.launch.workspace.branch')=${result.branch} AND r.project_id=${target.projectId} AND r.mission_id=${target.missionId} AND r.task_id=${result.taskId}
      AND r.attempt_id=${result.attemptId} AND t.current_attempt_id=r.attempt_id AND t.status='ACCEPTED'
      AND c.operation_id=${operationId} AND r.base_commit=${result.baseCommit}
      AND EXISTS(SELECT 1 FROM json_each(c.manifest_json,'$.requiredTasks') required
        WHERE json_extract(required.value,'$.taskId')=r.task_id AND json_extract(required.value,'$.attemptId')=r.attempt_id
          AND json_extract(required.value,'$.acceptedCommit')=${result.commit} AND json_extract(required.value,'$.artifactDigest')=${result.artifactDigest})
      AND json_extract(r.acceptance_json,'$.acceptedCommit')=${result.commit} AND json_extract(r.acceptance_json,'$.artifactDigest')=${result.artifactDigest}
      AND json_extract(r.review_decision_json,'$.verdict')='PASS' AND json_extract(r.review_decision_json,'$.reviewedCommit')=${result.commit}`;
    if (!row || !row.handback || !row.patch || slpProofDigest(row.packet) !== row.packetDigest)
      return yield* deny("STALE_EVIDENCE");
    const handback = JSON.parse(row.handback) as NonNullable<Attempt["handback"]>;
    const decision = JSON.parse(row.decision) as NonNullable<
      NonNullable<Attempt["review"]>["decision"]
    >;
    const accepted = JSON.parse(row.acceptance) as NonNullable<Attempt["acceptance"]>;
    if (
      !handback.artifact ||
      handback.commit !== result.commit ||
      handback.artifact.baseCommit !== result.baseCommit ||
      slpProofDigest(JSON.stringify(handback.artifact)) !== result.artifactDigest ||
      slpProofDigest(row.patch) !== handback.artifact.patchDigest ||
      accepted.reviewId !== row.reviewId ||
      decision.reviewId !== row.reviewId ||
      decision.artifactDigest !== result.artifactDigest ||
      !decision.applied
    )
      return yield* deny("STALE_EVIDENCE");
    // Manifest order is canonical by task ID. The plan independently pins the Lead's merge order.
    const manifest = yield* Schema.decodeUnknownEffect(
      Schema.fromJsonString(SlpMissionOutputManifest),
    )(row.manifest).pipe(Effect.mapError(() => deny("STALE_EVIDENCE")));
    const orderedHeads = yield* Schema.decodeUnknownEffect(
      Schema.fromJsonString(SlpIntegrationResult.fields.acceptedHeads),
    )(row.orderedHeads).pipe(Effect.mapError(() => deny("STALE_EVIDENCE")));
    if (
      mismatchedPin(result.acceptedHeads, orderedHeads) !== undefined ||
      orderedHeads.some((pin, i) => pin.taskId !== result.acceptedHeads[i]?.taskId)
    )
      return yield* deny("STALE_EVIDENCE");
    if (
      manifest.projectId !== target.projectId ||
      manifest.missionId !== target.missionId ||
      manifest.requiredTasks.filter((pin) => pin.taskId === result.taskId).length !== 1 ||
      mismatchedPin(
        result.acceptedHeads,
        manifest.requiredTasks.filter((pin) => pin.taskId !== result.taskId),
      ) !== undefined
    )
      return yield* deny("STALE_EVIDENCE");
    yield* checkHeads(target, result.taskId, result.acceptedHeads);
    yield* sql`INSERT INTO slp_integration_results(project_id,mission_id,result_json)
      VALUES(${target.projectId},${target.missionId},${JSON.stringify(result)})`;
  });
  const checkHeads = Effect.fn("SlpWorkspaceProjection.checkHeads")(function* (
    target: SlpMissionReadTarget,
    taskId: string,
    heads: SlpIntegrationResult["acceptedHeads"],
  ) {
    if (!heads.length) return yield* deny("PROOF_REQUIRED");
    const required = yield* sql<{
      taskId: string;
      contractVersion: number;
      criterionVersion: number;
    }>`
      WITH current_graph AS (
        SELECT graph_json AS graph FROM slp_mission_graphs WHERE project_id=${target.projectId} AND mission_id=${target.missionId}
        ORDER BY graph_version DESC LIMIT 1
      )
      SELECT source.value AS taskId,json_extract(task.value,'$.contractVersion') AS contractVersion,
        json_extract(task.value,'$.criterionVersion') AS criterionVersion
      FROM current_graph g JOIN json_each(g.graph,'$.requiredTasks') source
      LEFT JOIN json_each(g.graph,'$.tasks') task ON json_extract(task.value,'$.taskId')=source.value
      WHERE source.value<>${taskId}`;
    if (required.length !== heads.length) return yield* deny("STALE_EVIDENCE");
    const expected = new Map(required.map((pin) => [pin.taskId, pin]));
    const ids = new Set<string>();
    for (const head of heads) {
      const contract = expected.get(head.taskId);
      if (
        !contract ||
        contract.contractVersion !== head.contractVersion ||
        contract.criterionVersion !== head.criterionVersion
      )
        return yield* deny("STALE_EVIDENCE");
      if (head.taskId === taskId || ids.has(head.taskId)) return yield* deny("STALE_EVIDENCE");
      ids.add(head.taskId);
      const [valid] =
        yield* sql`SELECT 1 FROM slp_mission_review_attempts r JOIN slp_tasks t USING(project_id,mission_id,task_id)
        WHERE r.project_id=${target.projectId} AND r.mission_id=${target.missionId} AND r.task_id=${head.taskId}
        AND t.current_attempt_id=r.attempt_id AND r.attempt_id=${head.attemptId} AND t.status='ACCEPTED'
        AND r.contract_version=${head.contractVersion} AND r.criterion_version=${head.criterionVersion}
        AND json_extract(r.acceptance_json,'$.acceptedCommit')=${head.acceptedCommit} AND json_extract(r.acceptance_json,'$.artifactDigest')=${head.artifactDigest}`;
      if (!valid) return yield* deny("STALE_EVIDENCE");
    }
  });
  const integration = Effect.fn("SlpWorkspaceProjection.integration")(function* (
    target: SlpMissionReadTarget,
  ) {
    const [row] = yield* sql<{
      result: string;
    }>`SELECT result_json AS result FROM slp_integration_results WHERE project_id=${target.projectId} AND mission_id=${target.missionId}`;
    return row ? yield* parseResult(row.result) : undefined;
  });
  return { list, diff, runtime, planIntegration, saveIntegration, integration };
}
