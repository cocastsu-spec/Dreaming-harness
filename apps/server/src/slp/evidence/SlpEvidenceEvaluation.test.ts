// @effect-diagnostics nodeBuiltinImport:off -- The fixture independently serves target observations and hashes archived bytes.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  AuthEvidenceReadScope,
  AuthOrchestrationOperateScope,
  AuthSessionId,
  EventId,
  MessageId,
  NodeId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  RunId,
  ThreadId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { SqlClient } from "effect/sql/SqlClient";
import { it } from "vite-plus/test";

import type { AuthenticatedSession } from "../../auth/EnvironmentAuth.ts";
import * as ProjectionStore from "../../orchestration-v2/ProjectionStore.ts";
import * as Sqlite from "../../persistence/Sqlite.ts";
import { makeEvidenceTargetFixture } from "../testing/EvidenceTargetFixture.ts";
import { slpEvidenceArchiveRoot, slpEvidencePrincipalId } from "./EvidenceAuthority.ts";
import { makeSlpEvidenceEvaluationHandler } from "./SlpEvidenceEvaluation.ts";
import { makeSlpEvidenceReader } from "./SlpEvidenceReader.ts";

const projectId = ProjectId.make("project:evaluation");
const environmentId = "environment:evaluation";
const missionId = "mission:evaluation";
const canary = "synthetic-evaluator-private-header-a849f1";
const providerInstanceId = ProviderInstanceId.make("codex");
const modelSelection = { instanceId: providerInstanceId, model: "fixture" };
const readerThumbprint = "A".repeat(43);
const controllerThumbprint = "B".repeat(43);
const digest = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex");
const isActiveProject = (project: ProjectId) => Effect.succeed(project === projectId);
const readersJson = JSON.stringify([{ projectId, proofKeyThumbprint: readerThumbprint }]);

function session(
  proofKeyThumbprint: string,
  scopes: AuthenticatedSession["scopes"],
): AuthenticatedSession {
  return {
    sessionId: AuthSessionId.make(`session:${proofKeyThumbprint}`),
    method: "dpop-access-token",
    subject: "synthetic",
    proofKeyThumbprint,
    scopes,
  };
}

function assignment(name: string) {
  return {
    operationId: `operation:${name}`,
    intentId: `intent:${name}`,
    taskId: `task:${name}`,
    attemptId: `attempt:${name}`,
    threadId: ThreadId.make(`thread:${name}`),
    runId: RunId.make(`run:${name}`),
    messageId: MessageId.make(`message:${name}`),
    correlationId: `correlation:${name}`,
  };
}

const seed = Effect.fn("seedSlpEvidenceAssignment")(function* (
  row: ReturnType<typeof assignment>,
  status: "running" | "completed",
) {
  const sql = yield* SqlClient;
  const projection = yield* ProjectionStore.ProjectionStoreV2;
  const now = yield* DateTime.now;
  const timestamp = DateTime.formatIso(now);
  const { taskId, attemptId, intentId, operationId, threadId, runId, messageId, correlationId } = row;
  const assignmentId = `assignment:${operationId}`;
  const bindingId = `binding:${operationId}`;
  const commandId = `command:${operationId}`;
  const action = "slp.task.assign";
  const generation = 3;
  yield* sql.withTransaction(Effect.gen(function* () {
    yield* sql`INSERT OR IGNORE INTO slp_missions VALUES
      (${projectId}, ${missionId}, 'lead:fixture', 'Synthetic', 'test', 1, ${generation}, 'RUNNING')`;
    yield* sql`INSERT INTO slp_tasks VALUES (${projectId}, ${missionId}, ${taskId}, ${attemptId}, 'ASSIGNED')`;
    yield* sql`INSERT INTO slp_attempts VALUES (${projectId}, ${missionId}, ${taskId}, ${attemptId})`;
    yield* sql`INSERT INTO slp_assignments VALUES
      (${assignmentId}, ${projectId}, ${missionId}, ${taskId}, ${attemptId}, 'engineer:fixture', 'workspace:fixture', ${generation}, 1)`;
    yield* sql`INSERT INTO slp_runtime_bindings (
      binding_id, project_id, mission_id, assignment_id, environment_id, thread_id, generation,
      grant_revision, account_use_grant_ref, resource_lease_ref, native_run_id
    ) VALUES (
      ${bindingId}, ${projectId}, ${missionId}, ${assignmentId}, ${environmentId}, ${threadId}, ${generation},
      1, 'grant:fixture', 'lease:fixture', ${runId}
    )`;
    const [event] = yield* sql<{ sequence: number }>`INSERT INTO slp_events (
      project_id, mission_id, operation_id, correlation_id, action, generation, occurred_at
    ) VALUES (${projectId}, ${missionId}, ${operationId}, ${correlationId}, ${action}, ${generation}, ${timestamp})
      RETURNING sequence`;
    assert.ok(event);
    const receipt = JSON.stringify({
      schemaVersion: 1, operationId, projectId, missionId, action, version: 1, generation,
      eventSequence: event.sequence, intentIds: [intentId],
    });
    yield* sql`INSERT INTO slp_operations VALUES (
      ${operationId}, ${projectId}, ${missionId}, 'lead:fixture', ${action}, ${operationId}, 'fixture-hash', ${receipt}
    )`;
    yield* sql`INSERT INTO slp_dispatch_intents (
      intent_id, operation_id, binding_id, project_id, mission_id, generation, action, state,
      thread_id, command_id, message_id, frozen_json, forward_payload_digest, available_at,
      native_receipt_ref, native_run_id
    ) VALUES (
      ${intentId}, ${operationId}, ${bindingId}, ${projectId}, ${missionId}, ${generation}, 'start', 'ACCEPTED',
      ${threadId}, ${commandId}, ${messageId}, ${JSON.stringify({ privateHeader: canary })},
      'fixture-hash', ${timestamp}, ${commandId}, ${runId}
    )`;
    yield* sql`INSERT INTO orchestration_command_receipts (
      command_id, aggregate_kind, aggregate_id, command_type, accepted_at, result_sequence, status
    ) VALUES (${commandId}, 'thread', ${threadId}, 'thread.create', ${timestamp}, 1, 'accepted')`;
  }));
  yield* projection.apply({
    id: EventId.make(`event:thread:${threadId}`),
    type: "thread.created",
    threadId,
    occurredAt: now,
    payload: {
      id: threadId,
      projectId,
      title: "Synthetic evaluation",
      createdBy: "user",
      creationSource: "web",
      providerInstanceId,
      modelSelection,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      activeProviderThreadId: null,
      lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: threadId },
      forkedFrom: null,
      createdAt: now,
      updatedAt: now,
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
    },
  });
  const nodeId = NodeId.make(`node:${runId}`);
  yield* projection.apply({
    id: EventId.make(`event:run:${runId}`),
    type: "run.created",
    occurredAt: now,
    threadId,
    runId,
    nodeId,
    driver: ProviderDriverKind.make("codex"),
    providerInstanceId,
    payload: {
      id: runId, threadId, ordinal: 1, providerInstanceId, modelSelection,
      providerThreadId: null, userMessageId: messageId, rootNodeId: nodeId, activeAttemptId: null,
      status, requestedAt: now, startedAt: now, completedAt: status === "completed" ? now : null,
      checkpointId: null, contextHandoffId: null,
    },
  });
});

