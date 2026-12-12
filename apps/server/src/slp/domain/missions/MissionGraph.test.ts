import assert from "node:assert/strict";
import { it } from "vite-plus/test";

import {
  evaluateMissionCompletion,
  evaluateTaskDependencies,
  validateMissionGraph,
  type AcceptedTask,
  type MissionCompletionProof,
  type MissionGraph,
  type MissionTask,
  type TaskArtifactPin,
} from "./MissionGraph.ts";

const scope = { projectId: "project:fixture", missionId: "mission:fixture" };
const graphVersion = 5;
const digest = (digit: string) => "sha256:" + digit.repeat(64);
const key = (name: string) => "task:" + name;
const edge = (taskId: string, contractVersion = 1) => ({ taskId, contractVersion });
const node = (taskId: string, dependencies: readonly ReturnType<typeof edge>[] = []): MissionTask => ({
  ...scope, taskId, contractVersion: 1, criterionVersion: 2, criteriaIds: ["criterion:artifact"], dependencies,
});
const artifact = (name: string, digit: string): TaskArtifactPin => ({
  taskId: key(name), attemptId: "attempt:" + name, contractVersion: 1, criterionVersion: 2,
  acceptedCommit: digit.repeat(40), artifactDigest: digest(digit),
});
const a = artifact("a", "a");
const b = artifact("b", "b");
const c = artifact("c", "c");
const accepted = (pin: TaskArtifactPin, dependencies: readonly TaskArtifactPin[] = []): AcceptedTask => ({
  ...scope, ...pin, status: "ACCEPTED", currentAttemptId: pin.attemptId,
  acceptanceId: "acceptance:" + pin.taskId, dependencies,
});
const graph: MissionGraph = {
  ...scope, graphVersion,
  tasks: [node(c.taskId, [edge(b.taskId), edge(a.taskId)]), node(b.taskId, [edge(a.taskId)]), node(a.taskId)],
  requiredTasks: [c.taskId],
  criteria: [
    { id: "criterion:artifact", oracleRef: "oracle:artifact", expectedBehavior: "Artifact proof" },
    { id: "criterion:integration", oracleRef: "oracle:integration", expectedBehavior: "Works together" },
  ],
  integrationCriteria: ["criterion:integration"],
};
const facts = [accepted(c, [b, a]), accepted(a), accepted(b, [a])];
const manifest = digest("f");
const completion: MissionCompletionProof = {
  outputManifestDigest: manifest,
  integrationEvidence: [{
    ...scope, graphVersion, outputManifestDigest: manifest, criterionId: "criterion:integration",
    verdict: "PASS", evidenceRef: "evidence:integration",
  }],
  leadAcceptance: {
    ...scope, graphVersion, outputManifestDigest: manifest, acceptanceId: "acceptance:mission",
    role: "Lead", requiredTasks: [c],
  },
};

it("M01-T05 accepts same criterion across scoped tasks and orders dependencies before their consumers", () => {
  assert.deepEqual(validateMissionGraph(graph), { kind: "valid", order: [a.taskId, b.taskId, c.taskId] });
  const reversed = { ...graph, tasks: [...graph.tasks].reverse() };
  assert.deepEqual(validateMissionGraph(reversed), validateMissionGraph(graph));
  const solo = node("task:new");
  const sameDisplayIdentity = { ...solo, missionId: "mission:other" };
  assert.equal(validateMissionGraph({ ...graph, tasks: [...graph.tasks, sameDisplayIdentity] }).kind, "invalid");
});

