import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import { SqlClient } from "effect/sql/SqlClient";

import core from "../../persistence/Migrations/120_SlpCore.ts";
import registryMigration from "../../persistence/Migrations/131_SlpSkillRegistry.ts";
import bindingsMigration from "../../persistence/Migrations/133_SlpLearningSessionPins.ts";
import { digest } from "../memory/MemoryTypes.ts";
import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";
import {
  makeSlpSkillBindings,
  type SkillAliasUpdate,
  type SkillBindingsAuthority,
  type VerifiedSkillPromotion,
} from "./SlpSkillBindings.ts";
import { makeSlpSkillRegistry } from "./SlpSkillRegistry.ts";

const lead = {
  projectId: "project-a",
  principalId: "lead-a",
  stableOperationOwnerId: "lead-owner-a",
  role: "Lead",
} satisfies SlpAuthenticatedContext;
const scope = { projectId: lead.projectId, environmentId: "environment-a", principal: "registry-a" };
const source = { ref: "fixture-package", commit: "a".repeat(40), license: "MIT" };
const sourceUse = digest("complete source use at permission generation one");
const alias = "check-resource";

const binding = (session: string) => ({
  bindingId: "binding-" + session,
  threadId: "thread-" + session,
  generation: 1,
  alias,
});

const commands = (first: string, second: string) => ({
  seed: {
    kind: "seed",
    operationKey: "seed",
    alias,
    environmentId: scope.environmentId,
    expectedRevision: 0,
    expectedParentDigest: null,
    packageDigest: first,
  },
  promote: {
    kind: "promote",
    operationKey: "promote",
    alias,
    environmentId: scope.environmentId,
    expectedRevision: 1,
    expectedParentDigest: first,
    proposalId: "proposal-a",
    evaluationId: "evaluation-a",
  },
  rollback: {
    kind: "rollback",
    operationKey: "rollback",
    alias,
    environmentId: scope.environmentId,
    expectedRevision: 2,
    expectedParentDigest: second,
    targetRevision: 1,
  },
} as const satisfies Record<string, SkillAliasUpdate>);

