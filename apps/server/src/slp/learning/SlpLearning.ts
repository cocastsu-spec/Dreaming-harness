import { stableStringify } from "@t3tools/shared/relaySigning";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import { checkEvidenceOracle } from "../evidence/EvidenceOracle.ts";
import { Id, digest } from "../memory/MemoryTypes.ts";
import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";
import {
  Allocation,
  Candidate,
  CreateJob,
  Evaluation,
  FrozenPlan,
  LearningError,
  Packet,
  Plan,
  Report,
  SourceSlices,
  type LearningJob,
  type SourceSlice,
} from "./LearningTypes.ts";

type Actor = SlpAuthenticatedContext;
type Action = "create" | "claim" | "propose" | "freeze" | "evaluate" | "read" | "stop";
type State =
  | "QUEUED"
  | "CURATING"
  | "PROPOSED"
  | "EVALUATING"
  | "NEEDS_EVIDENCE"
  | "AWAITING_DECISION"
  | "REJECTED"
  | "STOPPED";

export interface LearningAuthority {
  // Owner callbacks check the current trigger, scope, policy, generation and relevant allocation.
  readonly authorize: (
    actor: Actor,
    action: Action,
    job: LearningJob,
    allocation?: Allocation,
    candidate?: Candidate,
  ) => Effect.Effect<boolean, LearningError>;
  // Resolve the complete current closure from owner provenance, honoring the target learning scope.
  readonly sources: (
    actor: Actor,
    job: LearningJob,
  ) => Effect.Effect<readonly SourceSlice[] | undefined, LearningError>;
  // Read back exact candidate bytes from the staging owner, including all files in a skill package.
  readonly candidateDigest: (
    actor: Actor,
    job: LearningJob,
    candidate: Candidate,
  ) => Effect.Effect<string | undefined, LearningError>;
}

interface Row {
  readonly jobId: string;
  readonly state: State;
  readonly packetJson: string;
  readonly packetDigest: string;
  readonly curator: string | null;
  readonly claimJson: string | null;
  readonly claimDigest: string | null;
  readonly proposalId: string | null;
  readonly candidateJson: string | null;
  readonly candidateMetadataDigest: string | null;
  readonly planJson: string | null;
  readonly planDigest: string | null;
  readonly resultJson: string | null;
  readonly resultDigest: string | null;
}

const fail = (code: LearningError["code"]) => new LearningError({ code });
const isLearningError = Schema.is(LearningError);
const isId = Schema.is(Id);
const storeError = Effect.mapError((error: unknown) =>
  isLearningError(error) ? error : fail("STORE_ERROR"),
);
const hash = (value: unknown) => digest(stableStringify(value));
const unique = (values: readonly string[]) => new Set(values).size === values.length;
const sameAllocation = (left: Allocation, right: Allocation) =>
  left.allocationId === right.allocationId && left.sessionRef === right.sessionRef;

const sourceUseRefs = (sources: readonly SourceSlice[]) =>
  sources.map((source) => ({
    sourceId: source.sourceId,
    sourceVersion: source.sourceVersion,
    sourceDigest: source.sourceDigest,
    sourceScope: source.sourceScope,
    sourcePermissionGeneration: source.sourcePermissionGeneration,
    allowedUse: source.allowedUse,
    derivationRef: source.derivationRef,
  }));

const decode = <A>(
  schema: Schema.Decoder<A>,
  value: unknown,
  code: LearningError["code"] = "VALIDATION_ERROR",
) =>
  Schema.decodeUnknownEffect(schema, { onExcessProperty: "error" })(value).pipe(
    Effect.mapError(() => fail(code)),
  );

const thaw = <A>(schema: Schema.Decoder<A>, json: string | null, expectedDigest: string | null) =>
  Effect.gen(function* () {
    if (json === null || digest(json) !== expectedDigest) return yield* fail("STORE_ERROR");
    const value = yield* Effect.try({
      try: () => JSON.parse(json) as unknown,
      catch: () => fail("STORE_ERROR"),
    });
    return yield* decode(schema, value, "STORE_ERROR");
  });

