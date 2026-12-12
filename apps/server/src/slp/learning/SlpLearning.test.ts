import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import { SqlClient } from "effect/sql/SqlClient";
import { it } from "vite-plus/test";

import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";
import { digest } from "../memory/MemoryTypes.ts";
import { makeEvidenceTargetFixture } from "../testing/EvidenceTargetFixture.ts";

const lead = {
  projectId: "project",
  principalId: "lead",
  stableOperationOwnerId: "lead-owner",
  role: "Lead",
} satisfies SlpAuthenticatedContext;
const curator = { ...lead, principalId: "curator", role: "Curator" } as const;
const reviewer = { ...lead, principalId: "reviewer", role: "Reviewer" } as const;
const source = {
  artifactRef: "artifact:s1",
  sourceId: "source-s1",
  sourceVersion: 1,
  sourceDigest: digest("immutable s1 evidence"),
  sourceScope: "project",
  sourcePermissionGeneration: 3,
  allowedUse: "learning",
  derivationRef: "run-s1",
  selectedRanges: [{ start: 5, end: 15 }],
  sourceTime: 10,
  outcome: "failure-and-correction",
  correctionRef: "artifact:correction",
  sensitivityClass: "project",
  revokedAt: null,
} as const;
const ancestor = {
  ...source,
  artifactRef: "artifact:ancestor",
  sourceId: "ancestor",
  sourceDigest: digest("original observation"),
  derivationRef: "root-provenance",
} as const;
const parentDigest = digest("original package");
const stagedBytes = "proposed immutable package";
const candidateDigest = digest(stagedBytes);
const allocation = { allocationId: "curator-allocation", sessionRef: "curator-session" };
const evaluation = { allocationId: "eval-allocation", sessionRef: "eval-session" };
const frozenCases = [
  { id: "training", split: "TRAINING" },
  { id: "holdout", split: "HOLDOUT" },
  { id: "regression", split: "REGRESSION" },
].map(({ id, split }) => ({
  id,
  split,
  fixtureDigest: digest(id),
  expected: { targetId: id, generation: 1, state: "VERIFIED", committed: [{ businessKey: id, count: 1 }] },
}));

const observed = (id: string, executesEffect: boolean, phase: string) => {
  const target = makeEvidenceTargetFixture();
  if (executesEffect) target.submit(id);
  const effects = target.readback();
  const state = effects[0]?.committed === 1 ? "VERIFIED" : "FAILED";
  const observation = {
    owner: { targetId: id, generation: 1, state },
    projection: { targetId: id, generation: 1, state },
    effects,
  };
  return {
    evidenceRef: `artifact:${id}:${phase}`,
    evidenceDigest: digest(JSON.stringify(observation)),
    subjectDigest: phase === "baseline" ? parentDigest : candidateDigest,
    observation,
  };
};

