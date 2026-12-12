// @effect-diagnostics-next-line nodeBuiltinImport:off -- a namespace-separated opaque principal ID.
import { createHash } from "node:crypto";

import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthProvidersManageScope,
  SlpPolicyTarget,
  SlpPolicyUpdate,
  type SlpPolicyReadback,
  decodeSlpCommand,
  decodeSlpPrepareAssignmentInput,
  SlpCommandError,
  SlpId,
  type SlpEvidencePublication,
  type SlpMissionReadTarget,
  type SlpRole,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import type { AuthenticatedSession } from "../auth/EnvironmentAuth.ts";
import type { SlpAccountAuthority } from "./integrations/accounts/SlpAccountAuthority.ts";
import type { SlpCommandUow } from "./persistence/SlpCommandUow.ts";

const decodePolicyTarget = Schema.decodeUnknownSync(SlpPolicyTarget, { onExcessProperty: "error" });
const decodePolicyUpdate = Schema.decodeUnknownSync(SlpPolicyUpdate, { onExcessProperty: "error" });

const decodeEnrollment = Schema.decodeUnknownSync(
  Schema.fromJsonString(
    Schema.Array(
      Schema.Struct({
        projectId: SlpId,
        principalId: Schema.String.check(Schema.isPattern(/^slp:principal:[0-9a-f]{64}$/)),
      }),
    ),
  ),
  { onExcessProperty: "error" },
);

export function parseSlpProjectEnrollment(config: string | undefined): ReadonlySet<string> {
  return new Set(
    config === undefined
      ? []
      : decodeEnrollment(config).map(({ projectId, principalId }) =>
          JSON.stringify([projectId, principalId]),
        ),
  );
}

export function slpPrincipalId(session: AuthenticatedSession, environmentId?: string): string {
  const identity =
    session.method === "dpop-access-token" && session.proofKeyThumbprint
      ? ["proof-key", session.proofKeyThumbprint]
      : session.method === "bearer-access-token" && session.verifiedDesktopBootstrap &&
          session.subject === "desktop-bootstrap" && environmentId
        ? ["desktop-bootstrap", environmentId]
        : ["session", session.sessionId];
  return "slp:principal:" + createHash("sha256").update(JSON.stringify(identity)).digest("hex");
}

