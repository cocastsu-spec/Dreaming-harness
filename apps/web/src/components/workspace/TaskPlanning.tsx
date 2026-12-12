import {
  SlpId,
  type SlpMissionGraph,
  type SlpMissionReadback,
  type SlpPrepareAssignmentInput,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { T, useGT } from "gt-react";
import { useLayoutEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import type { TaskStopAccess } from "./TaskStop";
import {
  type AssignCommand,
  type GraphCommand,
  commitWorkspaceMission,
  prepareWorkspaceAssignment,
} from "./workspaceMissionClient";

export type PendingTaskWrite =
  | { kind: "prepare"; command: SlpPrepareAssignmentInput }
  | { kind: "confirm"; command: AssignCommand }
  | { kind: "commit"; command: AssignCommand | GraphCommand };

export interface TaskPlanningAccess extends Pick<
  TaskStopAccess,
  "environmentId" | "connection" | "principalId"
> {
  pending: PendingTaskWrite | undefined;
  saved: readonly SlpPrepareAssignmentInput[];
  remember(write: PendingTaskWrite | null, rejectedPreparationId?: string): void;
  refresh(): void;
}

const isId = Schema.is(SlpId);
type Mission = SlpMissionReadback["mission"];

function graphFromForm(form: FormData, { projectId, missionId }: Mission): SlpMissionGraph | null {
  const scope = { projectId, missionId };
  const tasks: SlpMissionGraph["tasks"][number][] = [];
  const criteria = new Map<string, SlpMissionGraph["criteria"][number]>();
  const requiredTasks = form.getAll("task").map((value) => String(value).trim());
  if (!requiredTasks.every(isId) || new Set(requiredTasks).size !== requiredTasks.length)
    return null;
  for (const [index, taskId] of requiredTasks.entries()) {
    const field = (name: string) => String(form.get(name + index) ?? "").trim();
    const id = field("criterion");
    const expectedBehavior = field("behavior");
    const oracleRef = field("oracle");
    const existing = criteria.get(id);
    if (
      !isId(id) ||
      !expectedBehavior ||
      !oracleRef ||
      (existing &&
        (existing.expectedBehavior !== expectedBehavior || existing.oracleRef !== oracleRef))
    ) {
      return null;
    }
    criteria.set(id, { id, expectedBehavior, oracleRef });
    const parents = field("dependencies")
      .split(/[,\s]+/)
      .filter(Boolean);
    if (
      new Set(parents).size !== parents.length ||
      parents.some((parent) => !tasks.some((task) => task.taskId === parent))
    )
      return null;
    tasks.push({
      ...scope,
      taskId,
      contractVersion: 1,
      criterionVersion: 1,
      criteriaIds: [id],
      dependencies: parents.map((parent) => ({ taskId: parent, contractVersion: 1 })),
    });
  }
  return {
    ...scope,
    graphVersion: 1,
    tasks,
    requiredTasks,
    criteria: [...criteria.values()],
    integrationCriteria: [],
  };
}

function envelope(expectedVersion: number, operationKey = randomUUID()) {
  return {
    schemaVersion: 1 as const,
    commandId: randomUUID(),
    correlationId: randomUUID(),
    operationKey,
    expectedVersion,
  };
}

export function TaskPlanning({
  access,
  mission,
  unassigned,
}: {
  access: TaskPlanningAccess;
  mission: Mission;
  unassigned: SlpMissionGraph["tasks"];
}) {
  const gt = useGT();
  const { environmentId, connection, principalId, remember } = access;
  const pendingTask = access.pending?.command.target.taskId;
  const canRetry =
    pendingTask === null
      ? !unassigned.length
      : unassigned.some((task) => task.taskId === pendingTask);
  const pending = canRetry ? access.pending : undefined;
  const { projectId, missionId, generation, version } = mission;
  const [selectedTask, setSelectedTask] = useState(unassigned[0]?.taskId);
  const saved = access.saved.filter((command) => command.target.taskId === selectedTask);
  const [count, setCount] = useState(2);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const active = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => active.current?.abort(), []);

  async function send(write: Exclude<PendingTaskWrite, { kind: "confirm" }>) {
    if (active.current) return;
    const controller = new AbortController();
    active.current = controller;
    const { signal } = controller;
    setBusy(true);
    setError("");
    remember(write);
    try {
      const result =
        write.kind === "prepare"
          ? await prepareWorkspaceAssignment(
              environmentId,
              { connection, principalId, command: write.command },
              signal,
            )
          : await commitWorkspaceMission(
              environmentId,
              { connection, principalId, command: write.command },
              signal,
            );
      if (signal.aborted) return;
      if (result.status !== "ok") {
        if (result.status === "unavailable") return;
        // An earlier uncertain request can still own a reservation even if this retry failed.
        const rejectedId =
          write.kind === "prepare" &&
          !access.saved.some((item) => item.assignmentId === write.command.assignmentId)
            ? write.command.assignmentId
            : undefined;
        remember(null, rejectedId);
        setError(
          result.status === "denied"
            ? gt("The server denied this request. Check your Lead access.")
            : gt("The server rejected this request. Check dependencies and refresh the Mission."),
        );
        return;
      }
      const value = result.value;
      if ("state" in value) {
        if (write.kind !== "prepare") return;
        if (value.state === "RETRYABLE") {
          setError(
            value.reason === "ACCOUNT_UNAVAILABLE"
              ? gt("The account is unavailable. Retry when it has capacity.")
              : value.reason === "RESOURCE_UNAVAILABLE"
                ? gt("Workspace resources are unavailable. Retry when capacity is available.")
                : gt("Workspace preparation is unconfirmed. Retry the same request."),
          );
          return;
        }
        const { target, assignmentId, engineerId } = write.command;
        remember({
          kind: "confirm",
          command: {
            ...envelope(version, value.operationKey),
            action: "slp.task.assign",
            target,
            payload: { assignmentId, engineerId, workspaceRef: value.workspaceRef },
          },
        });
        return;
      }
      if (
        write.kind !== "commit" ||
        value.action !== write.command.action ||
        value.projectId !== projectId ||
        value.missionId !== missionId ||
        value.generation !== generation ||
        value.version !== version + 1
      )
        return;
      access.refresh();
    } finally {
      active.current = null;
      if (!signal.aborted) setBusy(false);
    }
  }

  const assignment =
    pending && pending.kind !== "prepare" && pending.command.action === "slp.task.assign"
      ? pending.command
      : null;
  return (
    <div className="grid gap-3 rounded-md border border-border p-3">
      {error && <p role="alert">{error}</p>}
      {pending && (
        <div className="grid gap-2">
          {assignment && (
            <>
              <p>
                <T>Task</T> · {assignment.target.taskId} · <T>Engineer</T> ·{" "}
                {assignment.payload.engineerId}
              </p>
              <p>
                <T>Assignment</T> · {assignment.payload.assignmentId}
              </p>
              <p>
                <T>Workspace reference</T> · {assignment.payload.workspaceRef}
              </p>
            </>
          )}
          {pending.kind === "prepare" && (
            <p>
              <T>Task</T> · {pending.command.target.taskId} · <T>Engineer</T> ·{" "}
              {pending.command.engineerId}
            </p>
          )}
          {busy ? (
            <p role="status">
              <T>Waiting for the server…</T>
            </p>
          ) : (
            <>
              {!error && pending.kind !== "confirm" && (
                <p role="alert">
                  <T>Request unconfirmed. Retry to reuse the same operation.</T>
                </p>
              )}
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  onClick={() =>
                    void send(
                      pending.kind === "confirm"
                        ? { kind: "commit", command: pending.command }
                        : pending,
                    )
                  }
                >
                  {pending.kind === "confirm" ? (
                    <T>Confirm assignment</T>
                  ) : pending.kind === "prepare" ? (
                    <T>Retry preparation</T>
                  ) : assignment ? (
                    <T>Retry assignment</T>
                  ) : (
                    <T>Retry graph</T>
                  )}
                </Button>
                {pending.kind !== "commit" && (
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => {
                      remember(null);
                      setError("");
                    }}
                  >
                    <T>Dismiss preparation</T>
                  </Button>
                )}
              </div>
            </>
          )}
        </div>
      )}
      <form
        hidden={!!pending}
        onSubmit={(event) => {
          event.preventDefault();
          if (pending) return;
          const form = new FormData(event.currentTarget);
          if (!unassigned.length) {
            const payload = graphFromForm(form, mission);
            if (!payload) {
              setError(
                gt(
                  "Check task and criterion IDs. Use unique tasks, consistent criteria and only earlier tasks as dependencies.",
                ),
              );
              return;
            }
            void send({
              kind: "commit",
              command: {
                ...envelope(version),
                action: "slp.graph.update",
                payload,
                target: { projectId, missionId, generation, taskId: null, attemptId: null },
              },
            });
            return;
          }
          const taskId = String(form.get("task"));
          const engineerId = String(form.get("engineer") ?? "").trim();
          if (!isId(engineerId) || !unassigned.some((task) => task.taskId === taskId)) {
            setError(gt("Select a task and enter a valid Engineer principal ID."));
            return;
          }
          const previous = saved.find((command) => command.engineerId === engineerId);
          if (previous && !form.has("fresh")) {
            void send({ kind: "prepare", command: { ...previous, expectedVersion: version } });
            return;
          }
          void send({
            kind: "prepare",
            command: {
              expectedVersion: version,
              assignmentId: randomUUID(),
              engineerId,
              target: { projectId, missionId, generation, taskId, attemptId: randomUUID() },
            },
          });
        }}
      >
        {unassigned.length ? (
          <div className="grid gap-3">
            <label className="grid gap-1">
              <T>Task to assign</T>
              <select
                name="task"
                value={selectedTask}
                onChange={(event) => {
                  setSelectedTask(event.target.value);
                  setError("");
                }}
                className="w-full rounded-md border border-border bg-background px-3 py-2"
              >
                {unassigned.map(({ taskId }) => (
                  <option key={taskId} value={taskId}>
                    {taskId}
                  </option>
                ))}
              </select>
            </label>
            {saved.length > 0 && (
              <div className="grid gap-2">
                <p>
                  <T>Resume a saved preparation to check the workspace and confirm again.</T>
                </p>
                {saved.map((command) => (
                  <div key={command.assignmentId} className="grid gap-1">
                    <p>
                      <T>Engineer</T> · {command.engineerId} · <T>Assignment</T> ·{" "}
                      {command.assignmentId}
                    </p>
                    <div>
                      <Button
                        type="button"
                        variant="outline"
                        onClick={() =>
                          void send({
                            kind: "prepare",
                            command: { ...command, expectedVersion: version },
                          })
                        }
                      >
                        <T>Resume preparation</T>
                      </Button>
                    </div>
                  </div>
                ))}
                <label key={saved[0]?.assignmentId} className="flex items-start gap-2">
                  <input type="checkbox" name="fresh" />
                  <T>Start a new preparation if the previous reservation expired.</T>
                </label>
              </div>
            )}
            <label key={selectedTask}>
              <T>Engineer principal ID</T>
              <Input
                nativeInput
                name="engineer"
                defaultValue={saved[0]?.engineerId}
                required
                maxLength={256}
              />
            </label>
            <div>
              <Button type="submit">
                <T>Prepare assignment</T>
              </Button>
            </div>
          </div>
        ) : (
          <div className="grid gap-3">
            <p>
              <T>All tasks are required. Leave dependencies blank for independent tasks.</T>
            </p>
            {Array.from({ length: count }, (_, index) => (
              <fieldset key={index} className="grid min-w-0 gap-2">
                <legend className="pb-1 font-medium">
                  {gt("Task {number}", { number: index + 1 })}
                </legend>
                <div className="grid gap-2 sm:grid-cols-2">
                  <label>
                    <T>Task ID</T>
                    <Input nativeInput name="task" required maxLength={256} />
                  </label>
                  <label>
                    <T>Criterion ID</T>
                    <Input nativeInput name={"criterion" + index} required maxLength={256} />
                  </label>
                  <label>
                    <T>Expected behavior</T>
                    <Input nativeInput name={"behavior" + index} required maxLength={4096} />
                  </label>
                  <label>
                    <T>Oracle reference</T>
                    <Input nativeInput name={"oracle" + index} required maxLength={4096} />
                  </label>
                </div>
                {index > 0 && (
                  <label>
                    <T>Earlier task IDs to depend on, separated by commas</T>
                    <Input nativeInput name={"dependencies" + index} />
                  </label>
                )}
              </fieldset>
            ))}
            <div className="flex flex-wrap gap-2">
              <Button type="button" variant="outline" onClick={() => setCount(count + 1)}>
                <T>Add task</T>
              </Button>
              {count > 1 && (
                <Button type="button" variant="outline" onClick={() => setCount(count - 1)}>
                  <T>Remove last task</T>
                </Button>
              )}
              <Button type="submit">
                <T>Create task graph</T>
              </Button>
            </div>
          </div>
        )}
      </form>
    </div>
  );
}
