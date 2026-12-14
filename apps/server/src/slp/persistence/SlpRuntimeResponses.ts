import {
  CommandId,
  MessageId,
  ProviderUserInputAnswers,
  type OrchestrationV2RuntimeRequest,
  type ProviderInstanceId,
  type ProviderSessionId,
  SlpCommandError,
  type OrchestrationV2Command,
  type ThreadId,
} from "@t3tools/contracts";
import type { SqlClient } from "effect/sql/SqlClient";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { slpProofDigest } from "../domain/missions/MissionProof.ts";
import { makeSlpAccountGrants, type AccountLaunchSelection } from "./SlpAccountGrants.ts";
import {
  makeSlpRuntimeBindings,
  type SlpRuntimeBindings,
  type SlpSendPermit,
} from "./SlpRuntimeBindings.ts";

type ResponseCommand = Extract<OrchestrationV2Command, { type: "runtime-request.respond" }>;
type Response = Pick<
  ResponseCommand,
  "commandId" | "threadId" | "requestId" | "decision" | "feedback" | "answers"
>;
const deny = () => new SlpCommandError({ code: "SCOPE_DENIED" });

function digest(kind: string, response: Response) {
  // T3 normalizes structured answers before passing them to the provider.
  const answers = Object.entries(response.answers ?? {})
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([key, value]) => [
      key,
      typeof value === "object" && value !== null && "answers" in value ? value.answers : value,
    ]);
  return slpProofDigest(
    JSON.stringify([kind, response.decision ?? null, response.feedback ?? null, answers]),
  );
}

// The persisted proof separates historical enqueue replay from checks that require live authority.
const requestIdentity = (sql: SqlClient) => sql`json_array(q.node_id,q.provider_turn_id,q.created_at,
  json_extract(q.payload_json,'$.nativeRequestRef.driver'),json_extract(q.payload_json,'$.nativeRequestRef.strength'),
  json_extract(q.payload_json,'$.nativeRequestRef.nativeId'))`;

const boundDigest = (row: { kind: string; identity: string }, response: Response) =>
  slpProofDigest(JSON.stringify([row.identity, digest(row.kind, response)]));

const authorityIdentity = (sql: SqlClient) => sql`json_array(m.stable_owner_id,s.actor_id,s.generation,s.binding_id,
  s.mcp_session_id,s.provider_session_id,s.provider_instance_id,g.grant_id,g.policy_revision,r.lease_id,r.host_epoch,r.server_epoch)`;
const scopedDigest = (row: { kind: string; identity: string; authority: string }, response: Response) =>
  [boundDigest(row, response), slpProofDigest(row.authority)].join(".");
const plannedDigest = (row: { kind: string; identity: string; authority: string; native: string }, response: Response) =>
  [scopedDigest(row, response), slpProofDigest(row.native)].join(".");

