import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import { type EnvironmentId, type SlpMissionReadback, ThreadId } from "@t3tools/contracts";
import { Link } from "@tanstack/react-router";
import { T, useGT } from "gt-react";
import { type RefObject, useEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { useThreadShell } from "../../state/entities";
import { buildThreadRouteParams } from "../../threadRoutes";
import { Button } from "../ui/button";
import { Textarea } from "../ui/textarea";
import { MissionDiff } from "./MissionDiff";
import type { MissionView } from "./MissionDetails";
import { commitWorkspaceMission, type OperatorCommand } from "./workspaceMissionClient";

type Participant = NonNullable<SlpMissionReadback["authority"]>["participants"][number];

function participantName(participant: Participant) {
  return participant.role === "Engineer"
    ? `${participant.role} ${participant.ordinal}`
    : participant.role;
}

function ParticipantRow({
  person,
  snapshot,
  environmentId,
}: {
  person: Participant;
  snapshot: SlpMissionReadback;
  environmentId: EnvironmentId;
}) {
  const gt = useGT();
  const actor = snapshot.authority?.actors.find(
    (item) => item.actorId === person.actorId && item.generation === snapshot.mission.generation,
  );
  const ref = actor?.threadId ? scopeThreadRef(environmentId, ThreadId.make(actor.threadId)) : null;
  const shell = useThreadShell(ref);
  const thread = shell?.projectId === snapshot.mission.projectId ? shell : null;
  const runtime = snapshot.runtime?.participants.find((item) => item.actorId === person.actorId);
  const holder = snapshot.runtime?.holders.find(
    (item) => item.actorId === person.actorId && item.generation === snapshot.mission.generation,
  );
  const attempt = snapshot.attempts.find(
    (item) => item.taskId === actor?.taskId && item.attemptId === actor?.attemptId,
  );
  const updated = runtime?.updatedAt ?? thread?.updatedAt;
  return (
    <li className="grid gap-1 border-t border-border py-3 text-sm first:border-0">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <strong>{participantName(person)}</strong>
        <span>{runtime?.status ?? thread?.runtime?.status ?? gt("Awaiting runtime status")}</span>
      </div>
      {actor?.taskId && (
        <p>
          <T>Task</T> · {actor.taskId}
        </p>
      )}
      {(thread?.worktreePath ?? attempt?.workspaceRef) && (
        <p>
          <T>Worktree</T> · <code>{thread?.worktreePath ?? attempt?.workspaceRef}</code>
        </p>
      )}
      {runtime?.waitingReason && (
        <p>
          <T>Waiting</T> · {runtime.waitingReason}
        </p>
      )}
      {updated && (
        <p className="text-xs text-muted-foreground">
          <T>Updated</T> · <time dateTime={updated}>{updated}</time>
        </p>
      )}
      {holder?.effective && (
        <p>
          <T>Effective profile</T> · {holder.effective.providerInstanceId} ·{" "}
          {holder.effective.model} ·{" "}
          {holder.effective.accountLabel ?? holder.effective.accountId ?? gt("Account unknown")} ·{" "}
          {holder.effective.workspaceMode ?? gt("Workspace mode unknown")} ·{" "}
          {holder.effective.runtimeMode} · {holder.effective.interactionMode}
        </p>
      )}
      {ref && (!shell || thread) && (
        <Link
          className="w-fit rounded text-primary underline underline-offset-4 focus-visible:ring-2"
          to="/$environmentId/$threadId"
          params={buildThreadRouteParams(ref)}
        >
          {thread?.hasPendingApprovals
            ? gt("Respond to {role} approval", { role: participantName(person) })
            : thread?.hasPendingUserInput
              ? gt("Answer {role} request", { role: participantName(person) })
              : gt("Open {role} thread", { role: participantName(person) })}
        </Link>
      )}
    </li>
  );
}

export interface PendingOperatorCommand {
  readonly command: OperatorCommand;
  readonly expectedReceiptGeneration: number;
}

export function MissionOperator({
  snapshot,
  environmentId,
  principalId,
  connection,
  view,
  canWrite,
  stopOnly = false,
  retries,
  refresh,
}: {
  snapshot: SlpMissionReadback;
  environmentId: EnvironmentId;
  principalId: string;
  connection: string;
  view: MissionView;
  canWrite: boolean;
  stopOnly?: boolean;
  retries: RefObject<Map<string, PendingOperatorCommand>>;
  refresh: () => void;
}) {
  const gt = useGT();
  const { mission, authority, recovery, runtime, integrationResult } = snapshot;
  const { projectId, missionId, generation, version } = mission;
  const participants = authority?.participants ?? [];
  const [recipient, setRecipient] = useState("");
  const [task, setTask] = useState("");
  const [text, setText] = useState("");
  const [reason, setReason] = useState("");
  const [confirm, setConfirm] = useState<string | null>(null);
  const [feedback, setFeedback] = useState("");
  const active = useRef(new Map<string, AbortController>());
  const [sending, setSending] = useState<ReadonlySet<string>>(new Set());
  useEffect(() => {
    const requests = active.current;
    return () => {
      for (const request of requests.values()) request.abort();
    };
  }, []);
  const terminal = mission.status === "STOPPED" || mission.status === "COMPLETED";
  const canCommunicate =
    canWrite && !!authority?.startPlan.ownsExecution && !terminal && mission.status !== "STOPPING";
  const canStop =
    canWrite &&
    !terminal &&
    (recovery ? recovery.allowedActions.includes("stop") : mission.status !== "STOPPING");
  const stopConfirmation = JSON.stringify([
    generation,
    version,
    mission.status,
    recovery?.recoveryRef,
  ]);
  const currentTask = snapshot.tasks.find((item) => item.taskId === task);
  const missionTarget = { projectId, missionId, generation, taskId: null, attemptId: null };
  const target = currentTask
    ? { ...missionTarget, taskId: currentTask.taskId, attemptId: currentTask.currentAttemptId }
    : missionTarget;
  const scoped = !task || !!currentTask;
  const getKey = (action: OperatorCommand["action"], targetGeneration = generation) =>
    JSON.stringify([principalId, projectId, missionId, targetGeneration, action]);
  const unconfirmed = [...retries.current.values()].filter(
    ({ command }) =>
      command.target.missionId === missionId && command.target.projectId === projectId,
  );
  function envelope() {
    return {
      schemaVersion: 1 as const,
      operationKey: randomUUID(),
      commandId: randomUUID(),
      correlationId: randomUUID(),
      expectedVersion: version,
    };
  }
  async function submit(command: OperatorCommand) {
    const key = getKey(command.action, command.target.generation);
    if (!canWrite || active.current.has(key)) return;
    const previous = retries.current.get(key);
    if (previous && previous.command.operationKey !== command.operationKey) return;
    // A recovery Stop uses the fence already installed by the original Stop.
    const pending = previous ?? {
      command,
      expectedReceiptGeneration:
        command.action === "slp.mission.stop" && mission.status !== "STOPPING"
          ? command.target.generation + 1
          : command.target.generation,
    };
    retries.current.set(key, pending);
    const controller = new AbortController();
    active.current.set(key, controller);
    setSending(new Set(active.current.keys()));
    setFeedback("");
    const result = await commitWorkspaceMission(
      environmentId,
      { principalId, connection, command },
      controller.signal,
    );
    if (controller.signal.aborted) return;
    active.current.delete(key);
    setSending(new Set(active.current.keys()));
    if (
      result.status === "ok" &&
      result.value.projectId === projectId &&
      result.value.missionId === missionId &&
      result.value.action === command.action &&
      result.value.version === command.expectedVersion + 1 &&
      result.value.generation === pending.expectedReceiptGeneration &&
      result.value.actor?.role === "Human" &&
      result.value.actor.actorId === principalId &&
      result.value.actor.taskId === command.target.taskId &&
      result.value.actor.attemptId === command.target.attemptId &&
      result.value.actor.threadId === null &&
      result.value.actor.providerInstanceId === null &&
      result.value.actor.providerSessionId === null
    ) {
      retries.current.delete(key);
      setFeedback(gt("Recorded by the server · {receipt}", { receipt: result.value.operationId }));
      if (command.action === "slp.message.send") {
        setText((current) => (current.trim() === command.payload.text ? "" : current));
      }
      if (command.action === "slp.supervisor.request") {
        setReason((current) => (current.trim() === command.payload.reason ? "" : current));
      }
      setConfirm(null);
      refresh();
    } else if (result.status === "denied" || result.status === "rejected") {
      retries.current.delete(key);
      setFeedback(
        result.detail ?? gt("The server declined this action. Check the latest Mission state."),
      );
      refresh();
    } else {
      setFeedback(gt("The server receipt is unconfirmed. Retry the original request."));
    }
  }
  const busy = (action: OperatorCommand["action"]) => retries.current.has(getKey(action));
  const roleName = (id: string) => {
    const person = participants.find((p) => p.actorId === id);
    return person ? participantName(person) : id === authority?.operatorId ? gt("Operator") : id;
  };
  const stopControls = canStop && (
    <div className="flex flex-wrap items-center gap-2">
      {confirm === stopConfirmation ? (
        <>
          <Button
            type="button"
            variant="destructive"
            disabled={busy("slp.mission.stop")}
            onClick={() =>
              void submit({
                ...envelope(),
                action: "slp.mission.stop",
                target: missionTarget,
                payload: { reason: "Operator stopped this Mission from Workspace" },
              })
            }
          >
            <T>Confirm Mission Stop</T>
          </Button>
          <Button type="button" variant="outline" onClick={() => setConfirm(null)}>
            <T>Cancel</T>
          </Button>
        </>
      ) : (
        <Button type="button" variant="outline" onClick={() => setConfirm(stopConfirmation)}>
          <T>Stop Mission</T>
        </Button>
      )}
    </div>
  );
  const receipts = (
    <>
      {feedback && <p role="status">{feedback}</p>}
      {!!unconfirmed.length && canWrite && (
        <div className="grid gap-2">
          {unconfirmed
            .filter(
              ({ command }) =>
                (!stopOnly || command.action === "slp.mission.stop") &&
                !sending.has(getKey(command.action, command.target.generation)),
            )
            .map(({ command }) => (
              <div key={command.operationKey}>
                <Button variant="outline" type="button" onClick={() => void submit(command)}>
                  {gt("Retry {action}", { action: command.action })}
                </Button>
              </div>
            ))}
        </div>
      )}
    </>
  );
  if (stopOnly)
    return (
      <>
        {stopControls}
        {receipts}
      </>
    );
  return (
    <section className="mt-4 grid gap-4 text-sm wrap-anywhere">
      {(view === "Overview" || view === "Activity") && (
        <>
          <div className="flex flex-wrap gap-2 text-xs text-muted-foreground">
            <span>
              <T>Server version</T> {version}
            </span>{" "}
            ·{" "}
            <span>
              <T>Generation</T> {generation}
            </span>
            {authority && (
              <>
                {" "}
                ·{" "}
                <span>
                  {authority.startPlan.ownsExecution ? (
                    <T>Execution reserved</T>
                  ) : (
                    <T>No execution reservation</T>
                  )}
                </span>
              </>
            )}
          </div>
          {authority?.startPlan.requestedProfileId && (
            <p>
              <T>Requested profile</T> · {authority.startPlan.requestedProfileId}
            </p>
          )}
          {(!runtime || !runtime.holders.length) && (
            <p className="text-muted-foreground">
              <T>No current native execution reported.</T>
            </p>
          )}
          {!!runtime?.holders.length && (
            <ul className="grid gap-1">
              {runtime.holders.map((holder) => (
                <li key={holder.runId}>
                  <strong>{roleName(holder.actorId)}</strong> · <T>Native slot</T> · {holder.state}
                  {!holder.effective && (
                    <>
                      {" "}
                      · <T>Effective profile and permission mode unavailable</T>
                    </>
                  )}
                </li>
              ))}
            </ul>
          )}
          {recovery && (
            <section className="grid gap-2 rounded border border-border p-3">
              <h3 className="font-medium">
                <T>Recovery required</T>
              </h3>
              <p>{recovery.reason}</p>
              {recovery.allowedActions.includes("resume") && (
                <div>
                  <Button
                    type="button"
                    disabled={!canWrite || busy("slp.mission.resume")}
                    onClick={() =>
                      void submit({
                        ...envelope(),
                        action: "slp.mission.resume",
                        target: missionTarget,
                        payload: {
                          recoveryRef: recovery.recoveryRef,
                          reason: "Operator resumed from Workspace",
                        },
                      })
                    }
                  >
                    <T>Resume Mission</T>
                  </Button>
                </div>
              )}
            </section>
          )}
          {stopControls}
          {runtime?.pausableWorkers
            .filter((worker) => worker.generation === generation)
            .map((worker) => (
              <div key={worker.runId}>
                <Button
                  type="button"
                  variant="outline"
                  disabled={!canWrite || busy("slp.worker.pause")}
                  onClick={() =>
                    void submit({
                      ...envelope(),
                      action: "slp.worker.pause",
                      target: {
                        ...missionTarget,
                        taskId: worker.taskId,
                        attemptId: worker.attemptId,
                      },
                      payload: {
                        assignmentId: worker.assignmentId,
                        runId: worker.runId,
                        reason: "Operator paused this worker for Supervisor capacity",
                      },
                    })
                  }
                >
                  {gt("Pause {worker} for Supervisor", { worker: roleName(worker.actorId) })}
                </Button>{" "}
                · {worker.taskId}
              </div>
            ))}
        </>
      )}
      {(view === "Agents" || view === "Overview") && !!participants.length && (
        <section>
          <h3 className="font-medium">
            <T>Mission participants</T>
          </h3>
          <ul>
            {participants.map((person) => (
              <ParticipantRow
                key={person.actorId}
                person={person}
                snapshot={snapshot}
                environmentId={environmentId}
              />
            ))}
          </ul>
        </section>
      )}
      {view === "Overview" && authority && (
        <details className="rounded border border-border p-3">
          <summary className="cursor-pointer font-medium">
            <T>Pinned role instructions</T>
          </summary>
          {authority.promptPins.map((pin) => (
            <div className="mt-3" key={pin.role}>
              <strong>{pin.role}</strong> · <T>Version</T> {pin.version} · <code>{pin.digest}</code>
              {authority.launches
                .filter((launch) => launch.role === pin.role)
                .map((launch) => (
                  <p key={JSON.stringify([launch.runId, launch.actorId])}>
                    <T>Native launch</T> · {launch.injectionMode} · {launch.digest}
                  </p>
                ))}
            </div>
          ))}
        </details>
      )}
      {(view === "Activity" || view === "Overview") && (
        <>
          {view === "Activity" && (
            <section className="grid gap-2">
              <h3 className="font-medium">
                <T>Messages</T>
              </h3>
              {!snapshot.messages?.length && (
                <p className="text-muted-foreground">
                  <T>No messages reported.</T>
                </p>
              )}
              {snapshot.messages?.map((message) => (
                <article key={message.messageId} className="rounded border border-border p-3">
                  <p>
                    {roleName(message.senderId)} → {roleName(message.recipientId)} · {message.state}
                  </p>
                  <p className="whitespace-pre-wrap">{message.text}</p>
                  {message.taskId && <p>{message.taskId}</p>}
                  {message.deliveryReceipt && (
                    <small>
                      <T>Delivery receipt</T> · {message.deliveryReceipt}
                    </small>
                  )}
                </article>
              ))}
            </section>
          )}
          {!!snapshot.incidents?.length && (
            <section>
              <h3 className="font-medium">
                <T>Supervisor incidents</T>
              </h3>
              {snapshot.incidents.map((incident) => (
                <article
                  className="mt-2 rounded border border-border p-3"
                  key={incident.incidentId}
                >
                  <strong>{incident.state}</strong> · {incident.reason}
                  {incident.recommendation && (
                    <p>
                      <T>Recommendation</T> · {incident.recommendation}
                    </p>
                  )}
                  {incident.evidenceRefs.map((ref) => (
                    <p key={ref}>{ref}</p>
                  ))}
                </article>
              ))}
            </section>
          )}
          {canCommunicate && (
            <div className="grid gap-3 rounded border border-border p-3">
              <h3 className="font-medium">
                <T>Contact the team</T>
              </h3>
              <label className="grid gap-1">
                <T>Conversation scope</T>
                <select
                  className="w-full min-w-0 max-w-full rounded border border-border bg-background p-2 focus-visible:ring-2 focus-visible:ring-ring"
                  value={task}
                  onChange={(e) => setTask(e.target.value)}
                >
                  <option value="">{gt("Entire Mission")}</option>
                  {snapshot.tasks.map((item) => (
                    <option key={item.taskId} value={item.taskId}>
                      {item.taskId}
                    </option>
                  ))}
                </select>
              </label>
              <form
                className="grid gap-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (scoped && text.trim() && participants.some((p) => p.actorId === recipient))
                    void submit({
                      ...envelope(),
                      action: "slp.message.send",
                      target,
                      payload: { recipientId: recipient, text: text.trim() },
                    });
                }}
              >
                <label className="grid gap-1">
                  <T>Recipient</T>
                  <select
                    className="w-full min-w-0 max-w-full rounded border border-border bg-background p-2 focus-visible:ring-2 focus-visible:ring-ring"
                    value={recipient}
                    onChange={(e) => setRecipient(e.target.value)}
                  >
                    <option value="">{gt("Choose a participant")}</option>
                    {participants.map((person) => (
                      <option key={person.actorId} value={person.actorId}>
                        {participantName(person)}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="grid gap-1">
                  <T>Message</T>
                  <Textarea
                    value={text}
                    maxLength={4096}
                    onChange={(e) => setText(e.target.value)}
                  />
                </label>
                <div>
                  <Button
                    type="submit"
                    disabled={
                      !scoped ||
                      !participants.some((p) => p.actorId === recipient) ||
                      !text.trim() ||
                      busy("slp.message.send")
                    }
                  >
                    <T>Send message</T>
                  </Button>
                </div>
              </form>
              <form
                className="grid gap-2 border-t border-border pt-3"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (scoped && reason.trim())
                    void submit({
                      ...envelope(),
                      action: "slp.supervisor.request",
                      target,
                      payload: { reason: reason.trim(), evidenceRefs: [] },
                    });
                }}
              >
                <label className="grid gap-1">
                  <T>Reason for Supervisor request</T>
                  <Textarea
                    value={reason}
                    maxLength={4096}
                    onChange={(e) => setReason(e.target.value)}
                  />
                </label>
                <div>
                  <Button
                    variant="outline"
                    type="submit"
                    disabled={!scoped || !reason.trim() || busy("slp.supervisor.request")}
                  >
                    <T>Request Supervisor</T>
                  </Button>
                </div>
              </form>
            </div>
          )}
        </>
      )}
      {receipts}
      {(view === "Overview" || view === "Review") && integrationResult && (
        <section className="grid gap-2 rounded-md border border-border p-3">
          <h3 className="font-semibold">
            <T>Integration result</T>
          </h3>
          <p>
            <T>Branch</T> · <code>{integrationResult.branch}</code>
          </p>
          <p>
            <T>Accepted commit</T> · <code>{integrationResult.commit}</code>
          </p>
          <p>
            <T>Run instructions</T>
          </p>
          <pre className="whitespace-pre-wrap">{integrationResult.runInstructions}</pre>
          <MissionDiff
            environmentId={environmentId}
            principalId={principalId}
            connection={connection}
            target={{
              projectId,
              missionId,
              taskId: integrationResult.taskId,
              attemptId: integrationResult.attemptId,
              commit: integrationResult.commit,
              artifactDigest: integrationResult.artifactDigest,
            }}
          />
        </section>
      )}
    </section>
  );
}