const makeFixture = Effect.fnUntraced(function* () {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped({ prefix: "t3-skill-bindings-" }));
  const importRoot = path.join(root, "imports");
  const storeRoot = path.join(root, "packages");
  const materializationRoot = path.join(root, "materialized");
  for (const directory of [importRoot, storeRoot, materializationRoot]) yield* fs.makeDirectory(directory);
  for (const directory of ["first", "second", "foreign"]) {
    const candidate = path.join(importRoot, directory);
    yield* fs.makeDirectory(candidate);
    yield* fs.writeFileString(
      path.join(candidate, "SKILL.md"),
      "---\nname: check-resource\ndescription: Read fixture evidence.\n---\n" + directory + "\n",
    );
  }
  const options = { importRoot, storeRoot, materializationRoot };
  const database = NodeSqliteClient.layer({ filename: path.join(root, "fixture.sqlite") });
  const controls = {
    mutationsAllowed: true,
    receiptAllowed: true,
    evidenceAllowed: true,
    promotionCurrent: true,
    bindingAllowed: true,
    currentSources: sourceUse as string | undefined,
    evidencePatch: {} as Partial<VerifiedSkillPromotion>,
    afterReadback: (): void => undefined,
  };
  let destination = 0;
  const service = Effect.fnUntraced(function* (first: string, second: string) {
    const sql = yield* SqlClient;
    const registry = makeSlpSkillRegistry(sql, options);
    const authority: SkillBindingsAuthority = {
      authorizeAlias: ({ actor, environmentId, action }) =>
        Effect.succeed(actor.projectId === scope.projectId && actor.principalId === lead.principalId &&
          environmentId === scope.environmentId &&
          (action === "readReceipt" ? controls.receiptAllowed : controls.mutationsAllowed)
          ? scope.principal : undefined),
      authorizeBinding: ({ actor, binding }) =>
        Effect.succeed(controls.bindingAllowed && actor.principalId === lead.principalId &&
          binding.environmentId === scope.environmentId ? scope.principal : undefined),
      readPackage: ({ scope, packageDigest, manifestDigest }) =>
        registry.materialize({ scope, packageDigest, destination: "readback-" + ++destination }).pipe(
          Effect.map((readback) =>
            readback.packageDigest === packageDigest && readback.manifestDigest === manifestDigest),
          Effect.orElseSucceed(() => false),
          Effect.tap(() => Effect.sync(controls.afterReadback)),
        ),
      authorizeBaseline: (proof) => Effect.succeed(proof.alias === alias && proof.packageDigest === first &&
        proof.scope.projectId === scope.projectId && proof.scope.environmentId === scope.environmentId &&
        proof.scope.principal === scope.principal),
      verifyPromotion: ({ proposalId, evaluationId }) =>
        Effect.succeed(controls.evidenceAllowed ? {
          verdict: "PASS",
          scope,
          alias,
          parentRevision: 1,
          parentDigest: first,
          packageDigest: second,
          proposalId,
          evaluationId,
          planDigest: digest("frozen plan"),
          evidenceDigest: digest("verified M14 holdout evidence"),
          sourceUseDigest: sourceUse,
          ...controls.evidencePatch,
        } : undefined),
      authorizePromotion: () => Effect.sync(() => controls.promotionCurrent),
      sourceUseDigest: () => Effect.sync(() => controls.currentSources),
    };
    return makeSlpSkillBindings(sql, authority);
  });

  const setup = Effect.gen(function* () {
    const sql = yield* SqlClient;
    yield* core;
    yield* registryMigration;
    yield* bindingsMigration;
    yield* sql`INSERT INTO slp_missions VALUES
      (${scope.projectId}, 'mission', ${lead.stableOperationOwnerId}, 'fixture', 'fixture', 1, 1, 'RUNNING'),
      ('project-b', 'mission', 'foreign', 'fixture', 'fixture', 1, 1, 'RUNNING')`;
    for (const [project, session, environment] of [
      [scope.projectId, "s1", scope.environmentId],
      [scope.projectId, "s2", scope.environmentId],
      [scope.projectId, "s3", scope.environmentId],
      [scope.projectId, "other-environment", "environment-b"],
      ["project-b", "foreign", scope.environmentId],
    ] as const) {
      const runtime = binding(session);
      yield* sql`INSERT INTO slp_tasks VALUES (${project}, 'mission', ${session}, 'attempt', 'READY')`;
      yield* sql`INSERT INTO slp_attempts VALUES (${project}, 'mission', ${session}, 'attempt')`;
      yield* sql`INSERT INTO slp_assignments VALUES
        (${session}, ${project}, 'mission', ${session}, 'attempt', 'engineer', 'workspace', 1, 1)`;
      yield* sql`INSERT INTO slp_runtime_bindings (
        binding_id, project_id, mission_id, assignment_id, environment_id, thread_id,
        generation, grant_revision, account_use_grant_ref, resource_lease_ref
      ) VALUES (${runtime.bindingId}, ${project}, 'mission', ${session}, ${environment}, ${runtime.threadId},
        1, 1, 'grant', 'lease')`;
    }
    const registry = makeSlpSkillRegistry(sql, options);
    const first = yield* registry.admit({ scope, source, directory: "first" });
    const second = yield* registry.admit({ scope, source, directory: "second" });
    const foreign = yield* registry.admit({
      scope: { ...scope, projectId: "project-b" }, source, directory: "foreign",
    });
    return { first, second, foreign };
  });
  const packages = yield* setup.pipe(Effect.provide(database));
  const open = <A, E>(body: (owner: ReturnType<typeof makeSlpSkillBindings>) => Effect.Effect<A, E, SqlClient>) =>
    Effect.gen(function* () {
      const owner = yield* service(packages.first.packageDigest, packages.second.packageDigest);
      return yield* body(owner);
    }).pipe(Effect.provide(database));
  return { ...packages, open, controls, fs, path };
});

