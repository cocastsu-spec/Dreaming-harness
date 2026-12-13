// @effect-diagnostics-next-line nodeBuiltinImport:off -- Retained allocation evidence uses a synchronous digest.
import { createHash } from "node:crypto";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { SqlError } from "effect/sql/SqlError";
import type { SqlClient } from "effect/sql/SqlClient";

import {
  activateLease,
  canUseLease,
  fenceLease,
  initialAssignmentPreparationPhase,
  rolePreparationPhase,
  normalizeResourceRequest,
  orderAdmissionQueue,
  planResourceAdmission,
  releaseLease,
  renewLease,
  resourceRequestIdentity,
  startProvisioning,
  type AccountGrantRef,
  type AdmissionDecision,
  type AllocationReadback,
  type DrainEvidence,
  type HostBudget,
  type LeaseHandle,
  type ResourceAuthority,
  type ResourceLease,
  type ResourceRequest,
} from "../domain/allocations/ResourceAdmission.ts";
import { makeSlpAccountGrants } from "./SlpAccountGrants.ts";
import type { SlpNativeSendGate } from "../integrations/SlpNativeSendGate.ts";

interface Scope {
  readonly projectId: string;
  readonly missionId: string;
  readonly generation: number;
  readonly environmentId: string;
}

interface ResourceOffer {
  readonly scope: Scope;
  readonly request: ResourceRequest;
  readonly leaseId: string;
  readonly allocationId: string;
  readonly immediateOnly?: boolean;
}

interface ReservationPermit extends Scope {
  readonly bindingId: string;
  readonly resourceLeaseRef: string;
  readonly accountUseGrantRef: string;
  readonly grantRevision: number;
}

interface ReservationBinding extends ReservationPermit {
  readonly assignmentId: string;
  readonly engineerId: string;
  readonly taskId: string;
  readonly attemptId: string;
  readonly workspaceBase: string;
  readonly effectiveProfileRef: string;
}

interface LeaseRow extends Scope {
  readonly leaseJson: string;
  readonly bindingId: string | null;
}

interface QueueRow extends Scope {
  readonly hostId: string;
  readonly ordinal: number;
  readonly enqueuedAt: number;
  readonly requestJson: string;
}

const queueAgeIntervalMs = 60_000;
const encodeResourceJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
const owns = (row: Scope, scope: Scope) =>
  row.projectId === scope.projectId &&
  row.missionId === scope.missionId &&
  row.generation === scope.generation &&
  row.environmentId === scope.environmentId;
const leaseOf = (row: LeaseRow) => JSON.parse(row.leaseJson) as ResourceLease;
const requestOf = (row: QueueRow) => JSON.parse(row.requestJson) as ResourceRequest;

export interface HeldProfile {
  readonly request: ResourceRequest;
  readonly driver: string | null;
}

export function profileBusy(
  held: readonly HeldProfile[],
  accountId: string,
  driver: string,
  homeRef: string | undefined,
  writerKey?: string,
) {
  return held.some(({ request, driver: heldDriver }) => {
    const keys = request.requirements.resourceKeys;
    if (
      writerKey &&
      homeRef &&
      heldDriver === driver &&
      keys.includes(writerKey) &&
      keys.includes(`provider-profile:${accountId}`) &&
      keys.includes(`provider-home:${homeRef}`)
    )
      return false;
    if (keys.includes(`provider-profile:${accountId}`)) return true;
    if (homeRef && keys.includes(`provider-home:${homeRef}`)) return true;
    // Different observed identities can still alias a Codex home. A missing grant is unproven.
    if (!request.accountGrantRef || driver !== "codex" || heldDriver === "pi") return false;
    return (
      heldDriver !== "codex" ||
      !homeRef ||
      !keys.some((key) => /^provider-home:sha256:[0-9a-f]{64}$/.test(key))
    );
  });
}