it("publishes scoped failed and passing evaluations from real stores and an independent target", async () => {
  const failedRow = assignment("failed");
  const passedRow = {
    ...assignment("rerun"),
    runId: RunId.make(
      "run:thread:workflow%3A674a5f732fdc43e94cebb90dc3a66fdf47039e19377b9af656cbcfbe7520957f:ordinal:1",
    ),
  };
  const target = makeEvidenceTargetFixture({ duplicateBusinessKey: failedRow.messageId });
  const businessKeys = new Map([failedRow, passedRow].map((row) => [row.operationId, row.messageId]));
  for (const messageId of businessKeys.values()) {
    target.submit(messageId);
    target.submit(messageId);
  }
  const readbacks: string[] = [];
  const server = createServer((request, response) => {
    const { pathname, searchParams } = new URL(request.url ?? "", "http://127.0.0.1");
    const operationId = searchParams.get("operationId");
    const businessKey = operationId === null ? undefined : businessKeys.get(operationId);
    if (
      request.method !== "GET" || pathname !== "/readback" || operationId === null ||
      searchParams.get("environmentId") !== environmentId || searchParams.get("projectId") !== projectId ||
      businessKey !== searchParams.get("businessKey")
    ) {
      response.writeHead(404).end();
      return;
    }
    const observation = target.readback().find((effect) => effect.businessKey === businessKey);
    assert.ok(observation);
    readbacks.push(operationId);
    response.writeHead(200, { "content-type": "application/json" })
      .end(JSON.stringify({ environmentId, projectId, operationId, ...observation }));
  });
  const output = process.env.W02C_EVALUATION_OUTPUT;
  const provenance = process.env.W02C_EVALUATION_PROVENANCE;
  assert.ok(output === undefined || provenance !== undefined, "Retained evidence needs run provenance");
  const secretsDir = await mkdtemp(join(output ?? tmpdir(), "slp-evidence-evaluation-"));
  const archiveRoot = slpEvidenceArchiveRoot(secretsDir);
  try {
    await mkdir(archiveRoot, { mode: 0o700 });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    await Effect.runPromise(Effect.gen(function* () {
      yield* seed(failedRow, "running");
      yield* seed(passedRow, "completed");
      const sql = yield* SqlClient;
      const projection = yield* ProjectionStore.ProjectionStoreV2;
      const manifestDigest = `sha256:${"a".repeat(64)}`;
      const evaluate = makeSlpEvidenceEvaluationHandler({
        sql, projection, secretsDir, environmentId, readersJson, isActiveProject,
        evaluationJson: provenance === undefined
          ? JSON.stringify({
              endpoint: `http://127.0.0.1:${address.port}/readback`,
              targetMode: "LOCAL_FIXTURE", canaries: [canary],
              candidateCommit: "a".repeat(40), specDigest: manifestDigest, fixtureDigest: manifestDigest,
              toolchainManifestDigest: manifestDigest, permissionManifestDigest: manifestDigest,
            })
          : JSON.stringify({
              ...JSON.parse(provenance),
              endpoint: `http://127.0.0.1:${address.port}/readback`,
              targetMode: "LOCAL_FIXTURE", canaries: [canary],
            }),
        proofControllers: new Set([JSON.stringify([projectId, slpEvidencePrincipalId(controllerThumbprint)])]),
        projectLeads: new Set(),
      });
      const controller = session(controllerThumbprint, [AuthOrchestrationOperateScope]);
      const reader = session(readerThumbprint, [AuthEvidenceReadScope]);
      const read = makeSlpEvidenceReader({ secretsDir, environmentId, readersJson, isActiveProject });
      const request = { projectId, operationId: failedRow.operationId };
      const denied = yield* evaluate(reader, request).pipe(Effect.flip);
      assert.equal(denied.code, "SCOPE_DENIED");
      assert.deepEqual(readbacks, []);
      const failed = yield* evaluate(controller, request);
      const passed = yield* evaluate(controller, { projectId, operationId: passedRow.operationId });
      assert.notEqual(failed.executionId, passed.executionId);
      assert.equal(failed.verdict, "FAIL");
      assert.equal(passed.verdict, "PASS");
      assert.deepEqual(readbacks, [failedRow.operationId, passedRow.operationId]);

      for (const [result, row] of [[failed, failedRow], [passed, passedRow]] as const) {
        const key = { schemaVersion: 1, projectId, executionId: result.executionId };
        const artifactRequest = { ...key, artifactId: "evaluation:oracle" };
        const manifest = yield* read(reader, key);
        const artifact = yield* read(reader, artifactRequest);
        assert.ok(manifest.status === "available" && manifest.kind === "manifest");
        assert.ok(artifact.status === "available" && artifact.kind === "artifact");
        assert.equal(manifest.archiveDigest, result.archiveDigest);
        assert.equal(manifest.manifest.verdict, result.verdict);
        assert.equal(artifact.archiveDigest, result.archiveDigest);
        const bundleDirectory = digest(JSON.stringify([environmentId, projectId, result.executionId]));
        const bundle = yield* Effect.promise(() => readFile(join(archiveRoot, bundleDirectory, "bundle.json")));
        const bytes = Buffer.from(artifact.contentBase64, "base64");
        assert.equal(`sha256:${digest(bundle)}`, result.archiveDigest);
        assert.equal(`sha256:${digest(bytes)}`, artifact.artifact.digest);
        assert.equal(bundle.includes(canary), false);
        assert.equal(bytes.includes(canary), false);
        const report = JSON.parse(bytes.toString("utf8"));
        assert.equal(report.trace.identity.correlationId, row.correlationId);
        assert.equal(report.trace.identity.attemptId, row.attemptId);
        assert.equal(report.trace.status, "COMPLETE");
        assert.ok(report.trace.proofRefs.includes(`command:${row.operationId}`));
        const projectionDigest = digest(JSON.stringify([environmentId, projectId, row.threadId, row.runId]));
        assert.ok(report.trace.proofRefs.includes(`run:sha256:${projectionDigest}`));
        assert.equal(report.trace.proofRefs.includes(row.runId), false);
        assert.deepEqual(report.expected.committed, [{ businessKey: row.messageId, count: 1 }]);
        assert.deepEqual(report.actual.effects, [{ businessKey: row.messageId, rawRequests: 2, committed: result.verdict === "PASS" ? 1 : 2 }]);
        assert.equal(report.actual.projectionStatus, result.verdict === "PASS" ? "completed" : "running");
        assert.deepEqual(report.issues, result.verdict === "PASS" ? [] : ["PROJECTION_MISMATCH", "COMMITTED_EFFECT_MISMATCH"]);
        assert.deepEqual(yield* read(undefined, artifactRequest), { schemaVersion: 1, status: "unavailable" });
        const wrongReader = session("C".repeat(43), [AuthEvidenceReadScope]);
        assert.deepEqual(yield* read(wrongReader, artifactRequest), { schemaVersion: 1, status: "unavailable" });
        assert.deepEqual(yield* read(reader, { ...artifactRequest, projectId: "project:other" }), { schemaVersion: 1, status: "unavailable" });
        const foreign = makeSlpEvidenceReader({ secretsDir, environmentId: "environment:other", readersJson, isActiveProject });
        assert.deepEqual(yield* foreign(reader, artifactRequest), { schemaVersion: 1, status: "unavailable" });
      }
    }).pipe(Effect.provide(ProjectionStore.layer.pipe(Layer.provideMerge(Sqlite.layerMemory)))));
  } finally {
    if (server.listening) await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
    if (output === undefined) await rm(secretsDir, { recursive: true, force: true });
  }
});
