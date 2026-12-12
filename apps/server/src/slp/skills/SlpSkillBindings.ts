import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import { Digest, digest, Id } from "../memory/MemoryTypes.ts";
import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";
import type { SkillScope, SkillSource } from "./SlpSkillRegistry.ts";

type Actor = SlpAuthenticatedContext;

interface AliasTarget {
  readonly operationKey: string;
  readonly alias: string;
  readonly environmentId: string;
  readonly expectedRevision: number;
  readonly expectedParentDigest: string | null;
}

export type SkillAliasUpdate = AliasTarget & (
  | { readonly kind: "seed"; readonly packageDigest: string }
  | { readonly kind: "promote"; readonly proposalId: string; readonly evaluationId: string }
  | { readonly kind: "rollback"; readonly targetRevision: number }
);

export interface VerifiedSkillPromotion {
  readonly verdict: "PASS";
  readonly scope: SkillScope;
  readonly alias: string;
  readonly parentRevision: number;
  readonly parentDigest: string;
  readonly packageDigest: string;
  readonly proposalId: string;
  readonly evaluationId: string;
  readonly planDigest: string;
  readonly evidenceDigest: string;
  readonly sourceUseDigest: string;
}

export interface SkillBindingRequest {
  readonly bindingId: string;
  readonly threadId: string;
  readonly generation: number;
  readonly alias: string;
}

interface RuntimeBinding {
  readonly bindingId: string;
  readonly projectId: string;
  readonly missionId: string;
  readonly assignmentId: string;
  readonly environmentId: string;
  readonly threadId: string;
  readonly generation: number;
  readonly grantRevision: number;
  readonly engineerId: string;
}

interface PackageProof {
  readonly actor: Actor;
  readonly scope: SkillScope;
  readonly packageDigest: string;
  readonly manifestDigest: string;
  readonly source: SkillSource;
}

export interface SkillBindingsAuthority {
  readonly authorizeAlias: (input: {
    readonly actor: Actor;
    readonly environmentId: string;
    readonly alias: string;
    readonly action: SkillAliasUpdate["kind"] | "readReceipt";
  }) => Effect.Effect<string | undefined>;
  readonly authorizeBinding: (input: {
    readonly actor: Actor;
    readonly binding: RuntimeBinding;
    readonly alias: string;
  }) => Effect.Effect<string | undefined>;
  readonly readPackage: (input: PackageProof) => Effect.Effect<boolean>;
  readonly authorizeBaseline: (input: PackageProof & { readonly alias: string }) => Effect.Effect<boolean>;
  readonly verifyPromotion: (input: {
    readonly actor: Actor;
    readonly scope: SkillScope;
    readonly alias: string;
    readonly proposalId: string;
    readonly evaluationId: string;
  }) => Effect.Effect<VerifiedSkillPromotion | undefined>;
  readonly authorizePromotion: (input: {
    readonly actor: Actor;
    readonly proof: VerifiedSkillPromotion;
  }) => Effect.Effect<boolean>;
  readonly sourceUseDigest: (input: PackageProof) => Effect.Effect<string | undefined>;
}

export class SkillBindingsError extends Schema.TaggedError<SkillBindingsError>()("SkillBindingsError", {
  code: Schema.Literals([
    "VALIDATION_ERROR",
    "SCOPE_DENIED",
    "CAS_CONFLICT",
    "OPERATION_CONFLICT",
    "PACKAGE_UNAVAILABLE",
    "SOURCE_UNAVAILABLE",
    "EVIDENCE_DENIED",
    "PIN_REQUIRED",
    "STORE_ERROR",
  ]),
}) {}

interface AliasRevision {
  readonly alias: string;
  readonly revision: number;
  readonly packageDigest: string;
  readonly manifestDigest: string;
  readonly sourceUseDigest: string;
  readonly parentDigest: string | null;
  readonly kind: SkillAliasUpdate["kind"];
  readonly proposalId: string | null;
  readonly evaluationId: string | null;
  readonly planDigest: string | null;
  readonly evidenceDigest: string | null;
  readonly rollbackRevision: number | null;
  readonly createdAt: number;
}

