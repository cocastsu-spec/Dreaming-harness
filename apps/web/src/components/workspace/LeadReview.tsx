import { SlpId, type SlpMissionGraph, type SlpMissionReadback } from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { T } from "gt-react";
import { useLayoutEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Textarea } from "../ui/textarea";
import { toastManager } from "../ui/toast";
import type { TaskPlanningAccess } from "./TaskPlanning";
import { commitWorkspaceMission, type LeadReviewCommand } from "./workspaceMissionClient";

export type LeadReviewAccess = Pick<
  TaskPlanningAccess,
  "environmentId" | "connection" | "principalId" | "refresh"
>;

const isId = Schema.is(SlpId);

export function LeadReview({
  access,
  mission,
  attempt,
  contract,
  status,
  pinsMatch,
}: {
  access: LeadReviewAccess;
  mission: SlpMissionReadback["mission"];
  attempt: SlpMissionReadback["attempts"][number];
  contract: SlpMissionGraph["tasks"][number];
  status: string;
  pinsMatch: boolean;
}) {
  const { environmentId, connection, principalId } = access;
  const { missionId, projectId, version, generation } = mission;
  const { taskId, attemptId, engineerId, handback, review } = attempt;
  const [reviewer, setReviewer] = useState("");
  const [reason, setReason] = useState("");
  const [resumeThread, setResumeThread] = useState(false);
  const [command, setCommand] = useState<LeadReviewCommand | null>(null);
  const [state, setState] = useState<"idle" | "sending" | "unavailable" | "denied" | "rejected">(
    "idle",
  );
  const active = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => active.current?.abort(), []);

  if (!handback || !["HANDBACK", "REVIEWING", "REVISION_REQUIRED"].includes(status)) return null;
  const { artifactDigest, commit } = handback;
  const reviewerId = reviewer.trim();
  const independent = isId(reviewerId) && reviewerId !== engineerId && reviewerId !== principalId;
  const decision = review?.decision;
  const canRequest = status === "HANDBACK" && !review && pinsMatch;
  const matchingDecision =
    pinsMatch &&
    review !== null &&
    decision?.applied === true &&
    review.reviewerId !== engineerId &&
    review.reviewerId !== principalId &&
    review.requestedBy === principalId &&
    decision.reviewId === review.reviewId &&
    review.artifactDigest === artifactDigest &&
    decision.artifactDigest === artifactDigest &&
    review.reviewedCommit === commit &&
    decision.reviewedCommit === commit &&
    review.criterionVersion === attempt.criterionVersion &&
    decision.criterionVersion === attempt.criterionVersion &&
    contract.contractVersion === attempt.contractVersion &&
    contract.criterionVersion === attempt.criterionVersion;
  const canResume =
    status === "REVISION_REQUIRED" &&
    matchingDecision &&
    decision.verdict === "REQUEST_CHANGES" &&
    attempt.dependencies.length === review.dependencies.length &&
    review.dependencies.every((pin) =>
      attempt.dependencies.some(
        (other) =>
          other.taskId === pin.taskId &&
          other.contractVersion === pin.contractVersion &&
          other.criterionVersion === pin.criterionVersion &&
          other.attemptId === pin.attemptId &&
          other.acceptedCommit === pin.acceptedCommit &&
          other.artifactDigest === pin.artifactDigest,
      ),
    );
  const canAccept =
    status === "REVIEWING" &&
    matchingDecision &&
    decision.verdict === "PASS" &&
    !decision.findings.some((item) => item.severity === "BLOCKING" && item.status === "OPEN") &&
    contract.criteriaIds.every((id) =>
      decision.criterionEvidence.some(
        (entry) => entry.criterionId === id && entry.verdict === "PASS",
      ),
    );

  function envelope() {
    return {
      schemaVersion: 1 as const,
      commandId: randomUUID(),
      operationKey: randomUUID(),
      correlationId: randomUUID(),
      expectedVersion: version,
      target: { projectId, missionId, generation, taskId, attemptId },
    };
  }

  async function submit() {
    if (!command || active.current) return;
    const controller = new AbortController();
    active.current = controller;
    setState("sending");
    const result = await commitWorkspaceMission(
      environmentId,
      { connection, principalId, command },
      controller.signal,
    );
    if (controller.signal.aborted) return;
    active.current = null;
    if (result.status !== "ok") {
      setState(result.status);
      return;
    }
    const receipt = result.value;
    if (
      receipt.action !== command.action ||
      receipt.projectId !== projectId ||
      receipt.missionId !== missionId ||
      receipt.generation !== generation ||
      receipt.version !== version + 1 ||
      (command.action === "slp.task.revise" &&
        receipt.intentIds.length !== (command.payload.resumeThread ? 1 : 0))
    ) {
      setState("unavailable");
      return;
    }
    if (command.action === "slp.task.revise" && command.payload.resumeThread) {
      toastManager.add({
        type: "success",
        title: <T>Revision queued in the same Engineer thread</T>,
        description: <T>Execution is still unconfirmed.</T>,
      });
    }
    access.refresh();
  }

  if (state === "denied" || state === "rejected") {
    return (
      <p role="alert" className="mt-3 text-destructive">
        {state === "denied" ? (
          <T>The server denied this review action. Check your Lead access.</T>
        ) : (
          <T>The server rejected this review action. Refresh the Mission and check the evidence.</T>
        )}
      </p>
    );
  }

  if (resumeThread && !canResume) {
    return (
      <p role="alert">
        <T>Review evidence changed. Refresh the Mission before queuing a turn.</T>
      </p>
    );
  }

  if (command) {
    return (
      <div className="mt-3 grid gap-2 rounded-md border border-border p-3">
        <p>
          <T>Task</T> · {taskId} · <T>Attempt</T> · {attemptId}
        </p>
        <p>
          {command.action === "slp.task.revise" && command.payload.resumeThread ? (
            <T>Resume from reviewed commit</T>
          ) : (
            <T>Candidate commit</T>
          )}{" "}
          · <code>{commit}</code>
        </p>
        {command.action === "slp.review.request" ? (
          <p>
            <T>Request review from</T> {command.payload.reviewerId}
          </p>
        ) : command.action === "slp.task.revise" ? (
          <>
            <p>
              <T>Return to Engineer</T> {engineerId} · <T>New attempt</T>{" "}
              {command.payload.newAttemptId}
            </p>
            <p>{command.payload.reason}</p>
            <p>
              <T>Assignment</T> · {attempt.assignmentId} · <T>Workspace</T> · {attempt.workspaceRef}
            </p>
            {command.payload.resumeThread ? (
              <p>
                <T>
                  Queue one AI turn in the same Engineer thread. The provider may consume quota.
                  A queue receipt confirms scheduling only.
                </T>
              </p>
            ) : (
              <p>
                <T>Record the revision without queuing an AI turn.</T>
              </p>
            )}
          </>
        ) : (
          <p>
            <T>Accept the candidate from review</T> {command.payload.reviewId}
          </p>
        )}
        {state === "unavailable" && (
          <p role="alert">
            <T>Review action unconfirmed. Retry to send the same operation.</T>
          </p>
        )}
        <div className="flex flex-wrap gap-2">
          <Button type="button" disabled={state === "sending"} onClick={() => void submit()}>
            {state === "unavailable" ? (
              <T>Retry review action</T>
            ) : command.action === "slp.review.request" ? (
              <T>Confirm review request</T>
            ) : command.action === "slp.task.revise" && command.payload.resumeThread ? (
              <T>Confirm revision and queue AI turn</T>
            ) : command.action === "slp.task.revise" ? (
              <T>Confirm revision</T>
            ) : (
              <T>Confirm acceptance</T>
            )}
          </Button>
          {state === "idle" && (
            <Button type="button" variant="outline" onClick={() => setCommand(null)}>
              <T>Cancel</T>
            </Button>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="mt-3 grid gap-3 border-t border-border pt-3">
      {!pinsMatch && (
        <p>
          <T>Dependency evidence has changed. Route a revision to use the current artifacts.</T>
        </p>
      )}
      {canRequest && (
        <div className="grid gap-2">
          <label>
            <T>Reviewer principal ID</T>
            <Input
              nativeInput
              maxLength={256}
              value={reviewer}
              onChange={(event) => setReviewer(event.target.value)}
            />
          </label>
          {reviewer && !independent && (
            <p role="alert">
              <T>Enter a valid reviewer ID different from the Lead and Engineer.</T>
            </p>
          )}
          <div>
            <Button
              type="button"
              disabled={!independent}
              onClick={() =>
                setCommand({
                  ...envelope(),
                  action: "slp.review.request",
                  payload: { reviewerId, artifactDigest },
                })
              }
            >
              <T>Request review</T>
            </Button>
          </div>
        </div>
      )}
      {canAccept && review && (
        <div>
          <Button
            type="button"
            onClick={() =>
              setCommand({
                ...envelope(),
                action: "slp.task.accept",
                payload: { reviewId: review.reviewId, artifactDigest },
              })
            }
          >
            <T>Accept handback</T>
          </Button>
        </div>
      )}
      <label>
        <T>Revision reason</T>
        <Textarea
          maxLength={4096}
          value={reason}
          onChange={(event) => setReason(event.target.value)}
        />
      </label>
      {canResume && (
        <label className="flex items-start gap-2">
          <input
            type="checkbox"
            checked={resumeThread}
            onChange={(event) => setResumeThread(event.target.checked)}
          />
          <T>Queue one AI turn in the same Engineer thread. The provider may consume quota.</T>
        </label>
      )}
      <div>
        <Button
          type="button"
          variant="outline"
          disabled={!reason.trim()}
          onClick={() =>
            setCommand({
              ...envelope(),
              action: "slp.task.revise",
              payload: {
                newAttemptId: randomUUID(),
                artifactDigest,
                reason: reason.trim(),
                ...(resumeThread ? { resumeThread: true as const } : {}),
              },
            })
          }
        >
          <T>Route revision</T>
        </Button>
      </div>
    </div>
  );
}
