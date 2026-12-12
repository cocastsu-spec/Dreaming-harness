// @effect-diagnostics-next-line nodeBuiltinImport:off -- Bind opaque orchestration IDs to portable archive references.
import { createHash } from "node:crypto";
import { AuthOrchestrationOperateScope, ProjectId, RunId, SlpCommandError, ThreadId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import packageJson from "../../../package.json" with { type: "json" };
import type { AuthenticatedSession } from "../../auth/EnvironmentAuth.ts";
import type { ProjectionStoreV2 } from "../../orchestration-v2/ProjectionStore.ts";
import { slpEvidenceArchiveRoot, slpEvidencePrincipalId, slpEvidenceReaders } from "./EvidenceAuthority.ts";
import type { EvidenceTrace } from "./EvidenceOracle.ts";
import { makeEvidencePublisher, type EvidenceOperation } from "./EvidencePublication.ts";
import { isEvidenceId } from "./EvidenceScalars.ts";
import { makeSlpEffectReadback } from "./SlpEffectReadback.ts";

const digest = Schema.String.check(Schema.isPattern(/^sha256:[0-9a-f]{64}$/u));
const decodeConfig = Schema.decodeUnknownSync(
  Schema.fromJsonString(Schema.Struct({
    endpoint: Schema.String,
    targetMode: Schema.Literals(["LIVE", "LOCAL_FIXTURE"]),
    candidateCommit: Schema.String.check(Schema.isPattern(/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/u)),
    specDigest: digest,
    fixtureDigest: digest,
    toolchainManifestDigest: digest,
    permissionManifestDigest: digest,
    canaries: Schema.Array(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(256))).check(Schema.isMaxLength(16)),
  })),
  { onExcessProperty: "error" },
);

interface Options {
  readonly sql: SqlClient;
  readonly projection: Pick<ProjectionStoreV2["Service"], "getThreadShell" | "getRun">;
  readonly secretsDir: string;
  readonly environmentId: string;
  readonly evaluationJson: string | undefined;
  readonly readersJson: string | undefined;
  readonly isActiveProject: (projectId: ProjectId) => Effect.Effect<boolean, unknown>;
  readonly proofControllers: ReadonlySet<string>;
  readonly projectLeads: ReadonlySet<string>;
}

interface AssignmentReadback {
  readonly missionId: string;
  readonly taskId: string | null;
  readonly attemptId: string | null;
  readonly generation: number;
  readonly eventSequence: number | null;
  readonly correlationId: string | null;
  readonly intentId: string;
  readonly threadId: string;
  readonly messageId: string | null;
  readonly state: string;
  readonly nativeReceiptRef: string | null;
  readonly runId: string | null;
}

function readAssignment(sql: SqlClient, environmentId: string, { projectId, operationId }: EvidenceOperation) {
  return sql<AssignmentReadback>`
    SELECT o.mission_id AS missionId, a.task_id AS taskId, a.attempt_id AS attemptId,
      i.generation, e.sequence AS eventSequence, e.correlation_id AS correlationId,
      i.intent_id AS intentId, i.thread_id AS threadId, i.message_id AS messageId,
      i.state, n.command_id AS nativeReceiptRef, i.native_run_id AS runId
    FROM slp_operations o
    JOIN slp_dispatch_intents i ON i.operation_id = o.operation_id AND i.project_id = o.project_id
      AND i.mission_id = o.mission_id AND i.generation = json_extract(o.receipt_json, '$.generation')
      AND i.intent_id IN (SELECT value FROM json_each(o.receipt_json, '$.intentIds'))
    JOIN slp_runtime_bindings b ON b.binding_id = i.binding_id AND b.project_id = i.project_id
      AND b.mission_id = i.mission_id AND b.thread_id = i.thread_id AND b.generation = i.generation
      AND b.environment_id = ${environmentId}
    LEFT JOIN slp_events e ON e.operation_id = o.operation_id AND e.project_id = o.project_id
      AND e.mission_id = o.mission_id AND e.action = o.action AND e.generation = i.generation
      AND e.sequence = json_extract(o.receipt_json, '$.eventSequence')
    LEFT JOIN slp_assignments a ON a.assignment_id = b.assignment_id AND a.project_id = b.project_id
      AND a.mission_id = b.mission_id AND a.generation = i.generation
    LEFT JOIN orchestration_command_receipts n ON n.command_id = i.native_receipt_ref
      AND n.aggregate_kind = 'thread' AND n.aggregate_id = i.thread_id AND n.status = 'accepted'
      AND (
        (n.command_id = i.command_id AND i.action = 'start' AND n.command_type = 'thread.create')
        OR (n.command_id = i.command_id AND i.action = 'continue' AND n.command_type = 'message.dispatch')
        OR (n.command_id = i.related_command_id AND n.command_type = 'message.dispatch')
      )
    WHERE o.project_id = ${projectId} AND o.operation_id = ${operationId}
      AND o.action = 'slp.task.assign' AND i.action IN ('start', 'continue')
    LIMIT 2
  `;
}