export function makeSlpResourceReservations(
  sql: SqlClient,
  serverEpoch: string,
  withMission?: SlpNativeSendGate["Service"]["withMission"],
  accountGrant?: (
    scope: Scope & { readonly principal: string },
    ref: AccountGrantRef,
  ) => Effect.Effect<ResourceAuthority["accountGrant"], SqlError>,
) {
  const scopeColumns = sql`project_id AS projectId, mission_id AS missionId,
    mission_generation AS generation, environment_id AS environmentId`;
  const leaseColumns = sql`${scopeColumns}, lease_json AS leaseJson, binding_id AS bindingId`;
  const queueColumns = sql`${scopeColumns}, host_id AS hostId,
    ordinal, enqueued_at AS enqueuedAt, request_json AS requestJson`;
  const readHost = (hostId: string) => sql<{ hostEpoch: number; lastAuthorityAt: number }>`
    SELECT host_epoch AS hostEpoch, last_authority_at AS lastAuthorityAt
    FROM slp_resource_hosts WHERE host_id = ${hostId}
  `;
  const observeHost = (hostId: string, hostEpoch: number, now: number) => sql`
    INSERT INTO slp_resource_hosts (host_id, host_epoch, last_authority_at)
    VALUES (${hostId}, ${hostEpoch}, ${now})
    ON CONFLICT (host_id) DO UPDATE SET
      host_epoch = excluded.host_epoch, last_authority_at = excluded.last_authority_at
  `;
  const read = (leaseId: string) => sql<LeaseRow>`
    SELECT ${leaseColumns} FROM slp_resource_reservations WHERE lease_id = ${leaseId}
  `;
  const heldProfiles = (hostId: string) =>
    sql<{ leaseJson: string; driver: string | null }>`
    SELECT r.lease_json AS leaseJson, json_extract(g.grant_json, '$.driver') AS driver
    FROM slp_resource_reservations r
    LEFT JOIN slp_account_grants g
      ON g.grant_id = json_extract(r.lease_json, '$.request.accountGrantRef.grantId')
    WHERE r.host_id = ${hostId} AND r.state <> 'RELEASED'
  `.pipe(
      Effect.map((rows) =>
        rows.map(({ leaseJson, driver }) => ({
          request: (JSON.parse(leaseJson) as ResourceLease).request,
          driver,
        })),
      ),
    );
  const save = Effect.fn("SlpResourceReservations.save")(function* (lease: ResourceLease) {
    const leaseJson = yield* encodeResourceJson(lease);
    yield* sql`
      UPDATE slp_resource_reservations SET state = ${lease.state}, expiry = ${lease.expiry},
        lease_json = ${leaseJson} WHERE lease_id = ${lease.id}
    `;
  });

  const readAuthority = Effect.fn("SlpResourceReservations.readAuthority")(function* (
    scope: Scope,
    request: ResourceRequest,
    authority: ResourceAuthority,
  ): Effect.fn.Return<ResourceAuthority, SqlError> {
    if (accountGrant === undefined || request.accountGrantRef === undefined) return authority;
    const { accountGrant: _untrusted, ...rest } = authority;
    const grant = yield* accountGrant(
      { ...scope, principal: authority.principal },
      request.accountGrantRef,
    );
    return grant === undefined ? rest : { ...rest, accountGrant: grant };
  });

  // Host facts come from the application owner. Account authority is resolved again in SQLite.
  const reserve = Effect.fn("SlpResourceReservations.reserve")(function* (
    offer: ResourceOffer,
    requestedAuthority: ResourceAuthority,
    host: HostBudget,
  ): Effect.fn.Return<AdmissionDecision, Effect.Error<ReturnType<typeof save>>> {
    const { scope, request, leaseId, allocationId } = offer;
    if (
      ![scope.projectId, scope.missionId, scope.environmentId].every(
        (key) => key.length > 0 && key.trim() === key,
      ) ||
      !Number.isSafeInteger(scope.generation) ||
      scope.generation < 0 ||
      scope.missionId !== request.missionId
    )
      return { state: "BLOCKED", reason: "VALIDATION_ERROR" };

    return yield* sql.withTransaction(
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis;
        const authority = yield* readAuthority(scope, request, requestedAuthority);
        if (
          ([initialAssignmentPreparationPhase, rolePreparationPhase].includes(request.phase) &&
            accountGrant === undefined) ||
          (accountGrant && request.accountGrantRef && !authority.accountGrant)
        )
          return { state: "BLOCKED", reason: "SCOPE_DENIED" } as const;
        const [prior] = yield* sql<LeaseRow>`
        SELECT ${leaseColumns} FROM slp_resource_reservations
        WHERE principal = ${authority.principal} AND operation_key = ${request.operationKey}
      `;
        if (prior !== undefined) {
          if (!owns(prior, scope)) return { state: "BLOCKED", reason: "SCOPE_DENIED" } as const;
          return planResourceAdmission({
            request,
            authority,
            host,
            leases: [leaseOf(prior)],
            now,
            leaseId,
            allocationId,
          });
        }

        const [mission] = yield* sql<{ generation: number; status: string }>`
        SELECT generation, status FROM slp_missions
        WHERE project_id = ${scope.projectId} AND mission_id = ${scope.missionId}
      `;
        if (
          mission !== undefined &&
          (mission.generation !== scope.generation ||
            (mission.status !== "DRAFT" && mission.status !== "RUNNING"))
        ) {
          return { state: "BLOCKED", reason: "STALE_GENERATION" } as const;
        }
        const [observed] = yield* readHost(host.hostId);
        if (observed !== undefined) {
          if (observed.hostEpoch > host.hostEpoch)
            return { state: "BLOCKED", reason: "STALE_GENERATION" } as const;
          if (observed.lastAuthorityAt > now)
            return { state: "BLOCKED", reason: "BLOCKED_ENVIRONMENT" } as const;
        }
        const holds = yield* sql<LeaseRow>`
        SELECT ${leaseColumns} FROM slp_resource_reservations
        WHERE state <> 'RELEASED' OR lease_id = ${leaseId} OR allocation_id = ${allocationId}
      `;
        const decision = planResourceAdmission({
          request,
          authority,
          host,
          leases: holds.map(leaseOf),
          now,
          leaseId,
          allocationId,
        });
        if (decision.state === "BLOCKED" || decision.state === "REPLAYED") return decision;

        const normalized = normalizeResourceRequest(request);
        const [priorQueue] = yield* sql<QueueRow>`
        SELECT ${queueColumns} FROM slp_resource_queue
        WHERE principal = ${authority.principal} AND operation_key = ${request.operationKey}
      `;
        if (
          priorQueue !== undefined &&
          (!owns(priorQueue, scope) ||
            priorQueue.hostId !== host.hostId ||
            resourceRequestIdentity(requestOf(priorQueue)) !== resourceRequestIdentity(normalized))
        )
          return { state: "BLOCKED", reason: "IDEMPOTENCY_CONFLICT" } as const;

        yield* observeHost(host.hostId, host.hostEpoch, now);
        const order =
          yield* sql<QueueRow>`SELECT ${queueColumns} FROM slp_resource_queue WHERE host_id = ${host.hostId}`;
        const candidate = {
          request: normalized,
          enqueuedAt: priorQueue?.enqueuedAt ?? now,
          ordinal: priorQueue?.ordinal ?? Number.MAX_SAFE_INTEGER,
        };
        const first = orderAdmissionQueue(
          [
            ...order
              .filter((row) => row.ordinal !== priorQueue?.ordinal)
              .map((row) => ({
                ordinal: row.ordinal,
                request: requestOf(row),
                enqueuedAt: row.enqueuedAt,
              })),
            candidate,
          ],
          now,
          queueAgeIntervalMs,
        )[0];
        if (decision.state === "QUEUED" || first !== candidate) {
          if (!offer.immediateOnly && priorQueue === undefined) {
            const requestJson = yield* encodeResourceJson(normalized);
            yield* sql`
          INSERT INTO slp_resource_queue (
            principal, operation_key, project_id, mission_id, mission_generation,
            environment_id, host_id, enqueued_at, request_json
          ) VALUES (
            ${authority.principal}, ${request.operationKey}, ${scope.projectId}, ${scope.missionId},
            ${scope.generation}, ${scope.environmentId}, ${host.hostId}, ${now}, ${requestJson}
          )
        `;
          }
          return decision.state === "QUEUED"
            ? decision
            : ({ state: "QUEUED", reason: "RESOURCE_UNAVAILABLE" } as const);
        }

        const lease = decision.lease;
        const leaseJson = yield* encodeResourceJson(lease);
        yield* sql`
        INSERT INTO slp_resource_reservations (
          lease_id, allocation_id, project_id, mission_id, mission_generation, environment_id,
          principal, operation_key, host_id, host_epoch, server_epoch, state, expiry, lease_json
        ) VALUES (
          ${lease.id}, ${lease.allocationId}, ${scope.projectId}, ${scope.missionId}, ${scope.generation},
          ${scope.environmentId}, ${lease.principal}, ${request.operationKey}, ${lease.hostId},
          ${lease.hostEpoch}, ${serverEpoch}, ${lease.state}, ${lease.expiry}, ${leaseJson}
        )
      `;
        if (priorQueue !== undefined)
          yield* sql`DELETE FROM slp_resource_queue WHERE ordinal = ${priorQueue.ordinal}`;
        return decision;
      }),
    );
  });

  const current = Effect.fn("SlpResourceReservations.current")(function* (
    scope: Scope,
    leaseId: string,
    now: number,
  ) {
    const [row] = yield* sql<LeaseRow>`
      SELECT ${leaseColumns} FROM slp_resource_reservations
      WHERE lease_id = ${leaseId} AND server_epoch = ${serverEpoch} AND expiry > ${now}
        AND EXISTS (
          SELECT 1 FROM slp_resource_hosts AS h
          WHERE h.host_id = slp_resource_reservations.host_id
            AND h.host_epoch = slp_resource_reservations.host_epoch AND h.last_authority_at <= ${now}
        )
    `;
    if (row === undefined || !owns(row, scope)) return undefined;
    const lease = leaseOf(row);
    if (lease.lastAuthorityAt > now || lease.expiry <= now) return undefined;
    return { row, lease };
  });

  const transition = Effect.fn("SlpResourceReservations.transition")(function* <A>(
    scope: Scope,
    leaseId: string,
    denied: A,
    authority: ResourceAuthority,
    decide: (
      lease: ResourceLease,
      now: number,
      currentAuthority: ResourceAuthority,
    ) => { result: A; next?: ResourceLease },
  ) {
    return yield* sql.withTransaction(
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis;
        const entry = yield* current(scope, leaseId, now);
        if (entry === undefined) return denied;
        const currentAuthority = yield* readAuthority(scope, entry.lease.request, authority);
        const { result, next } = decide(entry.lease, now, currentAuthority);
        if (next !== undefined) {
          yield* observeHost(next.hostId, next.hostEpoch, next.lastAuthorityAt);
          yield* save(next);
        }
        return result;
      }),
    );
  });

  const beginProvisioning = (scope: Scope, handle: LeaseHandle, authority: ResourceAuthority) =>
    transition<ResourceLease | undefined>(
      scope,
      handle.leaseId,
      undefined,
      authority,
      (lease, now, currentAuthority) => {
        const next = startProvisioning(lease, currentAuthority, handle, now);
        return next === undefined ? { result: undefined } : { result: next, next };
      },
    );
  const inspectOwned = Effect.fn("SlpResourceReservations.inspectOwned")(function* (
    scope: Scope,
    leaseId: string,
    principal: string,
  ) {
    const [row] = yield* read(leaseId);
    if (row === undefined || !owns(row, scope)) return undefined;
    const lease = leaseOf(row);
    return lease.principal === principal ? lease : undefined;
  });

  const readAssignmentPreparation = Effect.fn("SlpResourceReservations.readAssignmentPreparation")(
    function* (
      scope: Scope,
      principal: string,
      operationKey: string,
      taskId: string | null,
      assignmentId: string,
      phase = initialAssignmentPreparationPhase,
    ) {
      const [exact] = yield* sql<LeaseRow>`
        SELECT ${leaseColumns} FROM slp_resource_reservations
        WHERE principal = ${principal} AND operation_key = ${operationKey}
      `;
      if (exact !== undefined) {
        const lease = leaseOf(exact);
        if (
          owns(exact, scope) &&
          lease.request.phase === phase &&
          lease.request.requirements.profile === "WORKTREE" &&
          lease.request.taskId === taskId &&
          lease.request.jobId === assignmentId
        )
          return { kind: "exact", lease, bound: exact.bindingId !== null } as const;
        return { kind: "conflict" } as const;
      }
      const [competing] = yield* sql`
        SELECT 1 FROM slp_resource_reservations
        WHERE state <> 'RELEASED' AND json_extract(lease_json, '$.request.phase') = ${phase}
          AND (
            json_extract(lease_json, '$.request.jobId') = ${assignmentId} OR (
              project_id = ${scope.projectId} AND mission_id = ${scope.missionId}
              AND mission_generation = ${scope.generation} AND environment_id = ${scope.environmentId}
              AND ${phase} = ${initialAssignmentPreparationPhase} AND json_extract(lease_json, '$.request.taskId') = ${taskId}
            )
          ) LIMIT 1
      `;
      return { kind: competing === undefined ? "absent" : "conflict" } as const;
    },
  );

  // The producer holds the Mission gate and has settled its provisioning call.
  const abandonAssignmentPreparation = Effect.fn(
    "SlpResourceReservations.abandonAssignmentPreparation",
  )(function* (scope: Scope, preparation: ResourceLease) {
    return yield* sql.withTransaction(
      Effect.gen(function* () {
        const [row] = yield* read(preparation.id);
        if (row === undefined || !owns(row, scope) || row.bindingId !== null) return false;
        const lease = leaseOf(row);
        if (
          lease.principal !== preparation.principal ||
          lease.allocationId !== preparation.allocationId ||
          lease.request.operationKey !== preparation.request.operationKey ||
          ![initialAssignmentPreparationPhase, rolePreparationPhase].includes(
            lease.request.phase,
          ) ||
          lease.request.requirements.profile !== "WORKTREE"
        )
          return false;
        if (lease.state === "RELEASED") return true;
        const fenced = fenceLease(lease);
        const digestInput = yield* encodeResourceJson([
          "slp-assignment-preparation-abandoned",
          fenced.id,
          fenced.allocationId,
          fenced.hostEpoch,
          fenced.fencingToken,
          fenced.request.operationKey,
        ]);
        const digest = createHash("sha256").update(digestInput).digest("hex");
        yield* save(
          releaseLease(fenced, {
            leaseId: fenced.id,
            allocationId: fenced.allocationId,
            hostEpoch: fenced.hostEpoch,
            fencingToken: fenced.fencingToken,
            digest: "sha256:" + digest,
            provisioningFenced: true,
            processesStopped: true,
            inputFenced: true,
            artifactsRetained: true,
          }),
        );
        return true;
      }),
    );
  });
  const canUse = Effect.fn("SlpResourceReservations.canUse")(function* (
    scope: Scope,
    handle: LeaseHandle,
    authority: ResourceAuthority,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const entry = yield* current(scope, handle.leaseId, now);
    if (entry === undefined) return false;
    const currentAuthority = yield* readAuthority(scope, entry.lease.request, authority);
    return canUseLease(entry.lease, currentAuthority, handle, now);
  });
  const activate = (scope: Scope, evidence: AllocationReadback, authority: ResourceAuthority) =>
    transition<ReturnType<typeof activateLease>>(
      scope,
      evidence.leaseId,
      { state: "BLOCKED", reason: "STALE_GENERATION" },
      authority,
      (lease, now, currentAuthority) => {
        const result = activateLease(lease, currentAuthority, evidence, now);
        return result.state === "ACTIVE" ? { result, next: result.lease } : { result };
      },
    );
  const renew = (scope: Scope, handle: LeaseHandle, authority: ResourceAuthority) =>
    transition<ResourceLease | undefined>(
      scope,
      handle.leaseId,
      undefined,
      authority,
      (lease, now, currentAuthority) => {
        const next = renewLease(lease, currentAuthority, handle, now);
        return next === undefined ? { result: undefined } : { result: next, next };
      },
    );

  // A Stop receipt can precede the native terminal event. Recheck the same proof at release.
  const terminalAssignment = Effect.fn("SlpResourceReservations.terminalAssignment")(function* (
    stopId: string,
    environmentId: string,
  ) {
    const [row] = yield* sql<
      Scope & {
        leaseJson: string;
        workspaceRef: string;
        repository: string;
        revokedAt: number | null;
      }
    >`
      SELECT r.project_id AS projectId, r.mission_id AS missionId, r.mission_generation AS generation,
        r.environment_id AS environmentId, r.lease_json AS leaseJson, COALESCE(a.workspace_ref,json_extract(r.lease_json,'$.roleWorkspaceRef')) AS workspaceRef,
        p.workspace_root AS repository, g.revoked_at AS revokedAt
      FROM slp_dispatch_intents s
      JOIN slp_runtime_bindings b ON b.binding_id = s.binding_id AND b.thread_id = s.thread_id
        AND b.project_id = s.project_id AND b.mission_id = s.mission_id AND b.revoked = 1
      JOIN slp_missions m ON m.project_id = b.project_id AND m.mission_id = b.mission_id
        AND ((m.generation = s.generation AND m.generation = b.generation + 1
          AND m.status IN ('STOPPING', 'STOPPED', 'COMPLETED')) OR (
          s.generation = b.generation AND (
            (m.generation = b.generation AND m.status = 'RUNNING') OR
            (m.generation = b.generation + 1 AND m.status IN ('STOPPING', 'STOPPED'))
          ) AND (s.action = 'start' OR EXISTS (SELECT 1 FROM slp_operations o
            WHERE o.operation_id = s.operation_id AND o.action = 'slp.task.stop'))
        ))
      JOIN slp_resource_reservations r ON r.binding_id = b.binding_id AND r.lease_id = b.resource_lease_ref
        AND r.project_id = b.project_id AND r.mission_id = b.mission_id AND r.mission_generation = b.generation
        AND r.assignment_id IS b.assignment_id AND r.environment_id = b.environment_id
      JOIN slp_resource_hosts h ON h.host_id = r.host_id AND h.host_epoch = r.host_epoch
      LEFT JOIN slp_assignments a ON a.assignment_id = r.assignment_id AND a.project_id = r.project_id
        AND a.mission_id = r.mission_id AND a.generation = r.mission_generation
        AND a.engineer_id = r.principal AND a.active = 0
      JOIN slp_account_grants g ON g.grant_id = b.account_use_grant_ref AND g.policy_revision = b.grant_revision
        AND g.project_id = r.project_id AND g.mission_id = r.mission_id AND g.generation = r.mission_generation
        AND g.principal = r.principal AND g.environment_id = r.environment_id
      JOIN projection_projects p ON p.project_id = r.project_id
      WHERE s.intent_id=${stopId} AND (a.assignment_id IS NOT NULL OR (
        r.assignment_id IS NULL AND r.role_actor_id=b.role_actor_id AND r.role_actor_id=r.principal
        AND json_type(r.lease_json,'$.roleWorkspaceRef')='text'
        AND m.generation=b.generation+1 AND m.status IN ('STOPPING','STOPPED')
        AND NOT EXISTS(SELECT 1 FROM slp_turn_slots WHERE binding_id=b.binding_id AND state<>'RELEASED')))
        AND (
        (s.action = 'stop' AND s.state = 'ACCEPTED'
          AND (s.server_epoch=${serverEpoch} OR (
            json_extract(r.lease_json,'$.recovery.epoch')=${serverEpoch} AND EXISTS(
              SELECT 1 FROM slp_dispatch_attempts d WHERE d.intent_id=s.intent_id
                AND d.server_epoch=s.server_epoch AND d.state='ACCEPTED')))
          AND s.native_run_id = b.native_run_id
          AND EXISTS (SELECT 1 FROM orchestration_v2_projection_threads t
            WHERE t.thread_id = b.thread_id AND t.project_id = r.project_id)) OR
        (s.action = 'start' AND s.state = 'CANCELLED' AND s.claim_attempt = 0
          AND s.generation = b.generation AND s.native_run_id IS NULL AND b.native_run_id IS NULL
          AND s.native_receipt_ref IS NULL AND s.source_intent_id IS NULL
          AND json_extract(s.frozen_json, '$.plan.resourceLeaseRef') = r.lease_id
          AND json_extract(s.frozen_json, '$.plan.bindingId') = b.binding_id
          AND json_extract(s.frozen_json, '$.plan.accountUseGrantRef') = g.grant_id
          AND json_extract(s.frozen_json, '$.plan.grantRevision') = g.policy_revision
          AND json_extract(s.frozen_json, '$.plan.environmentId') = r.environment_id
          AND json_extract(s.frozen_json, '$.plan.effectiveProfileRef') =
            json_extract(r.lease_json, '$.allocationEvidence.manifestDigest')
          AND (r.role_actor_id IS NOT NULL AND r.assignment_id IS NULL OR EXISTS (SELECT 1 FROM slp_tasks task WHERE task.project_id = a.project_id
            AND task.mission_id = a.mission_id AND task.task_id = a.task_id
            AND task.current_attempt_id = a.attempt_id AND task.status = 'STOPPED'))
          AND NOT EXISTS (SELECT 1 FROM slp_dispatch_attempts d WHERE d.intent_id = s.intent_id)
          AND NOT EXISTS (SELECT 1 FROM slp_dispatch_intents other
            WHERE other.binding_id = b.binding_id AND other.intent_id <> s.intent_id)
          AND NOT EXISTS (SELECT 1 FROM slp_message_permits mp
            WHERE mp.binding_id = b.binding_id AND mp.enqueue_state IS NOT NULL)
          AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_threads t WHERE t.thread_id = b.thread_id))
        )
        AND r.state = 'DRAINING' AND r.server_epoch = ${serverEpoch} AND r.environment_id = ${environmentId}
        AND (json_type(r.lease_json,'$.recovery') IS NULL OR (
          json_extract(r.lease_json,'$.recovery.epoch')=${serverEpoch}
          AND json_extract(r.lease_json,'$.recovery.hydrated')=1
          AND json_extract(r.lease_json,'$.recovery.state') IN ('unsent','idle','resumed')
          AND json_extract(r.lease_json,'$.recovery.bindingId')=b.binding_id
          AND NOT EXISTS(SELECT 1 FROM slp_turn_slots WHERE binding_id=b.binding_id AND state<>'RELEASED')))
        AND r.operation_key = json_extract(r.lease_json, '$.request.operationKey')
        AND r.lease_id = json_extract(r.lease_json, '$.id')
        AND r.allocation_id = json_extract(r.lease_json, '$.allocationId')
        AND r.host_id = json_extract(r.lease_json, '$.hostId')
        AND r.host_epoch = json_extract(r.lease_json, '$.hostEpoch')
        AND r.principal = json_extract(r.lease_json, '$.principal')
        AND r.mission_id = json_extract(r.lease_json, '$.request.missionId')
        AND r.mission_generation = json_extract(r.lease_json, '$.request.jobGeneration')
        AND COALESCE(r.assignment_id,r.role_actor_id)=json_extract(r.lease_json, '$.request.jobId')
        AND (r.assignment_id IS NULL OR (a.task_id=json_extract(r.lease_json, '$.request.taskId')
          AND a.attempt_id=json_extract(r.lease_json, '$.request.attemptId')))
        AND json_extract(g.grant_json, '$.identityRef') = json_extract(r.lease_json, '$.request.accountGrantRef.accountId')
        AND g.grant_id = json_extract(r.lease_json, '$.request.accountGrantRef.grantId')
        AND g.policy_revision = json_extract(r.lease_json, '$.request.authorityRevision')
        AND g.policy_revision = json_extract(r.lease_json, '$.request.accountGrantRef.policyRevision')
        AND g.generation = json_extract(r.lease_json, '$.request.accountGrantRef.permissionGeneration')
        AND NOT EXISTS (SELECT 1 FROM slp_runtime_bindings other WHERE other.binding_id <> b.binding_id
          AND (other.resource_lease_ref = r.lease_id OR other.account_use_grant_ref = g.grant_id))
        AND NOT EXISTS (SELECT 1 FROM slp_resource_reservations other WHERE other.lease_id <> r.lease_id
          AND json_extract(other.lease_json, '$.request.accountGrantRef.grantId') = g.grant_id)
        AND NOT EXISTS (SELECT 1 FROM slp_resource_queue q
          WHERE json_extract(q.request_json, '$.accountGrantRef.grantId') = g.grant_id)
        AND NOT EXISTS (SELECT 1 FROM slp_message_permits WHERE binding_id = b.binding_id AND enqueue_state = 'ENQUEUING')
        AND (s.action = 'start' OR EXISTS (
          SELECT 1 FROM slp_dispatch_intents i WHERE i.intent_id = s.source_intent_id
            AND i.binding_id = b.binding_id AND i.action <> 'stop' AND i.state = 'ACCEPTED'
            AND i.native_run_id = b.native_run_id))
        AND NOT EXISTS (
          SELECT 1 FROM slp_dispatch_intents i WHERE i.binding_id = b.binding_id AND (
            i.state NOT IN ('ACCEPTED', 'REJECTED', 'CANCELLED') OR
(i.action='stop' AND i.state<>'ACCEPTED' AND NOT (
              i.state='CANCELLED' AND i.source_intent_id IS NULL AND i.native_receipt_ref IS NULL AND i.reconcile_only=0
              AND NOT EXISTS(SELECT 1 FROM slp_dispatch_attempts past WHERE past.intent_id=i.intent_id AND past.state IN ('ACCEPTED','UNCERTAIN'))
              AND EXISTS(SELECT 1 FROM slp_operations pause WHERE pause.operation_id=i.operation_id AND pause.action='slp.worker.pause'))) OR
            (i.action <> 'stop' AND i.state = 'ACCEPTED' AND NOT EXISTS (
              SELECT 1 FROM slp_dispatch_intents st
              JOIN orchestration_v2_projection_runs run ON run.run_id = i.native_run_id AND run.thread_id = b.thread_id
              WHERE st.source_intent_id = i.intent_id AND st.binding_id = b.binding_id
                AND st.thread_id = b.thread_id AND st.project_id = b.project_id AND st.mission_id = b.mission_id
                AND st.generation = s.generation AND st.native_run_id = i.native_run_id
                AND st.action = 'stop' AND st.state = 'ACCEPTED' AND (st.server_epoch=r.server_epoch OR
                  (json_extract(r.lease_json,'$.recovery.epoch')=r.server_epoch AND EXISTS(
                    SELECT 1 FROM slp_dispatch_attempts d WHERE d.intent_id=st.intent_id AND d.server_epoch=st.server_epoch AND d.state='ACCEPTED')))
                AND i.thread_id = b.thread_id AND i.project_id = b.project_id AND i.mission_id = b.mission_id
                AND i.generation=b.generation AND (i.server_epoch=r.server_epoch OR
                  (json_extract(r.lease_json,'$.recovery.epoch')=r.server_epoch AND EXISTS(
                    SELECT 1 FROM slp_dispatch_attempts d WHERE d.intent_id=i.intent_id AND d.server_epoch=i.server_epoch AND d.state='ACCEPTED')))
                AND json_extract(i.frozen_json, '$.plan.resourceLeaseRef') = r.lease_id
                AND json_extract(i.frozen_json, '$.plan.bindingId') = b.binding_id
                AND json_extract(i.frozen_json, '$.plan.grantRevision') = b.grant_revision
                AND json_extract(i.frozen_json, '$.plan.accountUseGrantRef') = g.grant_id
                AND json_extract(i.frozen_json, '$.plan.environmentId') = r.environment_id
                AND json_extract(i.frozen_json, '$.plan.effectiveProfileRef') =
                  json_extract(r.lease_json, '$.allocationEvidence.manifestDigest')
                AND length(i.native_receipt_ref) > 0 AND length(st.native_receipt_ref) > 0
                AND json_extract(run.payload_json, '$.userMessageId') = i.message_id
                AND json_extract(run.payload_json, '$.id') = run.run_id
                AND json_extract(run.payload_json, '$.threadId') = run.thread_id
                AND json_extract(run.payload_json, '$.status') = run.status
                AND json_extract(run.payload_json, '$.completedAt') = run.completed_at
            ))
          )
        )
        AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_provider_turns turn
          WHERE turn.thread_id = b.thread_id AND (turn.completed_at IS NULL OR
            turn.status NOT IN ('completed', 'failed', 'cancelled', 'interrupted')))
        AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_run_attempts attempt
          WHERE attempt.thread_id = b.thread_id AND
            attempt.status NOT IN ('completed', 'failed', 'cancelled', 'interrupted', 'rolled_back'))
        AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_runs sibling
          WHERE sibling.thread_id = b.thread_id AND (sibling.completed_at IS NULL OR
            sibling.status NOT IN ('completed', 'failed', 'cancelled', 'interrupted', 'rolled_back')))
    `;
    if (row === undefined) return undefined;
    const lease = JSON.parse(row.leaseJson) as ResourceLease;
    if (
      lease.state !== "DRAINING" ||
      !(lease.request.phase === initialAssignmentPreparationPhase || ("roleWorkspaceRef" in lease && typeof lease.roleWorkspaceRef === "string")) ||
      lease.request.requirements.profile !== "WORKTREE" ||
      lease.allocationEvidence?.profile !== "WORKTREE" ||
      lease.allocationEvidence.leaseId !== lease.id ||
      lease.allocationEvidence.allocationId !== lease.allocationId ||
      lease.allocationEvidence.hostEpoch !== lease.hostEpoch ||
      !Number.isSafeInteger(lease.fencingToken) ||
      !Number.isSafeInteger(lease.allocationEvidence.fencingToken) ||
      lease.fencingToken <= lease.allocationEvidence.fencingToken
    )
      return undefined;
    if (lease.fencingToken !== lease.allocationEvidence.fencingToken + 1) {
      // The query binds a hydrated recovery to this binding, current epoch and frozen manifest.
      const recovery = "recovery" in lease ? lease.recovery : undefined;
      if (!recovery || typeof recovery !== "object" || !("originEpoch" in recovery) ||
          typeof recovery.originEpoch !== "string" || !recovery.originEpoch || recovery.originEpoch === serverEpoch)
        return undefined;
    }
    return { ...row, lease };
  });

  type TerminalProof = {
    readonly stopId: string;
    readonly workspaceRef: string;
    readonly repository: string;
    readonly leaseJson: string;
  };
  const drain = Effect.fn("SlpResourceReservations.drain")(function* (
    scope: Scope,
    leaseId: string,
    decide: (lease: ResourceLease) => ResourceLease,
    inspected?: TerminalProof,
  ) {
    const action = sql.withTransaction(
      Effect.gen(function* () {
        const [row] = yield* read(leaseId);
        if (row === undefined || !owns(row, scope)) return undefined;
        const lease = leaseOf(row);
        const next = decide(lease);
        if (inspected !== undefined) {
          const proof = yield* terminalAssignment(inspected.stopId, scope.environmentId);
          const ref = lease.request.accountGrantRef;
          if (
            proof?.leaseJson !== inspected.leaseJson ||
            proof.leaseJson !== row.leaseJson ||
            proof.workspaceRef !== inspected.workspaceRef ||
            proof.repository !== inspected.repository ||
            ref === undefined ||
            next.state !== "RELEASED" ||
            (proof.revokedAt === null &&
              !(yield* makeSlpAccountGrants(sql).revoke(
                { ...scope, principal: lease.principal },
                ref.grantId,
                ref.policyRevision,
              )))
          )
            return undefined;
        }
        if (next !== lease) yield* save(next);
        return next;
      }),
    );
    return yield* withMission === undefined
      ? action
      : withMission(scope.projectId, scope.missionId, action);
  });
  const fence = (scope: Scope, leaseId: string) => drain(scope, leaseId, fenceLease);
  const release = (scope: Scope, evidence: DrainEvidence, inspected?: TerminalProof) =>
    drain(scope, evidence.leaseId, (lease) => releaseLease(lease, evidence), inspected);

  const recover = Effect.fn("SlpResourceReservations.recover")(function* () {
    return yield* sql.withTransaction(
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis;
        const stale = yield* sql<LeaseRow>`
        SELECT ${leaseColumns} FROM slp_resource_reservations
        WHERE state IN ('RESERVED', 'PROVISIONING', 'ACTIVE') AND (
          expiry <= ${now} OR server_epoch <> ${serverEpoch} OR EXISTS (
            SELECT 1 FROM slp_resource_hosts AS h
            WHERE h.host_id = slp_resource_reservations.host_id
              AND h.host_epoch <> slp_resource_reservations.host_epoch
          )
        )
      `;
        for (const row of stale) yield* save({ ...fenceLease(leaseOf(row)), state: "QUARANTINED" });
        const cleanup = yield* sql<LeaseRow>`
        SELECT ${leaseColumns} FROM slp_resource_reservations WHERE state IN ('DRAINING', 'QUARANTINED')
      `;
        return cleanup.map(({ projectId, missionId, generation, environmentId, leaseJson }) => ({
          scope: { projectId, missionId, generation, environmentId },
          lease: JSON.parse(leaseJson) as ResourceLease,
        }));
      }),
    );
  });

  const readActive = Effect.fn("SlpResourceReservations.readActive")(function* (
    permit: ReservationPermit,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const entry = yield* current(permit, permit.resourceLeaseRef, now);
    const ref = entry?.lease.request.accountGrantRef;
    if (
      entry &&
      ref &&
      accountGrant &&
      !(yield* accountGrant({ ...permit, principal: entry.lease.principal }, ref))
    )
      return undefined;
    return entry?.lease.state === "ACTIVE" &&
      ref !== undefined &&
      ref.grantId === permit.accountUseGrantRef &&
      ref.policyRevision === permit.grantRevision
      ? entry
      : undefined;
  });

  const canDispatch = Effect.fn("SlpResourceReservations.canDispatch")(function* (
    permit: ReservationPermit,
  ) {
    const entry = yield* readActive(permit);
    return entry?.row.bindingId === permit.bindingId;
  });

  const dueRenewals = Effect.fn("SlpResourceReservations.dueRenewals")(function* () {
    const now = yield* Clock.currentTimeMillis;
    return yield* sql<ReservationPermit>`SELECT r.project_id AS projectId,r.mission_id AS missionId,r.mission_generation AS generation,
      r.environment_id AS environmentId,r.binding_id AS bindingId,r.lease_id AS resourceLeaseRef,b.account_use_grant_ref AS accountUseGrantRef,
      b.grant_revision AS grantRevision FROM slp_resource_reservations r JOIN slp_runtime_bindings b ON b.binding_id=r.binding_id
      JOIN slp_mission_start_plans p ON p.project_id=r.project_id AND p.mission_id=r.mission_id AND p.execution_owner=1
      WHERE b.revoked=0 AND r.server_epoch=${serverEpoch} AND r.state='ACTIVE' AND r.expiry>${now}
        AND json_extract(r.lease_json,'$.request.phase') IN (${initialAssignmentPreparationPhase},${rolePreparationPhase})
        AND r.expiry-${now} <= json_extract(r.lease_json,'$.leaseDurationMs')/2 ORDER BY r.expiry`;
  });
  const renewBound = Effect.fn("SlpResourceReservations.renewBound")(function* (
    permit: ReservationPermit,
  ) {
    if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
    const now = yield* Clock.currentTimeMillis;
    const entry = yield* readActive(permit);
    if (!entry || entry.row.bindingId !== permit.bindingId) return false;
    const lease = entry.lease;
    const authority = yield* readAuthority(permit, lease.request, {
      principal: lease.principal,
      jobGeneration: permit.generation,
      authorityRevision: permit.grantRevision,
      hostEpoch: lease.hostEpoch,
    });
    const next = renewLease(lease, authority, { ...lease, leaseId: lease.id }, now, true);
    if (!next || next.expiry <= lease.expiry) return false;
    yield* observeHost(next.hostId, next.hostEpoch, now);
    yield* save(next);
    return true;
  });

  const bindRoleInTransaction = Effect.fn("SlpResourceReservations.bindRoleInTransaction")(
    function* (
      binding: ReservationPermit & {
        roleActorId: string;
        workspaceBase: string;
        effectiveProfileRef: string;
      },
    ) {
      if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
      const entry = yield* readActive(binding);
      if (
        !entry ||
        entry.lease.request.phase !== rolePreparationPhase ||
        entry.lease.principal !== binding.roleActorId ||
        entry.lease.request.jobId !== binding.roleActorId ||
        entry.lease.request.baseCommit !== binding.workspaceBase ||
        entry.lease.allocationEvidence?.manifestDigest !== binding.effectiveProfileRef
      )
        return false;
      const rows =
        yield* sql`UPDATE slp_resource_reservations SET binding_id=${binding.bindingId},role_actor_id=${binding.roleActorId}
      WHERE lease_id=${binding.resourceLeaseRef} AND (binding_id IS NULL OR binding_id=${binding.bindingId})
      AND EXISTS(SELECT 1 FROM slp_role_actors a JOIN slp_runtime_bindings b ON b.role_actor_id=a.actor_id AND b.thread_id=a.thread_id
        WHERE a.actor_id=${binding.roleActorId} AND a.generation=${binding.generation} AND a.revoked=0 AND b.revoked=0
        AND b.binding_id=${binding.bindingId} AND b.assignment_id IS NULL AND a.role<>'Engineer'
        AND a.task_id IS ${entry.lease.request.taskId} AND a.attempt_id IS ${entry.lease.request.attemptId})
      RETURNING lease_id`;
      return rows.length === 1;
    },
  );
  const moveAttemptInTransaction = Effect.fn("SlpResourceReservations.moveAttemptInTransaction")(
    function* (binding: ReservationBinding, previousAttemptId: string) {
      if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
      const entry = yield* readActive(binding);
      if (
        !entry ||
        entry.row.bindingId !== binding.bindingId ||
        entry.lease.request.phase !== initialAssignmentPreparationPhase ||
        entry.lease.request.jobId !== binding.assignmentId ||
        entry.lease.request.attemptId !== previousAttemptId ||
        entry.lease.request.taskId !== binding.taskId ||
        entry.lease.principal !== binding.engineerId ||
        entry.lease.request.baseCommit !== binding.workspaceBase ||
        entry.lease.allocationEvidence?.manifestDigest !== binding.effectiveProfileRef
      )
        return false;
      yield* save({
        ...entry.lease,
        request: { ...entry.lease.request, attemptId: binding.attemptId },
      });
      return true;
    },
  );

  const bindInTransaction = Effect.fn("SlpResourceReservations.bindInTransaction")(function* (
    binding: ReservationBinding,
  ) {
    if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
    const entry = yield* readActive(binding);
    if (
      entry === undefined ||
      entry.lease.principal !== binding.engineerId ||
      entry.lease.request.taskId !== binding.taskId ||
      entry.lease.request.attemptId !== binding.attemptId ||
      (entry.lease.request.phase === initialAssignmentPreparationPhase &&
        entry.lease.request.jobId !== binding.assignmentId) ||
      entry.lease.request.baseCommit !== binding.workspaceBase ||
      entry.lease.allocationEvidence?.manifestDigest !== binding.effectiveProfileRef
    )
      return false;

    const rows = yield* sql`
      UPDATE slp_resource_reservations SET binding_id = ${binding.bindingId}, assignment_id = ${binding.assignmentId}
      WHERE lease_id = ${binding.resourceLeaseRef} AND (
        binding_id IS NULL OR (binding_id = ${binding.bindingId} AND assignment_id = ${binding.assignmentId})
      ) AND NOT EXISTS (
        SELECT 1 FROM slp_resource_reservations
        WHERE binding_id = ${binding.bindingId} AND lease_id <> ${binding.resourceLeaseRef}
      ) RETURNING lease_id
    `;
    return rows.length === 1;
  });

  const fenceAssignmentInTransaction = Effect.fn(
    "SlpResourceReservations.fenceAssignmentInTransaction",
  )(function* (projectId: string, missionId: string, generation: number, assignmentId: string) {
    if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
    const held = yield* sql<LeaseRow>`
        SELECT ${leaseColumns} FROM slp_resource_reservations
        WHERE project_id = ${projectId} AND mission_id = ${missionId}
          AND mission_generation = ${generation} AND assignment_id = ${assignmentId}
          AND state IN ('RESERVED', 'PROVISIONING', 'ACTIVE')
      `;
    for (const row of held) yield* save(fenceLease(leaseOf(row)));
    yield* sql`DELETE FROM slp_resource_queue WHERE project_id = ${projectId}
        AND mission_id = ${missionId} AND mission_generation = ${generation}
        AND json_extract(request_json, '$.jobId') = ${assignmentId}`;
    return true;
  });

  const fenceMissionInTransaction = Effect.fn("SlpResourceReservations.fenceMissionInTransaction")(
    function* (projectId: string, missionId: string, generation: number) {
      if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
      const held = yield* sql<LeaseRow>`
      SELECT ${leaseColumns} FROM slp_resource_reservations
      WHERE project_id = ${projectId} AND mission_id = ${missionId} AND mission_generation = ${generation}
        AND state IN ('RESERVED', 'PROVISIONING', 'ACTIVE')
    `;
      for (const row of held) yield* save(fenceLease(leaseOf(row)));
      yield* sql`DELETE FROM slp_resource_queue WHERE project_id = ${projectId} AND mission_id = ${missionId}
      AND mission_generation = ${generation}`;
      return true;
    },
  );

  const fenceAccountAuthorityInTransaction = Effect.fn(
    "SlpResourceReservations.fenceAccountAuthorityInTransaction",
  )(function* (scope: Pick<Scope, "projectId" | "environmentId">, grantIds: readonly string[]) {
    if (Option.isNone(yield* Effect.serviceOption(sql.transactionService))) return false;
    if (grantIds.length === 0) return true;
    const held = yield* sql<LeaseRow>`SELECT ${leaseColumns} FROM slp_resource_reservations
      WHERE project_id = ${scope.projectId} AND environment_id = ${scope.environmentId}
      AND state IN ('RESERVED', 'PROVISIONING', 'ACTIVE')
      AND json_extract(lease_json, '$.request.accountGrantRef.grantId') IN ${sql.in(grantIds)}`;
    for (const row of held) yield* save(fenceLease(leaseOf(row)));
    yield* sql`DELETE FROM slp_resource_queue
      WHERE project_id = ${scope.projectId} AND environment_id = ${scope.environmentId}
      AND json_extract(request_json, '$.accountGrantRef.grantId') IN ${sql.in(grantIds)}`;
    return true;
  });

  return {
    sql,
    serverEpoch,
    heldProfiles,
    fenceAccountAuthorityInTransaction,
    reserve,
    readHostEpoch: (hostId: string) =>
      readHost(hostId).pipe(Effect.map(([host]) => host?.hostEpoch ?? 1)),
    readAssignmentPreparation,
    abandonAssignmentPreparation,
    inspectOwned,
    canUse,
    beginProvisioning,
    activate,
    renew,
    fence,
    release,
    recover,
    terminalAssignment,
    canDispatch,
    dueRenewals,
    renewBound,
    bindRoleInTransaction,
    bindInTransaction,
    moveAttemptInTransaction,
    fenceMissionInTransaction,
    fenceAssignmentInTransaction,
  };
}

export class SlpResourceReservations extends Context.Service<
  SlpResourceReservations,
  ReturnType<typeof makeSlpResourceReservations>
>()("t3/slp/persistence/SlpResourceReservations") {}
