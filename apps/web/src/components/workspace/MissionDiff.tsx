import type { EnvironmentId } from "@t3tools/contracts";
import { T } from "gt-react";
import { useEffect, useState } from "react";
import {
  readWorkspaceDiff,
  type AttemptDiffInput,
  type MissionResult,
} from "./workspaceMissionClient";

export function MissionDiff({
  environmentId,
  principalId,
  connection,
  target,
}: {
  environmentId: EnvironmentId;
  principalId: string;
  connection: string;
  target: AttemptDiffInput;
}) {
  const [open, setOpen] = useState(false);
  const [result, setResult] = useState<MissionResult<string> | null>(null);
  const { projectId, missionId, taskId, attemptId, commit, artifactDigest } = target;
  // The archived patch belongs to an immutable attempt. Fetch bytes only when opened.
  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    setResult(null);
    void readWorkspaceDiff(
      environmentId,
      { connection, principalId },
      { projectId, missionId, taskId, attemptId, commit, artifactDigest },
      controller.signal,
    ).then((value) => {
      if (!controller.signal.aborted) setResult(value);
    });
    return () => controller.abort();
  }, [
    open,
    environmentId,
    connection,
    principalId,
    projectId,
    missionId,
    taskId,
    attemptId,
    commit,
    artifactDigest,
  ]);
  return (
    <details
      className="mt-2 rounded border border-border p-2"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="cursor-pointer font-medium">
        <T>View commit diff</T> · <code>{commit.slice(0, 12)}</code>
      </summary>
      {open &&
        (!result ? (
          <p role="status">
            <T>Loading the archived patch</T>
          </p>
        ) : result.status !== "ok" ? (
          <p role="alert">
            <T>Could not verify the patch for this commit.</T>
          </p>
        ) : result.value ? (
          <pre tabIndex={0} className="mt-2 max-h-96 overflow-auto rounded bg-muted p-2 text-xs">
            {result.value}
          </pre>
        ) : (
          <p>
            <T>No file changes in this patch.</T>
          </p>
        ))}
    </details>
  );
}