function configuredPublisher(options: Options) {
  if (options.evaluationJson === undefined) return undefined;
  const { endpoint, targetMode, canaries, toolchainManifestDigest, permissionManifestDigest, ...details } = decodeConfig(options.evaluationJson);
  const { environmentId, sql, projection } = options;
  const readEffects = makeSlpEffectReadback(endpoint);
  return makeEvidencePublisher({
    privateRoot: slpEvidenceArchiveRoot(options.secretsDir),
    environmentId,
    canaries,
    provenance: {
      ...details,
      environment: {
        os: process.platform,
        architecture: process.arch,
        hostAlias: environmentId,
        backend: "t3-orchestration-v2",
        backendVersion: packageJson.version,
        imageDigest: null,
        runtimeVersions: [{ kind: "node", version: process.versions.node, binaryDigest: null }],
        toolchainManifestDigest,
        permissionManifestDigest,
      },
    },
    isActiveProject: async (projectId) => {
      if (!(await Effect.runPromise(options.isActiveProject(ProjectId.make(projectId))))) {
        throw new SlpCommandError({ code: "SCOPE_DENIED" });
      }
      return true;
    },
    readersForProject: slpEvidenceReaders(options.readersJson),
    async evaluate(operation) {
      const { projectId, operationId } = operation;
      const rows = await Effect.runPromise(readAssignment(sql, environmentId, operation));
      const row = rows[0];
      if (rows.length !== 1 || row === undefined || !isEvidenceId(row.messageId)) {
        throw new SlpCommandError({ code: "SCOPE_DENIED" });
      }
      const { missionId, taskId, attemptId, generation, correlationId, intentId, messageId } = row;
      const target = { targetId: intentId, generation };
      const runId = Schema.is(RunId)(row.runId) ? row.runId : undefined;
      const readProjection = Effect.gen(function* () {
        if (!isEvidenceId(row.threadId) || runId === undefined) return undefined;
        const threadId = ThreadId.make(row.threadId);
        const shell = yield* projection.getThreadShell(threadId);
        if (shell?.projectId !== projectId || shell.deletedAt !== null) return undefined;
        const run = yield* projection.getRun(threadId, runId);
        return run?.id === runId && run.threadId === threadId && run.userMessageId === messageId
          ? run
          : undefined;
      }).pipe(Effect.orElseSucceed(() => undefined));
      const [run, effects] = await Promise.all([
        Effect.runPromise(readProjection),
        readEffects({ environmentId, projectId, operationId, businessKey: messageId }),
      ]);
      const identity = { traceId: operationId, operationId, correlationId, projectId, missionId, taskId, attemptId, generation };
      const stages = ["OWNER", "INTENT", "NATIVE_RECEIPT", "PROJECTION", "EFFECT"] as const;
      const ownerPresent = row.eventSequence !== null && correlationId !== null && taskId !== null && attemptId !== null;
      const accepted = row.state === "ACCEPTED" && isEvidenceId(row.nativeReceiptRef) && runId !== undefined;
      const spans: EvidenceTrace[] = [];
      if (correlationId !== null) {
        const bound = { ...identity, correlationId };
        if (ownerPresent) spans.push({ ...bound, stage: "OWNER", parentSpanId: null, spanId: "owner", proofRef: `slp:event:${row.eventSequence}` });
        spans.push({ ...bound, stage: "INTENT", parentSpanId: "owner", spanId: "intent", proofRef: intentId });
        if (isEvidenceId(row.nativeReceiptRef)) spans.push({ ...bound, stage: "NATIVE_RECEIPT", parentSpanId: "intent", spanId: "receipt", proofRef: row.nativeReceiptRef });
        if (run !== undefined) {
          // Native run IDs can contain escaped delimiters. Do not decode or truncate them.
          const digest = createHash("sha256").update(JSON.stringify([environmentId, projectId, run.threadId, run.id])).digest("hex");
          spans.push({ ...bound, stage: "PROJECTION", parentSpanId: "receipt", spanId: "projection", proofRef: `run:sha256:${digest}` });
        }
        if (effects !== null) spans.push({ ...bound, stage: "EFFECT", parentSpanId: "projection", spanId: "effect", proofRef: messageId });
      }
      return {
        expected: { ...target, state: "COMMITTED", committed: [{ businessKey: messageId, count: 1 }] },
        observed: {
          owner: ownerPresent ? { ...target, state: accepted ? "COMMITTED" : row.state } : null,
          projection: run === undefined ? null : { ...target, state: run.status === "completed" ? "COMMITTED" : run.status },
          effects,
        },
        ownerStatus: row.state,
        projectionStatus: run?.status ?? null,
        trace: { identity, stages, spans },
        targetMode,
      };
    },
  });
}

export function makeSlpEvidenceEvaluationHandler(options: Options) {
  let publish: ReturnType<typeof configuredPublisher>;
  try {
    publish = configuredPublisher(options);
  } catch {
    publish = undefined;
  }
  return (session: AuthenticatedSession | undefined, operation: EvidenceOperation) => {
    if (
      publish === undefined || session?.method !== "dpop-access-token" || !session.proofKeyThumbprint ||
      !session.scopes.includes(AuthOrchestrationOperateScope)
    ) return Effect.fail(new SlpCommandError({ code: "SCOPE_DENIED" }));
    const principalId = slpEvidencePrincipalId(session.proofKeyThumbprint);
    const key = JSON.stringify([operation.projectId, principalId]);
    if (!options.proofControllers.has(key) || options.projectLeads.has(key)) {
      return Effect.fail(new SlpCommandError({ code: "SCOPE_DENIED" }));
    }
    const admittedPublisher = publish;
    return Effect.tryPromise({
      try: () => admittedPublisher(operation),
      catch: (cause) => cause instanceof SlpCommandError ? cause : new SlpCommandError({ code: "STORE_ERROR" }),
    });
  };
}