it("M01-T05 rejects missing or duplicate scope and graph references, cycles, and undeclared criteria", () => {
  const replaceA = (task: MissionTask): MissionGraph => ({ ...graph, tasks: [graph.tasks[0]!, graph.tasks[1]!, task] });
  const inputs: readonly [MissionGraph, string][] = [
    [{ ...graph, tasks: [...graph.tasks, graph.tasks[0]!] }, "DUPLICATE_TASK"],
    [replaceA({ ...node(a.taskId), projectId: "project:foreign" }), "TASK_SCOPE_MISMATCH"],
    [replaceA(node(a.taskId, [edge("task:absent")])), "DEPENDENCY_NOT_DECLARED"],
    [replaceA(node(a.taskId, [edge(a.taskId)])), "DEPENDENCY_CYCLE"],
    [replaceA(node(a.taskId, [edge(b.taskId)])), "DEPENDENCY_CYCLE"],
    [replaceA(node(a.taskId, [edge(b.taskId, 3)])), "DEPENDENCY_VERSION_MISMATCH"],
    [replaceA(node(a.taskId, [edge(b.taskId), edge(b.taskId)])), "DUPLICATE_DEPENDENCY"],
    [replaceA({ ...node(a.taskId), criteriaIds: ["criterion:unknown"] }), "CRITERION_NOT_DECLARED"],
    [replaceA({ ...node(a.taskId), criteriaIds: ["criterion:artifact", "criterion:artifact"] }), "INVALID_TASK"],
    [{ ...graph, integrationCriteria: ["criterion:unknown"] }, "CRITERION_NOT_DECLARED"],
    [{ ...graph, requiredTasks: ["task:absent"] }, "REQUIRED_TASK_NOT_DECLARED"],
    [{ ...graph, criteria: [...graph.criteria, graph.criteria[0]!] }, "INVALID_CRITERIA"],
    [{ ...graph, criteria: [{ ...graph.criteria[0]!, oracleRef: "   " }, graph.criteria[1]!] }, "INVALID_CRITERIA"],
  ];
  for (const [input, reason] of inputs) {
    const actual = validateMissionGraph(input);
    assert.equal(actual.kind, "invalid");
    assert.equal(actual.kind === "invalid" && actual.reason, reason);
  }
});

it("M01-T05 validates a deep graph and holds consumers until proof belongs to the current attempt", () => {
  const nodes = Array.from({ length: 5000 }, (_, index) =>
    node("chain:" + index, index === 0 ? [] : [edge("chain:" + (index - 1))]));
  const deep = validateMissionGraph({ ...graph, tasks: nodes.reverse(), requiredTasks: ["chain:4999"] });
  assert.equal(deep.kind, "valid");
  if (deep.kind === "valid") assert.equal(deep.order.at(-1), "chain:4999");
  assert.deepEqual(evaluateTaskDependencies(graph, b.taskId, []),
    { kind: "blocked", reason: "DEPENDENCY_NOT_ACCEPTED", taskId: a.taskId });
  const staleAttempt = { ...accepted(a), currentAttemptId: "attempt:replacement" };
  assert.deepEqual(evaluateTaskDependencies(graph, b.taskId, [staleAttempt]),
    { kind: "blocked", reason: "INVALID_ACCEPTANCE", taskId: a.taskId });
  const foreign = { ...accepted(a), missionId: "mission:foreign" };
  assert.deepEqual(evaluateTaskDependencies(graph, b.taskId, [foreign]),
    { kind: "blocked", reason: "DEPENDENCY_NOT_ACCEPTED", taskId: a.taskId });
  assert.deepEqual(evaluateTaskDependencies(graph, b.taskId, [accepted(a), accepted(a)]),
    { kind: "blocked", reason: "INVALID_ACCEPTANCE", taskId: a.taskId });
  for (const fact of [
    { ...accepted(a), status: "finished_unverified" },
    { ...accepted(a), acceptanceId: "" },
    accepted({ ...a, acceptedCommit: "aaaaaaa" }),
    accepted({ ...a, artifactDigest: "sha256:invalid" }),
  ]) {
    assert.deepEqual(evaluateTaskDependencies(graph, b.taskId, [fact]),
      { kind: "blocked", reason: "INVALID_ACCEPTANCE", taskId: a.taskId });
  }
});

