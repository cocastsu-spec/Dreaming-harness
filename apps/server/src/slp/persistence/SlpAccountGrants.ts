import {
  ProviderInstanceId,
  ProviderInteractionMode,
  ProviderOptionSelections,
  RuntimeMode,
} from "@t3tools/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";
import { SqlError, UnknownError } from "effect/sql/SqlError";

import type {
  AccountGrantRef,
  ResourceAuthority,
} from "../domain/allocations/ResourceAdmission.ts";
import type { AccountPoolPolicy } from "../domain/accounts/AccountPoolPolicy.ts";

export interface AccountUseScope {
  readonly projectId: string;
  readonly environmentId: string;
  readonly missionId: string;
  readonly generation: number;
  readonly principal: string;
}

export interface AccountModelSelection {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: ProviderOptionSelections | undefined;
}

export interface AccountLaunchSelection extends AccountModelSelection {
  readonly runtimeMode: RuntimeMode;
  readonly interactionMode: ProviderInteractionMode;
}

export interface AccountUseGrant extends AccountUseScope {
  readonly grantId: string;
  readonly accountId: string;
  readonly policyRevision: number;
  readonly expiresAt: number;
  readonly requested: AccountLaunchSelection;
  readonly effective: AccountLaunchSelection;
  readonly driver: "codex" | "pi";
  readonly identityRef: string;
  readonly homeRef?: string;
  readonly writerKey?: string;
}

const encodeJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
const decodePolicy = Schema.decodeEffect(
  Schema.fromJsonString(
    Schema.Struct({
      scope: Schema.Struct({ projectId: Schema.String, environmentId: Schema.String }),
      revision: Schema.Number,
      orderedIds: Schema.Array(Schema.String),
      excludedIds: Schema.Array(Schema.String),
      allowedModels: Schema.Array(Schema.String),
      maxConcurrent: Schema.Number,
    }),
  ),
);
const launchSelection = Schema.Struct({
  instanceId: Schema.String,
  model: Schema.String,
  options: Schema.optional(ProviderOptionSelections),
  runtimeMode: RuntimeMode,
  interactionMode: ProviderInteractionMode,
});
const decodeGrant = Schema.decodeEffect(
  Schema.fromJsonString(
    Schema.Struct({
      projectId: Schema.String,
      environmentId: Schema.String,
      missionId: Schema.String,
      generation: Schema.Number,
      principal: Schema.String,
      grantId: Schema.String,
      accountId: Schema.String,
      policyRevision: Schema.Number,
      expiresAt: Schema.Number,
      requested: launchSelection,
      effective: launchSelection,
      driver: Schema.Literals(["codex", "pi"]),
      identityRef: Schema.String,
      homeRef: Schema.optionalKey(Schema.String),
      writerKey: Schema.optionalKey(Schema.String),
    }),
  ),
);
const invalidAuthorityRow = () =>
  new SqlError({
    reason: new UnknownError({ cause: "Stored account authority is invalid", operation: "decode" }),
  });
const isKey = (value: string) => value.length > 0 && value.trim() === value;
const isProviderInstanceId = Schema.is(ProviderInstanceId);
const isRuntimeMode = Schema.is(RuntimeMode);
const isInteractionMode = Schema.is(ProviderInteractionMode);
const isCounter = (value: number) => Number.isSafeInteger(value) && value >= 0;
const includesSelection = (policy: AccountPoolPolicy, grant: AccountUseGrant) =>
  policy.orderedIds.includes(grant.accountId) &&
  !policy.excludedIds.includes(grant.accountId) &&
  policy.allowedModels.includes(grant.requested.model) &&
  policy.allowedModels.includes(grant.effective.model) &&
  grant.effective.instanceId === grant.accountId;

