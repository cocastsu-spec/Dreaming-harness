import type {
  EnvironmentId,
  SlpMissionReadback,
  SlpMissionGraph,
  SlpOperationReceipt,
  SlpTaskAcceptance,
} from "@t3tools/contracts";
import { T, useMessages } from "gt-react";

import { LeadReview, type LeadReviewAccess } from "./LeadReview";
import { TaskPlanning, type TaskPlanningAccess } from "./TaskPlanning";
import { MissionDiff } from "./MissionDiff";
import { TaskStop, type TaskStopAccess } from "./TaskStop";
import { workspaceLabels } from "./WorkspaceNavigation";

export type MissionView = "Overview" | "Agents" | "Tasks" | "Worktrees" | "Review" | "Activity";

function consistentTasks(snapshot: SlpMissionReadback) {
  const { mission, graph, tasks, attempts, completion, completionDrain } = snapshot;
  if (new Set(tasks.map((task) => task.taskId)).size !== tasks.length) return false;
  if (mission.status === "RUNNING" && (completion !== null || completionDrain !== null)) {
    return false;
  }
  if (
    graph &&
    (graph.projectId !== mission.projectId ||
      graph.missionId !== mission.missionId ||
      new Set(graph.tasks.map((task) => task.taskId)).size !== graph.tasks.length ||
      graph.tasks.some(
        (task) => task.projectId !== mission.projectId || task.missionId !== mission.missionId,
      ))
  ) {
    return false;
  }
  const attemptKeys = attempts.map((item) => JSON.stringify([item.taskId, item.attemptId]));
  if (new Set(attemptKeys).size !== attemptKeys.length) return false;
  const assignments = new Set<string>();
  for (const task of tasks) {
    const attempt = attempts.find(
      (item) => item.taskId === task.taskId && item.attemptId === task.currentAttemptId,
    );
    if (!attempt) continue;
    if (assignments.has(attempt.assignmentId)) return false;
    assignments.add(attempt.assignmentId);
    if (task.status !== "ASSIGNED" && task.status !== "IN_PROGRESS") continue;
    if (attempt.handback || attempt.review || attempt.acceptance) return false;
    if (graph) {
      const contract = graph.tasks.find((item) => item.taskId === task.taskId);
      if (
        !contract ||
        attempt.graphVersion > graph.graphVersion ||
        attempt.contractVersion !== contract.contractVersion ||
        attempt.criterionVersion !== contract.criterionVersion
      ) {
        return false;
      }
    }
  }
  return true;
}

function matchingPins(
  dependencies: SlpMissionGraph["tasks"][number]["dependencies"],
  frozen: SlpTaskAcceptance["dependencies"],
  facts: ReadonlyMap<string, SlpTaskAcceptance>,
) {
  if (frozen.length !== dependencies.length) return false;
  const pins = new Map(frozen.map((pin) => [pin.taskId, pin]));
  return dependencies.every((dep) => {
    const pin = pins.get(dep.taskId);
    const parent = facts.get(dep.taskId);
    return (
      pin &&
      parent &&
      dep.contractVersion === parent.contractVersion &&
      pin.contractVersion === parent.contractVersion &&
      pin.criterionVersion === parent.criterionVersion &&
      pin.attemptId === parent.attemptId &&
      pin.acceptedCommit === parent.acceptedCommit &&
      pin.artifactDigest === parent.artifactDigest
    );
  });
}

