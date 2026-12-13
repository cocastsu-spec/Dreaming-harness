import {
  CommandId,
  MessageId,
  SlpCommandError,
  type OrchestrationV2Command,
  type ThreadId,
} from "@t3tools/contracts";
import type { SqlClient } from "effect/sql/SqlClient";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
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

export const checkSlpResponseCommand = Effect.fn("SlpRuntimeResponses.checkCommand")(function* (
  sql: SqlClient,
  command: ResponseCommand,
  kind: string,
) {
  if (!(yield* makeSlpRuntimeBindings(sql).ownsThread(command.threadId))) return true;
  if (command.attachmentsByQuestionId && Object.keys(command.attachmentsByQuestionId).length)
    return false;
  const [planned] = yield* sql`SELECT 1 FROM slp_runtime_response_permits p
    JOIN slp_turn_slots s ON s.run_id=p.run_id AND s.thread_id=p.thread_id AND s.generation=p.generation AND s.state='ENQUEUED'
    JOIN slp_missions m ON m.project_id=s.project_id AND m.mission_id=s.mission_id AND m.generation=s.generation
    JOIN slp_runtime_bindings b ON b.binding_id=s.binding_id AND b.revoked=0
    WHERE p.command_id=${command.commandId} AND p.thread_id=${command.threadId} AND p.request_id=${command.requestId}
      AND p.response_digest=${digest(kind, command)} AND p.state='PLANNED'`;
  return planned !== undefined;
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
  const target = Effect.fn("SlpRuntimeResponses.target")(function* (response: Response) {
    const now = yield* Clock.currentTimeMillis;
    const [row] = yield* sql<{
      kind: string;
      requestStatus: string;
      supportsFeedback: number | null;
      runId: string;
      messageId: string;
      generation: number;
      providerSessionId: string;
      providerInstanceId: string;
      projectId: string;
      missionId: string;
    }>`
      SELECT q.kind,q.status AS requestStatus,json_extract(q.payload_json,'$.responseCapability.supportsFeedback') AS supportsFeedback,s.run_id AS runId,s.message_id AS messageId,s.generation,
        s.provider_session_id AS providerSessionId,s.provider_instance_id AS providerInstanceId,s.project_id AS projectId,s.mission_id AS missionId
      FROM orchestration_v2_projection_runtime_requests q
      JOIN orchestration_v2_projection_nodes n ON n.node_id=q.node_id AND n.thread_id=q.thread_id
      JOIN slp_turn_slots s ON s.thread_id=q.thread_id AND s.run_id=n.run_id AND s.state='ENQUEUED'
      JOIN slp_role_actors a ON a.actor_id=s.actor_id AND a.generation=s.generation AND a.thread_id=s.thread_id
        AND a.provider_session_id=s.mcp_session_id AND a.provider_instance_id=s.provider_instance_id AND a.revoked=0
      JOIN slp_missions m ON m.project_id=s.project_id AND m.mission_id=s.mission_id AND m.generation=s.generation AND m.status IN ('RUNNING','DRAFT')
      JOIN slp_mission_start_plans p ON p.project_id=s.project_id AND p.mission_id=s.mission_id AND p.execution_owner=1
      JOIN slp_runtime_bindings b ON b.binding_id=s.binding_id AND b.thread_id=s.thread_id AND b.revoked=0
      JOIN slp_account_grants g ON g.grant_id=b.account_use_grant_ref AND g.revoked_at IS NULL AND g.expires_at>${now}
      JOIN slp_account_policies ap ON ap.project_id=b.project_id AND ap.environment_id=b.environment_id AND ap.revision=g.policy_revision
      JOIN slp_resource_reservations r ON r.lease_id=b.resource_lease_ref AND r.binding_id=b.binding_id AND r.state='ACTIVE' AND r.expiry>${now}
      JOIN orchestration_v2_projection_runs run ON run.run_id=s.run_id AND run.thread_id=s.thread_id AND run.completed_at IS NULL
      WHERE q.thread_id=${response.threadId} AND q.runtime_request_id=${response.requestId}
        AND json_extract(q.payload_json,'$.responseCapability.type')='live'
        AND json_extract(q.payload_json,'$.responseCapability.providerSessionId')=s.provider_session_id
        AND length(json_extract(q.payload_json,'$.nativeRequestRef.nativeId'))>0`;
    if (!row) return yield* deny();
    return row;
  });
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
  const delivered = Effect.fn("SlpRuntimeResponses.delivered")(function* (response: Response) {
    const [receipt] = yield* sql<{kind: string; digest: string; providerSessionId: string}>`
      SELECT q.kind,p.response_digest AS digest,p.provider_session_id AS providerSessionId
      FROM slp_runtime_response_permits p JOIN orchestration_v2_projection_runtime_requests q
        ON q.thread_id=p.thread_id AND q.runtime_request_id=p.request_id
      WHERE p.thread_id=${response.threadId} AND p.request_id=${response.requestId} AND p.command_id=${response.commandId}
        AND p.state='ENQUEUED' AND q.status='resolved'`;
    return receipt && receipt.digest === digest(receipt.kind, response) ? receipt.providerSessionId : undefined;
  });
  const plan = Effect.fn("SlpRuntimeResponses.plan")(
    function* (response: ResponseCommand) {
      if (response.attachmentsByQuestionId && Object.keys(response.attachmentsByQuestionId).length)
        return yield* deny();
      const now = yield* Clock.currentTimeMillis;
      const [canonical] = yield* sql<{ commandId: string; kind: string; hash: string }>`
        SELECT p.command_id AS commandId,q.kind,p.response_digest AS hash FROM slp_runtime_response_permits p
        JOIN orchestration_v2_projection_runtime_requests q ON q.thread_id=p.thread_id AND q.runtime_request_id=p.request_id AND q.status='resolved'
        JOIN slp_turn_slots s ON s.run_id=p.run_id AND s.thread_id=p.thread_id AND s.generation=p.generation
        JOIN slp_missions m ON m.project_id=s.project_id AND m.mission_id=s.mission_id AND m.generation=s.generation AND m.status IN ('RUNNING','DRAFT')
        JOIN slp_runtime_bindings b ON b.binding_id=s.binding_id AND b.revoked=0
        JOIN slp_role_actors a ON a.actor_id=s.actor_id AND a.thread_id=s.thread_id AND a.generation=s.generation AND a.revoked=0
        JOIN slp_account_grants g ON g.grant_id=b.account_use_grant_ref AND g.revoked_at IS NULL AND g.expires_at>${now}
        JOIN slp_account_policies policy ON policy.project_id=b.project_id AND policy.environment_id=b.environment_id AND policy.revision=g.policy_revision
        JOIN slp_resource_reservations res ON res.lease_id=b.resource_lease_ref AND res.binding_id=b.binding_id AND res.state='ACTIVE' AND res.expiry>${now}
        JOIN orchestration_command_receipts r ON r.command_id=p.command_id AND r.status='accepted'
          AND r.aggregate_kind='thread' AND r.aggregate_id=p.thread_id AND r.command_type='runtime-request.respond'
        WHERE p.thread_id=${response.threadId} AND p.request_id=${response.requestId} AND p.state='ENQUEUED'
          AND NOT EXISTS(SELECT 1 FROM orchestration_command_receipts another WHERE another.command_id=${response.commandId} AND another.command_id<>p.command_id)`;
      if (canonical) {
        if (canonical.hash !== digest(canonical.kind, response)) return yield* deny();
        return CommandId.make(canonical.commandId);
      }
      const row = yield* target(response);
      const hash = digest(row.kind, response);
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
      WHERE p.state='PLANNED' AND p.command_id<>excluded.command_id AND p.run_id=excluded.run_id AND p.generation=excluded.generation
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
    const row = yield* target(response);
    const [prior] = yield* stored(response);
    if (
      row.requestStatus !== "resolved" ||
      row.providerSessionId !== providerSessionId ||
      !prior ||
      prior.runId !== row.runId ||
      prior.generation !== row.generation ||
      prior.providerSessionId !== providerSessionId ||
      prior.providerInstanceId !== row.providerInstanceId ||
      prior.commandId !== response.commandId ||
      prior.digest !== digest(row.kind, response) ||
      prior.state === "ENQUEUING"
    )
      return yield* deny();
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
    const previousSession = yield* delivered(response);
    if (previousSession === providerSessionId) return { delivered: true, send: () => Effect.fail(deny()) };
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
            const value = yield* enqueue;
            yield* mark("ENQUEUING", "ENQUEUED");
            return value;
          }),
        ),
      );
    return { delivered: checked.delivered, send };
  });
  return { plan, prepare };
}
