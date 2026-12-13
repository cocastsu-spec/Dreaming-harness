import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";
import type { SlpSendPermit } from "./SlpRuntimeBindings.ts";

interface TurnScope {
  readonly projectId: string;
  readonly missionId: string;
}
export interface SlpWireTurn {
  readonly actorId: string;
  readonly runId: string;
  readonly threadId: string;
  readonly messageId: string;
  readonly mcpSessionId: string;
  readonly providerSessionId: string;
  readonly providerInstanceId: string;
}

export function makeSlpTurnSlots(sql: SqlClient) {
  const reconcile = Effect.fn("SlpTurnSlots.reconcile")(function* (scope: TurnScope) {
    const now = yield* Clock.currentTimeMillis;
    return yield* sql`UPDATE slp_turn_slots AS s SET state='RELEASED',updated_at=${now}
      WHERE s.project_id=${scope.projectId} AND s.mission_id=${scope.missionId} AND s.state<>'RELEASED'
      AND EXISTS (SELECT 1 FROM orchestration_v2_projection_runs r
        JOIN orchestration_v2_projection_run_attempts a ON a.run_id=r.run_id AND a.thread_id=r.thread_id
          AND a.attempt_id=json_extract(r.payload_json,'$.activeAttemptId') AND a.provider_instance_id=s.provider_instance_id
        JOIN orchestration_v2_projection_provider_turns t ON t.run_attempt_id=a.attempt_id AND t.thread_id=a.thread_id
          AND t.provider_thread_id=a.provider_thread_id AND (a.provider_turn_id IS NULL OR a.provider_turn_id=t.provider_turn_id)
        JOIN orchestration_v2_projection_provider_threads pt ON pt.provider_thread_id=t.provider_thread_id AND pt.thread_id=s.thread_id
          AND pt.provider_instance_id=s.provider_instance_id AND pt.provider_session_id=s.provider_session_id
        WHERE r.run_id=s.run_id AND r.thread_id=s.thread_id AND r.provider_instance_id=s.provider_instance_id
          AND json_extract(r.payload_json,'$.userMessageId')=s.message_id
          AND r.completed_at IS NOT NULL AND r.status IN ('completed','interrupted','cancelled','failed')
          AND a.status IN ('completed','interrupted','cancelled','failed')
          AND t.completed_at IS NOT NULL AND t.status IN ('completed','interrupted','cancelled','failed')
          AND json_extract(t.payload_json,'$.nativeTurnRef.strength')='strong'
          AND length(json_extract(t.payload_json,'$.nativeTurnRef.nativeId'))>0
          AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_run_attempts sibling
            WHERE sibling.run_id=r.run_id AND sibling.status NOT IN ('completed','interrupted','cancelled','failed','rolled_back'))
          AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_provider_turns sibling
            WHERE sibling.run_attempt_id=a.attempt_id AND (sibling.completed_at IS NULL OR
              sibling.status NOT IN ('completed','interrupted','cancelled','failed'))))
      RETURNING run_id AS runId`;
  });

  // T3 admission precedes turn/start. Include admitted requests awaiting their first queue offer.
  const available = Effect.fn("SlpTurnSlots.available")(function* (
    scope: TurnScope & { bindingId: string },
  ) {
    const [role] = yield* sql<{
      max: number;
    }>`SELECT MIN(2,json_extract(ap.policy_json,'$.maxConcurrent')) AS max
      FROM slp_runtime_bindings b JOIN slp_binding_slot_owners o USING(binding_id)
      JOIN slp_account_grants g ON g.grant_id=b.account_use_grant_ref AND g.principal=o.actor_id
      JOIN slp_account_policies ap ON ap.project_id=b.project_id AND ap.environment_id=b.environment_id AND ap.revision=b.grant_revision
      WHERE b.binding_id=${scope.bindingId}`;
    if (!role) return true;
    yield* reconcile(scope);
    const [count] = yield* sql<{ n: number }>`SELECT COUNT(*) AS n FROM (
      SELECT run_id FROM slp_turn_slots WHERE project_id=${scope.projectId} AND mission_id=${scope.missionId} AND state<>'RELEASED'
      UNION ALL SELECT i.native_run_id FROM slp_dispatch_intents i JOIN slp_message_permits p USING(intent_id)
        LEFT JOIN orchestration_v2_projection_runs r ON r.run_id=i.native_run_id AND r.thread_id=i.thread_id
        WHERE i.project_id=${scope.projectId} AND i.mission_id=${scope.missionId} AND i.action<>'stop'
          AND i.state='ACCEPTED' AND p.enqueue_state IS NULL AND r.completed_at IS NULL)`;
    return !!count && count.n < role.max;
  });
  const claim = Effect.fn("SlpTurnSlots.claim")(function* (
    permit: SlpSendPermit,
    turn: SlpWireTurn,
  ) {
    yield* reconcile(permit);
    const now = yield* Clock.currentTimeMillis;
    const rows = yield* sql`INSERT INTO slp_turn_slots(project_id,mission_id,generation,actor_id,
        thread_id,message_id,run_id,mcp_session_id,provider_session_id,provider_instance_id,binding_id,state,updated_at)
      SELECT o.project_id,o.mission_id,o.generation,o.actor_id,o.thread_id,${turn.messageId},${turn.runId},
        ${turn.mcpSessionId},${turn.providerSessionId},${turn.providerInstanceId},o.binding_id,'ENQUEUING',${now}
      FROM slp_binding_slot_owners o
      JOIN slp_role_actors a ON a.actor_id=o.actor_id AND a.thread_id=o.thread_id AND a.generation=o.generation
        AND a.provider_instance_id=${turn.providerInstanceId} AND a.revoked=0
      JOIN slp_mission_start_plans plan ON plan.project_id=o.project_id AND plan.mission_id=o.mission_id AND plan.execution_owner=1
      JOIN slp_account_grants g ON g.grant_id=${permit.accountUseGrantRef} AND g.principal=o.actor_id
        AND g.revoked_at IS NULL AND g.expires_at>${now} AND g.generation=o.generation
      JOIN slp_account_policies policy ON policy.project_id=o.project_id AND policy.environment_id=g.environment_id AND policy.revision=g.policy_revision
      JOIN slp_resource_reservations res ON res.binding_id=o.binding_id AND res.lease_id=${permit.resourceLeaseRef}
        AND res.principal=o.actor_id AND res.state='ACTIVE' AND res.expiry>${now}
      WHERE o.binding_id=${permit.bindingId} AND o.actor_id=${turn.actorId} AND o.thread_id=${turn.threadId}
        AND o.generation=${permit.currentGeneration}
        AND (SELECT COUNT(*) FROM slp_turn_slots s WHERE s.project_id=o.project_id AND s.mission_id=o.mission_id AND s.state<>'RELEASED')
          < MIN(2,json_extract(policy.policy_json,'$.maxConcurrent'))
        AND NOT EXISTS (SELECT 1 FROM slp_turn_slots s WHERE s.thread_id=o.thread_id AND s.state<>'RELEASED')
        AND NOT EXISTS (SELECT 1 FROM slp_turn_slots s WHERE s.state<>'RELEASED' AND s.provider_instance_id=${turn.providerInstanceId}
          AND s.provider_session_id<>${turn.providerSessionId})
      ON CONFLICT DO NOTHING RETURNING run_id`;
    return rows.length === 1;
  });

  const holders = (scope: TurnScope) => sql<{
    threadId: string;
    messageId: string;
    runId: string;
    actorId: string;
    generation: number;
    state: string;
  }>`
    SELECT thread_id AS threadId,message_id AS messageId,run_id AS runId,actor_id AS actorId,generation,state
    FROM slp_turn_slots WHERE project_id=${scope.projectId} AND mission_id=${scope.missionId} AND state<>'RELEASED' ORDER BY updated_at`;
  const enqueued = Effect.fn("SlpTurnSlots.enqueued")(function* (
    turn: Pick<SlpWireTurn, "threadId" | "messageId" | "runId">,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const updated = yield* sql`UPDATE slp_turn_slots SET state='ENQUEUED',updated_at=${now}
      WHERE thread_id=${turn.threadId} AND message_id=${turn.messageId} AND run_id=${turn.runId} AND state='ENQUEUING' RETURNING run_id`;
    return updated.length === 1;
  });
  return { claim, enqueued, holders, reconcile, available };
}
