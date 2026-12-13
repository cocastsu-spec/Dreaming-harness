import { ProviderInstanceId, type ModelSelection } from "@t3tools/contracts";
import * as KeyedLock from "@t3tools/shared/KeyedLock";
import { modelSelectionsEqual } from "@t3tools/shared/model";
import { ACCOUNT_QUOTA_MAX_AGE_MS } from "@t3tools/contracts/slpAccounts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import type { ProviderInstanceRegistry } from "../../../provider/ProviderInstanceRegistry.ts";
import {
  selectEligibleAccount,
  type AccountPoolPolicy,
} from "../../domain/accounts/AccountPoolPolicy.ts";
import {
  type HeldProfile,
  profileBusy,
  type SlpResourceReservations,
} from "../../persistence/SlpResourceReservations.ts";
import {
  makeSlpAccountGrants,
  type AccountLaunchSelection,
  type AccountModelSelection,
  type AccountUseGrant,
  type AccountUseScope,
} from "../../persistence/SlpAccountGrants.ts";
import type { SlpDispatchIntent } from "../../persistence/SlpIntentStore.ts";
import { slpProofDigest } from "../../domain/missions/MissionProof.ts";
import { rolePreparationPhase } from "../../domain/allocations/ResourceAdmission.ts";
import type { SlpSendPermit } from "../../persistence/SlpRuntimeBindings.ts";
import type { SlpNativeSendGate } from "../SlpNativeSendGate.ts";
import { makeSlpNativeAccounts, optionsAreKnown } from "./SlpNativeAccounts.ts";

const accountModel = ({ instanceId, model, options }: AccountModelSelection): ModelSelection => ({
  instanceId: ProviderInstanceId.make(instanceId),
  model,
  ...(options === undefined ? {} : { options }),
});

const isProviderInstanceId = Schema.is(ProviderInstanceId);
const sameSelection = (left: AccountLaunchSelection, right: AccountLaunchSelection) =>
  isProviderInstanceId(left.instanceId) &&
  isProviderInstanceId(right.instanceId) &&
  left.runtimeMode === right.runtimeMode &&
  left.interactionMode === right.interactionMode &&
  modelSelectionsEqual(accountModel(left), accountModel(right));

