import {
  type EnvironmentId,
  SlpId,
  type SlpMissionReadback,
  decodeSlpCommand,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { T, useGT } from "gt-react";
import { useLayoutEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Textarea } from "../ui/textarea";
import {
  commitWorkspaceMission,
  readWorkspaceMission,
  type ParticipantCommand,
} from "./workspaceMissionClient";

type Scope = {
  environmentId: EnvironmentId;
  projectId: string;
  missionId: string;
  connection: string;
  principalId: string;
  canWrite: boolean;
};
type Attempt = SlpMissionReadback["attempts"][number];
const valid = Schema.is(SlpId);

function participation(snapshot: SlpMissionReadback, scope: Scope, taskId: string) {
  const { mission, tasks, attempts } = snapshot;
  if (
    snapshot.authority !== undefined ||
    mission.projectId !== scope.projectId ||
    mission.missionId !== scope.missionId ||
    tasks.length !== 1 ||
    tasks[0]?.taskId !== taskId ||
    attempts.some((entry) => entry.taskId !== taskId)
  )
    return null;
  const task = tasks[0];
  const current = attempts.filter((entry) => entry.attemptId === task.currentAttemptId);
  const attempt = current[0];
  if (!attempt || current.length !== 1) return null;
  const { review, engineerId, handback } = attempt;
  const engineer = engineerId === scope.principalId;
  const reviewer =
    review?.reviewerId === scope.principalId &&
    !engineer &&
    review.requestedBy !== scope.principalId;
  if (!engineer && !reviewer) return null;
  const open =
    scope.canWrite && mission.status === "RUNNING" && !snapshot.completion && !attempt.acceptance;
  const canSubmit =
    open &&
    engineer &&
    !handback &&
    !review &&
    (task.status === "ASSIGNED" || task.status === "IN_PROGRESS");
  const canReview =
    open &&
    reviewer &&
    task.status === "REVIEWING" &&
    !!handback &&
    !!review &&
    !review.decision &&
    review.reviewedCommit === handback.commit &&
    review.artifactDigest === handback.artifactDigest &&
    review.criterionVersion === attempt.criterionVersion;
  return { mission, task, attempt, canSubmit, canReview };
}

export function ParticipantReview(scope: Scope) {
  const gt = useGT();
  const [task, setTask] = useState("");
  const [result, setResult] = useState<ReturnType<typeof participation>>(null);
  const [notice, setNotice] = useState("");
  const [loading, setLoading] = useState(false);
  const [writing, setWriting] = useState(false);
  const controller = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => controller.current?.abort(), []);
  async function open() {
    const taskId = task.trim();
    if (!valid(taskId) || !valid(scope.missionId) || controller.current) return;
    const request = new AbortController();
    controller.current = request;
    setResult(null);
    setNotice("");
    setWriting(false);
    setLoading(true);
    try {
      const response = await readWorkspaceMission(
        scope.environmentId,
        {
          connection: scope.connection,
          principalId: scope.principalId,
          target: { projectId: scope.projectId, missionId: scope.missionId, taskId },
        },
        request.signal,
      );
      if (request.signal.aborted) return;
      const current =
        response.status === "ok" ? participation(response.value, scope, taskId) : null;
      if (current) setResult(current);
      else
        setNotice(
          response.status === "unavailable"
            ? gt("The task could not be loaded. Reconnect and try again.")
            : gt("No current assignment or review is available to this sign-in for that task."),
        );
    } finally {
      controller.current = null;
      if (!request.signal.aborted) setLoading(false);
    }
  }
  return (
    <section className="mt-4 grid gap-3 rounded-md border border-border p-4">
      <h3 className="font-medium">
        <T>My assigned task or review</T>
      </h3>
      <p className="text-sm text-muted-foreground">
        <T>Use the Mission ID above and the task ID from your assignment.</T>
      </p>
      <form
        className="flex flex-wrap items-end gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          void open();
        }}
      >
        <label className="grid flex-1 gap-1">
          <T>Assigned task ID</T>
          <Input
            nativeInput
            maxLength={256}
            value={task}
            disabled={loading || writing}
            onChange={(event) => {
              setTask(event.target.value);
              setResult(null);
              setNotice("");
            }}
          />
        </label>
        <Button
          type="submit"
          variant="outline"
          disabled={loading || writing || !valid(task.trim()) || !valid(scope.missionId)}
        >
          {loading ? <T>Loading task</T> : <T>Open assigned task</T>}
        </Button>
      </form>
      {notice && <p role="alert">{notice}</p>}
      {result && (
        <div className="grid gap-2 wrap-anywhere text-sm">
          <p>
            <T>Current attempt</T> · {result.attempt.attemptId} · {result.task.status}
          </p>
          <p>
            <T>Assignment</T> · {result.attempt.assignmentId} · {result.attempt.workspaceRef}
          </p>
          {result.attempt.revision && (
            <p>
              <T>Revision requested</T> · {result.attempt.revision.reason}
            </p>
          )}
          {result.attempt.handback && (
            <p>
              <T>Submitted commit</T> · <code>{result.attempt.handback.commit}</code> ·{" "}
              <code>{result.attempt.handback.artifactDigest}</code>
            </p>
          )}
          {result.attempt.review && (
            <p>
              <T>Review ID</T> · {result.attempt.review.reviewId}
            </p>
          )}
          {result.attempt.review?.decision && (
            <p>
              <T>Verdict</T> · {result.attempt.review.decision.verdict}
            </p>
          )}
          {(result.canSubmit || result.canReview) && (
            <ParticipantWrite
              scope={scope}
              mission={result.mission}
              attempt={result.attempt}
              reviewing={result.canReview}
              refresh={open}
              setWriting={setWriting}
            />
          )}
        </div>
      )}
    </section>
  );
}

