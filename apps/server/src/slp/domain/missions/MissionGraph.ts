import type { SlpCommand } from "@t3tools/contracts";

import {
  isEvidenceCommit,
  isEvidenceDigest,
  isEvidenceId,
} from "../../evidence/EvidenceScalars.ts";

type MissionScope = Pick<SlpCommand["target"], "projectId" | "missionId">;

type DependencyRef = {
  readonly taskId: string;
  readonly contractVersion: number;
};

export type MissionTask = MissionScope &
  DependencyRef & {
    readonly criterionVersion: number;
    readonly criteriaIds: readonly string[];
    readonly dependencies: readonly DependencyRef[];
  };

export type MissionGraph = MissionScope & {
  readonly graphVersion: number;
  readonly tasks: readonly MissionTask[];
  readonly requiredTasks: readonly string[];
  readonly criteria: readonly {
    readonly id: string;
    readonly oracleRef: string;
    readonly expectedBehavior: string;
  }[];
  readonly integrationCriteria?: readonly string[] | undefined;
};

export type TaskArtifactPin = DependencyRef & {
  readonly attemptId: string;
  readonly criterionVersion: number;
  readonly acceptedCommit: string;
  readonly artifactDigest: string;
};

/** Projection of the authoritative Task, current attempt, and acceptance receipt. */
export type AcceptedTask = MissionScope &
  TaskArtifactPin & {
    readonly status: string;
    readonly currentAttemptId: string;
    readonly acceptanceId: string;
    readonly dependencies: readonly TaskArtifactPin[];
  };

type MissionOutput = MissionScope & {
  readonly graphVersion: number;
  readonly outputManifestDigest: string;
};

export type MissionCompletionProof = {
  readonly outputManifestDigest: string;
  readonly integrationEvidence: readonly (MissionOutput & {
    readonly criterionId: string;
    readonly verdict: string;
    readonly evidenceRef: string;
  })[];
  readonly leadAcceptance?:
    | (MissionOutput & {
        readonly role: string;
        readonly acceptanceId: string;
        readonly requiredTasks: readonly TaskArtifactPin[];
      })
    | undefined;
};

type GraphIssue =
  | "INVALID_GRAPH"
  | "INTEGRATION_CRITERIA_MISSING"
  | "INVALID_CRITERIA"
  | "CRITERION_NOT_DECLARED"
  | "INVALID_TASK"
  | "TASK_SCOPE_MISMATCH"
  | "DUPLICATE_TASK"
  | "INVALID_REQUIRED_TASKS"
  | "REQUIRED_TASK_NOT_DECLARED"
  | "DUPLICATE_DEPENDENCY"
  | "DEPENDENCY_NOT_DECLARED"
  | "DEPENDENCY_VERSION_MISMATCH"
  | "DEPENDENCY_CYCLE";

type InvalidGraph = { kind: "invalid"; reason: GraphIssue };
type IndexedGraph = {
  kind: "valid";
  order: readonly string[];
  tasks: ReadonlyMap<string, MissionTask>;
  integrationCriteria: readonly string[];
};

type DependencyBlocker = {
  kind: "blocked";
  reason: "DEPENDENCY_NOT_ACCEPTED" | "INVALID_ACCEPTANCE" | "STALE_DEPENDENCY";
  taskId: string;
};

type InvalidGraphBlocker = { kind: "blocked"; reason: "INVALID_GRAPH"; graphReason: GraphIssue };

type DependencyResult =
  | InvalidGraphBlocker
  | DependencyBlocker
  | { kind: "blocked"; reason: "TASK_NOT_DECLARED"; taskId: string }
  | { kind: "ready"; dependencies: readonly TaskArtifactPin[] };

type CompletionResult =
  | InvalidGraphBlocker
  | DependencyBlocker
  | { kind: "blocked"; reason: "REQUIRED_TASK_NOT_ACCEPTED"; taskId: string }
  | { kind: "blocked"; reason: "INVALID_OUTPUT_MANIFEST" | "INVALID_LEAD_ACCEPTANCE" }
  | { kind: "blocked"; reason: "INTEGRATION_CRITERION_UNPROVEN"; criterionId: string }
  | { kind: "complete" };