function evaluate(plan: Plan, report: typeof Report.Type) {
  const byId = new Map(report.results.map((row) => [row.id, row]));
  if (byId.size !== report.results.length || byId.size !== plan.cases.length) return undefined;
  const results = [];
  const improvedCases = [];
  let incomplete = false;
  let regressionFailed = false;
  let candidateFailed = false;
  for (const test of plan.cases) {
    const result = byId.get(test.id);
    if (result === undefined || result.baseline.evidenceRef === result.candidate.evidenceRef) {
      return undefined;
    }
    const baselineIssues = checkEvidenceOracle(test.expected, result.baseline.observation);
    const candidateIssues = checkEvidenceOracle(test.expected, result.candidate.observation);
    const baselineMissing = baselineIssues.some((issue) => issue.endsWith("EVIDENCE_MISSING"));
    const candidateMissing = candidateIssues.some((issue) => issue.endsWith("EVIDENCE_MISSING"));
    const baselineTargets = [
      result.baseline.observation.owner,
      result.baseline.observation.projection,
    ];
    const comparableBaseline = baselineTargets.every(
      (target) =>
        target?.targetId === test.expected.targetId &&
        target.generation === test.expected.generation,
    );
    incomplete ||= baselineMissing || candidateMissing || !comparableBaseline;
    regressionFailed ||= test.split === "REGRESSION" && baselineIssues.length > 0;
    candidateFailed ||= candidateIssues.some((issue) => !issue.endsWith("EVIDENCE_MISSING"));
    if (
      comparableBaseline &&
      !baselineMissing &&
      baselineIssues.length > 0 &&
      candidateIssues.length === 0
    ) {
      improvedCases.push(test.id);
    }
    results.push({ ...result, baselineIssues, candidateIssues });
  }
  const verdict = candidateFailed
    ? "FAIL"
    : incomplete || regressionFailed || improvedCases.length === 0
      ? "INSUFFICIENT_EVIDENCE"
      : "PASS";
  return { ...report, results, improvedCases, sampleCount: results.length, verdict } satisfies typeof Evaluation.Type;
}