export interface SkillAliasReceipt extends AliasRevision {
  readonly scope: SkillScope;
  readonly operationKey: string;
}

export interface SkillBindingPin extends SkillBindingRequest {
  readonly scope: SkillScope;
  readonly revision: number;
  readonly packageDigest: string;
  readonly manifestDigest: string;
  readonly sourceUseDigest: string;
  readonly resolvedAt: number;
}

interface PinRow {
  readonly generation: number;
  readonly scopeKey: string;
  readonly alias: string;
  readonly revision: number;
  readonly resolvedAt: number;
}

const fail = (code: SkillBindingsError["code"]) => new SkillBindingsError({ code });
const isSkillBindingsError = Schema.is(SkillBindingsError);
const storeError = Effect.mapError((error: unknown) =>
  isSkillBindingsError(error) ? error : fail("STORE_ERROR"),
);
const isId = Schema.is(Id);
const isDigest = Schema.is(Digest);
const isAlias = (value: string) => /^[a-z0-9]+(?:-[a-z0-9]+)*$/u.test(value) && value.length <= 64;
const isScopeKey = (value: unknown): value is string =>
  typeof value === "string" && value.length > 0 && value.length <= 256 && value.trim() === value;
const scopeKey = ({ projectId, environmentId, principal }: SkillScope) =>
  digest(JSON.stringify([projectId, environmentId, principal])).slice("sha256:".length);

function requestDigest(input: SkillAliasUpdate) {
  const target = [input.kind, input.environmentId, input.alias, input.expectedRevision, input.expectedParentDigest];
  switch (input.kind) {
    case "seed": return digest(JSON.stringify([...target, input.packageDigest]));
    case "promote": return digest(JSON.stringify([...target, input.proposalId, input.evaluationId]));
    case "rollback": return digest(JSON.stringify([...target, input.targetRevision]));
  }
}

function validUpdate(input: SkillAliasUpdate) {
  if (!isScopeKey(input.environmentId) || !isId(input.operationKey) || !isAlias(input.alias) ||
    !Number.isSafeInteger(input.expectedRevision) || input.expectedRevision < 0 ||
    input.expectedRevision >= Number.MAX_SAFE_INTEGER) return false;
  if (input.kind === "seed") {
    return input.expectedRevision === 0 && input.expectedParentDigest === null && isDigest(input.packageDigest);
  }
  if (input.expectedRevision === 0 || !isDigest(input.expectedParentDigest)) return false;
  if (input.kind === "promote") return isId(input.proposalId) && isId(input.evaluationId);
  return input.kind === "rollback" && Number.isSafeInteger(input.targetRevision) &&
    input.targetRevision > 0 && input.targetRevision < input.expectedRevision;
}