function taskReadiness(snapshot: SlpMissionReadback, current: SlpMissionReadback["attempts"]) {
  const { graph, tasks } = snapshot;
  if (!graph) return [];
  const started = new Map(tasks.map((task) => [task.taskId, task]));
  const contracts = new Map(graph.tasks.map((task) => [task.taskId, task]));
  const facts = new Map<string, SlpTaskAcceptance>();
  for (const { taskId, attemptId, acceptance } of current) {
    const contract = contracts.get(taskId);
    if (
      contract &&
      started.get(taskId)?.status === "ACCEPTED" &&
      acceptance?.projectId === graph.projectId &&
      acceptance.missionId === graph.missionId &&
      acceptance.taskId === taskId &&
      acceptance.attemptId === attemptId &&
      acceptance.contractVersion === contract.contractVersion &&
      acceptance.criterionVersion === contract.criterionVersion
    ) {
      facts.set(taskId, acceptance);
    }
  }

  // An accepted task can depend on superseded artifacts. Verify each ancestor once, roots first.
  const accepted = new Set<string>();
  const waiting = new Map<string, string[]>();
  const remaining = new Map<string, number>();
  for (const { taskId, dependencies } of graph.tasks) {
    const fact = facts.get(taskId);
    if (!fact || !matchingPins(dependencies, fact.dependencies, facts)) continue;
    if (!dependencies.length) accepted.add(taskId);
    remaining.set(taskId, dependencies.length);
    for (const dep of dependencies) {
      const children = waiting.get(dep.taskId) ?? [];
      children.push(taskId);
      waiting.set(dep.taskId, children);
    }
  }
  for (const parent of accepted) {
    for (const child of waiting.get(parent) ?? []) {
      const count = remaining.get(child)! - 1;
      remaining.set(child, count);
      if (count === 0) accepted.add(child);
    }
  }
  return graph.tasks.map((task) => ({
    task,
    started: started.get(task.taskId),
    matches: (pins: SlpTaskAcceptance["dependencies"]) =>
      matchingPins(task.dependencies, pins, facts),
    blocked: task.dependencies.filter(
      (dep) =>
        !accepted.has(dep.taskId) || facts.get(dep.taskId)?.contractVersion !== dep.contractVersion,
    ),
  }));
}