it.effect("keeps S1 on v1 across restart, admits S2 on v2, and admits S3 on rollback v1", () =>
  Effect.gen(function* () {
    const f = yield* makeFixture();
    const { seed, promote, rollback } = commands(f.first.packageDigest, f.second.packageDigest);
    const initial = yield* f.open((owner) => Effect.gen(function* () {
      yield* owner.updateAlias(lead, seed);
      return yield* owner.pinForBinding(lead, binding("s1"));
    }));

    yield* f.open((owner) => Effect.gen(function* () {
      yield* owner.updateAlias(lead, promote);
      const second = yield* owner.pinForBinding(lead, binding("s2"));
      assert.equal(second.packageDigest, f.second.packageDigest);
      assert.equal(second.revision, 2);
      assert.deepEqual(yield* owner.requireBindingPin(lead, binding("s1")), initial);
    }));

    yield* f.open((owner) => Effect.gen(function* () {
      const receipt = yield* owner.updateAlias(lead, rollback);
      const third = yield* owner.pinForBinding(lead, binding("s3"));
      assert.equal(third.packageDigest, f.first.packageDigest);
      assert.equal(third.revision, 3);
      assert.equal(receipt.rollbackRevision, 1);
      assert.equal(initial.packageDigest, f.first.packageDigest);
      assert.equal(initial.revision, 1);
      assert.deepEqual(yield* owner.pinForBinding(lead, binding("s1")), initial);
      assert.equal((yield* owner.requireBindingPin(lead, binding("s2"))).revision, 2);
    }));
  }).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("commits one concurrent CAS and replays the original receipt after rollback and restart", () =>
  Effect.gen(function* () {
    const f = yield* makeFixture();
    const { seed, promote, rollback } = commands(f.first.packageDigest, f.second.packageDigest);
    const contender = { ...promote, operationKey: "contender", proposalId: "proposal-b" };
    const winner = yield* f.open((owner) => Effect.gen(function* () {
      yield* owner.updateAlias(lead, seed);
      const run = (input: SkillAliasUpdate) => owner.updateAlias(lead, input).pipe(Effect.result);
      const [left, right] = yield* Effect.all([run(promote), run(contender)], { concurrency: 2 });
      if (left._tag === "Success" && right._tag === "Failure") {
        assert.equal(right.failure.code, "CAS_CONFLICT");
        return { input: promote, receipt: left.success };
      }
      if (left._tag === "Failure" && right._tag === "Success") {
        assert.equal(left.failure.code, "CAS_CONFLICT");
        return { input: contender, receipt: right.success };
      }
      return yield* Effect.die("Expected one CAS winner.");
    }));

    yield* f.open((owner) => Effect.gen(function* () {
      yield* owner.updateAlias(lead, rollback);
      f.controls.mutationsAllowed = false;
      assert.deepEqual(yield* owner.updateAlias(lead, winner.input), winner.receipt);
      const conflict = yield* owner.updateAlias(lead, { ...winner.input, evaluationId: "conflict" }).pipe(Effect.flip);
      assert.equal(conflict.code, "OPERATION_CONFLICT");
      const retargeted = { ...winner.input, environmentId: "environment-b" };
      assert.equal((yield* owner.updateAlias(lead, retargeted).pipe(Effect.flip)).code, "OPERATION_CONFLICT");
      f.controls.receiptAllowed = false;
      const denied = yield* owner.updateAlias(lead, winner.input).pipe(Effect.flip);
      assert.equal(denied.code, "SCOPE_DENIED");
      f.controls.mutationsAllowed = true;
      const stale = yield* owner.updateAlias(lead, { ...promote, operationKey: "stale" }).pipe(Effect.flip);
      assert.equal(stale.code, "CAS_CONFLICT");
      const sql = yield* SqlClient;
      const [rows] = yield* sql<{ count: number }>`SELECT COUNT(*) AS count FROM slp_skill_alias_revisions`;
      assert.equal(rows?.count, 3);
    }));
  }).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("rejects foreign package and binding scope, missing pins, and stopped binding reuse", () =>
  Effect.gen(function* () {
    const f = yield* makeFixture();
    const { seed } = commands(f.first.packageDigest, f.second.packageDigest);
    yield* f.open((owner) => Effect.gen(function* () {
      const foreign = yield* owner.updateAlias(lead, { ...seed, packageDigest: f.foreign.packageDigest }).pipe(Effect.flip);
      assert.equal(foreign.code, "PACKAGE_UNAVAILABLE");
      for (const unapproved of [{ ...seed, packageDigest: f.second.packageDigest }, { ...seed, alias: "other-alias" }]) {
        assert.equal((yield* owner.updateAlias(lead, unapproved).pipe(Effect.flip)).code, "EVIDENCE_DENIED");
      }
      yield* owner.updateAlias(lead, seed);
      for (const input of [binding("foreign"), binding("other-environment"),
        { ...binding("s1"), threadId: "thread-s2" }, { ...binding("s1"), generation: 2 }]) {
        const denied = yield* owner.pinForBinding(lead, input).pipe(Effect.flip);
        assert.equal(denied.code, "SCOPE_DENIED");
      }
      const missing = yield* owner.requireBindingPin(lead, binding("s1")).pipe(Effect.flip);
      assert.equal(missing.code, "PIN_REQUIRED");
      yield* owner.pinForBinding(lead, binding("s1"));
      f.controls.bindingAllowed = false;
      assert.equal((yield* owner.requireBindingPin(lead, binding("s1")).pipe(Effect.flip)).code, "SCOPE_DENIED");
      f.controls.bindingAllowed = true;
      const sql = yield* SqlClient;
      yield* sql`UPDATE slp_missions SET generation = 2, status = 'STOPPING' WHERE project_id = ${scope.projectId}`;
      assert.equal((yield* owner.requireBindingPin(lead, binding("s1")).pipe(Effect.flip)).code, "SCOPE_DENIED");
    }));
  }).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("leaves the alias unchanged when promotion authority, evidence, bytes or source closure fail", () =>
  Effect.gen(function* () {
    const f = yield* makeFixture();
    const { seed, promote, rollback } = commands(f.first.packageDigest, f.second.packageDigest);
    yield* f.open((owner) => Effect.gen(function* () {
      yield* owner.updateAlias(lead, seed);
      yield* owner.pinForBinding(lead, binding("s1"));
      const attempt = () => owner.updateAlias(lead, promote).pipe(Effect.flip);
      f.controls.mutationsAllowed = false;
      assert.equal((yield* attempt()).code, "SCOPE_DENIED");
      f.controls.mutationsAllowed = true;
      f.controls.evidenceAllowed = false;
      assert.equal((yield* attempt()).code, "EVIDENCE_DENIED");
      f.controls.evidenceAllowed = true;
      f.controls.evidencePatch = { parentRevision: 99 };
      assert.equal((yield* attempt()).code, "EVIDENCE_DENIED");
      f.controls.evidencePatch = {};
      f.controls.afterReadback = () => { f.controls.promotionCurrent = false; };
      assert.equal((yield* attempt()).code, "EVIDENCE_DENIED");
      f.controls.promotionCurrent = true;
      f.controls.afterReadback = () => { f.controls.currentSources = undefined; };
      assert.equal((yield* attempt()).code, "SOURCE_UNAVAILABLE");
      f.controls.afterReadback = () => undefined;
      f.controls.currentSources = sourceUse;
      const storedSkill = f.path.join(f.second.storageRoot, "SKILL.md");
      const storedBytes = yield* f.fs.readFileString(storedSkill);
      yield* f.fs.remove(storedSkill);
      assert.equal((yield* attempt()).code, "PACKAGE_UNAVAILABLE");
      yield* f.fs.writeFileString(storedSkill, storedBytes);
      assert.equal((yield* owner.pinForBinding(lead, binding("s2"))).revision, 1);
      const receipt = yield* owner.updateAlias(lead, promote);
      assert.equal(receipt.revision, 2);
      f.controls.currentSources = digest("different source permission generation");
      assert.equal((yield* owner.updateAlias(lead, rollback).pipe(Effect.flip)).code, "SOURCE_UNAVAILABLE");
      assert.equal((yield* owner.requireBindingPin(lead, binding("s1")).pipe(Effect.flip)).code, "SOURCE_UNAVAILABLE");
      const denied = yield* owner.pinForBinding(lead, binding("s3")).pipe(Effect.flip);
      assert.equal(denied.code, "SOURCE_UNAVAILABLE");
      f.controls.currentSources = sourceUse;
      assert.equal((yield* owner.pinForBinding(lead, binding("s3"))).revision, 2);
    }));
  }).pipe(Effect.provide(NodeServices.layer)),
);