function sameScope(left: MissionScope, right: MissionScope): boolean {
  return left.projectId === right.projectId && left.missionId === right.missionId;
}

function positiveVersion(value: number): boolean {
  return Number.isSafeInteger(value) && value > 0;
}

function uniqueIds(ids: readonly string[]): boolean {
  return ids.every(isEvidenceId) && new Set(ids).size === ids.length;
}

function hasText(value: string): boolean {
  return typeof value === "string" && value.trim().length > 0;
}

function indexGraph(graph: MissionGraph): IndexedGraph | InvalidGraph {
  if (
    !isEvidenceId(graph.projectId) ||
    !isEvidenceId(graph.missionId) ||
    !positiveVersion(graph.graphVersion)
  ) {
    return { kind: "invalid", reason: "INVALID_GRAPH" };
  }
  if (!Array.isArray(graph.integrationCriteria)) {
    return { kind: "invalid", reason: "INTEGRATION_CRITERIA_MISSING" };
  }
  const criterionIds = graph.criteria.map((criterion) => criterion.id);
  if (
    !uniqueIds(criterionIds) ||
    !uniqueIds(graph.integrationCriteria) ||
    graph.criteria.some(
      ({ oracleRef, expectedBehavior }) => !hasText(oracleRef) || !hasText(expectedBehavior),
    )
  ) {
    return { kind: "invalid", reason: "INVALID_CRITERIA" };
  }
  const declaredCriteria = new Set(criterionIds);
  if (graph.integrationCriteria.some((id) => !declaredCriteria.has(id))) {
    return { kind: "invalid", reason: "CRITERION_NOT_DECLARED" };
  }

  const tasks = new Map<string, MissionTask>();
  for (const task of graph.tasks) {
    if (!sameScope(graph, task)) return { kind: "invalid", reason: "TASK_SCOPE_MISMATCH" };
    if (
      !isEvidenceId(task.taskId) ||
      !positiveVersion(task.contractVersion) ||
      !positiveVersion(task.criterionVersion) ||
      task.criteriaIds.length === 0 ||
      !uniqueIds(task.criteriaIds)
    ) {
      return { kind: "invalid", reason: "INVALID_TASK" };
    }
    if (tasks.has(task.taskId)) return { kind: "invalid", reason: "DUPLICATE_TASK" };
    if (task.criteriaIds.some((id) => !declaredCriteria.has(id))) {
      return { kind: "invalid", reason: "CRITERION_NOT_DECLARED" };
    }
    tasks.set(task.taskId, task);
  }
  if (!uniqueIds(graph.requiredTasks)) return { kind: "invalid", reason: "INVALID_REQUIRED_TASKS" };
  if (graph.requiredTasks.some((id) => !tasks.has(id))) {
    return { kind: "invalid", reason: "REQUIRED_TASK_NOT_DECLARED" };
  }

  const taskIds = [...tasks.keys()].sort();
  const consumers = new Map(taskIds.map((id) => [id, [] as string[]]));
  const remaining = new Map<string, number>();
  const order: string[] = [];
  for (const taskId of taskIds) {
    const { dependencies } = tasks.get(taskId)!;
    const seen = new Set<string>();
    for (const dependency of dependencies) {
      const parent = tasks.get(dependency.taskId);
      if (!parent) return { kind: "invalid", reason: "DEPENDENCY_NOT_DECLARED" };
      if (seen.has(parent.taskId)) return { kind: "invalid", reason: "DUPLICATE_DEPENDENCY" };
      if (parent.contractVersion !== dependency.contractVersion) {
        return { kind: "invalid", reason: "DEPENDENCY_VERSION_MISMATCH" };
      }
      seen.add(parent.taskId);
      consumers.get(parent.taskId)!.push(taskId);
    }
    remaining.set(taskId, dependencies.length);
    if (dependencies.length === 0) order.push(taskId);
  }

  // Sorted roots and consumers make the queue independent of input ordering.
  for (let index = 0; index < order.length; index++) {
    for (const consumer of consumers.get(order[index]!)!) {
      const count = remaining.get(consumer)! - 1;
      remaining.set(consumer, count);
      if (count === 0) order.push(consumer);
    }
  }
  if (order.length !== tasks.size) return { kind: "invalid", reason: "DEPENDENCY_CYCLE" };
  return { kind: "valid", order, tasks, integrationCriteria: graph.integrationCriteria };
}