export function MissionDetails({
  snapshot,
  view,
  receipt,
  stop,
  diffAccess,
  lead,
}: {
  snapshot: SlpMissionReadback;
  view: Exclude<MissionView, "Overview">;
  receipt: SlpOperationReceipt | null;
  stop?: (TaskStopAccess & TaskPlanningAccess) | null;
  lead?: LeadReviewAccess | null;
  diffAccess?:
    | { environmentId: EnvironmentId; principalId: string; connection: string }
    | undefined;
}) {
  const messages = useMessages();
  const { mission, graph, attempts, tasks, completion, completionDrain, outputManifest } = snapshot;
  if ((view === "Tasks" || view === "Review") && !consistentTasks(snapshot)) {
    return (
      <p role="alert" className="mt-3 text-sm text-destructive">
        <T>The task assignments are inconsistent. Refresh the Mission before continuing.</T>
      </p>
    );
  }
  const current = attempts.filter((attempt) =>
    tasks.some(
      (task) => task.taskId === attempt.taskId && task.currentAttemptId === attempt.attemptId,
    ),
  );
  const readiness = view === "Tasks" || view === "Review" ? taskReadiness(snapshot, current) : [];
  const unassigned = readiness.filter(({ started }) => !started);
  const eligible = unassigned.filter(({ blocked }) => !blocked.length).map(({ task }) => task);
  const rows =
    view === "Review"
      ? attempts.filter((attempt) => attempt.handback || attempt.review || attempt.revision)
      : current;
  const created =
    receipt?.action === "slp.mission.create" &&
    receipt.projectId === mission.projectId &&
    receipt.missionId === mission.missionId
      ? receipt
      : null;
  return (
    <section
      className="mt-4 grid gap-3 text-sm wrap-anywhere"
      aria-label={messages(workspaceLabels[view])}
    >
      <p className="text-muted-foreground">
        <T>Mission snapshot</T> · <code>{mission.missionId}</code> · <T>Version</T>{" "}
        {mission.version} · <T>Generation</T> {mission.generation}
      </p>
      {view === "Tasks" &&
        unassigned.map(({ task, blocked }) => (
          <div key={task.taskId} className="rounded-md border border-border p-3">
            <p className="font-medium">
              {task.taskId} · {blocked.length ? <T>Blocked</T> : <T>Unassigned</T>}
            </p>
            {blocked.length > 0 && (
              <p className="text-muted-foreground">
                <T>Waiting for current acceptance of</T>{" "}
                {blocked.map((dep) => dep.taskId).join(", ")}
              </p>
            )}
            {graph?.criteria
              .filter(({ id }) => task.criteriaIds.includes(id))
              .map((criterion) => (
                <p key={criterion.id}>
                  {criterion.id} · {criterion.expectedBehavior} · <T>Oracle</T>{" "}
                  {criterion.oracleRef}
                </p>
              ))}
            {task.dependencies.map((dep) => (
              <p key={dep.taskId}>
                <T>Depends on</T> {dep.taskId} · <T>Contract</T> {dep.contractVersion}
              </p>
            ))}
          </div>
        ))}
      {view === "Tasks" &&
        !snapshot.authority &&
        stop &&
        (mission.status === "DRAFT" || mission.status === "RUNNING") &&
        (graph ? eligible.length > 0 : tasks.length === 0 && attempts.length === 0) && (
          <TaskPlanning access={stop} mission={mission} unassigned={eligible} />
        )}
      {view === "Tasks" ? (
        tasks.length === 0 ? (
          unassigned.length > 0 ? null : (
            <p>
              <T>No tasks in this Mission.</T>
            </p>
          )
        ) : (
          <ul className="grid gap-2">
            {tasks.map((task) => {
              const runtime = snapshot.runtime?.tasks.find((item) => item.taskId === task.taskId);
              const contract = graph?.tasks.find((item) => item.taskId === task.taskId);
              const attempt = current.find(
                (item) => item.taskId === task.taskId && item.attemptId === task.currentAttemptId,
              );
              return (
                <li key={task.taskId}>
                  <details className="rounded-md border border-border p-3">
                    <summary className="cursor-pointer font-medium">
                      {task.taskId} · {runtime?.status ?? task.status}
                    </summary>
                    <p>
                      <T>Current attempt</T> · {task.currentAttemptId}
                    </p>
                    {runtime?.waitingReason && (
                      <p>
                        <T>Waiting</T> · {runtime.waitingReason}
                      </p>
                    )}
                    {runtime?.updatedAt && (
                      <p>
                        <T>Updated</T> ·{" "}
                        <time dateTime={runtime.updatedAt}>{runtime.updatedAt}</time>
                      </p>
                    )}
                    {contract && (
                      <p>
                        <T>Criteria</T> · {contract.criteriaIds.join(", ")}
                      </p>
                    )}
                    {contract?.dependencies.map((dep) => (
                      <p key={dep.taskId}>
                        <T>Depends on</T> {dep.taskId} · <T>Contract</T> {dep.contractVersion}
                      </p>
                    ))}
                    {attempt ? (
                      <>
                        <p>
                          <T>Engineer</T> · {attempt.engineerId}
                        </p>
                        <p>
                          <T>Workspace reference</T> · {attempt.workspaceRef}
                        </p>
                        {stop &&
                          mission.status === "RUNNING" &&
                          (task.status === "ASSIGNED" || task.status === "IN_PROGRESS") && (
                            <TaskStop
                              key={attempt.attemptId}
                              access={stop}
                              mission={mission}
                              attempt={attempt}
                            />
                          )}
                        {attempt.handback && (
                          <p>
                            <T>Candidate</T> · <code>{attempt.handback.commit}</code>
                          </p>
                        )}
                      </>
                    ) : (
                      <p>
                        <T>No assignment was reported for this attempt.</T>
                      </p>
                    )}
                  </details>
                </li>
              );
            })}
          </ul>
        )
      ) : view === "Activity" ? (
        <div className="grid gap-2">
          {created && (
            <details className="rounded-md border border-border p-3">
              <summary className="cursor-pointer">
                <T>Mission creation receipt</T> · {created.operationId}
              </summary>
              <p>
                <T>Mission ID</T> · {created.missionId}
              </p>
              <p>
                <T>Project ID</T> · {created.projectId}
              </p>
              <p>
                <T>Event sequence</T> · {created.eventSequence}
              </p>
              <p>
                <T>Version</T> {created.version} · <T>Generation</T> {created.generation}
              </p>
            </details>
          )}
          {attempts.map((attempt) => (
            <div
              key={JSON.stringify([attempt.taskId, attempt.attemptId])}
              className="rounded-md border border-border p-3"
            >
              <p>
                {attempt.taskId} · {attempt.attemptId} · {attempt.assignmentId}
              </p>
              {attempt.revision && (
                <p>
                  {attempt.revision.revisedAt} · {attempt.revision.operationId} ·{" "}
                  {attempt.revision.reason}
                </p>
              )}
              {attempt.handback && (
                <p>
                  {attempt.handback.submittedAt} · {attempt.handback.handbackId}
                </p>
              )}
              {attempt.review && (
                <p>
                  {attempt.review.requestedAt} · {attempt.review.reviewId}
                </p>
              )}
              {attempt.review?.decision && (
                <p>
                  {attempt.review.decision.recordedAt} · {attempt.review.decision.decisionId} ·{" "}
                  {attempt.review.decision.verdict}
                </p>
              )}
              {attempt.acceptance && (
                <p>
                  {attempt.acceptance.acceptedAt} · {attempt.acceptance.acceptanceId}
                </p>
              )}
            </div>
          ))}
          {completion && (
            <p>
              <T>Mission accepted</T> · {completion.acceptedAt} · {completion.acceptanceId}
            </p>
          )}
          {outputManifest && (
            <p>
              <T>Output digest</T> · <code>{outputManifest.digest}</code>
            </p>
          )}
          {completionDrain?.map((item) => (
            <p key={item.intentId}>
              <T>Stop</T> · {item.intentId} · {item.state} · {item.targetRunId} ·{" "}
              {item.nativeReceiptRef}
            </p>
          ))}
          {!created && !attempts.length && !completion && !completionDrain?.length && (
            <p>
              <T>No operation receipts are available for this Mission in this session.</T>
            </p>
          )}
        </div>
      ) : (
        <>
          {!rows.length && (
            <p>
              {view === "Review" ? (
                <T>No reviews have been requested.</T>
              ) : view === "Agents" ? (
                <T>No current Engineer assignments.</T>
              ) : (
                <T>No current Mission worktree bindings.</T>
              )}
            </p>
          )}
          {rows.map((attempt) => {
            const entry = readiness.find(({ task }) => task.taskId === attempt.taskId);
            const currentAttempt = entry?.started?.currentAttemptId === attempt.attemptId;
            return (
              <details
                key={JSON.stringify([attempt.taskId, attempt.attemptId])}
                className="rounded-md border border-border p-3"
              >
                <summary className="cursor-pointer font-medium">
                  {view === "Review"
                    ? (attempt.review?.reviewId ??
                      attempt.handback?.handbackId ??
                      attempt.attemptId)
                    : view === "Agents"
                      ? attempt.engineerId
                      : attempt.workspaceRef}{" "}
                  · {attempt.taskId}
                  {view === "Review" && entry?.started && (
                    <> · {currentAttempt ? entry.started.status : <T>Previous attempt</T>}</>
                  )}
                </summary>
                <p>
                  <T>Attempt</T> · {attempt.attemptId}
                </p>
                <p>
                  <T>Assignment</T> · {attempt.assignmentId}
                </p>
                <p>
                  <T>Engineer</T> · {attempt.engineerId}
                </p>
                <p>
                  <T>Workspace reference</T> · {attempt.workspaceRef}
                </p>
                <p>
                  <T>Base commit</T> · <code>{attempt.baseCommit}</code>
                </p>
                {attempt.handback && (
                  <>
                    <p>
                      <T>Candidate commit</T> · <code>{attempt.handback.commit}</code>
                    </p>
                    <p>
                      <T>Artifact digest</T> · <code>{attempt.handback.artifactDigest}</code>
                    </p>
                    {view === "Review" &&
                      diffAccess &&
                      (!attempt.review ||
                        (attempt.review.reviewedCommit === attempt.handback.commit &&
                          attempt.review.artifactDigest === attempt.handback.artifactDigest)) && (
                        <MissionDiff
                          key={attempt.handback.artifactDigest}
                          {...diffAccess}
                          target={{
                            projectId: mission.projectId,
                            missionId: mission.missionId,
                            taskId: attempt.taskId,
                            attemptId: attempt.attemptId,
                            commit: attempt.handback.commit,
                            artifactDigest: attempt.handback.artifactDigest,
                          }}
                        />
                      )}
                    {view === "Review" &&
                      attempt.handback.evidence.map((item, index) => (
                        <p key={index}>
                          <T>Handback evidence</T> · {item.evidenceRef} · {item.environmentRef} ·{" "}
                          <code>{item.command}</code>
                        </p>
                      ))}
                  </>
                )}
                {view === "Review" && attempt.revision && (
                  <p>
                    <T>Revision of</T> {attempt.previousAttemptId} · {attempt.revision.reason} ·{" "}
                    {attempt.revision.operationId}
                  </p>
                )}
                {attempt.review && (
                  <>
                    <p>
                      <T>Reviewer</T> · {attempt.review.reviewerId} · <T>Round</T>{" "}
                      {attempt.review.previewIndex}
                    </p>
                    <p>
                      <T>Reviewed commit</T> · <code>{attempt.review.reviewedCommit}</code>
                    </p>
                    {attempt.review.decision ? (
                      <>
                        <p>
                          {attempt.review.decision.verdict} ·{" "}
                          {attempt.review.decision.applied ? <T>Applied</T> : <T>Not applied</T>}
                        </p>
                        {attempt.review.decision.findings.map((item) => (
                          <p key={item.findingId}>
                            {item.findingId} · {item.status} · {item.severity} · {item.summary} ·{" "}
                            {item.evidenceRef}
                          </p>
                        ))}
                        {view === "Review" &&
                          attempt.review.decision.criterionEvidence.map((item) => (
                            <p key={item.criterionId}>
                              {item.criterionId} · {item.verdict} · {item.evidenceRef} ·{" "}
                              <code>{item.command}</code>
                            </p>
                          ))}
                      </>
                    ) : (
                      <p>
                        <T>No decision recorded.</T>
                      </p>
                    )}
                  </>
                )}
                {view === "Review" && attempt.acceptance && (
                  <p>
                    <T>Accepted commit</T> · {attempt.acceptance.acceptedCommit} ·{" "}
                    {attempt.acceptance.acceptanceId}
                  </p>
                )}
                {view === "Review" &&
                  !snapshot.authority &&
                  lead &&
                  currentAttempt &&
                  entry?.started &&
                  !entry.blocked.length &&
                  mission.status === "RUNNING" &&
                  !attempt.acceptance &&
                  attempt.handback && (
                    <LeadReview
                      key={JSON.stringify([
                        lead.environmentId,
                        lead.connection,
                        lead.principalId,
                        mission.projectId,
                        mission.missionId,
                        mission.generation,
                        mission.version,
                      ])}
                      access={lead}
                      mission={mission}
                      attempt={attempt}
                      contract={entry.task}
                      status={entry.started.status}
                      pinsMatch={entry.matches(
                        attempt.review?.dependencies ?? attempt.dependencies,
                      )}
                    />
                  )}
              </details>
            );
          })}
        </>
      )}
    </section>
  );
}
