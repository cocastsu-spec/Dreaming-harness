import {
  SLP_MAX_REVIEW_ROUNDS,
  SlpCommandError,
  SlpMissionGraph,
  type SlpRoleCommand,
  type SlpCommand,
  type SlpEvidencePublication,
  type SlpMissionCompletion,
  type SlpMissionOutputManifest,
  type SlpMissionReadback,
  type SlpMissionReadTarget,
  type SlpTaskAcceptance,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import {
  evaluateMissionCompletion,
  evaluateTaskDependencies,
  validateMissionGraph,
  type AcceptedTask,
  type TaskArtifactPin,
} from "../domain/missions/MissionGraph.ts";
import { slpProofDigest, type CapturedSlpArtifact } from "../domain/missions/MissionProof.ts";
import { makeSlpRoleAuthority } from "./SlpRoleAuthority.ts";
import { makeSlpMissionProofStore, matchesExecutedCriterion } from "./SlpMissionProofStore.ts";
import type { SlpIntentStore } from "./SlpIntentStore.ts";
import type { SlpRuntimeBindings } from "./SlpRuntimeBindings.ts";

type Scope = Pick<SlpMissionReadTarget, "projectId" | "missionId">;
type AttemptTarget = Scope & { readonly taskId: string; readonly attemptId: string };
type Attempt = SlpMissionReadback["attempts"][number];
type Handback = NonNullable<Attempt["handback"]>;
type Review = NonNullable<Attempt["review"]>;
type Decision = NonNullable<Review["decision"]>;
type AttemptSnapshot = Omit<Attempt, "handback" | "review" | "acceptance">;
type ReviewCommand = Exclude<
  SlpCommand,
  | SlpRoleCommand
  | { action: "slp.mission.create" | "slp.mission.stop" | "slp.task.stop" | "slp.task.assign" }
>;

interface AttemptRow extends Omit<AttemptSnapshot, "dependencies" | "revision"> {
  readonly dependenciesJson: string;
  readonly revisionJson: string | null;
  readonly handbackJson: string | null;
  readonly reviewId: string | null;
  readonly reviewerId: string | null;
  readonly requestJson: string | null;
  readonly decisionJson: string | null;
  readonly acceptanceJson: string | null;
}

const deny = (code: SlpCommandError["code"], detail?: string) =>
  new SlpCommandError(detail === undefined ? { code } : { code, detail });
const decodeGraph = Schema.decodeEffect(Schema.fromJsonString(SlpMissionGraph));
const unpack = <A>(value: string | null): A | null =>
  value === null ? null : (JSON.parse(value) as A);

function taskContractKey(task: SlpMissionGraph["tasks"][number] | undefined) {
  return (
    task &&
    JSON.stringify({
      ...task,
      criteriaIds: task.criteriaIds.toSorted(),
      dependencies: task.dependencies.toSorted((a, b) =>
        a.taskId < b.taskId ? -1 : a.taskId === b.taskId ? 0 : 1,
      ),
    })
  );
}

export function makeSlpMissionReviewStore(
  sql: SqlClient,
  intents: SlpIntentStore,
  bindings: SlpRuntimeBindings,
) {
  const proofs = makeSlpMissionProofStore(sql);
  const columns = sql`
    task_id AS taskId, attempt_id AS attemptId, previous_attempt_id AS previousAttemptId,
    assignment_id AS assignmentId, engineer_id AS engineerId, workspace_ref AS workspaceRef,
    graph_version AS graphVersion, base_commit AS baseCommit, contract_version AS contractVersion, criterion_version AS criterionVersion,
    dependencies_json AS dependenciesJson, revision_json AS revisionJson,
    handback_json AS handbackJson, review_id AS reviewId, reviewer_id AS reviewerId,
    review_request_json AS requestJson, review_decision_json AS decisionJson, acceptance_json AS acceptanceJson
  `;
  const exact = ({ projectId, missionId, taskId, attemptId }: AttemptTarget) => sql`
    project_id = ${projectId} AND mission_id = ${missionId} AND task_id = ${taskId} AND attempt_id = ${attemptId}
  `;
  const missionScope = ({ projectId, missionId }: Scope) =>
    sql`project_id = ${projectId} AND mission_id = ${missionId}`;
  const taskScope = (target: AttemptTarget) =>
    sql`${missionScope(target)} AND task_id = ${target.taskId}`;

  const latestGraph = Effect.fn("SlpMissionReviewStore.latestGraph")(function* (target: Scope) {
    const [row] = yield* sql<{ graph: string }>`
      SELECT graph_json AS graph FROM slp_mission_graphs WHERE ${missionScope(target)}
      ORDER BY graph_version DESC LIMIT 1
    `;
    return row === undefined ? undefined : yield* decodeGraph(row.graph);
  });
  const completion = Effect.fn("SlpMissionReviewStore.completion")(function* (target: Scope) {
    const [row] = yield* sql<{ completion: string; manifest: string }>`
      SELECT completion_json AS completion, manifest_json AS manifest
      FROM slp_mission_completions WHERE ${missionScope(target)}
    `;
    return row === undefined
      ? null
      : {
          record: unpack<SlpMissionCompletion>(row.completion)!,
          manifest: {
            manifest: unpack<SlpMissionOutputManifest>(row.manifest)!,
            digest: slpProofDigest(row.manifest),
          },
        };
  });
  const attempt = Effect.fn("SlpMissionReviewStore.attempt")(function* (target: AttemptTarget) {
    const [row] = yield* sql<AttemptRow>`
      SELECT ${columns} FROM slp_mission_review_attempts WHERE ${exact(target)}
    `;
    return row;
  });
  const acceptedTasks = Effect.fn("SlpMissionReviewStore.acceptedTasks")(function* (target: Scope) {
    const { projectId, missionId } = target;
    const rows = yield* sql<{ currentAttemptId: string; status: string; acceptance: string }>`
      SELECT t.current_attempt_id AS currentAttemptId, t.status, a.acceptance_json AS acceptance
      FROM slp_tasks t JOIN slp_mission_review_attempts a
        ON t.project_id = a.project_id AND t.mission_id = a.mission_id
        AND t.task_id = a.task_id AND t.current_attempt_id = a.attempt_id
      WHERE t.project_id = ${projectId} AND t.mission_id = ${missionId} AND a.acceptance_json IS NOT NULL
    `;
    return rows.map(({ currentAttemptId, status, acceptance }): AcceptedTask => ({
      ...unpack<SlpTaskAcceptance>(acceptance)!,
      currentAttemptId,
      status,
    }));
  });

  const outputManifest = Effect.fn("SlpMissionReviewStore.outputManifest")(function* (
    graph: SlpMissionGraph,
  ) {
    const facts = yield* acceptedTasks(graph);
    const current = new Map(facts.map((fact) => [fact.taskId, fact]));
    const requiredTasks: TaskArtifactPin[] = [];
    for (const taskId of graph.requiredTasks.toSorted()) {
      const fact = current.get(taskId);
      if (
        fact?.status !== "ACCEPTED" ||
        fact.currentAttemptId !== fact.attemptId ||
        evaluateTaskDependencies(graph, taskId, facts, fact.dependencies).kind !== "ready"
      )
        return null;
      const { attemptId, contractVersion, criterionVersion, acceptedCommit, artifactDigest } = fact;
      const target = { projectId: graph.projectId, missionId: graph.missionId, taskId, attemptId };
      const row = yield* attempt(target);
      const handback = row && unpack<Handback>(row.handbackJson);
      if (
        !handback ||
        handback.commit !== acceptedCommit ||
        handback.artifactDigest !== artifactDigest ||
        !(yield* artifactIsRetained(target, handback))
      )
        return null;
      requiredTasks.push({
        taskId,
        attemptId,
        contractVersion,
        criterionVersion,
        acceptedCommit,
        artifactDigest,
      });
    }
    const manifest: SlpMissionOutputManifest = {
      projectId: graph.projectId,
      missionId: graph.missionId,
      schemaVersion: 1,
      graphVersion: graph.graphVersion,
      requiredTasks,
    };
    return { manifest, digest: slpProofDigest(JSON.stringify(manifest)) };
  });

  const dependencyPins = Effect.fn("SlpMissionReviewStore.dependencyPins")(function* (
    graph: SlpMissionGraph,
    taskId: string,
    frozen?: readonly TaskArtifactPin[],
  ) {
    const result = evaluateTaskDependencies(graph, taskId, yield* acceptedTasks(graph), frozen);
    if (result.kind === "blocked") {
      return yield* deny(
        "DEPENDENCY_BLOCKED",
        "taskId" in result ? `${result.reason}: ${result.taskId}` : result.reason,
      );
    }
    return result.dependencies;
  });

  const upsertGraph = Effect.fn("SlpMissionReviewStore.updateGraph")(function* (
    target: Scope,
    proposed: SlpMissionGraph,
    operationId: string,
  ) {
    const result = validateMissionGraph(proposed);
    if (proposed.projectId !== target.projectId || proposed.missionId !== target.missionId) {
      return yield* deny("SCOPE_DENIED");
    }
    if (result.kind === "invalid") return yield* deny("INVALID_GRAPH", result.reason);
    const previous = yield* latestGraph(target);
    if (proposed.graphVersion !== (previous?.graphVersion ?? 0) + 1) {
      return yield* deny("VERSION_CONFLICT");
    }
    const started = yield* sql<{
      taskId: string;
    }>`SELECT task_id AS taskId FROM slp_tasks WHERE ${missionScope(target)}`;
    const r1 = yield* makeSlpRoleAuthority(sql).exists(target);
    if (r1 && started.length > 0)
      return yield* deny("VERSION_CONFLICT", "Task graph is frozen after the first assignment.");
    if (r1) {
      for (const { taskId } of proposed.tasks) {
        yield* sql`INSERT INTO slp_task_lineages(task_lineage_id,project_id,mission_id,task_id)
          VALUES('slp:lineage:' || lower(hex(randomblob(16))),${target.projectId},${target.missionId},${taskId}) ON CONFLICT DO NOTHING`;
      }
    }
    const oldTasks = new Map(previous?.tasks.map((task) => [task.taskId, task]));
    const newTasks = new Map(proposed.tasks.map((task) => [task.taskId, task]));
    const oldCriteria = new Map(previous?.criteria.map((criterion) => [criterion.id, criterion]));
    const newCriteria = new Map(proposed.criteria.map((criterion) => [criterion.id, criterion]));
    if (
      started.length > 0 &&
      previous &&
      (JSON.stringify(previous.requiredTasks.toSorted()) !==
        JSON.stringify(proposed.requiredTasks.toSorted()) ||
        JSON.stringify(previous.integrationCriteria.toSorted()) !==
          JSON.stringify(proposed.integrationCriteria.toSorted()) ||
        previous.integrationCriteria.some(
          (id) => JSON.stringify(oldCriteria.get(id)) !== JSON.stringify(newCriteria.get(id)),
        ))
    ) {
      return yield* deny(
        "VERSION_CONFLICT",
        "Mission completion criteria are frozen after assignment.",
      );
    }
    for (const { taskId } of started) {
      const existing = oldTasks.get(taskId);
      if (
        !existing ||
        taskContractKey(existing) !== taskContractKey(newTasks.get(taskId)) ||
        existing.criteriaIds.some(
          (id) => JSON.stringify(oldCriteria.get(id)) !== JSON.stringify(newCriteria.get(id)),
        )
      ) {
        return yield* deny(
          "VERSION_CONFLICT",
          "An assigned task contract and its criteria are frozen.",
        );
      }
    }
    yield* sql`
      INSERT INTO slp_mission_graphs (project_id, mission_id, graph_version, operation_id, graph_json)
      VALUES (${target.projectId}, ${target.missionId}, ${proposed.graphVersion}, ${operationId}, ${JSON.stringify(proposed)})
    `;
  });

  // Integration is the sole graph extension after dispatch. Derive it entirely from
  // the frozen graph and accepted source facts, including every source test on the stage.
  const stageGraph = Effect.fn("SlpMissionReviewStore.stageGraph")(function* (
    command: Extract<SlpRoleCommand, { action: "slp.integration.assign" }>,
  ) {
    const { target, payload } = command;
    const graph = yield* latestGraph(target);
    if (!graph || graph.tasks.some((task) => task.taskId === target.taskId))
      return yield* deny("INVALID_GRAPH");
    const manifest = yield* outputManifest(graph);
    const sources = manifest?.manifest.requiredTasks;
    if (!sources?.length || sources.length !== payload.acceptedHeads.length ||
        new Set(payload.acceptedHeads.map((pin) => pin.taskId)).size !== sources.length ||
        payload.acceptedHeads.some((pin) => !sources.some((source) =>
          source.taskId === pin.taskId && source.attemptId === pin.attemptId &&
          source.acceptedCommit === pin.acceptedCommit && source.artifactDigest === pin.artifactDigest &&
          source.contractVersion === pin.contractVersion && source.criterionVersion === pin.criterionVersion)))
      return yield* deny("STALE_EVIDENCE");
    if (!graph.integrationCriteria.length || !payload.criteriaIds.length ||
        payload.criteriaIds.some((id) => !graph.criteria.some((criterion) => criterion.id === id)))
      return yield* deny("INVALID_GRAPH");
    const criteriaIds = [...new Set([
      ...graph.tasks.filter((task) => graph.requiredTasks.includes(task.taskId)).flatMap((task) => task.criteriaIds),
      ...graph.integrationCriteria, ...payload.criteriaIds,
    ])];
    const stage = {
      projectId: target.projectId, missionId: target.missionId, taskId: target.taskId,
      contractVersion: 1, criterionVersion: 1, criteriaIds,
      dependencies: payload.acceptedHeads.map(({ taskId, contractVersion }) => ({ taskId, contractVersion })),
    };
    const next = { ...graph, graphVersion: graph.graphVersion + 1,
      tasks: [...graph.tasks, stage], requiredTasks: [...graph.requiredTasks, stage.taskId] };
    if (validateMissionGraph(next).kind === "invalid") return yield* deny("INVALID_GRAPH");
    return next;
  });

  const assignmentTarget = Effect.fn("SlpMissionReviewStore.assignmentTarget")(function* (
    target: AttemptTarget,
  ) {
    const graph = yield* latestGraph(target);
    if (graph === undefined) return undefined;
    const task = graph.tasks.find((entry) => entry.taskId === target.taskId);
    if (!task)
      return yield* deny("INVALID_GRAPH", "Assignment task is not declared by the Mission graph.");
    const prior = yield* attempt(target);
    const dependencies = yield* dependencyPins(
      graph,
      task.taskId,
      prior && unpack<readonly TaskArtifactPin[]>(prior.dependenciesJson)!,
    );
    return { graph, task, prior, dependencies };
  });

  const validateInitialAssignment = Effect.fn("SlpMissionReviewStore.validateInitialAssignment")(
    function* (target: AttemptTarget, assignmentId: string) {
      const [claimed] = yield* sql`
      SELECT 1 FROM slp_tasks WHERE ${taskScope(target)}
      UNION ALL SELECT 1 FROM slp_assignments WHERE assignment_id = ${assignmentId}
      LIMIT 1
    `;
      if (claimed) return yield* deny("VERSION_CONFLICT");
      if ((yield* assignmentTarget(target)) === undefined)
        return yield* deny("INVALID_GRAPH", "Initial assignment requires a Mission graph.");
    },
  );

  const prepareAssignment = Effect.fn("SlpMissionReviewStore.prepareAssignment")(function* (
    command: Extract<SlpCommand, { action: "slp.task.assign" }>,
  ) {
    const { target, payload } = command;
    const prepared = yield* assignmentTarget(target);
    if (prepared === undefined) return undefined;
    const { graph, task, prior, dependencies } = prepared;
    if (prior) {
      const [current] = yield* sql<{ status: string }>`
        SELECT status FROM slp_tasks WHERE ${taskScope(target)} AND current_attempt_id = ${target.attemptId}
      `;
      if (current?.status !== "ASSIGNED") return yield* deny("VERSION_CONFLICT");
      return undefined;
    }
    return {
      taskId: task.taskId,
      attemptId: target.attemptId,
      previousAttemptId: null,
      graphVersion: graph.graphVersion,
      contractVersion: task.contractVersion,
      criterionVersion: task.criterionVersion,
      ...payload,
      dependencies,
      criteria: graph.criteria.filter((criterion) => task.criteriaIds.includes(criterion.id)),
      revision: null,
    } satisfies Omit<AttemptSnapshot, "baseCommit"> & { criteria: SlpMissionGraph["criteria"] };
  });

  const recordAssignment = (target: Scope, data: AttemptSnapshot) => sql`
    INSERT INTO slp_mission_review_attempts (
      project_id, mission_id, task_id, attempt_id, previous_attempt_id,
      graph_version, base_commit, contract_version, criterion_version, assignment_id, engineer_id, workspace_ref,
      dependencies_json, revision_json
    ) VALUES (
      ${target.projectId}, ${target.missionId}, ${data.taskId}, ${data.attemptId}, ${data.previousAttemptId},
      ${data.graphVersion}, ${data.baseCommit}, ${data.contractVersion}, ${data.criterionVersion}, ${data.assignmentId},
      ${data.engineerId}, ${data.workspaceRef}, ${JSON.stringify(data.dependencies)},
      ${data.revision === null ? null : JSON.stringify(data.revision)}
    )
  `;

  const participantCanCommit = Effect.fn("SlpMissionReviewStore.participantCanCommit")(function* (
    command: Extract<SlpCommand, { action: "slp.task.handback" | "slp.review.record" }>,
    principalId: string,
  ) {
    const row = yield* attempt(command.target);
    return command.action === "slp.task.handback"
      ? row?.engineerId === principalId
      : row?.reviewerId === principalId && row.reviewId === command.payload.reviewId;
  });

  const handbackBase = Effect.fn("SlpMissionReviewStore.handbackBase")(function* (
    target: AttemptTarget & { readonly generation: number },
    principalId: string,
  ) {
    const snapshot = yield* attempt(target);
    if (snapshot?.engineerId !== principalId || snapshot.handbackJson !== null) return undefined;
    const [active] = yield* sql`
      SELECT 1 FROM slp_assignments WHERE ${exact(target)}
        AND assignment_id = ${snapshot.assignmentId} AND generation = ${target.generation} AND active = 1
    `;
    return active ? snapshot.baseCommit : undefined;
  });

  const reviewHead = Effect.fn("SlpMissionReviewStore.reviewHead")(function* (
    command: Extract<SlpCommand, { action: "slp.task.accept" | "slp.task.handback" | "slp.task.revise" }>,
    principalId: string,
  ) {
    const { target } = command;
    const row = yield* attempt(target);
    if (!row) return undefined;
    const [active] = yield* sql`
      SELECT 1 FROM slp_assignments a JOIN slp_tasks t
        ON t.project_id = a.project_id AND t.mission_id = a.mission_id AND t.task_id = a.task_id
          AND t.current_attempt_id = a.attempt_id
      WHERE a.project_id = ${target.projectId} AND a.mission_id = ${target.missionId}
        AND a.generation = ${target.generation} AND a.task_id = ${target.taskId}
        AND a.attempt_id = ${target.attemptId} AND a.assignment_id = ${row.assignmentId}
        AND a.engineer_id = ${row.engineerId} AND a.workspace_ref = ${row.workspaceRef} AND a.active = 1
    `;
    if (!active) return undefined;
    const handback = unpack<Handback>(row.handbackJson);
    if (command.action === "slp.task.handback") {
      if (row.engineerId !== principalId || handback !== null) return undefined;
    } else if (!handback || handback.artifactDigest !== command.payload.artifactDigest ||
        (command.action === "slp.task.accept" && row.reviewId !== command.payload.reviewId)) return undefined;
    const commit = command.action === "slp.task.handback" ? command.payload.commit : handback?.commit;
    if (!commit) return undefined;
    return { ...target, assignmentId: row.assignmentId, workspaceRef: row.workspaceRef,
      engineerId: row.engineerId, baseCommit: row.baseCommit, commit };
  });

  const artifactIsRetained = Effect.fn("SlpMissionReviewStore.artifactIsRetained")(function* (
    target: AttemptTarget,
    handback: Handback,
  ) {
    const [stored] = yield* sql<{ patch: Uint8Array | null }>`
      SELECT artifact_patch AS patch FROM slp_mission_review_attempts WHERE ${exact(target)}
    `;
    return (
      stored?.patch != null &&
      slpProofDigest(stored.patch) === handback.artifact.patchDigest &&
      slpProofDigest(JSON.stringify(handback.artifact)) === handback.artifactDigest
    );
  });

  const reviewEvidenceIsVerified = Effect.fn("SlpMissionReviewStore.reviewEvidenceIsVerified")(
    function* (
      target: AttemptTarget & { readonly generation: number },
      handback: Handback,
      decision: Pick<
        Decision,
        "reviewId" | "checkoutRef" | "outputsRef" | "criterionEvidence" | "findings"
      >,
    ) {
      const matching = (criterionId: string, evidenceRef: string) =>
        proofs
          .read(target, evidenceRef)
          .pipe(
            Effect.map((entry) =>
              entry?.subject.kind === "task-review" &&
              entry.subject.taskId === target.taskId &&
              entry.subject.attemptId === target.attemptId &&
              entry.subject.criterionId === criterionId &&
              entry.subject.reviewId === decision.reviewId &&
              entry.subject.checkoutRef === decision.checkoutRef &&
              entry.subject.outputsRef === decision.outputsRef &&
              entry.checkoutCwd !== undefined &&
              entry.execution.candidateCommit === handback.commit &&
              entry.execution.packageDigest === handback.artifactDigest
                ? { execution: entry.execution, checkoutCwd: entry.checkoutCwd }
                : undefined,
            ),
          );
      for (const evidence of decision.criterionEvidence) {
        if (evidence.verdict !== "PASS") continue;
        const proof = yield* matching(evidence.criterionId, evidence.evidenceRef);
        if (!proof || !matchesExecutedCriterion(proof.execution, evidence, proof.checkoutCwd))
          return false;
      }
      for (const finding of decision.findings) {
        if (
          finding.severity === "BLOCKING" &&
          finding.status === "CLOSED" &&
          !(yield* matching(finding.criterionId, finding.evidenceRef))
        )
          return false;
      }
      return true;
    },
  );

  const publishEvidence = Effect.fn("SlpMissionReviewStore.publishEvidence")(function* (
    input: SlpEvidencePublication,
    publisher: string,
  ) {
    const { subject, projectId, missionId } = input;
    const graph = yield* latestGraph(input);
    if (!graph) return yield* deny("INVALID_GRAPH");
    const decoded = yield* proofs
      .decodePublication(publisher, input)
      .pipe(
        Effect.mapError(() =>
          deny("PROOF_REQUIRED", "Evidence bundle integrity or ownership check failed."),
        ),
      );
    if (decoded.execution.caseId !== subject.criterionId) return yield* deny("STALE_EVIDENCE");
    if (subject.kind === "task-review") {
      const target = { projectId, missionId, taskId: subject.taskId, attemptId: subject.attemptId };
      const row = yield* attempt(target);
      const handback = row && unpack<Handback>(row.handbackJson);
      const review = row && unpack<Omit<Review, "decision">>(row.requestJson);
      if (
        !row ||
        !handback ||
        !review ||
        review.reviewId !== subject.reviewId ||
        !graph.tasks.some(
          (task) =>
            task.taskId === subject.taskId && task.criteriaIds.includes(subject.criterionId),
        ) ||
        subject.checkoutRef === row.workspaceRef ||
        subject.outputsRef === row.workspaceRef ||
        subject.checkoutRef === subject.outputsRef ||
        decoded.execution.candidateCommit !== handback.commit ||
        decoded.execution.packageDigest !== handback.artifactDigest ||
        !(yield* artifactIsRetained(target, handback))
      )
        return yield* deny("STALE_EVIDENCE");
    } else {
      const manifest = yield* outputManifest(graph);
      if (
        !manifest ||
        subject.graphVersion !== graph.graphVersion ||
        !graph.integrationCriteria.includes(subject.criterionId) ||
        subject.outputManifestDigest !== manifest.digest ||
        decoded.execution.packageDigest !== manifest.digest
      ) {
        return yield* deny("STALE_EVIDENCE");
      }
    }
    const [engineer] = yield* sql`
      SELECT 1 FROM slp_mission_review_attempts WHERE ${missionScope(input)} AND engineer_id = ${publisher} LIMIT 1
    `;
    if (engineer) return yield* deny("ROLE_DENIED");
    return yield* proofs.record(publisher, input, decoded.bytes);
  });

  const writeStatus = (target: AttemptTarget, status: string) => sql`
    UPDATE slp_tasks SET status = ${status}
    WHERE ${taskScope(target)} AND current_attempt_id = ${target.attemptId}
  `;

  const apply = Effect.fn("SlpMissionReviewStore.apply")(function* (
    command: ReviewCommand,
    operationId: string,
    principalId: string,
    now: string,
    captured?: CapturedSlpArtifact,
    native?: import("./SlpRoleAuthority.ts").SlpNativeCredential,
  ) {
    if (command.action === "slp.graph.update") {
      yield* upsertGraph(command.target, command.payload, operationId);
      return;
    }
    const graph = yield* latestGraph(command.target);
    if (!graph) return yield* deny("INVALID_GRAPH", "A Mission graph is required.");

    if (command.action === "slp.mission.complete") {
      const { payload, target } = command;
      if (payload.graphVersion !== graph.graphVersion) return yield* deny("STALE_EVIDENCE");
      const manifest = yield* outputManifest(graph);
      if (!manifest || payload.outputManifestDigest !== manifest.digest) {
        return yield* deny("PROOF_REQUIRED", "A current Mission output manifest is required.");
      }
      for (const evidence of payload.integrationEvidence) {
        const published = yield* proofs.read(target, evidence.evidenceRef);
        if (
          evidence.verdict !== "PASS" ||
          published?.subject.kind !== "mission-integration" ||
          published.subject.graphVersion !== graph.graphVersion ||
          published.subject.outputManifestDigest !== manifest.digest ||
          published.subject.criterionId !== evidence.criterionId ||
          !matchesExecutedCriterion(published.execution, evidence)
        ) {
          return yield* deny(
            "PROOF_REQUIRED",
            "Integration evidence has no matching verified publication.",
          );
        }
      }
      const output = {
        projectId: target.projectId,
        missionId: target.missionId,
        graphVersion: graph.graphVersion,
        outputManifestDigest: payload.outputManifestDigest,
      };
      const result = evaluateMissionCompletion(graph, yield* acceptedTasks(target), {
        outputManifestDigest: payload.outputManifestDigest,
        integrationEvidence: payload.integrationEvidence.map((evidence) => ({
          ...evidence,
          ...output,
        })),
        leadAcceptance: {
          ...output,
          role: "Lead",
          acceptanceId: operationId,
          requiredTasks: payload.requiredTasks,
        },
      });
      if (result.kind === "blocked") return yield* deny("PROOF_REQUIRED", result.reason);
      const record: SlpMissionCompletion = {
        ...payload,
        acceptanceId: operationId,
        leadId: principalId,
        acceptedAt: now,
      };
      yield* sql`
        INSERT INTO slp_mission_completions (project_id, mission_id, operation_id, completion_json, manifest_json)
        VALUES (${target.projectId}, ${target.missionId}, ${operationId}, ${JSON.stringify(record)}, ${JSON.stringify(manifest.manifest)})
      `;
      return;
    }

    const { target } = command;
    const row = yield* attempt(target);
    const [taskState] = yield* sql<{ currentAttemptId: string; status: string }>`
      SELECT current_attempt_id AS currentAttemptId, status FROM slp_tasks WHERE ${taskScope(target)}
    `;
    if (!row || !taskState) return yield* deny("STALE_EVIDENCE");
    const isCurrent = taskState.currentAttemptId === target.attemptId;
    if (!isCurrent && command.action !== "slp.review.record") return yield* deny("STALE_EVIDENCE");

    if (command.action === "slp.task.handback") {
      if (
        row.handbackJson !== null ||
        (taskState.status !== "ASSIGNED" && taskState.status !== "IN_PROGRESS")
      ) {
        return yield* deny("VERSION_CONFLICT");
      }
      if (
        !captured ||
        captured.manifest.baseCommit !== (yield* handbackBase(target, principalId)) ||
        captured.manifest.commit !== command.payload.commit ||
        captured.manifest.patchDigest !== slpProofDigest(captured.patch) ||
        command.payload.dirtyPatchDigest !== undefined
      ) {
        return yield* deny("PROOF_REQUIRED", "An immutable committed artifact is required.");
      }
      const artifactDigest = slpProofDigest(JSON.stringify(captured.manifest));
      if (
        command.payload.artifactDigest !== undefined &&
        command.payload.artifactDigest !== artifactDigest
      ) {
        return yield* deny("STALE_EVIDENCE");
      }
      const record: Handback = {
        ...command.payload,
        artifactDigest,
        artifact: captured.manifest,
        handbackId: operationId,
        submittedAt: now,
      };
      const revision = unpack<NonNullable<Attempt["revision"]>>(row.revisionJson);
      if (revision && native) {
        const [submitted] = yield* sql`
          INSERT INTO slp_pending_handbacks(operation_id,project_id,mission_id,generation,task_id,attempt_id,
            assignment_id,engineer_id,revision_intent_id,binding_id,thread_id,mcp_session_id,run_id,message_id,
            handback_json,submitted_at)
          SELECT ${operationId},i.project_id,i.mission_id,i.generation,${target.taskId},${target.attemptId},
            b.assignment_id,s.actor_id,i.intent_id,i.binding_id,i.thread_id,s.mcp_session_id,s.run_id,s.message_id,
            ${JSON.stringify(record)},${now}
          FROM slp_dispatch_intents i JOIN slp_runtime_bindings b USING(binding_id)
          JOIN slp_turn_slots s ON s.binding_id=b.binding_id AND s.thread_id=i.thread_id AND s.message_id=i.message_id
            AND s.run_id=i.native_run_id AND s.generation=i.generation AND s.actor_id=${principalId}
          JOIN slp_message_permits permit ON permit.intent_id=i.intent_id AND permit.binding_id=i.binding_id
            AND permit.message_id=i.message_id AND permit.enqueue_state='ENQUEUED'
          JOIN orchestration_v2_projection_runs run ON run.thread_id=i.thread_id AND run.run_id=s.run_id
            AND json_extract(run.payload_json,'$.userMessageId')=i.message_id
          WHERE i.operation_id=${revision.operationId} AND i.project_id=${target.projectId}
            AND i.mission_id=${target.missionId} AND i.generation=${target.generation}
            AND i.action='continue' AND i.state='ACCEPTED' AND b.revoked=0 AND b.assignment_id=${row.assignmentId}
            AND i.thread_id=${native.threadId} AND s.mcp_session_id=${native.providerSessionId}
            AND s.provider_instance_id=${native.providerInstanceId}
            AND (s.state='ENQUEUED' OR (s.state='RELEASED' AND run.status='completed'))
            AND NOT EXISTS(SELECT 1 FROM orchestration_v2_projection_runs newer
              WHERE newer.thread_id=run.thread_id AND newer.ordinal>run.ordinal)
          ON CONFLICT DO NOTHING RETURNING operation_id`;
        if (!submitted) return yield* deny("ATTEMPT_ADMISSION_PENDING");
        yield* sql`UPDATE slp_mission_review_attempts SET artifact_patch=${captured.patch} WHERE ${exact(target)}`;
        yield* writeStatus(target, "WAITING_FOR_TERMINAL");
        return;
      }
      // A record-only revision has no intent. A queued correction owns this attempt
      // until its exact message has been consumed and the corresponding run completes.
      if (revision) {
        const [pending] = yield* sql`
          SELECT 1 FROM slp_dispatch_intents i
          LEFT JOIN slp_message_permits p ON p.intent_id = i.intent_id
          LEFT JOIN orchestration_v2_projection_runs r ON r.run_id = i.native_run_id
            AND r.thread_id = i.thread_id AND json_extract(r.payload_json, '$.userMessageId') = i.message_id
          WHERE i.operation_id = ${revision.operationId} AND i.project_id = ${target.projectId}
            AND i.mission_id = ${target.missionId} AND i.action = 'continue'
            AND (i.state <> 'ACCEPTED' OR p.enqueue_state IS NOT 'ENQUEUED'
              OR r.status IS NOT 'completed' OR r.completed_at IS NULL)
        `;
        if (pending) return yield* deny("VERSION_CONFLICT");
      }
      yield* sql`
        UPDATE slp_mission_review_attempts SET handback_json = ${JSON.stringify(record)},
          artifact_patch = ${captured.patch} WHERE ${exact(target)}
      `;
      yield* writeStatus(target, "HANDBACK");
      return;
    }

    const handback = unpack<Handback>(row.handbackJson);
    if (!handback || handback.artifactDigest !== command.payload.artifactDigest) {
      return yield* deny("STALE_EVIDENCE");
    }
    const task = graph.tasks.find((candidate) => candidate.taskId === target.taskId);
    if (!task) return yield* deny("INVALID_GRAPH");
    const dependencies = unpack<readonly TaskArtifactPin[]>(row.dependenciesJson)!;
    if (command.action === "slp.review.request") {
      const { reviewerId } = command.payload;
      if (reviewerId === row.engineerId || reviewerId === principalId)
        return yield* deny("ROLE_DENIED");
      if (row.reviewId !== null || taskState.status !== "HANDBACK")
        return yield* deny("VERSION_CONFLICT");
      if (!(yield* artifactIsRetained(target, handback))) return yield* deny("PROOF_REQUIRED");
      yield* dependencyPins(graph, task.taskId, dependencies);
      let previewIndex: number;
      if (yield* makeSlpRoleAuthority(sql).exists(target)) {
        const [round] = yield* sql<{
          count: number;
        }>`UPDATE slp_task_lineages SET review_rounds=review_rounds+1
          WHERE ${taskScope(target)} AND review_rounds<${SLP_MAX_REVIEW_ROUNDS} RETURNING review_rounds AS count`;
        if (!round)
          return yield* deny(
            "REVIEW_LIMIT",
            "Six review rounds consumed. Operator decision required.",
          );
        previewIndex = round.count;
      } else {
        const [previews] = yield* sql<{
          count: number;
        }>`SELECT COUNT(review_id) AS count FROM slp_mission_review_attempts WHERE ${taskScope(target)}`;
        previewIndex = (previews?.count ?? 0) + 1;
      }
      const request: Omit<Review, "decision"> = {
        ...command.payload,
        reviewId: operationId,
        reviewedCommit: handback.commit,
        criterionVersion: row.criterionVersion,
        dependencies,
        previewIndex,
        requestedBy: principalId,
        requestedAt: now,
      };
      yield* sql`
        UPDATE slp_mission_review_attempts SET review_id = ${operationId}, reviewer_id = ${reviewerId},
          review_request_json = ${JSON.stringify(request)} WHERE ${exact(target)}
      `;
      yield* writeStatus(target, "REVIEWING");
      return;
    }

    if (command.action === "slp.task.revise") {
      const { newAttemptId, reason } = command.payload;
      if (
        newAttemptId === row.attemptId ||
        (yield* attempt({ ...target, attemptId: newAttemptId }))
      ) {
        return yield* deny("VERSION_CONFLICT");
      }
      const [lineage] = yield* sql<{
        rounds: number;
      }>`SELECT review_rounds AS rounds FROM slp_task_lineages WHERE ${taskScope(target)}`;
      if (lineage && lineage.rounds >= SLP_MAX_REVIEW_ROUNDS)
        return yield* deny(
          "REVIEW_LIMIT",
          "Six review rounds consumed. Operator decision required.",
        );
      const resume = command.payload.resumeThread === true;
      if (lineage && !resume)
        return yield* deny(
          "STALE_EVIDENCE",
          "Revision must continue the assigned Engineer thread.",
        );
      const decision = unpack<Decision>(row.decisionJson);
      const request = unpack<Omit<Review, "decision">>(row.requestJson);
      if (resume && (!request || !decision?.applied || decision.verdict !== "REQUEST_CHANGES" ||
          taskState.status !== "REVISION_REQUIRED" || decision.reviewId !== request.reviewId ||
          decision.reviewedCommit !== handback.commit || decision.artifactDigest !== handback.artifactDigest ||
          request.reviewerId === row.engineerId || request.reviewerId === principalId ||
          row.criterionVersion !== task.criterionVersion || row.contractVersion !== task.contractVersion ||
          !(yield* artifactIsRetained(target, handback)))) return yield* deny("STALE_EVIDENCE");
      const revisedPins = yield* dependencyPins(graph, task.taskId, resume ? dependencies : undefined);
      const { projectId, missionId, generation } = target;
      if (
        !(yield* intents.fenceAssignmentForRevision(
          projectId,
          missionId,
          generation,
          row.assignmentId,
        ))
      ) {
        return yield* deny("ATTEMPT_ADMISSION_PENDING");
      }
      // A continuation keeps the live binding only if the caller atomically issues its new permit.
      if (!resume) yield* bindings.revokeAssignment(projectId, missionId, generation, row.assignmentId);
      const created = yield* sql`
        INSERT INTO slp_attempts (project_id, mission_id, task_id, attempt_id)
        VALUES (${target.projectId}, ${target.missionId}, ${target.taskId}, ${newAttemptId})
        ON CONFLICT DO NOTHING RETURNING attempt_id
      `;
      if (created.length !== 1) return yield* deny("VERSION_CONFLICT");
      const moved = yield* sql`
        UPDATE slp_assignments SET attempt_id = ${newAttemptId} WHERE ${exact(target)}
          AND assignment_id = ${row.assignmentId} AND active = 1 RETURNING assignment_id
      `;
      if (moved.length !== 1) return yield* deny("VERSION_CONFLICT");
      yield* recordAssignment(target, {
        taskId: row.taskId,
        attemptId: newAttemptId,
        previousAttemptId: row.attemptId,
        assignmentId: row.assignmentId,
        engineerId: row.engineerId,
        workspaceRef: row.workspaceRef,
        graphVersion: graph.graphVersion,
        baseCommit: row.baseCommit,
        contractVersion: task.contractVersion,
        criterionVersion: task.criterionVersion,
        dependencies: revisedPins,
        revision: { operationId, leadId: principalId, reason, revisedAt: now },
      });
      yield* sql`
        UPDATE slp_tasks SET current_attempt_id = ${newAttemptId}, status = 'ASSIGNED' WHERE ${taskScope(target)}
      `;
      if (resume && decision) return {
        assignmentId: row.assignmentId, engineerId: row.engineerId, workspaceRef: row.workspaceRef,
        previousAttemptId: row.attemptId, commit: handback.commit, reviewId: decision.reviewId,
        findings: decision.findings, dependencies: revisedPins,
        criteria: graph.criteria.filter((criterion) => task.criteriaIds.includes(criterion.id)),
      };
      return;
    }

    const request = unpack<Omit<Review, "decision">>(row.requestJson);
    if (!request || request.reviewId !== command.payload.reviewId)
      return yield* deny("STALE_EVIDENCE");
    if (command.action === "slp.review.record") {
      const { payload } = command;
      if (row.decisionJson !== null) return yield* deny("VERSION_CONFLICT");
      if (
        payload.reviewedCommit !== request.reviewedCommit ||
        payload.criterionVersion !== request.criterionVersion
      ) {
        return yield* deny("STALE_EVIDENCE");
      }
      if (
        payload.checkoutRef === row.workspaceRef ||
        payload.outputsRef === row.workspaceRef ||
        payload.outputsRef === payload.checkoutRef
      )
        return yield* deny("VALIDATION_ERROR");
      const declared = new Set(task.criteriaIds);
      const distinct = new Set(payload.findings.map((finding) => finding.findingId));
      const criterionIds = new Set(payload.criterionEvidence.map((entry) => entry.criterionId));
      if (
        distinct.size !== payload.findings.length ||
        criterionIds.size !== payload.criterionEvidence.length ||
        payload.findings.some((finding) => !declared.has(finding.criterionId)) ||
        payload.criterionEvidence.some((entry) => !declared.has(entry.criterionId))
      ) {
        return yield* deny("VALIDATION_ERROR");
      }
      const decision: Decision = {
        ...payload,
        decisionId: operationId,
        applied: isCurrent,
        recordedAt: now,
      };
      if (
        payload.verdict === "PASS" &&
        (!task.criteriaIds.every((id) =>
          payload.criterionEvidence.some(
            (evidence) => evidence.criterionId === id && evidence.verdict === "PASS",
          ),
        ) ||
          !(yield* reviewEvidenceIsVerified(target, handback, decision)))
      )
        return yield* deny(
          "PROOF_REQUIRED",
          "Reviewer PASS requires independently published proof.",
        );
      yield* sql`
        UPDATE slp_mission_review_attempts SET review_decision_json = ${JSON.stringify(decision)} WHERE ${exact(target)}
      `;
      if (isCurrent && payload.verdict !== "PASS") {
        const blocked =
          request.previewIndex >= SLP_MAX_REVIEW_ROUNDS &&
          (yield* makeSlpRoleAuthority(sql).exists(target));
        yield* writeStatus(target, blocked ? "BLOCKED" : "REVISION_REQUIRED");
      }
      return;
    }

    const decision = unpack<Decision>(row.decisionJson);
    if (
      taskState.status !== "REVIEWING" ||
      decision?.verdict !== "PASS" ||
      !decision.applied ||
      decision.findings.some(
        (finding) => finding.severity === "BLOCKING" && finding.status === "OPEN",
      ) ||
      task.criteriaIds.some(
        (id) =>
          !decision.criterionEvidence.some(
            (entry) => entry.criterionId === id && entry.verdict === "PASS",
          ),
      )
    ) {
      return yield* deny("PROOF_REQUIRED");
    }
    if (
      task.contractVersion !== row.contractVersion ||
      task.criterionVersion !== row.criterionVersion
    ) {
      return yield* deny("STALE_EVIDENCE");
    }
    if (
      !(yield* artifactIsRetained(target, handback)) ||
      !(yield* reviewEvidenceIsVerified(target, handback, decision))
    )
      return yield* deny("PROOF_REQUIRED");
    yield* dependencyPins(graph, task.taskId, request.dependencies);
    const acceptance: SlpTaskAcceptance = {
      projectId: target.projectId,
      missionId: target.missionId,
      taskId: target.taskId,
      attemptId: target.attemptId,
      acceptedCommit: handback.commit,
      artifactDigest: handback.artifactDigest,
      acceptanceId: operationId,
      leadId: principalId,
      reviewId: request.reviewId,
      contractVersion: row.contractVersion,
      criterionVersion: row.criterionVersion,
      dependencies: request.dependencies,
      acceptedAt: now,
    };
    yield* sql`
      UPDATE slp_mission_review_attempts SET acceptance_json = ${JSON.stringify(acceptance)} WHERE ${exact(target)}
    `;
    yield* writeStatus(target, "ACCEPTED");
  });

  const read = Effect.fn("SlpMissionReviewStore.read")(function* (
    target: SlpMissionReadTarget,
    principalId: string,
    ownerId: string,
    allowOwner: boolean,
    scopedObserver = false,
  ) {
    const [mission] = yield* sql<SlpMissionReadback["mission"] & { owner: string }>`
      SELECT project_id AS projectId, mission_id AS missionId, stable_owner_id AS owner,
        objective, scope, version, generation, status
      FROM slp_missions WHERE ${missionScope(target)}
    `;
    if (!mission) return yield* deny("SCOPE_DENIED");
    const owner = allowOwner && mission.owner === ownerId;
    if (!owner && target.taskId === null) return yield* deny("SCOPE_DENIED");
    const selected = target.taskId === null ? sql`1 = 1` : sql`task_id = ${target.taskId}`;
    const visibility =
      owner || scopedObserver
        ? sql`1 = 1`
        : sql`(engineer_id = ${principalId} OR reviewer_id = ${principalId})`;
    const rows = yield* sql<AttemptRow>`
      SELECT ${columns} FROM slp_mission_review_attempts WHERE ${missionScope(target)} AND ${selected}
      AND ${visibility} ORDER BY rowid
    `;
    if (!owner && !scopedObserver && rows.length === 0) return yield* deny("SCOPE_DENIED");
    const tasks = yield* sql<SlpMissionReadback["tasks"][number]>`
      SELECT task_id AS taskId, current_attempt_id AS currentAttemptId, status FROM slp_tasks
      WHERE ${missionScope(target)} AND ${selected} ORDER BY task_id
    `;
    const attempts = rows.map((row): Attempt => {
      const {
        dependenciesJson,
        revisionJson,
        handbackJson,
        requestJson,
        decisionJson,
        acceptanceJson,
        reviewId: _reviewId,
        reviewerId: _reviewerId,
        ...fields
      } = row;
      const request = unpack<Omit<Review, "decision">>(requestJson);
      return {
        ...fields,
        dependencies: unpack<readonly TaskArtifactPin[]>(dependenciesJson)!,
        revision: unpack<NonNullable<Attempt["revision"]>>(revisionJson),
        handback: unpack<Handback>(handbackJson),
        review: request && { ...request, decision: unpack<Decision>(decisionJson) },
        acceptance: unpack<SlpTaskAcceptance>(acceptanceJson),
      };
    });
    const current = attempts.find(
      (a) => a.taskId === target.taskId && a.attemptId === tasks[0]?.currentAttemptId,
    );
    let taskContract: SlpMissionReadback["taskContract"];
    if (current && target.taskId !== null) {
      const [pinned] = yield* sql<{
        graph: string;
      }>`SELECT graph_json AS graph FROM slp_mission_graphs
        WHERE ${missionScope(target)} AND graph_version=${current.graphVersion}`;
      if (!pinned) return yield* deny("STORE_ERROR", "Missing pinned task graph.");
      const snapshot = yield* decodeGraph(pinned.graph);
      const contract = snapshot.tasks.find((t) => t.taskId === current.taskId);
      if (
        !contract ||
        snapshot.projectId !== target.projectId ||
        snapshot.missionId !== target.missionId ||
        snapshot.graphVersion !== current.graphVersion ||
        contract.contractVersion !== current.contractVersion ||
        contract.criterionVersion !== current.criterionVersion
      )
        return yield* deny("STORE_ERROR", "Pinned task contract no longer matches the assignment.");
      const criteria = snapshot.criteria.filter((c) => contract.criteriaIds.includes(c.id));
      if (criteria.length !== contract.criteriaIds.length)
        return yield* deny("STORE_ERROR", "Pinned task criteria are incomplete.");
      taskContract = {
        taskId: current.taskId,
        attemptId: current.attemptId,
        graphVersion: current.graphVersion,
        contractVersion: contract.contractVersion,
        criterionVersion: contract.criterionVersion,
        criteria,
        dependencies: current.dependencies,
      };
    }
    const completed = yield* completion(target);
    const graph = owner ? ((yield* latestGraph(target)) ?? null) : null;
    const completionDrain =
      owner && completed
        ? yield* sql<NonNullable<SlpMissionReadback["completionDrain"]>[number]>`
        SELECT intent_id AS intentId, state, json_extract(frozen_json, '$.runId') AS targetRunId,
          native_receipt_ref AS nativeReceiptRef, native_run_id AS nativeRunId
        FROM slp_dispatch_intents
        WHERE ${missionScope(target)} AND operation_id = ${completed.record.acceptanceId}
          AND action = 'stop'
        ORDER BY intent_id
      `
        : null;
    const { owner: _owner, ...missionFields } = mission;
    const status = completed === null ? mission.status : "COMPLETED";
    return {
      mission: { ...missionFields, status },
      ...(taskContract ? { taskContract } : {}),
      graph,
      tasks:
        owner || scopedObserver
          ? tasks
          : tasks.filter((task) => rows.some((row) => row.attemptId === task.currentAttemptId)),
      attempts,
      completion: owner ? (completed?.record ?? null) : null,
      outputManifest:
        owner && completed ? completed.manifest : graph ? yield* outputManifest(graph) : null,
      completionDrain,
    } satisfies SlpMissionReadback;
  });

  return {
    apply,
    completion,
    handbackBase,
    stageGraph,
    latestGraph,
    outputManifest,
    reviewHead,
    matchesIntegrationCommit: (
      target: Scope & { generation: number },
      evidenceRef: string,
      commit: string,
    ) =>
      proofs
        .read(target, evidenceRef)
        .pipe(
          Effect.map(
            (r) =>
              r?.subject.kind === "mission-integration" && r.execution.candidateCommit === commit,
          ),
        ),
    participantCanCommit,
    prepareAssignment,
    publishEvidence,
    read,
    recordAssignment,
    validateInitialAssignment,
  };
}