export function makeSlpAccountGrants(sql: SqlClient) {
  const getPolicy = Effect.fn("SlpAccountGrants.getPolicy")(function* ({
    projectId,
    environmentId,
  }: AccountPoolPolicy["scope"]) {
    const [row] = yield* sql<{ readonly body: string }>`
      SELECT policy_json AS body FROM slp_account_policies
      WHERE project_id = ${projectId} AND environment_id = ${environmentId}
    `;
    if (row !== undefined)
      return yield* decodePolicy(row.body).pipe(Effect.mapError(invalidAuthorityRow));
  });

  const setPolicy = Effect.fn("SlpAccountGrants.setPolicy")(function* (
    policy: AccountPoolPolicy,
    expectedRevision: number | null,
  ) {
    const { projectId, environmentId } = policy.scope;
    if (
      ![projectId, environmentId, ...policy.allowedModels].every(isKey) ||
      ![...policy.orderedIds, ...policy.excludedIds].every(isProviderInstanceId) ||
      !Number.isSafeInteger(policy.maxConcurrent) ||
      policy.maxConcurrent < 1 ||
      (expectedRevision !== null && (!isCounter(expectedRevision) || expectedRevision < 1)) ||
      policy.revision !== (expectedRevision ?? 0) + 1 ||
      !isCounter(policy.revision)
    )
      return false;
    const body = yield* encodeJson({ ...policy, scope: { projectId, environmentId } });
    const updated =
      expectedRevision === null
        ? yield* sql`
          INSERT INTO slp_account_policies (project_id, environment_id, revision, policy_json)
          VALUES (${projectId}, ${environmentId}, ${policy.revision}, ${body})
          ON CONFLICT (project_id, environment_id) DO NOTHING RETURNING revision
        `
        : yield* sql`
          UPDATE slp_account_policies SET revision = ${policy.revision}, policy_json = ${body}
          WHERE project_id = ${projectId} AND environment_id = ${environmentId}
            AND revision = ${expectedRevision}
          RETURNING revision
        `;
    return updated.length === 1;
  });

  const issue = Effect.fn("SlpAccountGrants.issue")(function* (grant: AccountUseGrant) {
    const now = yield* Clock.currentTimeMillis;
    const { projectId, missionId, environmentId, generation, principal } = grant;
    if (
      ![projectId, missionId, environmentId, principal, grant.grantId, grant.identityRef].every(
        isKey,
      ) ||
      !isProviderInstanceId(grant.accountId) ||
      !isProviderInstanceId(grant.requested.instanceId) ||
      !/^sha256:[a-f0-9]{64}$/.test(grant.identityRef) ||
      (grant.homeRef !== undefined && !/^sha256:[a-f0-9]{64}$/.test(grant.homeRef)) ||
      (grant.driver !== "codex" && grant.driver !== "pi") ||
      !isRuntimeMode(grant.effective.runtimeMode) ||
      !isRuntimeMode(grant.requested.runtimeMode) ||
      !isInteractionMode(grant.effective.interactionMode) ||
      !isInteractionMode(grant.requested.interactionMode) ||
      !isCounter(generation) ||
      !isCounter(grant.expiresAt) ||
      grant.expiresAt <= now
    )
      return false;
    const policy = yield* getPolicy(grant);
    if (!policy || policy.revision !== grant.policyRevision || !includesSelection(policy, grant))
      return false;
    const selection = ({
      instanceId,
      model,
      options,
      runtimeMode,
      interactionMode,
    }: AccountLaunchSelection) => ({
      instanceId,
      model,
      runtimeMode,
      interactionMode,
      ...(options === undefined
        ? {}
        : { options: options.map(({ id, value }) => ({ id, value })) }),
    });
    const body = yield* encodeJson({
      projectId,
      missionId,
      environmentId,
      generation,
      principal,
      grantId: grant.grantId,
      accountId: grant.accountId,
      policyRevision: grant.policyRevision,
      expiresAt: grant.expiresAt,
      driver: grant.driver,
      identityRef: grant.identityRef,
      ...(grant.homeRef === undefined ? {} : { homeRef: grant.homeRef }),
      ...(grant.writerKey === undefined ? {} : { writerKey: grant.writerKey }),
      requested: selection(grant.requested),
      effective: selection(grant.effective),
    });
    const inserted = yield* sql`
      INSERT INTO slp_account_grants (
        grant_id, project_id, mission_id, environment_id, generation, principal,
        account_id, policy_revision, expires_at, grant_json
      ) SELECT ${grant.grantId}, ${projectId}, ${missionId}, ${environmentId}, ${generation},
        ${principal}, ${grant.accountId}, ${grant.policyRevision}, ${grant.expiresAt}, ${body}
      FROM slp_missions AS mission
      JOIN slp_account_policies AS policy ON policy.project_id = mission.project_id
        AND policy.environment_id = ${environmentId} AND policy.revision = ${grant.policyRevision}
      WHERE mission.project_id = ${projectId} AND mission.mission_id = ${missionId}
        AND mission.generation = ${generation} AND mission.status IN ('DRAFT', 'RUNNING')
      ON CONFLICT (grant_id) DO NOTHING RETURNING grant_id
    `;
    return inserted.length === 1;
  });

  const current = Effect.fn("SlpAccountGrants.current")(function* (
    scope: AccountUseScope,
    grantId: string,
    policyRevision: number,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const [row] = yield* sql<{ readonly body: string }>`
      SELECT grant_row.grant_json AS body FROM slp_account_grants AS grant_row
      JOIN slp_account_policies AS policy ON policy.project_id = grant_row.project_id
        AND policy.environment_id = grant_row.environment_id
        AND policy.revision = grant_row.policy_revision
      JOIN slp_missions AS mission ON mission.project_id = grant_row.project_id
        AND mission.mission_id = grant_row.mission_id AND mission.generation = grant_row.generation
      WHERE grant_row.grant_id = ${grantId} AND grant_row.project_id = ${scope.projectId}
        AND grant_row.environment_id = ${scope.environmentId} AND grant_row.mission_id = ${scope.missionId}
        AND grant_row.generation = ${scope.generation} AND grant_row.principal = ${scope.principal}
        AND grant_row.policy_revision = ${policyRevision} AND grant_row.revoked_at IS NULL
        AND grant_row.expires_at > ${now} AND mission.status IN ('DRAFT', 'RUNNING')
    `;
    if (row !== undefined)
      return yield* decodeGrant(row.body).pipe(Effect.mapError(invalidAuthorityRow));
  });

  const revoke = Effect.fn("SlpAccountGrants.revoke")(function* (
    scope: AccountUseScope,
    grantId: string,
    policyRevision: number,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const rows = yield* sql`
      UPDATE slp_account_grants SET revoked_at = ${now}
      WHERE grant_id = ${grantId} AND project_id = ${scope.projectId}
        AND environment_id = ${scope.environmentId} AND mission_id = ${scope.missionId}
        AND generation = ${scope.generation} AND principal = ${scope.principal}
        AND policy_revision = ${policyRevision} AND revoked_at IS NULL
      RETURNING grant_id
    `;
    return rows.length === 1;
  });

  const reservationGrant = Effect.fn("SlpAccountGrants.reservationGrant")(function* (
    scope: AccountUseScope,
    ref: AccountGrantRef,
  ): Effect.fn.Return<ResourceAuthority["accountGrant"], Effect.Error<ReturnType<typeof current>>> {
    if (ref.permissionGeneration !== scope.generation) return undefined;
    const grant = yield* current(scope, ref.grantId, ref.policyRevision);
    if (!grant || grant.identityRef !== ref.accountId) return undefined;
    const policy = yield* getPolicy(scope);
    return policy?.revision === grant.policyRevision
      ? {
          ref,
          expiresAt: grant.expiresAt,
          maxConcurrent: policy.maxConcurrent,
          ...(grant.writerKey ? { writerKey: grant.writerKey } : {}),
        }
      : undefined;
  });

  const bindingGrant = Effect.fn("SlpAccountGrants.bindingGrant")(function* (
    scope: Omit<AccountUseScope, "principal"> & {
      readonly bindingId: string;
      readonly accountUseGrantRef: string;
      readonly grantRevision: number;
      readonly resourceLeaseRef: string;
    },
  ) {
    const [assignment] = yield* sql<{ readonly principal: string }>`
      SELECT assignment.engineer_id AS principal FROM slp_runtime_bindings AS binding
      JOIN slp_assignments AS assignment ON assignment.assignment_id = binding.assignment_id
        AND assignment.project_id = binding.project_id AND assignment.mission_id = binding.mission_id
        AND assignment.generation = binding.generation AND assignment.active = 1
      WHERE binding.binding_id = ${scope.bindingId} AND binding.project_id = ${scope.projectId}
        AND binding.mission_id = ${scope.missionId} AND binding.environment_id = ${scope.environmentId}
        AND binding.generation = ${scope.generation} AND binding.revoked = 0
        AND binding.account_use_grant_ref = ${scope.accountUseGrantRef}
        AND binding.grant_revision = ${scope.grantRevision}
        AND binding.resource_lease_ref = ${scope.resourceLeaseRef}
    `;
    if (assignment)
      return yield* current(
        { ...scope, principal: assignment.principal },
        scope.accountUseGrantRef,
        scope.grantRevision,
      );
    const [actor] = yield* sql<{
      principal: string;
    }>`SELECT a.actor_id AS principal FROM slp_runtime_bindings b JOIN slp_role_actors a
      ON a.actor_id=b.role_actor_id AND a.project_id=b.project_id AND a.mission_id=b.mission_id AND a.generation=b.generation
        AND a.thread_id=b.thread_id AND a.revoked=0 AND a.role<>'Engineer'
      WHERE b.binding_id=${scope.bindingId} AND b.assignment_id IS NULL AND b.project_id=${scope.projectId}
        AND b.mission_id=${scope.missionId} AND b.environment_id=${scope.environmentId} AND b.generation=${scope.generation}
        AND b.revoked=0 AND b.grant_revision=${scope.grantRevision} AND b.account_use_grant_ref=${scope.accountUseGrantRef}
        AND b.resource_lease_ref=${scope.resourceLeaseRef}`;
    return actor
      ? yield* current(
          { ...scope, principal: actor.principal },
          scope.accountUseGrantRef,
          scope.grantRevision,
        )
      : undefined;
  });

  const extend = Effect.fn("SlpAccountGrants.extend")(function* (
    grant: AccountUseGrant,
    expiresAt: number,
  ) {
    const now = yield* Clock.currentTimeMillis;
    if (
      !Number.isSafeInteger(expiresAt) ||
      expiresAt <= grant.expiresAt ||
      !(yield* current(grant, grant.grantId, grant.policyRevision))
    )
      return false;
    const rows = yield* sql`UPDATE slp_account_grants SET expires_at=${expiresAt},
      grant_json=json_set(grant_json,'$.expiresAt',${expiresAt})
      WHERE grant_id=${grant.grantId} AND generation=${grant.generation} AND policy_revision=${grant.policyRevision}
        AND revoked_at IS NULL AND expires_at=${grant.expiresAt} AND expires_at>${now} RETURNING grant_id`;
    return rows.length === 1;
  });

  const policyGrantIds = Effect.fn("SlpAccountGrants.policyGrantIds")(function* (
    scope: AccountPoolPolicy["scope"],
    policyRevision: number,
  ) {
    const ids = yield* sql<{ readonly id: string }>`
      SELECT grant_id AS id FROM slp_account_grants WHERE project_id = ${scope.projectId}
      AND environment_id = ${scope.environmentId} AND policy_revision = ${policyRevision}
    `;
    return ids.map(({ id }) => id);
  });

  return {
    getPolicy,
    setPolicy,
    issue,
    current,
    extend,
    revoke,
    reservationGrant,
    bindingGrant,
    policyGrantIds,
  };
}
