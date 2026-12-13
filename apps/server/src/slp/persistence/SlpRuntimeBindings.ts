import type { MessageId, RunId, ThreadId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";

import {
  readFrozenSlpPacket,
  type SlpFrozenSkillSelection,
  type SlpIntentIdentity,
} from "./SlpIntentStore.ts";

export interface SlpSendPermit {
  readonly bindingId: string;
  readonly intentId: string;
  readonly projectId: string;
  readonly environmentId: string;
  readonly grantRevision: number;
  readonly accountUseGrantRef: string;
  readonly resourceLeaseRef: string;
  readonly missionId: string;
  readonly expectedGeneration: number;
  readonly currentGeneration: number;
  readonly revoked: number;
  readonly intentState: string;
  readonly enqueueState: "ENQUEUING" | "ENQUEUED" | null;
  readonly skillSelection?: SlpFrozenSkillSelection;
}

export function makeSlpRuntimeBindings(sql: SqlClient) {
  const plan = Effect.fn("SlpRuntimeBindings.plan")(function* (
    intent: SlpIntentIdentity,
    owner: string | { readonly roleActorId: string },
  ) {
    const roleActorId = typeof owner === "string" ? null : owner.roleActorId;
    const assignmentId = typeof owner === "string" ? owner : null;
    const forward = intent.plan;
    if (forward === undefined || intent.messageId === null) {
      return yield* Effect.die("A dispatch permit requires a frozen plan and message ID");
    }
    if (roleActorId) {
      const [planned] =
        yield* sql`SELECT 1 FROM slp_role_actors WHERE actor_id=${roleActorId} AND role<>'Engineer'
        AND thread_id=${intent.threadId} AND project_id=${intent.projectId} AND mission_id=${intent.missionId}
        AND generation=${intent.generation} AND revoked=0`;
      if (!planned) return false;
    }
    const rows =
      intent.action === "continue"
        ? yield* sql`
          SELECT binding_id FROM slp_runtime_bindings
          WHERE binding_id = ${intent.bindingId} AND project_id = ${intent.projectId}
            AND assignment_id IS ${assignmentId} ${roleActorId ? sql`AND role_actor_id=${roleActorId}` : sql``}
            AND mission_id = ${intent.missionId} AND thread_id = ${intent.threadId}
            AND generation = ${intent.generation} AND grant_revision = ${forward.grantRevision}
            AND account_use_grant_ref = ${forward.accountUseGrantRef}
            AND resource_lease_ref = ${forward.resourceLeaseRef}
            AND environment_id = ${forward.environmentId} AND revoked = 0
        `
        : yield* sql`
          INSERT INTO slp_runtime_bindings (
            binding_id, project_id, mission_id, assignment_id, environment_id, thread_id,
            generation, grant_revision, account_use_grant_ref, resource_lease_ref ${roleActorId ? sql`,role_actor_id` : sql``}
          ) VALUES (
            ${intent.bindingId}, ${intent.projectId}, ${intent.missionId}, ${assignmentId},
            ${forward.environmentId}, ${intent.threadId}, ${intent.generation}, ${forward.grantRevision},
            ${forward.accountUseGrantRef}, ${forward.resourceLeaseRef} ${roleActorId ? sql`,${roleActorId}` : sql``}
          ) ON CONFLICT DO NOTHING
          RETURNING binding_id
        `;
    if (rows.length !== 1) return false;
    yield* sql`
      INSERT INTO slp_message_permits (thread_id, message_id, intent_id, binding_id)
      VALUES (${intent.threadId}, ${intent.messageId}, ${intent.intentId}, ${intent.bindingId})
    `;
    return true;
  });

  const ownsThread = Effect.fn("SlpRuntimeBindings.ownsThread")(function* (threadId: ThreadId) {
    const rows = yield* sql`SELECT 1 FROM slp_runtime_bindings WHERE thread_id = ${threadId}
      UNION ALL SELECT 1 FROM slp_role_actors WHERE thread_id = ${threadId}
      UNION ALL SELECT 1 FROM slp_role_launches WHERE thread_id = ${threadId} LIMIT 1`;
    return rows.length > 0;
  });

  const permit = Effect.fn("SlpRuntimeBindings.permit")(function* (
    threadId: ThreadId,
    messageId: MessageId,
  ) {
    const [row] = yield* sql<
      SlpSendPermit & { readonly frozenJson: string; readonly frozenDigest: string }
    >`
      SELECT binding.binding_id AS bindingId, intent.intent_id AS intentId,
        binding.project_id AS projectId, binding.mission_id AS missionId,
        binding.environment_id AS environmentId, binding.grant_revision AS grantRevision,
        binding.account_use_grant_ref AS accountUseGrantRef, binding.resource_lease_ref AS resourceLeaseRef,
        intent.generation AS expectedGeneration, mission.generation AS currentGeneration,
        binding.revoked, intent.state AS intentState, permit.enqueue_state AS enqueueState,
        intent.frozen_json AS frozenJson, intent.forward_payload_digest AS frozenDigest
      FROM slp_message_permits AS permit
      JOIN slp_runtime_bindings AS binding ON binding.binding_id = permit.binding_id
        AND binding.thread_id = permit.thread_id
      JOIN slp_missions AS mission ON mission.project_id = binding.project_id
        AND mission.mission_id = binding.mission_id
      JOIN slp_dispatch_intents AS intent ON intent.intent_id = permit.intent_id
        AND intent.binding_id = permit.binding_id AND intent.thread_id = permit.thread_id
        AND intent.message_id = permit.message_id
      WHERE permit.thread_id = ${threadId} AND permit.message_id = ${messageId}
    `;
    if (row === undefined) return undefined;
    const { frozenJson, frozenDigest, ...permit } = row;
    return yield* Effect.try(() => {
      const { plan } = readFrozenSlpPacket(frozenJson, frozenDigest);
      if (plan?.skillSelection === undefined) return permit;
      if (plan.bindingId !== permit.bindingId || plan.environmentId !== permit.environmentId) {
        throw new Error("SLP frozen skill selection belongs to a different runtime binding");
      }
      return { ...permit, skillSelection: plan.skillSelection };
    });
  });

  const recordEnqueue = Effect.fn("SlpRuntimeBindings.recordEnqueue")(function* (
    threadId: ThreadId,
    messageId: MessageId,
    state: "ENQUEUING" | "ENQUEUED",
  ) {
    const rows = yield* sql`
      UPDATE slp_message_permits SET enqueue_state = ${state}
      WHERE thread_id = ${threadId} AND message_id = ${messageId}
        AND ${state === "ENQUEUING" ? sql`enqueue_state IS NULL` : sql`enqueue_state = 'ENQUEUING'`}
      RETURNING message_id
    `;
    return rows.length === 1;
  });

  const admitted = Effect.fn("SlpRuntimeBindings.admitted")(function* (
    bindingId: string,
    runId: RunId,
  ) {
    yield* sql`
      UPDATE slp_runtime_bindings SET native_run_id = ${runId} WHERE binding_id = ${bindingId}
    `;
  });

  const revoke = Effect.fn("SlpRuntimeBindings.revoke")(function* (
    projectId: string,
    missionId: string,
    generation: number,
  ) {
    yield* sql`
      UPDATE slp_runtime_bindings SET revoked = 1
      WHERE project_id = ${projectId} AND mission_id = ${missionId} AND generation = ${generation}
    `;
  });

  const revokeAssignment = Effect.fn("SlpRuntimeBindings.revokeAssignment")(function* (
    projectId: string,
    missionId: string,
    generation: number,
    assignmentId: string,
  ) {
    yield* sql`
      UPDATE slp_runtime_bindings SET revoked = 1
      WHERE project_id = ${projectId} AND mission_id = ${missionId}
        AND generation = ${generation} AND assignment_id = ${assignmentId}
    `;
  });

  return { sql, plan, ownsThread, permit, recordEnqueue, admitted, revoke, revokeAssignment };
}

export type SlpRuntimeBindings = ReturnType<typeof makeSlpRuntimeBindings>;
