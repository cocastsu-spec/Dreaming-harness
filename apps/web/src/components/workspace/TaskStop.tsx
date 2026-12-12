import type { EnvironmentId, SlpMissionReadback, SlpOperationReceipt } from "@t3tools/contracts";
import { T, useGT } from "gt-react";
import { type RefObject, useLayoutEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { Button } from "../ui/button";
import { commitWorkspaceMission, type TaskStopCommand } from "./workspaceMissionClient";

export interface TaskStopAccess {
  environmentId: EnvironmentId;
  connection: string;
  principalId: string;
  retries: RefObject<Map<string, TaskStopCommand>>;
  onReceipt(command: TaskStopCommand, value: SlpOperationReceipt): void;
}

export function TaskStop({
  access,
  mission,
  attempt,
}: {
  access: TaskStopAccess;
  mission: SlpMissionReadback["mission"];
  attempt: SlpMissionReadback["attempts"][number];
}) {
  const gt = useGT();
  const { environmentId, connection, principalId, retries } = access;
  const { projectId, missionId, generation, version } = mission;
  const { taskId, attemptId, assignmentId, engineerId } = attempt;
  const [state, setState] = useState<
    "idle" | "confirm" | "sending" | "unavailable" | "denied" | "rejected"
  >("idle");
  const active = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => active.current?.abort(), []);

  async function submit() {
    if (active.current || (state !== "confirm" && state !== "unavailable")) return;
    const target = { projectId, missionId, generation, taskId, attemptId };
    // A reconnect may restore the same principal and snapshot after the reply was lost.
    const key = JSON.stringify([principalId, target, version, assignmentId, engineerId]);
    const command: TaskStopCommand = retries.current.get(key) ?? {
      schemaVersion: 1,
      action: "slp.task.stop",
      commandId: randomUUID(),
      operationKey: randomUUID(),
      correlationId: randomUUID(),
      expectedVersion: version,
      target,
      payload: { assignmentId, engineerId, reason: "Stop requested from Workspace Tasks" },
    };
    const controller = new AbortController();
    active.current = controller;
    retries.current.set(key, command);
    setState("sending");
    const result = await commitWorkspaceMission(
      environmentId,
      { connection, principalId, command },
      controller.signal,
    );
    if (controller.signal.aborted) return;
    active.current = null;
    if (result.status !== "ok") {
      if (result.status === "rejected") retries.current.delete(key);
      setState(result.status);
      return;
    }
    const receipt = result.value;
    if (
      receipt.action !== command.action ||
      receipt.projectId !== projectId ||
      receipt.missionId !== missionId ||
      receipt.generation !== generation ||
      receipt.version !== version + 1
    ) {
      setState("unavailable");
      return;
    }
    retries.current.delete(key);
    access.onReceipt(command, receipt);
  }

  if (state === "idle") {
    return (
      <Button type="button" className="mt-2" variant="outline" onClick={() => setState("confirm")}>
        <T>Stop Engineer</T>
      </Button>
    );
  }
  if (state === "denied" || state === "rejected") {
    return (
      <p role="alert" className="mt-2 text-destructive">
        {state === "denied" ? (
          <T>The server denied this Stop request. Refresh the Mission to check access.</T>
        ) : (
          <T>The server rejected this Stop request. Refresh the Mission before trying again.</T>
        )}
      </p>
    );
  }
  return (
    <div className="mt-2 grid gap-2 rounded-md border border-border p-3">
      <p>
        {gt("Stop Engineer {engineer} on task {task}, attempt {attempt}?", {
          engineer: engineerId,
          task: taskId,
          attempt: attemptId,
        })}{" "}
        <T>This request applies only to this assignment.</T>
      </p>
      {state === "unavailable" && (
        <p role="alert">
          <T>Stop request unconfirmed. Retry to send the same operation.</T>
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button type="button" disabled={state === "sending"} onClick={() => void submit()}>
          {state === "unavailable" ? <T>Retry Stop</T> : <T>Confirm Stop</T>}
        </Button>
        {state === "confirm" && (
          <Button type="button" variant="outline" onClick={() => setState("idle")}>
            <T>Cancel</T>
          </Button>
        )}
      </div>
    </div>
  );
}