const currentAuthority = (sql: SqlClient, now: number) => sql`
  JOIN slp_binding_slot_owners owner ON owner.binding_id=s.binding_id AND owner.actor_id=s.actor_id
  JOIN slp_runtime_bindings b ON b.binding_id=s.binding_id AND b.generation=s.generation AND b.revoked=0
  JOIN slp_role_actors a ON a.actor_id=s.actor_id AND a.generation=s.generation AND a.thread_id=s.thread_id
    AND a.provider_session_id=s.mcp_session_id AND a.provider_instance_id=s.provider_instance_id AND a.revoked=0
  JOIN slp_missions m ON m.project_id=s.project_id AND m.mission_id=s.mission_id AND m.generation=s.generation
    AND m.status IN ('RUNNING','DRAFT')
  JOIN slp_project_operators op ON op.project_id=m.project_id AND op.principal_id=m.stable_owner_id
  JOIN projection_projects project ON project.project_id=m.project_id AND project.archived_at IS NULL AND project.deleted_at IS NULL
  JOIN slp_mission_start_plans start ON start.project_id=s.project_id AND start.mission_id=s.mission_id AND start.execution_owner=1
  JOIN slp_account_grants g ON g.grant_id=b.account_use_grant_ref AND g.principal=s.actor_id AND g.generation=s.generation
    AND g.project_id=b.project_id AND g.mission_id=b.mission_id AND g.environment_id=b.environment_id
    AND g.policy_revision=b.grant_revision AND g.revoked_at IS NULL AND g.expires_at>${now}
    AND json_extract(g.grant_json,'$.effective.instanceId')=s.provider_instance_id
  JOIN slp_account_policies ap ON ap.project_id=b.project_id AND ap.environment_id=b.environment_id AND ap.revision=g.policy_revision
  JOIN slp_resource_reservations r ON r.lease_id=b.resource_lease_ref AND r.binding_id=b.binding_id AND r.state='ACTIVE'
    AND r.project_id=s.project_id AND r.mission_id=s.mission_id AND r.mission_generation=s.generation
    AND r.environment_id=b.environment_id AND r.principal=s.actor_id AND r.expiry>${now}
    AND r.assignment_id IS b.assignment_id AND r.role_actor_id IS b.role_actor_id
    AND json_extract(r.lease_json,'$.lastAuthorityAt')<=${now}
    AND json_extract(r.lease_json,'$.request.accountGrantRef.grantId')=g.grant_id
    AND json_extract(r.lease_json,'$.request.accountGrantRef.policyRevision')=g.policy_revision
    AND json_extract(r.lease_json,'$.request.accountGrantRef.permissionGeneration')=s.generation
  JOIN slp_resource_hosts host ON host.host_id=r.host_id AND host.host_epoch=r.host_epoch AND host.last_authority_at<=${now}
  JOIN slp_message_permits mp ON mp.binding_id=b.binding_id AND mp.thread_id=s.thread_id AND mp.message_id=s.message_id
    AND mp.enqueue_state='ENQUEUED'
  JOIN slp_dispatch_intents i ON i.intent_id=mp.intent_id AND i.thread_id=s.thread_id AND i.binding_id=b.binding_id
    AND i.message_id=s.message_id AND i.generation=s.generation AND i.state IN ('ACCEPTED','FORWARDED')
    AND json_extract(i.frozen_json,'$.plan.accountUseGrantRef')=g.grant_id
    AND json_extract(i.frozen_json,'$.plan.grantRevision')=g.policy_revision
    AND json_extract(i.frozen_json,'$.plan.resourceLeaseRef')=r.lease_id
    AND i.server_epoch=r.server_epoch AND (i.native_run_id IS NULL OR i.native_run_id=s.run_id)
  JOIN slp_role_launches launch ON launch.actor_id=s.actor_id AND launch.run_id=s.run_id AND launch.thread_id=s.thread_id
    AND launch.generation=s.generation AND launch.provider_session_id=s.mcp_session_id
    AND (b.assignment_id IS NULL OR EXISTS (SELECT 1 FROM slp_assignments w WHERE w.assignment_id=b.assignment_id
      AND w.engineer_id=s.actor_id AND w.active=1 AND w.task_id=a.task_id AND w.attempt_id=a.attempt_id))`;