export function validateMissionGraph(
  graph: MissionGraph,
): InvalidGraph | { kind: "valid"; order: readonly string[] } {
  const result = indexGraph(graph);
  return result.kind === "invalid" ? result : { kind: "valid", order: result.order };
}

function samePin(pin: TaskArtifactPin, other: TaskArtifactPin): boolean {
  return (
    pin.taskId === other.taskId &&
    pin.attemptId === other.attemptId &&
    pin.contractVersion === other.contractVersion &&
    pin.criterionVersion === other.criterionVersion &&
    pin.acceptedCommit === other.acceptedCommit &&
    pin.artifactDigest === other.artifactDigest
  );
}

export function mismatchedPin(
  current: readonly TaskArtifactPin[],
  frozen: readonly TaskArtifactPin[],
): string | null | undefined {
  // A malformed entry may not have a task ID to report.
  if (!Array.isArray(frozen)) return null;
  const expected = new Map<string, TaskArtifactPin | null>();
  for (const pin of frozen) {
    if (!isEvidenceId(pin?.taskId)) return null;
    expected.set(pin.taskId, expected.has(pin.taskId) ? null : pin);
  }
  for (const pin of current) {
    const previous = expected.get(pin.taskId);
    if (!previous || !samePin(pin, previous)) return pin.taskId;
    expected.delete(pin.taskId);
  }
  return [...expected.keys()].sort()[0];
}

function dependencyIds(task: MissionTask): string[] {
  return task.dependencies.map(({ taskId }) => taskId).sort();
}

function acceptedPins(
  graph: MissionGraph,
  index: IndexedGraph,
  roots: readonly string[],
  facts: readonly AcceptedTask[],
): { kind: "accepted"; pins: ReadonlyMap<string, TaskArtifactPin> } | DependencyBlocker {
  const needed = new Set(roots);
  // The Set iterator visits newly added ancestors once, even for long dependency chains.
  for (const taskId of needed) {
    for (const dependency of index.tasks.get(taskId)!.dependencies) needed.add(dependency.taskId);
  }

  const local = new Map<string, AcceptedTask | null>();
  for (const fact of facts) {
    if (sameScope(graph, fact) && needed.has(fact.taskId)) {
      local.set(fact.taskId, local.has(fact.taskId) ? null : fact);
    }
  }
  const pins = new Map<string, TaskArtifactPin>();
  for (const taskId of index.order) {
    if (!needed.has(taskId)) continue;
    const fact = local.get(taskId);
    const task = index.tasks.get(taskId)!;
    if (fact === undefined) return { kind: "blocked", reason: "DEPENDENCY_NOT_ACCEPTED", taskId };
    if (
      !fact ||
      fact.status !== "ACCEPTED" ||
      !isEvidenceId(fact.acceptanceId) ||
      !isEvidenceId(fact.attemptId) ||
      fact.attemptId !== fact.currentAttemptId ||
      fact.contractVersion !== task.contractVersion ||
      fact.criterionVersion !== task.criterionVersion ||
      !isEvidenceCommit(fact.acceptedCommit) ||
      !isEvidenceDigest(fact.artifactDigest) ||
      !Array.isArray(fact.dependencies)
    ) {
      return { kind: "blocked", reason: "INVALID_ACCEPTANCE", taskId };
    }
    const current = dependencyIds(task).map((id) => pins.get(id)!);
    const mismatch = mismatchedPin(current, fact.dependencies);
    if (mismatch !== undefined) {
      return { kind: "blocked", reason: "STALE_DEPENDENCY", taskId: mismatch ?? taskId };
    }
    pins.set(taskId, {
      taskId,
      attemptId: fact.attemptId,
      contractVersion: fact.contractVersion,
      criterionVersion: fact.criterionVersion,
      acceptedCommit: fact.acceptedCommit,
      artifactDigest: fact.artifactDigest,
    });
  }
  return { kind: "accepted", pins };
}