it("retains independent target readbacks for a rejected and a passing candidate", async () => {
  const { default: migration } = await import("../../persistence/Migrations/130_SlpLearning.ts");
  const { makeSlpLearning } = await import("./SlpLearning.ts");
  let generation = source.sourcePermissionGeneration;
  let staged = stagedBytes;
  let readAllowed = true;
  let delayedSource: {
    readonly role: SlpAuthenticatedContext["role"];
    readonly entered: Deferred.Deferred<void>;
    readonly release: Deferred.Deferred<void>;
  } | undefined;
  const authority = {
    authorize: (_actor: SlpAuthenticatedContext, action: string) =>
      Effect.sync(() => action !== "read" || readAllowed),
    sources: (actor: SlpAuthenticatedContext) =>
      Effect.gen(function* () {
        const delay = delayedSource;
        if (delay !== undefined && actor.role === delay.role) {
          yield* Deferred.succeed(delay.entered, undefined);
          yield* Deferred.await(delay.release);
        }
        return [source, { ...ancestor, sourcePermissionGeneration: generation }];
      }),
    candidateDigest: () => Effect.sync(() => digest(staged)),
  };

  const directory = await mkdtemp(join(tmpdir(), "slp-learning-"));
  const filename = join(directory, "learning.sqlite");
  const sqlite = () => NodeSqliteClient.layer({ filename });
  try {
    const proposalId = await Effect.runPromise(
      Effect.gen(function* () {
        yield* migration;
        const sql = yield* SqlClient;
        let learning = makeSlpLearning(sql, authority);
        const create = (purpose: string, operationKey: string) => ({
          scopeId: "project",
          triggerId: "completed:s1",
          operationKey,
          purpose,
          generation: 1,
          policyRevision: 2,
          curatorVersion: "curator-v1",
          sourceMissionIds: ["mission"],
          sourceSessionRefs: ["s1"],
          sourceRuns: ["s1-run"],
          requestedSources: ["artifact:s1"],
          budgetReservation: "budget",
          resourceLeaseId: "resource-lease",
          allowedCapabilities: ["fixture:read"],
        });
        const input = create("rejection", "op-one");
        const job = yield* learning.createJob(lead, input);
        assert.equal((yield* learning.createJob(lead, input)).jobId, job.jobId);
        assert.equal((yield* learning.createJob(lead, { ...input, operationKey: "op-two" })).jobId, job.jobId);
        assert.equal(
          (yield* Effect.flip(learning.createJob(lead, { ...input, purpose: "different-request" }))).code,
          "DUPLICATE_PAYLOAD_CONFLICT",
        );
        assert.deepEqual((yield* learning.claimJob(curator, job.jobId, allocation)).sources, [ancestor, source]);

        const propose = (jobId: string, requestedCapabilities = ["fixture:read"]) =>
          learning.propose(curator, jobId, allocation, {
          kind: "procedure",
          target: "skill",
          candidateRef: "candidate-staging-ref",
          candidateDigest,
          parentRef: "skill-v1",
          parentDigest,
          claimedBenefit: "verifies the target boundary",
          appliesWhen: "a boundary must be verified",
          counterExamples: ["unrelated target"],
          requestedCapabilities,
          riskClass: "low",
        });
        assert.equal((yield* Effect.flip(propose(job.jobId, ["fixture:write"]))).code, "CAPABILITY_ESCALATION");
        const proposal = yield* propose(job.jobId);
        assert.equal(proposal.state, "PROPOSED");
        const freeze = {
          candidateDigest,
          baselineDigest: parentDigest,
          oracleDigest: digest("frozen independent oracle"),
          runtimeTupleDigest: digest("pinned runtime"),
          evaluator: evaluation,
          permittedTools: ["fixture:read"],
          budgetReservation: "eval-budget",
          cases: frozenCases,
        };
        yield* Effect.flip(learning.freezeEvaluation({ ...curator, role: "Reviewer" }, proposal.id, freeze));
        const plan = yield* learning.freezeEvaluation(reviewer, proposal.id, freeze);
        const report = (holdoutPasses: boolean) => ({
          planId: plan.planId,
          candidateDigest,
          runtimeTupleDigest: freeze.runtimeTupleDigest,
          environmentManifest: "environment-manifest",
          costUsd: null,
          results: frozenCases.map(({ id }) => ({
            id,
            baseline: observed(id, id === "regression", "baseline"),
            candidate: observed(id, id !== "holdout" || holdoutPasses, "candidate"),
          })),
        });
        staged += "!";
        assert.equal((yield* Effect.flip(learning.recordEvaluation(reviewer, proposal.id, evaluation, report(false)))).code, "CANDIDATE_CHANGED");
        staged = stagedBytes;
        const rejected = yield* learning.recordEvaluation(reviewer, proposal.id, evaluation, report(false));
        assert.equal(rejected.verdict, "FAIL");
        assert.equal(rejected.sampleCount, 3);
        assert.equal(rejected.costUsd, null);

        learning = makeSlpLearning(sql, authority);
        const read = yield* learning.readProposal(reviewer, proposal.id);
        assert.equal(read.state, "REJECTED");
        assert.deepEqual(
          read.transitiveSourceUseRefs.map(({ sourceId }) => sourceId),
          ["ancestor", "source-s1"],
        );
        assert.deepEqual(read.evaluation?.results[1]?.baseline, observed("holdout", false, "baseline"));
        assert.deepEqual(read.evaluation?.results[1]?.candidate, observed("holdout", false, "candidate"));
        assert.deepEqual(read.evaluation?.results[1]?.candidate.observation.effects, []);
        assert.deepEqual(yield* learning.recordEvaluation(reviewer, proposal.id, evaluation, report(false)), rejected);
        yield* Effect.flip(learning.recordEvaluation(reviewer, proposal.id, evaluation, report(true)));
        yield* Effect.flip(learning.readProposal(curator, proposal.id));

        const second = yield* learning.createJob(lead, create("acceptance", "op-three"));
        yield* learning.claimJob(curator, second.jobId, allocation);
        const passing = yield* propose(second.jobId);
        const secondPlan = yield* learning.freezeEvaluation(reviewer, passing.id, freeze);
        assert.notEqual(secondPlan.planId, plan.planId);
        assert.equal(
          (yield* Effect.flip(learning.recordEvaluation(reviewer, passing.id, evaluation, report(true)))).code,
          "ORACLE_CHANGED",
        );
        const accepted = yield* learning.recordEvaluation(reviewer, passing.id, evaluation, {
          ...report(true),
          planId: secondPlan.planId,
        });
        assert.equal(accepted.verdict, "PASS");
        assert.equal(accepted.results[1]?.candidate.observation.effects?.[0]?.committed, 1);
        assert.equal((yield* learning.readProposal(reviewer, passing.id)).state, "AWAITING_DECISION");

        yield* Effect.scoped(
          Effect.gen(function* () {
            const entered = yield* Deferred.make<void>();
            const release = yield* Deferred.make<void>();
            delayedSource = { role: "Reviewer", entered, release };
            const reader = yield* Effect.forkScoped(
              Effect.result(learning.readProposal(reviewer, passing.id)),
            );
            yield* Deferred.await(entered);
            readAllowed = false;
            yield* Deferred.succeed(release, undefined);
            const result = yield* Fiber.join(reader);
            assert.equal(result._tag, "Failure", "revoked in-flight proposal must not return data");
            assert.equal(result.failure.code, "SCOPE_DENIED");
            delayedSource = undefined;
            readAllowed = true;
          }),
        );
        const allowedRead = yield* learning.readProposal(reviewer, passing.id);
        assert.equal(allowedRead.state, "AWAITING_DECISION");
        assert.deepEqual(allowedRead.evaluation, accepted);

        const stopped = yield* learning.createJob(lead, create("stopped", "op-four"));
        yield* Effect.scoped(Effect.gen(function* () {
          const entered = yield* Deferred.make<void>();
          const release = yield* Deferred.make<void>();
          delayedSource = { role: "Curator", entered, release };
          const claim = yield* Effect.forkScoped(
            Effect.flip(learning.claimJob(curator, stopped.jobId, allocation)),
          );
          yield* Deferred.await(entered);
          yield* learning.stopJob(lead, stopped.jobId);
          yield* Deferred.succeed(release, undefined);
          assert.equal((yield* Fiber.join(claim)).code, "STOPPED");
          delayedSource = undefined;
        }));

        generation++;
        assert.equal((yield* Effect.flip(learning.readProposal(reviewer, proposal.id))).code, "REVOKED_SOURCE");
        return proposal.id;
      }).pipe(Effect.provide(sqlite())),
    );
    generation = source.sourcePermissionGeneration;
    await Effect.runPromise(
      Effect.gen(function* () {
        const sql = yield* SqlClient;
        const restored = yield* makeSlpLearning(sql, authority).readProposal(reviewer, proposalId);
        assert.equal(restored.state, "REJECTED");
        assert.equal(restored.evaluation?.verdict, "FAIL");
        assert.equal(restored.evaluation?.results[1]?.candidate.evidenceRef, "artifact:holdout:candidate");
      }).pipe(Effect.provide(sqlite())),
    );
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