it("M01-T07 holds stale review pins, transitive consumers, and mismatched acceptance versions", () => {
  assert.deepEqual(evaluateTaskDependencies(graph, c.taskId, facts),
    { kind: "ready", dependencies: [a, b] });
  assert.deepEqual(evaluateTaskDependencies(graph, c.taskId, facts, [b, a]),
    { kind: "ready", dependencies: [a, b] });
  const nextA = { ...a, artifactDigest: digest("e") };
  const changed = [accepted(nextA), accepted(b, [a]), accepted(c, [a, b])];
  assert.deepEqual(evaluateTaskDependencies(graph, b.taskId, changed, [a]),
    { kind: "blocked", reason: "STALE_DEPENDENCY", taskId: a.taskId });
  assert.deepEqual(evaluateTaskDependencies(graph, c.taskId, changed),
    { kind: "blocked", reason: "STALE_DEPENDENCY", taskId: a.taskId });
  assert.deepEqual(evaluateTaskDependencies(graph, b.taskId, [accepted({ ...a, criterionVersion: 3 })]),
    { kind: "blocked", reason: "INVALID_ACCEPTANCE", taskId: a.taskId });
  assert.deepEqual(evaluateTaskDependencies(graph, a.taskId, facts, [{} as TaskArtifactPin]),
    { kind: "blocked", reason: "STALE_DEPENDENCY", taskId: a.taskId });
  for (const prev of [
    [],
    [a, a],
    [{ ...a, acceptedCommit: "d".repeat(40) }],
    [{ ...a, artifactDigest: "sha256:invalid" }],
    [{ ...a, attemptId: "attempt:previous" }],
  ]) {
    assert.equal(evaluateTaskDependencies(graph, b.taskId, facts, prev).kind, "blocked");
  }
});

it("M01-T08 completes on Mission-owned evidence and Lead proof after accepting required tasks", () => {
  assert.deepEqual(evaluateMissionCompletion(graph, facts, completion), { kind: "complete" });
  assert.deepEqual(evaluateMissionCompletion(graph, facts, { ...completion, integrationEvidence: [] }),
    { kind: "blocked", reason: "INTEGRATION_CRITERION_UNPROVEN", criterionId: "criterion:integration" });
  const wrongGraph = { ...completion.integrationEvidence[0]!, graphVersion: graphVersion - 1 };
  assert.equal(evaluateMissionCompletion(graph, facts, { ...completion, integrationEvidence: [wrongGraph] }).kind, "blocked");
  assert.equal(evaluateMissionCompletion(graph, facts, {
    ...completion, integrationEvidence: [completion.integrationEvidence[0]!, completion.integrationEvidence[0]!],
  }).kind, "blocked");
  assert.equal(evaluateMissionCompletion(graph, facts, { ...completion, leadAcceptance: undefined }).kind, "blocked");
  assert.equal(evaluateMissionCompletion(graph, facts, {
    ...completion,
    leadAcceptance: { ...completion.leadAcceptance!, role: "Reviewer" },
  }).kind, "blocked");
  assert.equal(evaluateMissionCompletion(graph, facts, {
    ...completion,
    leadAcceptance: { ...completion.leadAcceptance!, requiredTasks: [c, {} as TaskArtifactPin] },
  }).kind, "blocked");
  assert.equal(evaluateMissionCompletion(graph, facts, { ...completion, outputManifestDigest: "missing" }).kind, "blocked");
  const replacement = { ...c, acceptedCommit: "d".repeat(40), artifactDigest: digest("d") };
  assert.equal(evaluateMissionCompletion(graph, [facts[1]!, facts[2]!, accepted(replacement, [a, b])], completion).kind, "blocked");
  assert.deepEqual(evaluateMissionCompletion(graph, [accepted({ ...a, artifactDigest: digest("e") }), ...facts.filter((fact) => fact.taskId !== a.taskId)], completion),
    { kind: "blocked", reason: "STALE_DEPENDENCY", taskId: a.taskId });
});

it("M01-T08 distinguishes explicit no-integration criteria from a missing declaration", () => {
  const empty = { ...graph, integrationCriteria: [] };
  const withoutEvidence = { ...completion, integrationEvidence: [] };
  assert.deepEqual(evaluateMissionCompletion(empty, facts, withoutEvidence), { kind: "complete" });
  assert.equal(evaluateMissionCompletion(empty, [accepted(a), accepted(b, [a])], withoutEvidence).kind, "blocked");
  assert.equal(evaluateMissionCompletion(empty, facts, { ...withoutEvidence, leadAcceptance: undefined }).kind, "blocked");
  const missing = { ...graph, integrationCriteria: undefined };
  assert.deepEqual(validateMissionGraph(missing), { kind: "invalid", reason: "INTEGRATION_CRITERIA_MISSING" });
  assert.equal(evaluateMissionCompletion(missing, facts, withoutEvidence).kind, "blocked");
});