function ParticipantWrite({
  scope,
  mission,
  attempt,
  reviewing,
  refresh,
  setWriting,
}: {
  scope: Scope;
  mission: SlpMissionReadback["mission"];
  attempt: Attempt;
  reviewing: boolean;
  refresh: () => Promise<void>;
  setWriting: (value: boolean) => void;
}) {
  const gt = useGT();
  const [pending, setPending] = useState<ParticipantCommand | null>(null);
  const [verdict, setVerdict] = useState("REQUEST_CHANGES");
  const [count, setCount] = useState(1);
  const [error, setError] = useState("");
  const [phase, setPhase] = useState<"draft" | "sending" | "retry" | "rejected">("draft");
  const controller = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => controller.current?.abort(), []);

  function prepare(data: FormData) {
    const field = (name: string) => String(data.get(name) ?? "").trim();
    const { review, taskId, attemptId } = attempt;
    const { projectId, missionId, generation, version } = mission;
    const evidence = Array.from({ length: count }, (_, i) => ({
      evidenceRef: field("evidence" + i),
      environmentRef: field("environment" + i),
      command: field("command" + i),
    }));
    const criterionEvidence = evidence.map((item, i) => ({
      ...item,
      criterionId: field("criterion" + i),
      verdict: field("result" + i),
    }));
    const checkout = field("checkout");
    const outputs = field("outputs");
    if (
      reviewing &&
      (!review ||
        checkout === outputs ||
        [checkout, outputs].includes(attempt.workspaceRef) ||
        new Set(criterionEvidence.map((item) => item.criterionId)).size !== count ||
        (verdict === "PASS" && criterionEvidence.some((item) => item.verdict !== "PASS")) ||
        (verdict === "REQUEST_CHANGES" &&
          !criterionEvidence.some((item) => item.verdict === "FAIL")))
    ) {
      setError(
        gt(
          "Use independent checkout and output references, distinct criteria and results that support the verdict.",
        ),
      );
      return;
    }
    const failed = criterionEvidence.filter((item) => item.verdict === "FAIL");
    try {
      const parsed = decodeSlpCommand({
        schemaVersion: 1,
        commandId: randomUUID(),
        correlationId: randomUUID(),
        operationKey: randomUUID(),
        expectedVersion: version,
        target: { projectId, missionId, generation, taskId, attemptId },
        ...(reviewing && review
          ? {
              action: "slp.review.record",
              payload: {
                reviewId: review.reviewId,
                reviewedCommit: review.reviewedCommit,
                artifactDigest: review.artifactDigest,
                criterionVersion: review.criterionVersion,
                checkoutRef: checkout,
                outputsRef: outputs,
                verdict,
                criterionEvidence,
                findings: failed.map((item) => ({
                  findingId: randomUUID(),
                  criterionId: item.criterionId,
                  evidenceRef: item.evidenceRef,
                  severity: "BLOCKING",
                  status: "OPEN",
                  summary: field("finding"),
                })),
              },
            }
          : { action: "slp.task.handback", payload: { commit: field("commit"), evidence } }),
      });
      if (parsed.action !== (reviewing ? "slp.review.record" : "slp.task.handback")) return;
      if (parsed.action === "slp.review.record" || parsed.action === "slp.task.handback") {
        setError("");
        setPending(parsed);
      }
    } catch {
      setError(gt("Check the commit, evidence identifiers and required fields."));
    }
  }

  async function submit(command: ParticipantCommand) {
    if (controller.current) return;
    const active = new AbortController();
    controller.current = active;
    setWriting(true);
    setPhase("sending");
    setError("");
    try {
      const response = await commitWorkspaceMission(
        scope.environmentId,
        { command, connection: scope.connection, principalId: scope.principalId },
        active.signal,
      );
      if (active.signal.aborted) return;
      if (
        response.status === "ok" &&
        response.value.action === command.action &&
        response.value.projectId === mission.projectId &&
        response.value.missionId === mission.missionId &&
        response.value.generation === mission.generation &&
        response.value.version === mission.version + 1
      ) {
        await refresh();
        return;
      }
      if (response.status === "denied" || response.status === "rejected") {
        setPhase("rejected");
        setError(
          gt(
            "The server refused this submission. Reload the task and check your role and evidence.",
          ),
        );
      } else {
        setPhase("retry");
        setError(
          gt("No matching receipt was received. Retry the same submission or reload the task."),
        );
      }
    } finally {
      controller.current = null;
      if (!active.signal.aborted) setWriting(false);
    }
  }
  return (
    <form
      className="grid gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (!pending) prepare(new FormData(event.currentTarget));
      }}
    >
      <fieldset disabled={!!pending} className="grid gap-2">
        {reviewing ? (
          <>
            <p>
              <T>PASS requires independent evidence published for every criterion.</T>
            </p>
            <label>
              <T>Review checkout reference</T>
              <Input nativeInput required name="checkout" />
            </label>
            <label>
              <T>Review outputs reference</T>
              <Input nativeInput required name="outputs" />
            </label>
            <label className="grid gap-1">
              <T>Review verdict</T>
              <select
                className="rounded border bg-background p-2"
                value={verdict}
                onChange={(event) => setVerdict(event.target.value)}
              >
                {["REQUEST_CHANGES", "PASS", "INSUFFICIENT_EVIDENCE", "BLOCKED"].map((v) => (
                  <option key={v}>{v}</option>
                ))}
              </select>
            </label>
          </>
        ) : (
          <label>
            <T>Committed worktree HEAD</T>
            <Input nativeInput name="commit" required pattern="[a-f0-9]{40}|[a-f0-9]{64}" />
          </label>
        )}
        {Array.from({ length: count }, (_, i) => (
          <fieldset key={i} className="grid gap-2 rounded border border-border p-3">
            <legend>
              <T>Evidence</T> {i + 1}
            </legend>
            {reviewing && (
              <>
                <label>
                  <T>Criterion ID</T>
                  <Input nativeInput name={"criterion" + i} required />
                </label>
                <label className="grid gap-1">
                  <T>Criterion result</T>
                  <select
                    className="rounded border bg-background p-2"
                    name={"result" + i}
                    defaultValue="NOT_RUN"
                  >
                    {["NOT_RUN", "PASS", "FAIL", "BLOCKED"].map((v) => (
                      <option key={v}>{v}</option>
                    ))}
                  </select>
                </label>
              </>
            )}
            <label>
              <T>Evidence reference</T>
              <Input nativeInput name={"evidence" + i} required />
            </label>
            <label>
              <T>Environment reference</T>
              <Input nativeInput name={"environment" + i} required />
            </label>
            <label>
              <T>Executed command</T>
              <Input nativeInput name={"command" + i} maxLength={4096} required />
            </label>
          </fieldset>
        ))}
        <div className="flex gap-2">
          <Button type="button" variant="outline" onClick={() => setCount(count + 1)}>
            <T>Add evidence</T>
          </Button>
          {count > 1 && (
            <Button type="button" variant="outline" onClick={() => setCount(count - 1)}>
              <T>Remove last evidence</T>
            </Button>
          )}
        </div>
        {reviewing && verdict !== "PASS" && (
          <label>
            <T>Finding for failed criteria</T>
            <Textarea name="finding" required={verdict === "REQUEST_CHANGES"} maxLength={4096} />
          </label>
        )}
        {!pending && (
          <Button type="submit">{reviewing ? <T>Check review</T> : <T>Check handback</T>}</Button>
        )}
      </fieldset>
      {pending && (
        <div className="grid gap-2">
          <p>
            {attempt.taskId} · {attempt.attemptId} ·{" "}
            {pending.action === "slp.task.handback"
              ? pending.payload.commit
              : pending.payload.verdict}
          </p>
          {phase !== "rejected" && (
            <Button
              type="button"
              disabled={phase === "sending"}
              onClick={() => void submit(pending)}
            >
              {phase === "retry" ? (
                <T>Retry submission</T>
              ) : reviewing ? (
                <T>Confirm review</T>
              ) : (
                <T>Confirm handback</T>
              )}
            </Button>
          )}
          {phase === "draft" && (
            <Button type="button" variant="outline" onClick={() => setPending(null)}>
              <T>Edit submission</T>
            </Button>
          )}
        </div>
      )}
      {error && <p role="alert">{error}</p>}
    </form>
  );
}