const target = Effect.fn("SlpRuntimeResponses.target")(function* (sql: SqlClient, response: Response) {
  const [row] = yield* sql<{
    kind: string;
    identity: string;
    authority: string;
    native: string;
    requestStatus: string;
    supportsFeedback: number | null;
    runId: string;
    messageId: string;
    generation: number;
    providerSessionId: string;
    providerInstanceId: string;
  }>`
    SELECT q.kind,${requestIdentity(sql)} AS identity,${authorityIdentity(sql)} AS authority,
      json_array(n.node_id,attempt.attempt_id,pt.provider_thread_id,json_extract(pt.payload_json,'$.nativeThreadRef.nativeId'),
        turn.provider_turn_id,json_extract(turn.payload_json,'$.nativeTurnRef.nativeId'),json_extract(q.payload_json,'$.responseCapability.supportsFeedback')) AS native,
      q.status AS requestStatus,
      json_extract(q.payload_json,'$.responseCapability.supportsFeedback') AS supportsFeedback,s.run_id AS runId,
      s.message_id AS messageId,s.generation,s.provider_session_id AS providerSessionId,s.provider_instance_id AS providerInstanceId
    FROM orchestration_v2_projection_runtime_requests q
    JOIN orchestration_v2_projection_nodes n ON n.node_id=q.node_id AND n.thread_id=q.thread_id AND n.provider_turn_id=q.provider_turn_id
      AND json_extract(n.payload_json,'$.runtimeRequestId')=q.runtime_request_id
      AND n.kind=CASE WHEN q.kind='user_input' THEN 'user_input_request' ELSE 'approval_request' END
      AND (q.status<>'pending' OR (n.completed_at IS NULL AND n.status='waiting'))
    JOIN slp_turn_slots s ON s.thread_id=q.thread_id AND s.run_id=n.run_id AND s.state='ENQUEUED'
    ${currentAuthority(sql, yield* Clock.currentTimeMillis)}
    JOIN orchestration_v2_projection_threads t ON t.thread_id=s.thread_id AND t.project_id=s.project_id
      AND t.archived_at IS NULL AND t.deleted_at IS NULL AND t.provider_instance_id=s.provider_instance_id
    JOIN orchestration_v2_projection_runs run ON run.run_id=s.run_id AND run.thread_id=s.thread_id AND run.completed_at IS NULL
      AND run.provider_instance_id=s.provider_instance_id AND run.status IN ('starting','running','waiting')
      AND json_extract(run.payload_json,'$.userMessageId')=s.message_id
    JOIN orchestration_v2_projection_run_attempts attempt ON attempt.run_id=run.run_id AND attempt.thread_id=s.thread_id
      AND attempt.attempt_id=json_extract(run.payload_json,'$.activeAttemptId') AND attempt.provider_instance_id=s.provider_instance_id
      AND attempt.provider_thread_id=n.provider_thread_id AND attempt.status IN ('starting','running','waiting')
    JOIN orchestration_v2_projection_provider_turns turn ON turn.provider_turn_id=q.provider_turn_id AND turn.thread_id=s.thread_id
      AND turn.run_attempt_id=attempt.attempt_id AND turn.provider_thread_id=attempt.provider_thread_id AND turn.completed_at IS NULL
      AND turn.status IN ('pending','running') AND (attempt.provider_turn_id IS NULL OR attempt.provider_turn_id=turn.provider_turn_id)
      AND json_extract(turn.payload_json,'$.nativeTurnRef.strength')='strong' AND length(json_extract(turn.payload_json,'$.nativeTurnRef.nativeId'))>0
    JOIN orchestration_v2_projection_provider_threads pt ON pt.provider_thread_id=turn.provider_thread_id AND pt.thread_id=s.thread_id
      AND pt.provider_instance_id=s.provider_instance_id AND pt.provider_session_id=s.provider_session_id
      AND pt.provider_thread_id=t.active_provider_thread_id AND json_extract(pt.payload_json,'$.nativeThreadRef.strength')='strong'
      AND length(json_extract(pt.payload_json,'$.nativeThreadRef.nativeId'))>0
    JOIN orchestration_v2_projection_provider_session_bindings sb ON sb.thread_id=s.thread_id AND sb.provider_session_id=s.provider_session_id
    JOIN orchestration_v2_projection_provider_sessions session ON session.provider_session_id=sb.provider_session_id
      AND session.provider_instance_id=s.provider_instance_id AND session.status IN ('ready','running','waiting')
    WHERE q.thread_id=${response.threadId} AND q.runtime_request_id=${response.requestId}
      AND (i.state='FORWARDED' OR b.native_run_id=s.run_id)
      AND json_extract(q.payload_json,'$.responseCapability.type')='live'
      AND json_extract(q.payload_json,'$.responseCapability.providerSessionId')=s.provider_session_id
      AND json_extract(q.payload_json,'$.nativeRequestRef.strength')='strong'
      AND json_extract(q.payload_json,'$.nativeRequestRef.driver')='codex'
      AND length(json_extract(q.payload_json,'$.nativeRequestRef.nativeId'))>0`;
  return row;
});