export function evaluateTaskDependencies(
  graph: MissionGraph,
  taskId: string,
  acceptedTasks: readonly AcceptedTask[],
  frozenDependencies?: readonly TaskArtifactPin[],
): DependencyResult {
  const index = indexGraph(graph);
  if (index.kind === "invalid") {
    return { kind: "blocked", reason: "INVALID_GRAPH", graphReason: index.reason };
  }
  const task = index.tasks.get(taskId);
  if (!task) return { kind: "blocked", reason: "TASK_NOT_DECLARED", taskId };
  const direct = dependencyIds(task);
  const accepted = acceptedPins(graph, index, direct, acceptedTasks);
  if (accepted.kind === "blocked") return accepted;
  const dependencies = direct.map((id) => accepted.pins.get(id)!);
  if (frozenDependencies !== undefined) {
    const mismatch = mismatchedPin(dependencies, frozenDependencies);
    if (mismatch !== undefined) {
      return { kind: "blocked", reason: "STALE_DEPENDENCY", taskId: mismatch ?? taskId };
    }
  }
  return { kind: "ready", dependencies };
}

function matchesOutput(graph: MissionGraph, digest: string, evidence: MissionOutput): boolean {
  return (
    sameScope(graph, evidence) &&
    evidence.graphVersion === graph.graphVersion &&
    evidence.outputManifestDigest === digest
  );
}

export function evaluateMissionCompletion(
  graph: MissionGraph,
  acceptedTasks: readonly AcceptedTask[],
  proof: MissionCompletionProof,
): CompletionResult {
  const index = indexGraph(graph);
  if (index.kind === "invalid") {
    return { kind: "blocked", reason: "INVALID_GRAPH", graphReason: index.reason };
  }
  const accepted = acceptedPins(graph, index, graph.requiredTasks, acceptedTasks);
  if (accepted.kind === "blocked") {
    if (
      accepted.reason === "DEPENDENCY_NOT_ACCEPTED" &&
      graph.requiredTasks.includes(accepted.taskId)
    ) {
      return { kind: "blocked", reason: "REQUIRED_TASK_NOT_ACCEPTED", taskId: accepted.taskId };
    }
    return accepted;
  }
  const { outputManifestDigest, integrationEvidence, leadAcceptance } = proof;
  if (!isEvidenceDigest(outputManifestDigest)) {
    return { kind: "blocked", reason: "INVALID_OUTPUT_MANIFEST" };
  }

  const scopedEvidence = new Map<string, (typeof integrationEvidence)[number] | null>();
  for (const evidence of integrationEvidence) {
    if (matchesOutput(graph, outputManifestDigest, evidence)) {
      const { criterionId } = evidence;
      scopedEvidence.set(criterionId, scopedEvidence.has(criterionId) ? null : evidence);
    }
  }
  for (const criterionId of [...index.integrationCriteria].sort()) {
    const evidence = scopedEvidence.get(criterionId);
    if (evidence?.verdict !== "PASS" || !isEvidenceId(evidence.evidenceRef)) {
      return { kind: "blocked", reason: "INTEGRATION_CRITERION_UNPROVEN", criterionId };
    }
  }

  const requiredPins = [...graph.requiredTasks].sort().map((id) => accepted.pins.get(id)!);
  if (
    !leadAcceptance ||
    !matchesOutput(graph, outputManifestDigest, leadAcceptance) ||
    leadAcceptance.role !== "Lead" ||
    !isEvidenceId(leadAcceptance.acceptanceId) ||
    mismatchedPin(requiredPins, leadAcceptance.requiredTasks) !== undefined
  ) {
    return { kind: "blocked", reason: "INVALID_LEAD_ACCEPTANCE" };
  }
  return { kind: "complete" };
}
