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
import * as Clock from "effect/Clock";
import {
  matchesIntegrationGitProof,
  type SlpIntegrationGitTarget,
  type SlpIntegrationGitProof,
} from "../integrations/SlpGitArtifact.ts";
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
      FROM slp_turn_slots s JOIN slp_binding_slot_owners owner ON owner.binding_id=s.binding_id AND owner.actor_id=s.actor_id
        AND owner.thread_id=s.thread_id AND owner.project_id=s.project_id AND owner.mission_id=s.mission_id AND owner.generation=s.generation
      JOIN slp_role_actors a ON a.actor_id=s.actor_id AND a.project_id=s.project_id AND a.mission_id=s.mission_id
      JOIN slp_missions m ON m.project_id=s.project_id AND m.mission_id=s.mission_id
      LEFT JOIN slp_mission_start_plans p ON p.project_id=s.project_id AND p.mission_id=s.mission_id
      JOIN slp_runtime_bindings b ON b.binding_id=s.binding_id AND b.thread_id=s.thread_id AND b.project_id=s.project_id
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
        AND a.generation=s.generation AND m.generation=s.generation AND a.thread_id=s.thread_id
        AND a.provider_instance_id=s.provider_instance_id AND a.revoked=0 AND b.revoked=0
        AND (a.provider_session_id=s.mcp_session_id OR (s.state='ENQUEUING' AND a.provider_session_id IS NULL))
        AND (b.assignment_id IS NULL OR (w.active=1 AND w.task_id=a.task_id AND w.attempt_id=a.attempt_id AND t.current_attempt_id=w.attempt_id))
      ORDER BY s.updated_at,s.run_id`;
    const holders: SlpMissionRuntime["holders"][number][] = [];
    const pausableWorkers: SlpMissionRuntime["pausableWorkers"][number][] = [];
    for (const row of held) {
      const a = authority.actors.find(
        (a) => a.actorId === row.actorId && (target.taskId === null || a.taskId === target.taskId),
      );
      if (!a) continue;
      const { effectiveJson, canPause, ...slot } = row;
      const selection: Effective | null =
        effectiveJson === null ? null : yield* parseEffective(effectiveJson);
      const effective = selection
        ? { ...selection, accountLabel: yield* accountLabel(selection.accountId) }
        : null;
      holders.push({
        ...slot,
        effective,
        taskId: a.taskId,
        attemptId: a.attemptId,
        assignmentId: a.assignmentId,
      });
      if (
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
        const slot = holders.find((s) => s.actorId === a.actorId);
        if (
          update &&
          ((update.status !== "ENQUEUING" && update.status !== "ENQUEUED") ||
            update.status === slot?.state)
        )
          return update;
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
    const [graph] = yield* sql<{
      version: number;
    }>`SELECT g.graph_version AS version FROM slp_mission_graphs g
      JOIN slp_missions m USING(project_id,mission_id) WHERE g.project_id=${target.projectId} AND g.mission_id=${target.missionId}
      AND m.generation=${target.generation} AND m.status IN ('DRAFT','RUNNING')
      ORDER BY g.graph_version DESC LIMIT 1`;
    if (!graph) return yield* deny("INVALID_GRAPH");
    const [existing] =
      yield* sql`SELECT 1 FROM slp_mission_graphs g JOIN json_each(g.graph_json,'$.tasks') t
      WHERE g.project_id=${target.projectId} AND g.mission_id=${target.missionId} AND json_extract(t.value,'$.taskId')=${target.taskId}
      UNION ALL SELECT 1 FROM slp_tasks WHERE project_id=${target.projectId} AND mission_id=${target.missionId} AND task_id=${target.taskId}
      LIMIT 1`;
    if (existing) return yield* deny("VERSION_CONFLICT");
    yield* checkHeads(target, null, payload.acceptedHeads);
    const [lineage] = yield* sql<{
      id: string;
    }>`INSERT INTO slp_task_lineages(task_lineage_id,project_id,mission_id,task_id)
      VALUES('slp:lineage:'||lower(hex(randomblob(16))),${target.projectId},${target.missionId},${target.taskId})
      ON CONFLICT DO NOTHING RETURNING task_lineage_id AS id`;
    if (!lineage) return yield* deny("VERSION_CONFLICT");
    const [inserted] =
      yield* sql`INSERT INTO slp_integration_plans(project_id,mission_id,task_id,attempt_id,engineer_id,operation_id,
        task_lineage_id,source_graph_version,generation,accepted_heads_json) VALUES(${target.projectId},${target.missionId},${target.taskId},${target.attemptId},
      ${payload.engineerId},${operationId},${lineage.id},${graph.version},${target.generation},${JSON.stringify(payload.acceptedHeads)}) ON CONFLICT DO NOTHING RETURNING task_id`;
    if (!inserted) return yield* deny("VERSION_CONFLICT");
  });
  const verifyStaging = Effect.fn("SlpWorkspaceProjection.verifyStaging")(function* (
    target: SlpMissionReadTarget,
    result: SlpIntegrationGitTarget,
  ) {
    const { graphVersion } = result;
    const rows = yield* sql<{
      attempt: string;
      previous: string | null;
      intent: string;
      source: string | null;
      binding: string;
      nativeThread: string;
      ordinal: number;
      packet: string;
      digest: string;
    }>`SELECT r.attempt_id AS attempt,r.previous_attempt_id AS previous,i.intent_id AS intent,i.source_intent_id AS source,
      i.binding_id AS binding,i.native_thread AS nativeThread,i.run_ordinal AS ordinal,i.frozen_json AS packet,i.forward_payload_digest AS digest
      FROM slp_integration_plans p
      JOIN slp_missions m ON m.project_id=p.project_id AND m.mission_id=p.mission_id AND m.generation=p.generation
      JOIN slp_mission_graphs g ON g.project_id=p.project_id AND g.mission_id=p.mission_id AND g.graph_version=p.source_graph_version
      JOIN slp_mission_graphs staged ON staged.project_id=p.project_id AND staged.mission_id=p.mission_id
        AND staged.operation_id=p.operation_id AND staged.graph_version=p.source_graph_version+1
        AND EXISTS(SELECT 1 FROM json_each(staged.graph_json,'$.requiredTasks') slot WHERE slot.value=p.task_id)
      JOIN slp_mission_review_attempts r ON r.project_id=p.project_id AND r.mission_id=p.mission_id AND r.task_id=p.task_id
        AND r.engineer_id=p.engineer_id AND r.base_commit=${result.baseCommit} AND r.graph_version BETWEEN staged.graph_version AND ${graphVersion}
      JOIN slp_assignments w ON w.assignment_id=r.assignment_id AND w.engineer_id=p.engineer_id AND w.workspace_ref=r.workspace_ref
        AND w.project_id=p.project_id AND w.mission_id=p.mission_id AND w.task_id=p.task_id AND w.generation=p.generation AND w.attempt_id=${result.attemptId}
      JOIN slp_binding_slot_owners b ON b.assignment_id=w.assignment_id AND b.actor_id=p.engineer_id
      JOIN slp_completed_native_intents i ON i.project_id=p.project_id AND i.mission_id=p.mission_id AND i.generation=p.generation
        AND i.binding_id=b.binding_id AND b.binding_id=${result.bindingId} AND i.thread_id=b.thread_id AND i.actor_id=b.actor_id
        AND i.branch=${result.branch} AND i.worktree=${result.worktree}
        AND length(i.native_thread)>0 AND length(i.worktree)>0 AND json_extract(i.frozen_json,'$.plan.workspaceBase')=r.base_commit
        AND json_extract(i.frozen_json,'$.plan.bindingId')=b.binding_id
      JOIN slp_operations op ON op.operation_id=i.operation_id AND op.project_id=p.project_id AND op.mission_id=p.mission_id
        AND json_extract(op.receipt_json,'$.operationId')=op.operation_id AND json_extract(op.receipt_json,'$.action')=op.action
        AND json_extract(op.receipt_json,'$.projectId')=p.project_id AND json_extract(op.receipt_json,'$.missionId')=p.mission_id
        AND json_extract(op.receipt_json,'$.generation')=p.generation AND json_extract(op.receipt_json,'$.actor.taskId')=p.task_id
        AND EXISTS(SELECT 1 FROM json_each(op.receipt_json,'$.intentIds') ids WHERE ids.value=i.intent_id)
      JOIN slp_role_actors lead ON lead.project_id=p.project_id AND lead.mission_id=p.mission_id AND lead.role='Lead'
        AND lead.actor_id=json_extract(op.receipt_json,'$.actor.actorId') AND json_extract(op.receipt_json,'$.actor.role')='Lead'
      LEFT JOIN slp_mission_review_attempts prev ON prev.project_id=p.project_id AND prev.mission_id=p.mission_id AND prev.task_id=p.task_id
        AND prev.attempt_id=r.previous_attempt_id AND prev.assignment_id=w.assignment_id AND prev.workspace_ref=w.workspace_ref
      WHERE p.project_id=${target.projectId} AND p.mission_id=${target.missionId} AND p.task_id=${result.taskId}
        AND ${graphVersion}=(SELECT MAX(graph_version) FROM slp_mission_graphs WHERE project_id=p.project_id AND mission_id=p.mission_id)
        AND EXISTS(SELECT 1 FROM slp_mission_graphs current JOIN json_each(current.graph_json,'$.requiredTasks') stage
          WHERE current.project_id=p.project_id AND current.mission_id=p.mission_id AND current.graph_version=${graphVersion} AND stage.value=p.task_id)
        AND NOT EXISTS(SELECT 1 FROM json_each(g.graph_json,'$.tasks') source WHERE json_extract(source.value,'$.taskId')=p.task_id)
        AND NOT EXISTS(SELECT 1 FROM json_each(g.graph_json,'$.requiredTasks') source
          WHERE NOT EXISTS(SELECT 1 FROM json_each(p.accepted_heads_json) pin JOIN json_each(g.graph_json,'$.tasks') task
            ON json_extract(task.value,'$.taskId')=source.value AND json_extract(task.value,'$.contractVersion')=json_extract(pin.value,'$.contractVersion')
            AND json_extract(task.value,'$.criterionVersion')=json_extract(pin.value,'$.criterionVersion') WHERE json_extract(pin.value,'$.taskId')=source.value))
        AND json_array_length(g.graph_json,'$.requiredTasks')=json_array_length(p.accepted_heads_json)
        AND NOT EXISTS(SELECT 1 FROM slp_mission_review_attempts sr
          LEFT JOIN slp_runtime_bindings sb ON sb.assignment_id=sr.assignment_id
          LEFT JOIN slp_dispatch_intents si ON si.binding_id=sb.binding_id AND si.action='start' AND si.state='ACCEPTED'
          WHERE sr.project_id=p.project_id AND sr.mission_id=p.mission_id AND sr.task_id<>p.task_id AND sr.acceptance_json IS NOT NULL
          AND (sr.workspace_ref=r.workspace_ref
            OR json_extract(si.frozen_json,'$.input.launch.workspace.worktreePath')=i.worktree
            OR json_extract(si.frozen_json,'$.input.launch.workspace.branch')=i.branch))
        AND (r.attempt_id<>${result.attemptId} OR (i.intent_id=${result.intentId} AND i.native_run_id=${result.runId}
          AND i.slot_session=i.current_session AND EXISTS(SELECT 1 FROM slp_runtime_bindings latest
          WHERE latest.binding_id=b.binding_id AND latest.native_run_id=i.native_run_id)
          AND NOT EXISTS(SELECT 1 FROM orchestration_v2_projection_runs later WHERE later.thread_id=i.thread_id AND later.ordinal>i.run_ordinal)
          AND NOT EXISTS(SELECT 1 FROM slp_dispatch_intents pending WHERE pending.binding_id=b.binding_id
            AND pending.state IN ('PREPARED','FORWARDED','UNCERTAIN'))))
        AND ((r.attempt_id=p.attempt_id AND r.previous_attempt_id IS NULL AND r.revision_json IS NULL
          AND i.action='start' AND i.source_intent_id IS NULL AND i.operation_id=p.operation_id AND op.action='slp.integration.assign'
          AND json_extract(op.receipt_json,'$.actor.attemptId')=r.attempt_id
          AND json_extract(i.frozen_json,'$.input.launch.workspace.type')='existing_worktree'
          AND json_extract(i.frozen_json,'$.input.launch.workspace.branch')=i.branch
          AND json_extract(i.frozen_json,'$.input.launch.workspace.worktreePath')=i.worktree)
        OR (r.attempt_id<>p.attempt_id AND i.action='continue' AND op.action='slp.task.revise'
          AND json_extract(i.frozen_json,'$.input.thread')=i.thread_id
          AND json_extract(r.revision_json,'$.operationId')=i.operation_id AND json_extract(r.revision_json,'$.leadId')=lead.actor_id
          AND json_extract(op.receipt_json,'$.actor.attemptId')=prev.attempt_id
          AND json_extract(prev.review_decision_json,'$.verdict')='REQUEST_CHANGES'
          AND json_extract(prev.review_decision_json,'$.applied')=1 AND json_extract(prev.review_decision_json,'$.reviewId')=prev.review_id
          AND json_extract(prev.review_decision_json,'$.artifactDigest')=json_extract(prev.handback_json,'$.artifactDigest')
          AND json_extract(prev.review_decision_json,'$.reviewedCommit')=json_extract(prev.handback_json,'$.commit')
          AND json_extract(i.frozen_json,'$.plan.revision.commit')=json_extract(prev.handback_json,'$.commit')
          AND json_extract(i.frozen_json,'$.plan.revision.sourceIntentId')=i.source_intent_id
          AND json_extract(i.frozen_json,'$.plan.revision.engineerId')=w.engineer_id
          AND json_extract(i.frozen_json,'$.plan.revision.assignmentId')=w.assignment_id
          AND json_extract(i.frozen_json,'$.plan.revision.taskId')=w.task_id
          AND json_extract(i.frozen_json,'$.plan.revision.workspaceRef')=w.workspace_ref
          AND json_extract(i.frozen_json,'$.plan.revision.nativeThreadId')=i.native_thread))
      ORDER BY i.run_ordinal`;
    // Each reviewed attempt must extend the preceding admitted turn on the same native workspace.
    const first = rows[0];
    if (!first || first.previous !== null || rows.at(-1)?.attempt !== result.attemptId)
      return yield* deny("STALE_EVIDENCE");
    for (const [index, row] of rows.entries()) {
      const previous = rows[index - 1];
      if (
        slpProofDigest(row.packet) !== row.digest ||
        (previous &&
          (row.previous !== previous.attempt ||
            row.source !== previous.intent ||
            row.ordinal !== previous.ordinal + 1 ||
            row.binding !== first.binding ||
            row.nativeThread !== first.nativeThread))
      )
        return yield* deny("STALE_EVIDENCE");
    }
  });
  const integrationTarget = Effect.fn("SlpWorkspaceProjection.integrationTarget")(function* (
    target: SlpMissionReadTarget,
    operationId: string,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const rows = yield* sql<
      Omit<
        SlpIntegrationGitTarget,
        "acceptedHeads" | "operationId" | "reviewDigest" | "graphDigest" | "sourceGraphDigest"
      > & { pins: string; review: string; graph: string; sourceGraph: string }
    >`
      SELECT p.project_id AS projectId,p.mission_id AS missionId,p.operation_id AS planId,p.task_lineage_id AS lineageId,
        m.version,m.generation,p.source_graph_version AS sourceGraphVersion,
        g.graph_version AS graphVersion,g.graph_json AS graph,src.graph_json AS sourceGraph,
        json_array(r.handback_json,r.review_request_json,r.review_decision_json,r.acceptance_json) AS review,
        json_extract(op.receipt_json,'$.actor.actorId') AS leadId,p.engineer_id AS engineerId,p.task_id AS taskId,
        r.attempt_id AS attemptId,r.review_id AS reviewId,r.assignment_id AS assignmentId,r.workspace_ref AS workspaceRef,
        b.binding_id AS bindingId,b.environment_id AS environmentId,lease.lease_id AS leaseId,lease.allocation_id AS allocationId,
        lease.host_epoch AS hostEpoch,lease.server_epoch AS serverEpoch,json_extract(lease.lease_json,'$.fencingToken') AS fencingToken,
        json_extract(lease.lease_json,'$.allocationEvidence.manifestDigest') AS manifestDigest,
        i.intent_id AS intentId,i.native_run_id AS runId,project.workspace_root AS repository,i.worktree,i.branch,r.base_commit AS baseCommit,
        json_extract(r.acceptance_json,'$.acceptedCommit') AS "commit",json_extract(r.handback_json,'$.artifact.tree') AS tree,
        json_extract(r.acceptance_json,'$.artifactDigest') AS artifactDigest,p.accepted_heads_json AS pins
      FROM slp_integration_plans p JOIN slp_operations op ON op.operation_id=p.operation_id
      JOIN slp_mission_graphs src ON src.project_id=p.project_id AND src.mission_id=p.mission_id AND src.graph_version=p.source_graph_version
      JOIN slp_mission_graphs g ON g.project_id=p.project_id AND g.mission_id=p.mission_id
        AND g.graph_version=(SELECT MAX(graph_version) FROM slp_mission_graphs WHERE project_id=p.project_id AND mission_id=p.mission_id)
      JOIN projection_projects project ON project.project_id=p.project_id AND project.archived_at IS NULL AND project.deleted_at IS NULL
      JOIN slp_missions m ON m.project_id=p.project_id AND m.mission_id=p.mission_id AND m.generation=p.generation AND m.status IN ('RUNNING','DRAFT')
      JOIN slp_tasks t ON t.project_id=p.project_id AND t.mission_id=p.mission_id AND t.task_id=p.task_id AND t.status='ACCEPTED'
      JOIN slp_mission_review_attempts r ON r.project_id=p.project_id AND r.mission_id=p.mission_id AND r.task_id=p.task_id
        AND r.attempt_id=t.current_attempt_id AND r.engineer_id=p.engineer_id AND r.acceptance_json IS NOT NULL
      JOIN slp_assignments w ON w.assignment_id=r.assignment_id AND w.attempt_id=r.attempt_id AND w.active=1
      JOIN slp_runtime_bindings b ON b.assignment_id=w.assignment_id AND b.generation=m.generation AND b.revoked=0
      JOIN slp_completed_native_intents i ON i.binding_id=b.binding_id AND i.native_run_id=b.native_run_id AND i.actor_id=p.engineer_id
      JOIN slp_resource_reservations lease ON lease.binding_id=b.binding_id AND lease.lease_id=b.resource_lease_ref
        AND lease.project_id=p.project_id AND lease.mission_id=p.mission_id AND lease.mission_generation=m.generation
        AND lease.environment_id=b.environment_id AND lease.assignment_id=w.assignment_id AND lease.principal=w.engineer_id
        AND lease.state='ACTIVE' AND lease.expiry>${now} AND json_type(lease.lease_json,'$.fencingToken')='integer'
        AND json_type(lease.lease_json,'$.allocationEvidence.manifestDigest')='text'
      JOIN slp_resource_hosts host ON host.host_id=lease.host_id AND host.host_epoch=lease.host_epoch
      WHERE p.project_id=${target.projectId} AND p.mission_id=${target.missionId}
        AND NOT EXISTS(SELECT 1 FROM slp_turn_slots held WHERE held.binding_id=b.binding_id AND held.state<>'RELEASED')`;
    const [row] = rows;
    if (!row || rows.length !== 1) return yield* deny("STALE_EVIDENCE");
    const { pins, review, graph, sourceGraph, ...scope } = row;
    const acceptedHeads = yield* Schema.decodeUnknownEffect(
      Schema.fromJsonString(SlpIntegrationResult.fields.acceptedHeads),
    )(pins).pipe(Effect.mapError(() => deny("STALE_EVIDENCE")));
    const snapshot = {
      ...scope,
      operationId,
      acceptedHeads,
      reviewDigest: slpProofDigest(review),
      graphDigest: slpProofDigest(graph),
      sourceGraphDigest: slpProofDigest(sourceGraph),
    };
    yield* verifyStaging(target, snapshot);
    yield* checkHeads(target, snapshot.taskId, acceptedHeads);
    return snapshot;
  });
  const saveIntegration = Effect.fn("SlpWorkspaceProjection.saveIntegration")(function* (
    target: SlpMissionReadTarget,
    result: SlpIntegrationResult,
    operationId: string,
    proof?: SlpIntegrationGitProof,
  ) {
    // Completion has already verified the review, dependency and integration evidence in this transaction.
    const [row] = yield* sql<{
      patch: Uint8Array;
      handback: string;
      reviewId: string;
      decision: string;
      acceptance: string;
      manifest: string;
      orderedHeads: string;
    }>`SELECT plan.accepted_heads_json AS orderedHeads,c.manifest_json AS manifest,
      r.artifact_patch AS patch,r.handback_json AS handback,r.review_id AS reviewId,r.review_decision_json AS decision,r.acceptance_json AS acceptance FROM slp_mission_review_attempts r JOIN slp_tasks t USING(project_id,mission_id,task_id)
      JOIN slp_mission_completions c USING(project_id,mission_id)
      JOIN slp_integration_plans plan ON plan.project_id=r.project_id AND plan.mission_id=r.mission_id AND plan.task_id=r.task_id AND plan.engineer_id=r.engineer_id
      WHERE r.project_id=${target.projectId} AND r.mission_id=${target.missionId} AND r.task_id=${result.taskId}
      AND r.attempt_id=${result.attemptId} AND t.current_attempt_id=r.attempt_id AND t.status='ACCEPTED'
      AND c.operation_id=${operationId} AND r.base_commit=${result.baseCommit}
      AND EXISTS(SELECT 1 FROM json_each(c.manifest_json,'$.requiredTasks') required
        WHERE json_extract(required.value,'$.taskId')=r.task_id AND json_extract(required.value,'$.attemptId')=r.attempt_id
          AND json_extract(required.value,'$.acceptedCommit')=${result.commit} AND json_extract(required.value,'$.artifactDigest')=${result.artifactDigest}
          AND json_extract(required.value,'$.criterionVersion')=r.criterion_version AND json_extract(required.value,'$.contractVersion')=r.contract_version)
      AND json_extract(r.acceptance_json,'$.acceptedCommit')=${result.commit} AND json_extract(r.acceptance_json,'$.artifactDigest')=${result.artifactDigest}
      AND json_extract(r.review_decision_json,'$.verdict')='PASS' AND json_extract(r.review_decision_json,'$.reviewedCommit')=${result.commit}`;
    if (!row || !row.handback || !row.patch) return yield* deny("STALE_EVIDENCE");
    const handback = JSON.parse(row.handback) as NonNullable<Attempt["handback"]>;
    const decision = JSON.parse(row.decision) as NonNullable<
      NonNullable<Attempt["review"]>["decision"]
    >;
    const accepted = JSON.parse(row.acceptance) as NonNullable<Attempt["acceptance"]>;
    if (
      !handback.artifact ||
      handback.commit !== result.commit ||
      handback.artifact.commit !== result.commit ||
      handback.artifactDigest !== result.artifactDigest ||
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
    const observed = yield* integrationTarget(target, operationId);
    if (
      !proof ||
      !matchesIntegrationGitProof(observed, proof) ||
      manifest.graphVersion !== observed.graphVersion ||
      result.commit !== observed.commit ||
      result.taskId !== observed.taskId ||
      result.attemptId !== observed.attemptId ||
      result.branch !== observed.branch ||
      result.baseCommit !== observed.baseCommit ||
      result.artifactDigest !== observed.artifactDigest
    )
      return yield* deny("STALE_EVIDENCE");
    yield* sql`INSERT INTO slp_integration_results(project_id,mission_id,result_json,operation_id,git_receipt_json)
      VALUES(${target.projectId},${target.missionId},${JSON.stringify(result)},${operationId},${proof.receipt})`;
  });
  const checkHeads = Effect.fn("SlpWorkspaceProjection.checkHeads")(function* (
    target: SlpMissionReadTarget,
    taskId: string | null,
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
      WHERE source.value IS NOT ${taskId}`;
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
  return {
    list,
    diff,
    runtime,
    integrationTarget,
    planIntegration: (...args: Parameters<typeof planIntegration>) =>
      sql.withTransaction(planIntegration(...args)),
    saveIntegration: (...args: Parameters<typeof saveIntegration>) =>
      sql.withTransaction(saveIntegration(...args)),
    integration,
  };
}