export const slpResponseAdmission = Effect.fn("SlpRuntimeResponses.admission")(function* (
  sql: SqlClient, command: ResponseCommand, kind?: string,
  queued?: Pick<Response, "requestId" | "decision" | "feedback" | "answers"> & { readonly providerSessionId: string },
) {
  if (!(yield* makeSlpRuntimeBindings(sql).ownsThread(command.threadId))) return "ordinary" as const;
  if (command.attachmentsByQuestionId && Object.keys(command.attachmentsByQuestionId).length) return "denied" as const;
  const row = yield* target(sql, command);
  if (!row || row.requestStatus !== "pending" || (kind !== undefined && kind !== row.kind)) return "denied" as const;
  if (queued && (queued.providerSessionId !== row.providerSessionId || queued.requestId !== command.requestId ||
    digest(row.kind, { ...command, decision: queued.decision, feedback: queued.feedback, answers: queued.answers }) !== digest(row.kind, command)))
    return "denied" as const;
  const [planned] = yield* sql`SELECT 1 FROM slp_runtime_response_permits WHERE command_id=${command.commandId}
    AND thread_id=${command.threadId} AND request_id=${command.requestId} AND response_digest=${plannedDigest(row,command)}
    AND run_id=${row.runId} AND provider_session_id=${row.providerSessionId} AND provider_instance_id=${row.providerInstanceId}
    AND generation=${row.generation} AND state='PLANNED'`;
  return planned ? "deferred" as const : "denied" as const;
});

export const checkSlpResponseCommand = (sql: SqlClient, command: ResponseCommand, kind: string) =>
  slpResponseAdmission(sql, command, kind).pipe(Effect.map((admission) => admission !== "denied"));

export const confirmedSlpResponse = Effect.fn("SlpRuntimeResponses.confirmed")(function* (
  sql: SqlClient, response: Response,
) {
  const [receipt] = yield* sql<{kind: string; identity: string; digest: string; status: string; providerSessionId: string}>`
    SELECT q.kind,${requestIdentity(sql)} AS identity,p.response_digest AS digest,q.status,p.provider_session_id AS providerSessionId
    FROM slp_runtime_response_permits p JOIN orchestration_v2_projection_runtime_requests q
      ON q.thread_id=p.thread_id AND q.runtime_request_id=p.request_id
    JOIN orchestration_command_receipts r ON r.command_id=p.command_id AND r.status='accepted' AND r.aggregate_id=p.thread_id
      AND r.aggregate_kind='thread' AND r.command_type='runtime-request.respond'
    WHERE p.thread_id=${response.threadId} AND p.request_id=${response.requestId} AND p.command_id=${response.commandId}
      AND p.state='ENQUEUED'`;
  return receipt && (receipt.digest.startsWith(boundDigest(receipt, response) + ".") ||
    (receipt.status === "resolved" && receipt.digest === digest(receipt.kind, response))) ? receipt : undefined;
});

const decodeUserInput = Schema.decodeUnknownEffect(Schema.fromJsonString(ProviderUserInputAnswers));