export function makeSlpAuthenticatedHandler(
  session: AuthenticatedSession,
  uow: Pick<
    SlpCommandUow["Service"],
    "commit" | "prepareAssignment" | "readMission" | "publishEvidence"
  >,
  isLocalProject: (projectId: string) => Effect.Effect<boolean, SlpCommandError>,
  projectLeads: ReadonlySet<string>,
  proofControllers: ReadonlySet<string>,
  environmentId?: string,
  accounts?: Pick<SlpAccountAuthority["Service"], "getPolicy" | "setPolicy" | "policyModels">,
) {
  const principalId = slpPrincipalId(session, environmentId);
  const enrollmentKey = (projectId: string) => JSON.stringify([projectId, principalId]);
  const isEnrolled = (projectId: string) => projectLeads.has(enrollmentKey(projectId));
  const deny = (code: SlpCommandError["code"]) => new SlpCommandError({ code });
  const actor = (projectId: string, role: SlpRole) => ({
    projectId,
    principalId,
    stableOperationOwnerId: principalId,
    role,
    requireActiveProject: true as const,
  });

  const commit = Effect.fn("SlpAuthenticatedHandler.commit")(function* (input: unknown) {
    if (!session.scopes.includes(AuthOrchestrationOperateScope)) return yield* deny("SCOPE_DENIED");
    const command = yield* Effect.try({
      try: () => decodeSlpCommand(input),
      catch: () => deny("VALIDATION_ERROR"),
    });
    const { projectId } = command.target;
    if (!(yield* isLocalProject(projectId))) return yield* deny("SCOPE_DENIED");
    if (command.action === "slp.task.handback")
      return yield* uow.commit(command, actor(projectId, "Engineer"));
    if (command.action === "slp.review.record")
      return yield* uow.commit(command, actor(projectId, "Reviewer"));
    if (!isEnrolled(projectId)) return yield* deny("SCOPE_DENIED");
    return yield* uow.commit(command, actor(projectId, "Lead"));
  });

  const readIdentity = Effect.fn("SlpAuthenticatedHandler.readIdentity")(function* ({
    projectId,
  }: {
    readonly projectId: string;
  }) {
    if (
      !session.scopes.includes(AuthOrchestrationReadScope) ||
      !(yield* isLocalProject(projectId))
    ) {
      return yield* deny("SCOPE_DENIED");
    }
    return { projectId, principalId, isEnrolled: isEnrolled(projectId) };
  });

  const prepareAssignment = Effect.fn("SlpAuthenticatedHandler.prepareAssignment")(function* (
    input: unknown,
  ) {
    if (!session.scopes.includes(AuthOrchestrationOperateScope)) return yield* deny("SCOPE_DENIED");
    const preparation = yield* Effect.try({
      try: () => decodeSlpPrepareAssignmentInput(input),
      catch: () => deny("VALIDATION_ERROR"),
    });
    const { projectId } = preparation.target;
    if (!isEnrolled(projectId) || !(yield* isLocalProject(projectId))) {
      return yield* deny("SCOPE_DENIED");
    }
    return yield* uow.prepareAssignment(preparation, actor(projectId, "Lead"));
  });

  const readMission = Effect.fn("SlpAuthenticatedHandler.readMission")(function* (
    target: SlpMissionReadTarget,
  ) {
    const identity = yield* readIdentity(target);
    // The owner read is allowed only after enrollment. The store separately checks participant history.
    return yield* uow.readMission(
      target,
      actor(target.projectId, identity.isEnrolled ? "Lead" : "Engineer"),
    );
  });

  const publishEvidence = Effect.fn("SlpAuthenticatedHandler.publishEvidence")(function* (
    input: SlpEvidencePublication,
  ) {
    const { projectId } = input;
    if (
      !session.scopes.includes(AuthOrchestrationOperateScope) ||
      !proofControllers.has(enrollmentKey(projectId)) ||
      isEnrolled(projectId) ||
      !(yield* isLocalProject(projectId))
    )
      return yield* deny("SCOPE_DENIED");
    return yield* uow.publishEvidence(input, actor(projectId, "TestController"));
  });

  const policyAccess = Effect.fn("SlpAuthenticatedHandler.policyAccess")(function* (projectId: string) {
    if (
      !session.scopes.includes(AuthProvidersManageScope) ||
      !session.scopes.includes(AuthOrchestrationOperateScope) ||
      !isEnrolled(projectId) || !(yield* isLocalProject(projectId))
    ) return yield* deny("SCOPE_DENIED");
    if (!accounts || !environmentId) return yield* deny("RESOURCE_UNAVAILABLE");
    return { accounts, scope: { projectId, environmentId } };
  });

  const readAccountPolicy = Effect.fn("SlpAuthenticatedHandler.readAccountPolicy")(function* (raw: unknown) {
    const { projectId } = yield* Effect.try({
      try: () => decodePolicyTarget(raw),
      catch: () => deny("VALIDATION_ERROR"),
    });
    const access = yield* policyAccess(projectId);
    const stored = yield* access.accounts.getPolicy(access.scope).pipe(
      Effect.mapError(() => deny("STORE_ERROR")),
    );
    if (stored && (stored.scope.projectId !== projectId || stored.scope.environmentId !== access.scope.environmentId))
      return yield* deny("STORE_ERROR");
    const policy = stored ? {
      revision: stored.revision, orderedIds: stored.orderedIds, excludedIds: stored.excludedIds,
      allowedModels: stored.allowedModels, maxConcurrent: stored.maxConcurrent,
    } : null;
    return { ...access.scope, principalId, policy } satisfies SlpPolicyReadback;
  });

  const setAccountPolicy = Effect.fn("SlpAuthenticatedHandler.setAccountPolicy")(function* (raw: unknown) {
    const input = yield* Effect.try({
      try: () => decodePolicyUpdate(raw),
      catch: () => deny("VALIDATION_ERROR"),
    });
    const { projectId, expectedPrincipalId, expectedRevision, ...fields } = input;
    const access = yield* policyAccess(projectId);
    if (expectedPrincipalId !== principalId) return yield* deny("SCOPE_DENIED");
    const { orderedIds, excludedIds, allowedModels } = fields;
    const revision = (expectedRevision ?? 0) + 1;
    if (
      !Number.isSafeInteger(revision) || !orderedIds.length || !allowedModels.length ||
      [orderedIds, excludedIds, allowedModels].some((ids) => new Set(ids).size !== ids.length) ||
      excludedIds.some((id) => !orderedIds.includes(id))
    ) return yield* deny("VALIDATION_ERROR");
    const current = yield* readAccountPolicy({ projectId });
    if ((current.policy?.revision ?? null) !== expectedRevision) return yield* deny("VERSION_CONFLICT");
    const models = new Set<string>();
    for (const id of orderedIds) {
      const available = yield* access.accounts.policyModels(id);
      if (!available) {
        if (excludedIds.includes(id) && current.policy?.orderedIds.includes(id)) continue;
        return yield* deny("RESOURCE_UNAVAILABLE");
      }
      for (const model of available) models.add(model);
    }
    // Excluding the entire pool must remain possible when every provider is offline.
    if (allowedModels.some((model) => !models.has(model) &&
      !(excludedIds.length === orderedIds.length && current.policy?.allowedModels.includes(model))))
      return yield* deny("VALIDATION_ERROR");
    if (!(yield* isLocalProject(projectId))) return yield* deny("SCOPE_DENIED");
    const policy = { ...fields, revision };
    const saved = yield* access.accounts.setPolicy({ ...policy, scope: access.scope }, expectedRevision)
      .pipe(Effect.mapError(() => deny("STORE_ERROR")));
    if (!saved) return yield* deny("VERSION_CONFLICT");
    return { ...access.scope, principalId, policy } satisfies SlpPolicyReadback;
  });

  return { commit, prepareAssignment, publishEvidence, readIdentity, readMission, readAccountPolicy, setAccountPolicy };
}