export function makeSlpSkillBindings(sql: SqlClient, authority: SkillBindingsAuthority) {
  const readRevision = Effect.fn("SlpSkillBindings.readRevision")(function* (
    key: string,
    alias: string,
    revision: number | null = null,
  ) {
    const [row] = yield* sql<AliasRevision>`
      SELECT alias, revision, package_digest AS packageDigest, manifest_digest AS manifestDigest,
        source_use_digest AS sourceUseDigest, parent_digest AS parentDigest, kind,
        proposal_id AS proposalId, evaluation_id AS evaluationId, plan_digest AS planDigest,
        evidence_digest AS evidenceDigest, rollback_revision AS rollbackRevision, created_at AS createdAt
      FROM slp_skill_alias_revisions
      WHERE scope_key = ${key} AND alias = ${alias} AND (${revision} IS NULL OR revision = ${revision})
      ORDER BY revision DESC LIMIT 1
    `;
    return row;
  });

  const readPackage = Effect.fn("SlpSkillBindings.readPackage")(function* (
    actor: Actor,
    scope: SkillScope,
    packageDigest: string,
    manifestDigest?: string,
  ) {
    const [row] = yield* sql<{
      readonly manifestDigest: string; readonly ref: string; readonly commit: string; readonly license: string;
    }>`
      SELECT manifest_digest AS manifestDigest, source_ref AS ref, source_commit AS "commit", license_ref AS license
      FROM slp_skill_packages WHERE scope_key = ${scopeKey(scope)} AND package_digest = ${packageDigest}
        AND project_id = ${scope.projectId} AND environment_id = ${scope.environmentId} AND principal = ${scope.principal}
    `;
    if (!row || !isDigest(row.manifestDigest) || (manifestDigest !== undefined && manifestDigest !== row.manifestDigest)) {
      return yield* fail("PACKAGE_UNAVAILABLE");
    }
    const { manifestDigest: storedManifest, ...source } = row;
    const proof: PackageProof = { actor, scope, packageDigest, manifestDigest: storedManifest, source };
    if (!(yield* authority.readPackage(proof))) return yield* fail("PACKAGE_UNAVAILABLE");
    return proof;
  });

  const requireLiveSource = Effect.fn("SlpSkillBindings.requireLiveSource")(function* (
    proof: PackageProof,
    expected?: string,
  ) {
    const current = yield* authority.sourceUseDigest(proof);
    if (!isDigest(current) || (expected !== undefined && current !== expected)) {
      return yield* fail("SOURCE_UNAVAILABLE");
    }
    return current;
  });

  const updateAlias = Effect.fn("SlpSkillBindings.updateAlias")(function* (actor: Actor, request: SkillAliasUpdate) {
    if (!isScopeKey(actor.projectId) || !isScopeKey(actor.principalId) || !isScopeKey(actor.stableOperationOwnerId)) {
      return yield* fail("SCOPE_DENIED");
    }
    const input = { ...request };
    if (!validUpdate(input)) return yield* fail("VALIDATION_ERROR");
    const { alias, environmentId, operationKey } = input;
    const projectId = actor.projectId;
    const stableOwnerId = actor.stableOperationOwnerId;
    const hash = requestDigest(input);
    const authorize = (action: SkillAliasUpdate["kind"] | "readReceipt") =>
      authority.authorizeAlias({ actor, environmentId, alias, action });

    return yield* sql.withTransaction(Effect.gen(function* () {
      const [prior] = yield* sql<{
        readonly requestDigest: string; readonly environmentId: string; readonly scopeKey: string; readonly alias: string; readonly revision: number;
      }>`
        SELECT request_digest AS requestDigest, environment_id AS environmentId, scope_key AS scopeKey, alias, revision
        FROM slp_skill_alias_operations WHERE project_id = ${projectId}
          AND stable_owner_id = ${stableOwnerId} AND operation_key = ${operationKey}
      `;
      if (prior) {
        const principal = yield* authority.authorizeAlias({ actor, environmentId: prior.environmentId, alias: prior.alias, action: "readReceipt" });
        if (!isScopeKey(principal)) return yield* fail("SCOPE_DENIED");
        const scope = { projectId, environmentId: prior.environmentId, principal };
        if (scopeKey(scope) !== prior.scopeKey) return yield* fail("SCOPE_DENIED");
        if (prior.requestDigest !== hash) return yield* fail("OPERATION_CONFLICT");
        const persisted = yield* readRevision(prior.scopeKey, prior.alias, prior.revision);
        if (!persisted) return yield* fail("STORE_ERROR");
        return { ...persisted, scope, operationKey } satisfies SkillAliasReceipt;
      }

      const principal = yield* authorize(input.kind);
      if (!isScopeKey(principal)) return yield* fail("SCOPE_DENIED");
      const scope = { projectId, environmentId, principal };
      const key = scopeKey(scope);
      const parent = yield* readRevision(key, alias);
      if ((parent?.revision ?? 0) !== input.expectedRevision || (parent?.packageDigest ?? null) !== input.expectedParentDigest) {
        return yield* fail("CAS_CONFLICT");
      }

      let promotion: VerifiedSkillPromotion | undefined;
      let rollback: AliasRevision | undefined;
      let packageDigest: string;
      switch (input.kind) {
        case "seed":
          packageDigest = input.packageDigest;
          break;
        case "promote":
          promotion = yield* authority.verifyPromotion({ actor, scope, alias, proposalId: input.proposalId, evaluationId: input.evaluationId });
          if (!promotion || promotion.verdict !== "PASS" || scopeKey(promotion.scope) !== key ||
            promotion.alias !== alias || promotion.parentRevision !== parent?.revision || promotion.parentDigest !== parent.packageDigest ||
            promotion.proposalId !== input.proposalId || promotion.evaluationId !== input.evaluationId ||
            promotion.packageDigest === promotion.parentDigest || !isDigest(promotion.packageDigest) || !isDigest(promotion.planDigest) ||
            !isDigest(promotion.evidenceDigest) || !isDigest(promotion.sourceUseDigest)) return yield* fail("EVIDENCE_DENIED");
          packageDigest = promotion.packageDigest;
          break;
        case "rollback":
          rollback = yield* readRevision(key, alias, input.targetRevision);
          if (!rollback) return yield* fail("CAS_CONFLICT");
          packageDigest = rollback.packageDigest;
          break;
      }

      const proof = yield* readPackage(actor, scope, packageDigest, rollback?.manifestDigest);
      const createdAt = yield* Clock.currentTimeMillis;
      if ((yield* authorize(input.kind)) !== principal) return yield* fail("SCOPE_DENIED");
      if (input.kind === "seed" && !(yield* authority.authorizeBaseline({ ...proof, alias }))) {
        return yield* fail("EVIDENCE_DENIED");
      }
      if (promotion && !(yield* authority.authorizePromotion({ actor, proof: promotion }))) return yield* fail("EVIDENCE_DENIED");
      const sourceUseDigest = yield* requireLiveSource(proof, rollback?.sourceUseDigest ?? promotion?.sourceUseDigest);
      const row: AliasRevision = {
        alias,
        revision: input.expectedRevision + 1,
        packageDigest,
        manifestDigest: proof.manifestDigest,
        sourceUseDigest,
        parentDigest: input.expectedParentDigest,
        kind: input.kind,
        proposalId: promotion?.proposalId ?? null,
        evaluationId: promotion?.evaluationId ?? null,
        planDigest: promotion?.planDigest ?? null,
        evidenceDigest: promotion?.evidenceDigest ?? null,
        rollbackRevision: rollback?.revision ?? null,
        createdAt,
      };
      yield* sql`
        INSERT INTO slp_skill_alias_revisions (
          scope_key, alias, revision, package_digest, manifest_digest, source_use_digest,
          parent_digest, kind, proposal_id, evaluation_id, plan_digest, evidence_digest, rollback_revision, created_at
        ) VALUES (
          ${key}, ${alias}, ${row.revision}, ${row.packageDigest}, ${row.manifestDigest}, ${row.sourceUseDigest},
          ${row.parentDigest}, ${row.kind}, ${row.proposalId}, ${row.evaluationId}, ${row.planDigest},
          ${row.evidenceDigest}, ${row.rollbackRevision}, ${row.createdAt}
        )
      `;
      yield* sql`
        INSERT INTO slp_skill_alias_operations (
          project_id, environment_id, stable_owner_id, operation_key, request_digest, scope_key, alias, revision
        ) VALUES (${projectId}, ${environmentId}, ${stableOwnerId}, ${operationKey}, ${hash}, ${key}, ${alias}, ${row.revision})
      `;
      return { ...row, scope, operationKey } satisfies SkillAliasReceipt;
    }));
  }, storeError);

  const requireActiveBinding = Effect.fn("SlpSkillBindings.requireActiveBinding")(function* (
    actor: Actor,
    input: SkillBindingRequest,
  ) {
    const [binding] = yield* sql<RuntimeBinding>`
      SELECT b.binding_id AS bindingId, b.project_id AS projectId, b.mission_id AS missionId,
        b.assignment_id AS assignmentId, b.environment_id AS environmentId, b.thread_id AS threadId,
        b.generation, b.grant_revision AS grantRevision, a.engineer_id AS engineerId
      FROM slp_runtime_bindings b
      JOIN slp_missions m ON m.project_id = b.project_id AND m.mission_id = b.mission_id AND m.generation = b.generation
      JOIN slp_assignments a ON a.assignment_id = b.assignment_id AND a.project_id = b.project_id
        AND a.mission_id = b.mission_id AND a.generation = b.generation
      JOIN slp_tasks t ON t.project_id = b.project_id AND t.mission_id = b.mission_id AND t.task_id = a.task_id
        AND t.current_attempt_id = a.attempt_id
      WHERE b.binding_id = ${input.bindingId} AND b.project_id = ${actor.projectId}
        AND b.thread_id = ${input.threadId} AND b.generation = ${input.generation}
        AND b.revoked = 0 AND a.active = 1 AND m.status = 'RUNNING'
    `;
    if (!binding) return yield* fail("SCOPE_DENIED");
    const principal = yield* authority.authorizeBinding({ actor, binding, alias: input.alias });
    if (!isScopeKey(principal)) return yield* fail("SCOPE_DENIED");
    return { projectId: binding.projectId, environmentId: binding.environmentId, principal } satisfies SkillScope;
  });

  const resolvePin = Effect.fn("SlpSkillBindings.resolvePin")(function* (
    actor: Actor,
    request: SkillBindingRequest,
    create: boolean,
  ) {
    const input = { ...request };
    if (!isScopeKey(actor.projectId) || !isScopeKey(actor.principalId)) return yield* fail("SCOPE_DENIED");
    if (!isScopeKey(input.bindingId) || !isScopeKey(input.threadId) || !isAlias(input.alias) ||
      !Number.isSafeInteger(input.generation) || input.generation < 1) return yield* fail("VALIDATION_ERROR");
    return yield* sql.withTransaction(Effect.gen(function* () {
      const scope = yield* requireActiveBinding(actor, input);
      const key = scopeKey(scope);
      const [pin] = yield* sql<PinRow>`
        SELECT generation, scope_key AS scopeKey, alias, revision, resolved_at AS resolvedAt
        FROM slp_skill_binding_pins WHERE binding_id = ${input.bindingId}
      `;
      if (pin && (pin.generation !== input.generation || pin.scopeKey !== key || pin.alias !== input.alias)) {
        return yield* fail("SCOPE_DENIED");
      }
      if (!pin && !create) return yield* fail("PIN_REQUIRED");
      const revision = yield* readRevision(key, input.alias, pin?.revision);
      if (!revision) return yield* fail(pin ? "STORE_ERROR" : "PACKAGE_UNAVAILABLE");
      const proof = yield* readPackage(actor, scope, revision.packageDigest, revision.manifestDigest);
      const resolvedAt = pin?.resolvedAt ?? (yield* Clock.currentTimeMillis);
      if (scopeKey(yield* requireActiveBinding(actor, input)) !== key) return yield* fail("SCOPE_DENIED");
      yield* requireLiveSource(proof, revision.sourceUseDigest);
      if (!pin) {
        yield* sql`
          INSERT INTO slp_skill_binding_pins (binding_id, generation, scope_key, alias, revision, resolved_at)
          VALUES (${input.bindingId}, ${input.generation}, ${key}, ${input.alias}, ${revision.revision}, ${resolvedAt})
        `;
      }
      return {
        ...input,
        scope,
        revision: revision.revision,
        packageDigest: revision.packageDigest,
        manifestDigest: revision.manifestDigest,
        sourceUseDigest: revision.sourceUseDigest,
        resolvedAt,
      } satisfies SkillBindingPin;
    }));
  }, storeError);

  return {
    updateAlias,
    pinForBinding: (actor: Actor, input: SkillBindingRequest) => resolvePin(actor, input, true),
    requireBindingPin: (actor: Actor, input: SkillBindingRequest) => resolvePin(actor, input, false),
  };
}