// A successful terminal notification can arrive while the native callback is still returning.
// Keep that exact card pending for the worker. Only ENQUEUED can publish the confirmed answer.
export const hasSlpUserInputOffer = Effect.fn("SlpRuntimeResponses.hasUserInputOffer")(function* (
  sql: SqlClient,
  threadId: ThreadId,
  request: OrchestrationV2RuntimeRequest,
  source: { readonly providerInstanceId: ProviderInstanceId; readonly providerSessionId: ProviderSessionId },
) {
  if (request.responseCapability.type !== "live" || request.responseCapability.providerSessionId !== source.providerSessionId)
    return false;
  const [offer] = yield* sql<{ commandId: string; identity: string; hash: string; answers: string }>`
    SELECT p.command_id AS commandId,${requestIdentity(sql)} AS identity,p.response_digest AS hash,
      json_extract(e.payload_json,'$.answers') AS answers
    FROM slp_runtime_response_permits p
    JOIN orchestration_v2_projection_runtime_requests q ON q.thread_id=p.thread_id AND q.runtime_request_id=p.request_id
    JOIN orchestration_v2_projection_nodes n ON n.thread_id=q.thread_id AND n.node_id=q.node_id AND n.run_id=p.run_id
    JOIN orchestration_command_receipts r ON r.command_id=p.command_id AND r.aggregate_kind='thread'
      AND r.aggregate_id=p.thread_id AND r.command_type='runtime-request.respond' AND r.status='accepted'
    JOIN orchestration_v2_effect_outbox e ON e.command_id=p.command_id AND e.thread_id=p.thread_id AND e.effect_type='runtime-request.respond'
      AND json_extract(e.payload_json,'$.resolveOnDelivery')=1 AND json_extract(e.payload_json,'$.requestId')=p.request_id
      AND json_extract(e.payload_json,'$.providerSessionId')=p.provider_session_id
    WHERE p.thread_id=${threadId} AND p.request_id=${request.id} AND p.state IN ('ENQUEUING','ENQUEUED')
      AND q.kind='user_input' AND q.status='pending' AND q.provider_turn_id=${request.providerTurnId}
      AND p.provider_session_id=${source.providerSessionId} AND p.provider_instance_id=${source.providerInstanceId}`;
  if (!offer) return false;
  const answers = yield* decodeUserInput(offer.answers);
  const hash = boundDigest({ kind: "user_input", identity: offer.identity }, {
    commandId: CommandId.make(offer.commandId), threadId, requestId: request.id, answers,
  });
  return offer.hash.startsWith(hash + ".");
});