export function makeSlpLearning(sql: SqlClient, owner: LearningAuthority) {
  const columns = sql`
    job_id AS jobId, state, packet_json AS packetJson, packet_digest AS packetDigest,
    curator_principal AS curator, curator_claim_json AS claimJson, curator_claim_digest AS claimDigest,
    proposal_id AS proposalId,
    candidate_json AS candidateJson, candidate_metadata_digest AS candidateMetadataDigest,
    plan_json AS planJson, plan_digest AS planDigest, result_json AS resultJson,
    result_digest AS resultDigest
  `;
  const lookup = Effect.fnUntraced(function* (actor: Actor, id: string, key: "job_id" | "proposal_id") {
    if (![actor.projectId, actor.principalId, actor.stableOperationOwnerId, id].every(isId)) {
      return yield* fail("SCOPE_DENIED");
    }
    const [row] = yield* sql<Row>`
      SELECT ${columns} FROM slp_learning_jobs WHERE project_id = ${actor.projectId} AND ${sql(key)} = ${id}
    `;
    if (row === undefined) return yield* fail("SCOPE_DENIED");
    const packet = yield* thaw(Packet, row.packetJson, row.packetDigest);
    return { row, packet };
  });

  const authorize = Effect.fnUntraced(function* (
    actor: Actor,
    action: Action,
    job: LearningJob,
    allocation?: Allocation,
    candidate?: Candidate,
  ) {
    if (!(yield* owner.authorize(actor, action, job, allocation, candidate))) {
      return yield* fail("SCOPE_DENIED");
    }
  });

  const resolveSources = Effect.fnUntraced(function* (
    actor: Actor,
    job: LearningJob,
    code: "SOURCE_MISSING" | "REVOKED_SOURCE",
  ) {
    const resolved = yield* owner.sources(actor, job);
    if (resolved === undefined) return yield* fail(code);
    const sources = yield* decode(SourceSlices, resolved, code);
    const refs = new Set(sources.map((source) => source.artifactRef));
    if (
      job.requestedSources.some((ref) => !refs.has(ref)) ||
      !unique(sources.map(({ sourceId, sourceVersion }) => stableStringify([sourceId, sourceVersion]))) ||
      sources.some(
        (source) => source.revokedAt !== null || source.selectedRanges.some(({ start, end }) => start >= end),
      )
    ) {
      return yield* fail(code);
    }
    return [...sources].sort((left, right) =>
      left.sourceId === right.sourceId
        ? left.sourceVersion - right.sourceVersion
        : left.sourceId < right.sourceId ? -1 : 1,
    );
  });

  const requireCurrentSources = Effect.fnUntraced(function* (actor: Actor, packet: typeof Packet.Type) {
    const sources = yield* resolveSources(actor, packet.job, "REVOKED_SOURCE");
    if (hash(sources) !== hash(packet.sources)) return yield* fail("REVOKED_SOURCE");
  });

  const checkCandidate = Effect.fnUntraced(function* (
    actor: Actor,
    action: "propose" | "freeze" | "evaluate",
    packet: typeof Packet.Type,
    allocation: Allocation,
    candidate: Candidate,
  ) {
    yield* authorize(actor, action, packet.job, allocation, candidate);
    yield* requireCurrentSources(actor, packet);
    const observed = yield* owner.candidateDigest(actor, packet.job, candidate);
    if (observed !== candidate.candidateDigest) return yield* fail("CANDIDATE_CHANGED");
    yield* requireCurrentSources(actor, packet);
    yield* authorize(actor, action, packet.job, allocation, candidate);
  });

  const createJob = Effect.fn("SlpLearning.createJob")(
    function* (actor: Actor, input: unknown) {
      if (
        (actor.role !== "Human" && actor.role !== "Lead") ||
        ![actor.projectId, actor.principalId, actor.stableOperationOwnerId].every(isId)
      ) return yield* fail("SCOPE_DENIED");

      const { operationKey, ...job } = yield* decode(CreateJob, input);
      yield* authorize(actor, "create", job);
      const requestDigest = hash(job);
      const previousOperation = sql<{ readonly jobId: string; readonly requestDigest: string }>`
        SELECT job_id AS jobId, request_digest AS requestDigest FROM slp_learning_operations
        WHERE project_id = ${actor.projectId} AND stable_owner_id = ${actor.stableOperationOwnerId}
          AND operation_key = ${operationKey}
      `;
      const [prior] = yield* previousOperation;
      if (prior !== undefined && prior.requestDigest !== requestDigest) {
        return yield* fail("DUPLICATE_PAYLOAD_CONFLICT");
      }
      const sources = yield* resolveSources(actor, job, prior === undefined ? "SOURCE_MISSING" : "REVOKED_SOURCE");
      yield* authorize(actor, "create", job);
      const sourceUseDigest = hash(sourceUseRefs(sources));
      const inputDigest = hash([
        job.sourceMissionIds,
        job.sourceSessionRefs,
        job.sourceRuns,
        job.requestedSources,
        sources,
      ]);
      const jobId = hash([
        "slp-learning-job-v1",
        actor.projectId,
        job.scopeId,
        inputDigest,
        job.curatorVersion,
        job.policyRevision,
        job.purpose,
      ]);
      const packetJson = stableStringify({ job, inputDigest, sourceUseDigest, sources });
      return yield* sql.withTransaction(Effect.gen(function* () {
        const [previous] = yield* previousOperation;
        if (previous !== undefined) {
          if (previous.requestDigest !== requestDigest) return yield* fail("DUPLICATE_PAYLOAD_CONFLICT");
          if (previous.jobId !== jobId) return yield* fail("REVOKED_SOURCE");
          const { row } = yield* lookup(actor, jobId, "job_id");
          return { jobId, inputDigest, state: row.state };
        }
        const now = yield* Clock.currentTimeMillis;
        const [inserted] = yield* sql`
        INSERT INTO slp_learning_jobs
          (job_id, project_id, packet_json, packet_digest, state, created_at, updated_at)
        VALUES (${jobId}, ${actor.projectId}, ${packetJson}, ${digest(packetJson)}, 'QUEUED', ${now}, ${now})
        ON CONFLICT (job_id) DO NOTHING RETURNING job_id
      `;
        if (inserted !== undefined) {
          for (const source of sources) {
            yield* sql`
            INSERT INTO slp_learning_source_uses (project_id, source_id, source_version, job_id)
            VALUES (${actor.projectId}, ${source.sourceId}, ${source.sourceVersion}, ${jobId})
          `;
          }
        }
        yield* sql`
        INSERT INTO slp_learning_operations (project_id, stable_owner_id, operation_key, request_digest, job_id)
        VALUES (${actor.projectId}, ${actor.stableOperationOwnerId}, ${operationKey}, ${requestDigest}, ${jobId})
      `;
        const { row, packet } = yield* lookup(actor, jobId, "job_id");
        if (packet.job.generation !== job.generation) return yield* fail("VERSION_CONFLICT");
        return { jobId, inputDigest, state: row.state };
      }));
    },
    storeError,
  );

  const claimJob = Effect.fn("SlpLearning.claimJob")(
    function* (actor: Actor, jobId: string, input: unknown) {
      if (actor.role !== "Curator") return yield* fail("SCOPE_DENIED");
      const allocation = yield* decode(Allocation, input);
      const { row, packet } = yield* lookup(actor, jobId, "job_id");
      yield* authorize(actor, "claim", packet.job, allocation);
      if (row.state === "STOPPED") return yield* fail("STOPPED");
      const claimJson = stableStringify(allocation);
      if (
        row.state !== "QUEUED" &&
        !(row.state === "CURATING" && row.curator === actor.principalId && row.claimDigest === digest(claimJson))
      ) return yield* fail("VERSION_CONFLICT");
      yield* requireCurrentSources(actor, packet);
      yield* authorize(actor, "claim", packet.job, allocation);
      const now = yield* Clock.currentTimeMillis;
      const [updated] = yield* sql`
        UPDATE slp_learning_jobs SET state = 'CURATING', curator_principal = ${actor.principalId},
          curator_claim_json = ${claimJson}, curator_claim_digest = ${digest(claimJson)},
          updated_at = ${now}
        WHERE job_id = ${jobId} AND state = 'QUEUED'
        RETURNING job_id
      `;
      if (updated === undefined) {
        const { row: current } = yield* lookup(actor, jobId, "job_id");
        if (current.state === "STOPPED") return yield* fail("STOPPED");
        if (
          current.state !== "CURATING" ||
          current.curator !== actor.principalId ||
          current.claimDigest !== digest(claimJson)
        ) return yield* fail("VERSION_CONFLICT");
      }
      return packet;
    },
    storeError,
  );

  const propose = Effect.fn("SlpLearning.propose")(
    function* (actor: Actor, jobId: string, claim: unknown, input: unknown) {
      if (actor.role !== "Curator") return yield* fail("SCOPE_DENIED");
      const allocation = yield* decode(Allocation, claim);
      const candidate = yield* decode(Candidate, input);
      const { row, packet } = yield* lookup(actor, jobId, "job_id");
      if (row.state === "STOPPED") return yield* fail("STOPPED");
      if (row.curator !== actor.principalId || row.claimDigest !== hash(allocation)) {
        return yield* fail("SCOPE_DENIED");
      }
      if (candidate.requestedCapabilities.some((capability) => !packet.job.allowedCapabilities.includes(capability))) {
        return yield* fail("CAPABILITY_ESCALATION");
      }

      yield* checkCandidate(actor, "propose", packet, allocation, candidate);
      const candidateJson = stableStringify(candidate);
      const candidateMetadataDigest = digest(candidateJson);
      const id = hash(["slp-learning-proposal-v1", jobId]);
      const now = yield* Clock.currentTimeMillis;
      const [updated] = yield* sql`
        UPDATE slp_learning_jobs
        SET state = 'PROPOSED', proposal_id = ${id}, candidate_json = ${candidateJson},
          candidate_metadata_digest = ${candidateMetadataDigest}, updated_at = ${now}
        WHERE job_id = ${jobId} AND state = 'CURATING'
        RETURNING job_id
      `;
      if (updated === undefined) {
        const { row: current } = yield* lookup(actor, jobId, "job_id");
        if (current.state === "STOPPED") return yield* fail("STOPPED");
        if (current.proposalId !== id || current.candidateMetadataDigest !== candidateMetadataDigest) {
          return yield* fail("VERSION_CONFLICT");
        }
        yield* thaw(Candidate, current.candidateJson, current.candidateMetadataDigest);
      }
      return { id, candidateDigest: candidate.candidateDigest, state: "PROPOSED" as const };
    },
    storeError,
  );

  const freezeEvaluation = Effect.fn("SlpLearning.freezeEvaluation")(
    function* (actor: Actor, proposalId: string, input: unknown) {
      if (actor.role !== "Reviewer") return yield* fail("SCOPE_DENIED");
      const plan = yield* decode(Plan, input);
      const { row, packet } = yield* lookup(actor, proposalId, "proposal_id");
      if (row.state === "STOPPED") return yield* fail("STOPPED");
      const curatorClaim = yield* thaw(Allocation, row.claimJson, row.claimDigest);
      if (
        actor.principalId === row.curator ||
        plan.evaluator.sessionRef === curatorClaim.sessionRef ||
        plan.evaluator.allocationId === curatorClaim.allocationId
      ) return yield* fail("SCOPE_DENIED");

      const candidate = yield* thaw(Candidate, row.candidateJson, row.candidateMetadataDigest);
      if (plan.candidateDigest !== candidate.candidateDigest) return yield* fail("CANDIDATE_CHANGED");
      if (
        plan.baselineDigest !== candidate.parentDigest ||
        new Set(plan.cases.map((test) => test.split)).size !== 3 ||
        !unique(plan.cases.map((test) => test.id)) ||
        !unique(plan.cases.map((test) => test.fixtureDigest)) ||
        plan.cases.some((test) => !unique(test.expected.committed.map((entry) => entry.businessKey)))
      ) return yield* fail("ORACLE_CHANGED");

      yield* checkCandidate(actor, "freeze", packet, plan.evaluator, candidate);
      const planJson = stableStringify({ ...plan, evaluatorId: actor.principalId, proposalId });
      const planDigest = digest(planJson);
      const now = yield* Clock.currentTimeMillis;
      const [updated] = yield* sql`
        UPDATE slp_learning_jobs SET state = 'EVALUATING', plan_json = ${planJson},
          plan_digest = ${planDigest}, updated_at = ${now}
        WHERE job_id = ${row.jobId} AND state = 'PROPOSED'
        RETURNING job_id
      `;
      if (updated === undefined) {
        const { row: current } = yield* lookup(actor, proposalId, "proposal_id");
        if (current.state === "STOPPED") return yield* fail("STOPPED");
        if (current.planDigest !== planDigest) return yield* fail("ORACLE_CHANGED");
        yield* thaw(FrozenPlan, current.planJson, current.planDigest);
      }
      return { planId: planDigest, ...plan };
    },
    storeError,
  );

  const recordEvaluation = Effect.fn("SlpLearning.recordEvaluation")(
    function* (actor: Actor, proposalId: string, claim: unknown, input: unknown) {
      if (actor.role !== "Reviewer") return yield* fail("SCOPE_DENIED");
      const allocation = yield* decode(Allocation, claim);
      const report = yield* decode(Report, input);
      const { row, packet } = yield* lookup(actor, proposalId, "proposal_id");
      if (row.state === "STOPPED") return yield* fail("STOPPED");
      if (row.planDigest === null) return yield* fail("VERSION_CONFLICT");
      const plan = yield* thaw(FrozenPlan, row.planJson, row.planDigest);
      if (actor.principalId !== plan.evaluatorId || !sameAllocation(allocation, plan.evaluator)) {
        return yield* fail("SCOPE_DENIED");
      }
      if (
        plan.proposalId !== proposalId ||
        report.planId !== row.planDigest ||
        report.runtimeTupleDigest !== plan.runtimeTupleDigest
      ) {
        return yield* fail("ORACLE_CHANGED");
      }
      const candidate = yield* thaw(Candidate, row.candidateJson, row.candidateMetadataDigest);
      if (
        report.candidateDigest !== candidate.candidateDigest ||
        report.results.some(({ candidate: observed }) => observed.subjectDigest !== candidate.candidateDigest)
      ) return yield* fail("CANDIDATE_CHANGED");
      if (report.results.some(({ baseline }) => baseline.subjectDigest !== plan.baselineDigest)) {
        return yield* fail("ORACLE_CHANGED");
      }
      yield* checkCandidate(actor, "evaluate", packet, allocation, candidate);

      const result = evaluate(plan, report);
      if (result === undefined) return yield* fail("ORACLE_CHANGED");
      const resultJson = stableStringify(result);
      const resultDigest = digest(resultJson);
      const state = result.verdict === "PASS"
        ? "AWAITING_DECISION"
        : result.verdict === "FAIL" ? "REJECTED" : "NEEDS_EVIDENCE";
      const now = yield* Clock.currentTimeMillis;
      const [updated] = yield* sql`
        UPDATE slp_learning_jobs SET state = ${state}, result_json = ${resultJson},
          result_digest = ${resultDigest}, updated_at = ${now}
        WHERE job_id = ${row.jobId} AND state = 'EVALUATING'
        RETURNING job_id
      `;
      if (updated === undefined) {
        const { row: current } = yield* lookup(actor, proposalId, "proposal_id");
        if (current.state === "STOPPED") return yield* fail("STOPPED");
        if (current.resultDigest !== resultDigest) return yield* fail("VERSION_CONFLICT");
        return yield* thaw(Evaluation, current.resultJson, current.resultDigest);
      }
      return result;
    },
    storeError,
  );

  const readProposal = Effect.fn("SlpLearning.readProposal")(
    function* (actor: Actor, id: string) {
      if (actor.role !== "Lead" && actor.role !== "Human" && actor.role !== "Reviewer") {
        return yield* fail("SCOPE_DENIED");
      }
      const { row, packet } = yield* lookup(actor, id, "proposal_id");
      if (actor.principalId === row.curator) return yield* fail("SCOPE_DENIED");
      yield* authorize(actor, "read", packet.job);
      yield* requireCurrentSources(actor, packet);
      const candidate = yield* thaw(Candidate, row.candidateJson, row.candidateMetadataDigest);
      const evaluation = row.resultDigest === null ? undefined : yield* thaw(Evaluation, row.resultJson, row.resultDigest);
      yield* authorize(actor, "read", packet.job);
      return {
        ...candidate,
        id,
        jobId: row.jobId,
        state: row.state,
        proposer: row.curator,
        effectiveScope: packet.job.scopeId,
        sourceRuns: packet.job.sourceRuns,
        sourceDigests: packet.sources.map((source) => source.sourceDigest),
        transitiveSourceUseRefs: sourceUseRefs(packet.sources),
        sourceUseDigest: packet.sourceUseDigest,
        planId: row.planDigest,
        evalRef: row.resultDigest,
        evaluation,
      };
    },
    storeError,
  );

  const stopJob = Effect.fn("SlpLearning.stopJob")(
    function* (actor: Actor, jobId: string) {
      if (actor.role !== "Human" && actor.role !== "Lead") return yield* fail("SCOPE_DENIED");
      const { packet } = yield* lookup(actor, jobId, "job_id");
      yield* authorize(actor, "stop", packet.job);
      const now = yield* Clock.currentTimeMillis;
      yield* sql`
        UPDATE slp_learning_jobs SET state = 'STOPPED', updated_at = ${now}
        WHERE job_id = ${jobId} AND state NOT IN ('REJECTED', 'STOPPED')
      `;
    },
    storeError,
  );

  return { createJob, claimJob, propose, freezeEvaluation, recordEvaluation, readProposal, stopJob };
}

export class SlpLearning extends Context.Service<
  SlpLearning,
  ReturnType<typeof makeSlpLearning>
>()("t3/slp/learning/SlpLearning") {}