export const makeSlpAccountAuthority = Effect.fn("SlpAccountAuthority.make")(function* (
  sql: SqlClient,
  registry: ProviderInstanceRegistry["Service"],
  environmentId: string,
) {
  const grants = makeSlpAccountGrants(sql);
  const observe = makeSlpNativeAccounts(
    registry,
    environmentId,
    yield* FileSystem.FileSystem,
    yield* Path.Path,
  );
  const policyLock = yield* KeyedLock.make<string>();
  const withPolicy = <A, E, R>(scope: AccountPoolPolicy["scope"], action: Effect.Effect<A, E, R>) =>
    policyLock.withLock(JSON.stringify([scope.projectId, scope.environmentId]), action);

  const roleProfile = Effect.fn("SlpAccountAuthority.roleProfile")(function* (
    scope: AccountUseScope,
  ) {
    const [plan] = yield* sql<{
      profile: string | null;
      boundProfile: string | null;
      revision: number | null;
      active: number;
      actorId: string | null;
      operationId: string | null;
    }>`
      SELECT p.requested_profile_id AS profile,COALESCE(a.provider_instance_id,lead.provider_instance_id) AS boundProfile,p.policy_revision AS revision,p.execution_owner AS active,a.actor_id AS actorId,a.planned_operation_id AS operationId
      FROM slp_mission_start_plans p LEFT JOIN slp_role_actors a ON a.project_id=p.project_id AND a.mission_id=p.mission_id
        AND a.generation=${scope.generation} AND a.actor_id=${scope.principal} AND a.revoked=0
      LEFT JOIN slp_role_actors lead ON lead.project_id=p.project_id AND lead.mission_id=p.mission_id AND lead.role=\'Lead\' AND lead.generation=${scope.generation} AND lead.revoked=0
      WHERE p.project_id=${scope.projectId} AND p.mission_id=${scope.missionId}`;
    return plan;
  });
  const writerKey = (account: {
    sharedSession: boolean;
    homeRef: string | undefined;
    identityRef: string;
    version: string;
    observation: { providerInstanceId: string };
  }) =>
    account.sharedSession && account.homeRef
      ? "provider-writer:" +
        slpProofDigest(
          JSON.stringify([
            account.observation.providerInstanceId,
            account.homeRef,
            account.identityRef,
            account.version,
          ]),
        )
      : undefined;
  const selectAccount = Effect.fn("SlpAccountAuthority.selectAccount")(function* (
    input: AccountUseScope & {
      readonly policyRevision: number;
      readonly driver: AccountUseGrant["driver"];
      readonly roleExecution?: boolean;
      readonly plannedOperationId?: string;
      readonly requested: AccountLaunchSelection;
    },
    held: readonly HeldProfile[] = [],
    planning = false,
  ) {
    if (input.environmentId !== environmentId)
      return { kind: "waiting", reason: "wrong-environment" } as const;
    if (!isProviderInstanceId(input.requested.instanceId))
      return { kind: "waiting", reason: "invalid-provider-instance" } as const;
    const policy = yield* grants.getPolicy(input);
    if (policy?.revision !== input.policyRevision)
      return { kind: "waiting", reason: "policy-changed" } as const;
    const plan = input.roleExecution ? yield* roleProfile(input) : undefined;
    if (
      plan &&
      ((!planning && !plan.active) ||
        !plan.actorId ||
        (plan.revision !== null && plan.revision !== policy.revision) ||
        (plan.profile !== null &&
          plan.boundProfile !== null &&
          plan.profile !== plan.boundProfile) ||
        (input.plannedOperationId !== undefined && plan.operationId !== input.plannedOperationId) ||
        input.driver !== "codex")
    )
      return { kind: "waiting", reason: "pinned-role-profile-unavailable" } as const;
    if (planning && !plan) return { kind: "waiting", reason: "no-role-plan" } as const;
    const required = plan?.profile ?? plan?.boundProfile;
    const candidates = [];
    for (const id of new Set(policy.orderedIds)) {
      if (policy.excludedIds.includes(id) || (required != null && id !== required)) continue;
      let account = yield* observe(id);
      if (plan && account.state === "UNKNOWN") account = yield* observe(id, true);
      if (
        account.state !== "VERIFIED" ||
        account.driver !== input.driver ||
        account.capabilities.start !== "SUPPORTED"
      )
        continue;
      const model = account.models.find((item) => item.slug === input.requested.model);
      if (model && optionsAreKnown(model, input.requested)) candidates.push(account);
    }
    const now = yield* Clock.currentTimeMillis;
    const available = candidates.filter(
      (account) =>
        !profileBusy(
          held,
          account.observation.providerInstanceId,
          account.driver,
          account.homeRef,
          plan ? writerKey(account) : undefined,
        ),
    );
    const select = (pool: typeof available) =>
      selectEligibleAccount(
        policy,
        { scope: input, expectedRevision: input.policyRevision, model: input.requested.model },
        pool.map(({ observation }) => observation),
        now,
      );
    const eligibility = select(available);
    if (eligibility.kind === "waiting") {
      if (available.length < candidates.length && select(candidates).kind === "eligible")
        return { kind: "waiting", reason: "profile-busy" } as const;
      return eligibility;
    }
    const account = available.find(
      (candidate) => candidate.observation.providerInstanceId === eligibility.accountId,
    );
    if (!account) return { kind: "waiting", reason: "provider-unavailable" } as const;
    return { kind: "selected", account, plan } as const;
  });

  const chooseGrant = Effect.fn("SlpAccountAuthority.chooseGrant")(function* (
    input: Parameters<typeof selectAccount>[0] & {
      readonly grantId: string;
      readonly expiresAt: number;
    },
    held: readonly HeldProfile[] = [],
  ) {
    const selected = yield* selectAccount(input, held);
    if (selected.kind !== "selected") return selected;
    const { account, plan } = selected;
    const effectiveId = account.observation.providerInstanceId;
    const expiresAt = Math.min(
      input.expiresAt,
      Date.parse(account.observedAt) + ACCOUNT_QUOTA_MAX_AGE_MS,
    );
    const grant: AccountUseGrant = {
      ...input,
      accountId: effectiveId,
      effective: { ...input.requested, instanceId: effectiveId },
      expiresAt,
      identityRef: account.identityRef,
      ...(plan && writerKey(account) ? { writerKey: writerKey(account)! } : {}),
      ...(account.homeRef === undefined ? {} : { homeRef: account.homeRef }),
    };
    return { kind: "selected", grant } as const;
  });

  const issue = Effect.fn("SlpAccountAuthority.issue")(function* (
    input: Parameters<typeof chooseGrant>[0],
  ) {
    const selected = yield* chooseGrant(input);
    if (selected.kind !== "selected") return selected;
    const { grant } = selected;
    if (yield* grants.issue(grant)) return { kind: "granted", grant } as const;
    const existing = yield* grants.current(input, input.grantId, input.policyRevision);
    if (
      existing &&
      existing.identityRef === grant.identityRef &&
      existing.homeRef === grant.homeRef &&
      existing.driver === grant.driver &&
      existing.expiresAt <= input.expiresAt &&
      sameSelection(existing.requested, grant.requested) &&
      sameSelection(existing.effective, grant.effective)
    )
      return { kind: "granted", grant: existing } as const;
    return { kind: "waiting", reason: "grant-not-current" } as const;
  });

  const accountReadiness = Effect.fn("SlpAccountAuthority.accountReadiness")(function* (
    grant: AccountUseGrant,
    selection: AccountLaunchSelection,
    refreshed?: Effect.Success<ReturnType<typeof observe>>,
  ) {
    if (grant.environmentId !== environmentId || !sameSelection(grant.effective, selection))
      return "revoked" as const;
    const policy = yield* grants.getPolicy(grant);
    if (
      !policy ||
      policy.revision !== grant.policyRevision ||
      !policy.orderedIds.includes(grant.accountId) ||
      policy.excludedIds.includes(grant.accountId) ||
      !policy.allowedModels.includes(selection.model)
    )
      return "revoked" as const;
    const account = refreshed ?? (yield* observe(grant.accountId));
    if (account.state !== "VERIFIED") return "waiting" as const;
    if (account.driver !== grant.driver || account.identityRef !== grant.identityRef)
      return "revoked" as const;
    if (grant.homeRef !== undefined && grant.homeRef !== account.homeRef) return "revoked" as const;
    if (grant.writerKey && grant.writerKey !== writerKey(account)) return "revoked" as const;
    if (account.capabilities.start !== "SUPPORTED") return "waiting" as const;
    const model = account.models.find((item) => item.slug === selection.model);
    if (!model || !optionsAreKnown(model, selection)) return "waiting" as const;
    return selectEligibleAccount(
      policy,
      {
        scope: grant,
        expectedRevision: grant.policyRevision,
        model: selection.model,
      },
      [account.observation],
      yield* Clock.currentTimeMillis,
    ).kind === "eligible"
      ? ("intact" as const)
      : ("waiting" as const);
  });

  const authorize = Effect.fn("SlpAccountAuthority.authorize")(
    function* (intent: SlpDispatchIntent) {
      if (intent.action === "stop") return "intact" as const;
      if (!intent.plan) return "revoked" as const;
      const grant = yield* grants.bindingGrant({
        ...intent.plan,
        projectId: intent.projectId,
        missionId: intent.missionId,
        generation: intent.generation,
        bindingId: intent.bindingId,
      });
      if (!grant) return "revoked" as const;
      const model = intent.input?.model;
      const launch = intent.input?.launch;
      const runtimeMode =
        intent.action === "start" ? launch?.runtimeMode : grant.effective.runtimeMode;
      const interactionMode =
        intent.action === "start" ? launch?.interactionMode : grant.effective.interactionMode;
      if (
        runtimeMode === undefined ||
        interactionMode === undefined ||
        (!model && intent.action === "start")
      )
        return "revoked" as const;
      const selection = { ...(model ?? grant.effective), runtimeMode, interactionMode };
      return yield* accountReadiness(grant, selection);
    },
    Effect.orElseSucceed(() => "unknown" as const),
  );

  const authorizeSend = Effect.fn("SlpAccountAuthority.authorizeSend")(
    function* (permit: SlpSendPermit, selection?: AccountLaunchSelection) {
      if (!selection) return false;
      const grant = yield* grants.bindingGrant({
        ...permit,
        generation: permit.expectedGeneration,
      });
      return grant !== undefined && (yield* accountReadiness(grant, selection)) === "intact";
    },
    Effect.orElseSucceed(() => false),
  );

  const management = (
    reservations: SlpResourceReservations["Service"],
    gate: SlpNativeSendGate["Service"],
  ) => {
    interface ResourceOffer {
      readonly offer: Omit<Parameters<typeof reservations.reserve>[0], "scope">;
      readonly authority: Omit<
        Parameters<typeof reservations.reserve>[1],
        "principal" | "accountGrant"
      >;
      readonly host: Parameters<typeof reservations.reserve>[2];
    }

    const scopeDenied = { state: "BLOCKED", reason: "SCOPE_DENIED" } as const;
    const busy = { state: "QUEUED", reason: "RESOURCE_UNAVAILABLE" } as const;
    const reserveWithGrant = (grant: AccountUseGrant, { offer, authority, host }: ResourceOffer) =>
      reservations.reserve(
        {
          ...offer,
          scope: grant,
          request: {
            ...offer.request,
            requirements: {
              ...offer.request.requirements,
              resourceKeys: [
                ...offer.request.requirements.resourceKeys.filter(
                  (key) =>
                    !key.startsWith("provider-profile:") &&
                    !key.startsWith("provider-home:") &&
                    !key.startsWith("provider-writer:"),
                ),
                `provider-profile:${grant.accountId}`,
                ...(grant.writerKey ? [grant.writerKey] : []),
                ...(grant.homeRef ? [`provider-home:${grant.homeRef}`] : []),
              ],
            },
            accountGrantRef: {
              accountId: grant.identityRef,
              grantId: grant.grantId,
              policyRevision: grant.policyRevision,
              permissionGeneration: grant.generation,
            },
          },
        },
        { ...authority, principal: grant.principal },
        host,
      );

    return {
      withPolicy,
      observe,
      issue,
      getPolicy: grants.getPolicy,
      roleProfile,
      selectProfile: Effect.fn("SlpAccountAuthority.selectProfile")(function* (
        scope: AccountUseScope,
        requested: AccountLaunchSelection,
      ) {
        const policy = yield* grants.getPolicy(scope);
        if (!policy) return undefined;
        const selection = yield* selectAccount(
          {
            ...scope,
            requested,
            driver: "codex",
            roleExecution: true,
            policyRevision: policy.revision,
          },
          [],
          true,
        );
        return selection.kind === "selected"
          ? selection.account.observation.providerInstanceId
          : undefined;
      }),
      renewBoundLeases: Effect.fn("SlpAccountAuthority.renewBoundLeases")(function* () {
        const due = yield* reservations.dueRenewals();
        const refreshed = new Map<string, Effect.Success<ReturnType<typeof observe>>>();
        for (const permit of due) {
          const grant = yield* grants.bindingGrant(permit);
          if (!grant) continue;
          const account = refreshed.get(grant.accountId) ?? (yield* observe(grant.accountId, true));
          refreshed.set(grant.accountId, account);
          if (account.state !== "VERIFIED") continue;
          yield* gate.withMission(
            permit.projectId,
            permit.missionId,
            withPolicy(
              permit,
              sql
                .withTransaction(
                  Effect.gen(function* () {
                    const current = yield* grants.bindingGrant(permit);
                    if (
                      !current ||
                      !(yield* reservations.canDispatch(permit)) ||
                      (yield* accountReadiness(current, current.effective, account)) !== "intact"
                    )
                      return;
                    const until = Date.parse(account.observedAt) + ACCOUNT_QUOTA_MAX_AGE_MS;
                    if (until > current.expiresAt && !(yield* grants.extend(current, until)))
                      return;
                    if (!(yield* reservations.renewBound(permit)))
                      return yield* Effect.fail("renewal-raced" as const);
                  }),
                )
                .pipe(
                  Effect.catchIf(
                    (e) => e === "renewal-raced",
                    () => Effect.void,
                  ),
                ),
            ),
          );
        }
      }),
      policyModels: Effect.fn("SlpAccountAuthority.policyModels")(function* (id: string) {
        if (!isProviderInstanceId(id)) return undefined;
        const instance = yield* registry.getInstance(id);
        if (!instance?.enabled || (instance.driverKind !== "codex" && instance.driverKind !== "pi"))
          return undefined;
        const snapshot = yield* instance.snapshot.getSnapshot;
        if (
          snapshot.instanceId !== id ||
          snapshot.driver !== instance.driverKind ||
          !snapshot.enabled ||
          !snapshot.installed ||
          snapshot.status !== "ready" ||
          snapshot.auth.status !== "authenticated" ||
          snapshot.availability === "unavailable" ||
          snapshot.modelsIncomplete ||
          snapshot.modelsRetained
        )
          return undefined;
        return snapshot.models.map((model) => model.slug);
      }),
      getNativeDriver: (instanceId: ProviderInstanceId) =>
        registry.getInstance(instanceId).pipe(
          Effect.map((instance) => {
            const driver = instance?.driverKind;
            return driver === "codex" || driver === "pi" ? driver : undefined;
          }),
        ),
      reserve: (
        input: AccountUseScope & {
          readonly grantId: string;
          readonly policyRevision: number;
        } & ResourceOffer,
      ) =>
        withPolicy(
          input,
          Effect.gen(function* () {
            const grant = yield* grants.current(input, input.grantId, input.policyRevision);
            if (!grant || (yield* accountReadiness(grant, grant.effective)) !== "intact")
              return scopeDenied;
            return yield* reserveWithGrant(grant, input);
          }),
        ),
      issueAndReserveImmediately: ({
        offer,
        authority,
        host,
        ...input
      }: Parameters<typeof chooseGrant>[0] & ResourceOffer) =>
        withPolicy(
          input,
          Effect.gen(function* () {
            if (offer.request.phase === rolePreparationPhase && !input.roleExecution)
              return scopeDenied;
            const selected = yield* chooseGrant(
              input,
              yield* reservations.heldProfiles(host.hostId),
            );
            if (selected.kind !== "selected")
              return selected.reason === "profile-busy" ? busy : scopeDenied;
            const { grant } = selected;
            const immediateOffer = {
              ...offer,
              immediateOnly: true,
              request: {
                ...offer.request,
                deadline: Math.min(offer.request.deadline, grant.expiresAt),
              },
            };
            // Keep the account grant only when the same transaction reserves its lease.
            return yield* sql
              .withTransaction(
                Effect.gen(function* () {
                  const held = yield* reservations.heldProfiles(host.hostId);
                  if (
                    profileBusy(held, grant.accountId, grant.driver, grant.homeRef, grant.writerKey)
                  )
                    return busy;
                  if (!(yield* grants.issue(grant))) return scopeDenied;
                  const decision = yield* reserveWithGrant(grant, {
                    offer: immediateOffer,
                    authority,
                    host,
                  });
                  if (decision.state === "RESERVED") return decision;
                  return yield* Effect.fail({
                    _tag: "ImmediateAccountAdmissionRefused",
                    decision,
                  } as const);
                }),
              )
              .pipe(
                Effect.catchTag("ImmediateAccountAdmissionRefused", ({ decision }) =>
                  Effect.succeed(decision),
                ),
              );
          }),
        ),
      abandonAssignmentPreparation: (
        scope: Parameters<typeof reservations.abandonAssignmentPreparation>[0],
        lease: Parameters<typeof reservations.abandonAssignmentPreparation>[1],
      ) =>
        withPolicy(
          scope,
          sql.withTransaction(
            Effect.gen(function* () {
              const abandoned = yield* reservations.abandonAssignmentPreparation(scope, lease);
              const ref = lease.request.accountGrantRef;
              if (abandoned && ref !== undefined) {
                yield* grants.revoke(
                  { ...scope, principal: lease.principal },
                  ref.grantId,
                  ref.policyRevision,
                );
              }
              return abandoned;
            }),
          ),
        ),
      setPolicy: (policy: AccountPoolPolicy, expectedRevision: number | null) =>
        withPolicy(
          policy.scope,
          sql.withTransaction(
            Effect.gen(function* () {
              if (
                policy.scope.environmentId !== environmentId ||
                !(yield* grants.setPolicy(policy, expectedRevision))
              )
                return false;
              if (expectedRevision !== null) {
                const ids = yield* grants.policyGrantIds(policy.scope, expectedRevision);
                yield* reservations.fenceAccountAuthorityInTransaction(policy.scope, ids);
              }
              return true;
            }),
          ),
        ),
      revoke: (scope: AccountUseScope, grantId: string, policyRevision: number) =>
        gate.withMission(
          scope.projectId,
          scope.missionId,
          withPolicy(
            scope,
            sql.withTransaction(
              Effect.gen(function* () {
                if (
                  scope.environmentId !== environmentId ||
                  !(yield* grants.revoke(scope, grantId, policyRevision))
                )
                  return false;
                yield* reservations.fenceAccountAuthorityInTransaction(scope, [grantId]);
                return true;
              }),
            ),
          ),
        ),
    };
  };

  return {
    authorize,
    authorizeSend,
    withPolicy,
    reservationGrant: grants.reservationGrant,
    management,
  };
});

export class SlpAccountAuthority extends Context.Service<
  SlpAccountAuthority,
  ReturnType<Effect.Success<ReturnType<typeof makeSlpAccountAuthority>>["management"]>
>()("t3/slp/integrations/accounts/SlpAccountAuthority") {}