export function makeSlpRuntimeResponses(
  bindings: SlpRuntimeBindings,
  authorize: (permit: SlpSendPermit, selection?: AccountLaunchSelection) => Effect.Effect<boolean>,
  withMission: <A, E, R>(
    projectId: string,
    missionId: string,
    action: Effect.Effect<A, E, R>,
  ) => Effect.Effect<A, E, R>,
  withPolicy: <A, E, R>(
    permit: SlpSendPermit,
    action: Effect.Effect<A, E, R>,
  ) => Effect.Effect<A, E, R>,
) {
  const sql = bindings.sql;
  const grants = makeSlpAccountGrants(sql);
  const stored = (response: Response) => sql<{
    commandId: string;
    digest: string;
    state: string;
    runId: string;
    generation: number;
    providerSessionId: string;
    providerInstanceId: string;
  }>`
    SELECT p.command_id AS commandId,p.response_digest AS digest,p.state,p.run_id AS runId,p.generation,
      p.provider_session_id AS providerSessionId,p.provider_instance_id AS providerInstanceId
    FROM slp_runtime_response_permits p WHERE p.thread_id=${response.threadId} AND p.request_id=${response.requestId}`;
  const plan = Effect.fn("SlpRuntimeResponses.plan")(
    function* (response: ResponseCommand) {
      if (response.attachmentsByQuestionId && Object.keys(response.attachmentsByQuestionId).length)
        return yield* deny();
      const now = yield* Clock.currentTimeMillis;
      // The receipt acknowledges one operator decision. A retry can replay it before the worker finishes delivery.
      const [canonical] = yield* sql<{
        commandId: string; kind: string; identity: string; authority: string; hash: string; state: string; status: string;
      }>`
        SELECT p.command_id AS commandId,q.kind,${requestIdentity(sql)} AS identity,
          ${authorityIdentity(sql)} AS authority,p.response_digest AS hash,p.state,q.status
        FROM slp_runtime_response_permits p
        JOIN orchestration_v2_projection_runtime_requests q ON q.thread_id=p.thread_id AND q.runtime_request_id=p.request_id
        JOIN slp_turn_slots s ON s.run_id=p.run_id AND s.thread_id=p.thread_id AND s.generation=p.generation
        ${currentAuthority(sql, now)}
        JOIN orchestration_command_receipts r ON r.command_id=p.command_id AND r.status='accepted'
          AND r.aggregate_kind='thread' AND r.aggregate_id=p.thread_id AND r.command_type='runtime-request.respond'
        WHERE p.thread_id=${response.threadId} AND p.request_id=${response.requestId}
          AND (q.status='pending' OR (q.status='resolved' AND p.state='ENQUEUED'))
          AND NOT EXISTS(SELECT 1 FROM orchestration_command_receipts another WHERE another.command_id=${response.commandId} AND another.command_id<>p.command_id)`;
      if (canonical) {
        if (canonical.state === "PLANNED") {
          const live = yield* target(sql, response);
          if (!live || canonical.hash !== plannedDigest(live, response)) return yield* deny();
        } else {
          // The provider may finish the turn before its queue callback returns. Replay has no send authority.
          const scoped = canonical.hash.startsWith(scopedDigest(canonical, response) + ".");
          const legacy = canonical.status === "resolved" && canonical.hash === digest(canonical.kind, response);
          if (!scoped && !legacy) return yield* deny();
        }
        return CommandId.make(canonical.commandId);
      }
      const row = yield* target(sql, response);
      if (!row) return yield* deny();
      const hash = plannedDigest(row, response);
      const [prior] = yield* stored(response);
      if (
        prior && prior.state === "PLANNED" &&
        prior.commandId === response.commandId &&
        prior.digest === hash &&
        prior.runId === row.runId
      )
        return;
      if (
        row.requestStatus !== "pending" ||
        (response.feedback !== undefined &&
          (row.supportsFeedback !== 1 ||
            row.kind === "user_input" ||
            response.decision !== "decline" ||
            !response.feedback.trim())) ||
        (row.kind === "user_input"
          ? response.answers === undefined || response.decision !== undefined
          : !["accept", "decline", "cancel"].includes(response.decision ?? "") ||
            response.answers !== undefined)
      )
        return yield* deny();
      // An admitted or partially delivered answer is immutable. A superseded planner is fenced again in the T3 commit transaction.
      const written =
        yield* sql`INSERT INTO slp_runtime_response_permits AS p(thread_id,request_id,run_id,provider_session_id,provider_instance_id,
      generation,response_digest,command_id,state,updated_at) VALUES(${response.threadId},${response.requestId},${row.runId},${row.providerSessionId},
      ${row.providerInstanceId},${row.generation},${hash},${response.commandId},'PLANNED',${yield* Clock.currentTimeMillis})
      ON CONFLICT(thread_id,request_id) DO UPDATE SET command_id=excluded.command_id,response_digest=excluded.response_digest,updated_at=excluded.updated_at
      WHERE p.state='PLANNED' AND (p.command_id<>excluded.command_id OR p.response_digest=${digest(row.kind, response)})
        AND p.run_id=excluded.run_id AND p.generation=excluded.generation
        AND p.provider_session_id=excluded.provider_session_id AND p.provider_instance_id=excluded.provider_instance_id
        AND NOT EXISTS(SELECT 1 FROM orchestration_command_receipts r WHERE r.command_id=p.command_id AND
          (r.status<>'rejected' OR r.aggregate_kind<>'thread' OR r.aggregate_id<>p.thread_id OR r.command_type<>'runtime-request.respond'))
        AND NOT EXISTS(SELECT 1 FROM orchestration_v2_effect_outbox e WHERE e.command_id=p.command_id)
        AND NOT EXISTS(SELECT 1 FROM orchestration_command_receipts r WHERE r.command_id=excluded.command_id)
      RETURNING request_id`;
      if (written.length !== 1) return yield* deny();
    },
    Effect.mapError(() => deny()),
  );

  const check = Effect.fn("SlpRuntimeResponses.check")(function* (
    response: Response,
    providerSessionId: string,
  ) {
    const row = yield* target(sql, response);
    if (!row) return yield* deny();
    const [prior] = yield* stored(response);
    if (
      row.providerSessionId !== providerSessionId ||
      !prior ||
      prior.runId !== row.runId ||
      prior.generation !== row.generation ||
      prior.providerSessionId !== providerSessionId ||
      prior.providerInstanceId !== row.providerInstanceId ||
      prior.commandId !== response.commandId ||
      prior.state === "ENQUEUING"
    )
      return yield* deny();
    if (row.requestStatus !== "pending" || prior.digest !== plannedDigest(row, response)) {
      // Older accepted commands recorded the native request in their T3 resolution event.
      if (row.requestStatus !== "resolved" || prior.digest !== digest(row.kind, response)) return yield* deny();
      const [original] = yield* sql`SELECT 1 FROM orchestration_events e
        JOIN orchestration_v2_projection_runtime_requests q ON q.thread_id=e.stream_id AND q.runtime_request_id=${response.requestId}
        WHERE e.command_id=${response.commandId} AND e.aggregate_kind='thread' AND e.stream_id=${response.threadId}
          AND e.event_type='runtime-request.updated' AND json_extract(e.payload_json,'$.id')=q.runtime_request_id
          AND json_extract(e.payload_json,'$.nodeId')=q.node_id AND json_extract(e.payload_json,'$.providerTurnId')=q.provider_turn_id
          AND json_extract(e.payload_json,'$.nativeRequestRef.nativeId')=json_extract(q.payload_json,'$.nativeRequestRef.nativeId')
          AND json_extract(e.payload_json,'$.nativeRequestRef.strength')='strong' AND json_extract(e.payload_json,'$.nativeRequestRef.driver')='codex'
          AND json_extract(e.payload_json,'$.responseCapability.providerSessionId')=${providerSessionId}
          AND json_extract(e.payload_json,'$.kind')=q.kind AND json_extract(e.payload_json,'$.status')='resolved'`;
      if (!original) return yield* deny();
    }
    const [admitted] = yield* sql`SELECT 1 FROM orchestration_command_receipts WHERE command_id=${response.commandId}
      AND status='accepted' AND aggregate_kind='thread' AND aggregate_id=${response.threadId} AND command_type='runtime-request.respond'`;
    if (!admitted) return yield* deny();
    const permit = yield* bindings.permit(
      response.threadId as ThreadId,
      MessageId.make(row.messageId),
    );
    if (
      !permit ||
      permit.revoked !== 0 ||
      permit.expectedGeneration !== permit.currentGeneration ||
      permit.enqueueState !== "ENQUEUED" ||
      !["ACCEPTED", "FORWARDED"].includes(permit.intentState)
    )
      return yield* deny();
    return { row, permit, delivered: prior.state === "ENQUEUED" };
  });
  const prepare = Effect.fn("SlpRuntimeResponses.prepare")(function* (
    response: Response,
    providerSessionId: string,
  ) {
    const previous = yield* confirmedSlpResponse(sql, response);
    if (previous?.providerSessionId === providerSessionId) return { delivered: true, send: () => Effect.fail(deny()) };
    const checked = yield* check(response, providerSessionId);
    const { permit } = checked;
    const send = <A, E, R>(enqueue: Effect.Effect<A, E, R>) =>
      withMission(
        permit.projectId,
        permit.missionId,
        withPolicy(
          permit,
          Effect.gen(function* () {
            const current = yield* check(response, providerSessionId);
            if (current.delivered) return yield* deny();
            const grant = yield* grants.bindingGrant({
              ...permit,
              generation: permit.expectedGeneration,
            });
            if (!grant || !(yield* authorize(current.permit, grant.effective)))
              return yield* deny();
            const mark = (before: string, after: string) =>
              Effect.gen(function* () {
                const [updated] =
                  yield* sql`UPDATE slp_runtime_response_permits SET state=${after},updated_at=${yield* Clock.currentTimeMillis}
          WHERE thread_id=${response.threadId} AND request_id=${response.requestId} AND command_id=${response.commandId} AND state=${before}
          RETURNING request_id`;
                if (!updated) return yield* deny();
              });
            yield* sql.withTransaction(
              Effect.gen(function* () {
                yield* check(response, providerSessionId);
                yield* mark("PLANNED", "ENQUEUING");
              }),
            );
            // Codex can emit serverRequest/resolved as soon as the queue accepts the
            // answer, interrupting the request handler before it records delivery.
            return yield* Effect.uninterruptible(
              enqueue.pipe(Effect.tap(() => mark("ENQUEUING", "ENQUEUED"))),
            );
          }),
        ),
      );
    return { delivered: checked.delivered, send };
  });
  return { plan, prepare };
}
