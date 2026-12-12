import {
  type EnvironmentId,
  SlpId,
  type SlpMissionReadback,
  type SlpOperationReceipt,
  type SlpPrepareAssignmentInput,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { T, useGT } from "gt-react";
import {
  type FormEvent,
  type RefObject,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { randomUUID } from "../../lib/utils";
import type { useProjects } from "../../state/entities";
import type { EnvironmentPresentation } from "../../state/environments";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Label } from "../ui/label";
import { Textarea } from "../ui/textarea";
import { MissionDetails, type MissionView } from "./MissionDetails";
import type { PendingTaskWrite } from "./TaskPlanning";
import { ParticipantReview } from "./ParticipantReview";
import { ProjectProfile } from "./ProjectProfile";
import {
  commitWorkspaceMission,
  type MissionCreateCommand,
  type MissionResult,
  type TaskStopCommand,
  readWorkspaceMission,
  readWorkspaceMissionIdentity,
  useWorkspaceMissionAccess,
} from "./workspaceMissionClient";

type WorkspaceProject = ReturnType<typeof useProjects>[number];
type IdentityResult = Awaited<ReturnType<typeof readWorkspaceMissionIdentity>>;
type Failure = Exclude<MissionResult<unknown>["status"], "ok">;
const isSlpId = Schema.is(SlpId);
const missionTextLimit = 4096;

interface MissionProject {
  readonly key: string;
  readonly environmentId: EnvironmentId;
  readonly environmentLabel: string;
  readonly projectId: string;
  readonly title: string;
}

interface MissionAttempt {
  readonly command: MissionCreateCommand;
  readonly principalId: string;
}

interface OpenedMission {
  readonly missionId: string;
  readonly principalId: string;
}

interface MissionConnection {
  readonly connection: string;
}

function missionReferenceKey(project: MissionProject, principalId: string) {
  return `workspace:last-mission:${JSON.stringify([project.environmentId, project.projectId, principalId])}`;
}

function restoreMissionReference(key: string) {
  try {
    const reference = localStorage.getItem(key);
    return isSlpId(reference) ? reference : "";
  } catch {
    return "";
  }
}

function saveMissionReference(key: string, missionId: string) {
  try {
    localStorage.setItem(key, missionId);
  } catch {
    // The server record and visible Mission ID remain available if local storage is blocked.
  }
}

export function WorkspaceMission({
  environments,
  projects,
  view = "Overview",
  onViewChange,
}: {
  view?: MissionView;
  onViewChange?: (view: MissionView) => void;
  environments: readonly EnvironmentPresentation[];
  projects: readonly WorkspaceProject[];
}) {
  const gt = useGT();
  const pickerId = useId();
  const selected = useRef("");
  const [selectedKey, setSelectedKey] = useState("");
  const [visited, setVisited] = useState<readonly MissionProject[]>([]);
  const environmentLabels = new Map(
    environments.map(({ environmentId, label }) => [environmentId, label]),
  );
  const choices: MissionProject[] = [];
  for (const project of projects) {
    const environmentLabel = environmentLabels.get(project.environmentId);
    if (
      environmentLabel === undefined ||
      project.isScratch ||
      project.archivedAt ||
      !isSlpId(project.id)
    ) {
      continue;
    }
    choices.push({
      key: JSON.stringify([project.environmentId, project.id]),
      environmentId: project.environmentId,
      environmentLabel,
      projectId: project.id,
      title: project.title,
    });
  }
  const activeKey = choices.some((project) => project.key === selectedKey) ? selectedKey : "";

  return (
    <section
      aria-labelledby={`${pickerId}-title`}
      className="grid gap-4 rounded-lg border border-border p-4"
    >
      <h2 id={`${pickerId}-title`} className="text-lg font-semibold">
        {view === "Overview" ? <T>Mission drafts</T> : <T>Mission snapshot</T>}
      </h2>
      {choices.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          <T>Open a workspace project to work with Mission drafts.</T>
        </p>
      ) : (
        <div className="grid gap-2">
          <Label htmlFor={pickerId}>
            <T>Project and environment</T>
          </Label>
          <select
            id={pickerId}
            className="w-full rounded-md border border-border bg-background px-3 py-2 text-sm focus-visible:ring-2 focus-visible:ring-ring"
            value={activeKey}
            onChange={(event) => {
              const next = choices.find((project) => project.key === event.target.value);
              selected.current = next?.key ?? "";
              setSelectedKey(selected.current);
              if (next) {
                setVisited((previous) =>
                  previous.some((project) => project.key === next.key)
                    ? previous
                    : [...previous, next],
                );
              }
            }}
          >
            <option value="">{gt("Select a project")}</option>
            {choices.map((project) => (
              <option key={project.key} value={project.key}>
                {gt("{title} ({projectId}) · {environment} ({environmentId})", {
                  title: project.title,
                  projectId: project.projectId,
                  environment: project.environmentLabel,
                  environmentId: project.environmentId,
                })}
              </option>
            ))}
          </select>
        </div>
      )}
      {view !== "Overview" && choices.length > 0 && !activeKey && (
        <p>
          <T>Select a project to open its Mission.</T>
        </p>
      )}
      {visited.map((project) => (
        <MissionProjectPanel
          key={project.key}
          project={project}
          active={activeKey === project.key}
          selected={selected}
          view={view}
          onViewChange={onViewChange}
          currentDefault={
            projects.find(
              (item) =>
                item.environmentId === project.environmentId && item.id === project.projectId,
            )?.defaultModelSelection ?? null
          }
        />
      ))}
    </section>
  );
}

function MissionProjectPanel({
  project,
  active,
  selected,
  view,
  onViewChange,
  currentDefault,
}: {
  view: MissionView;
  onViewChange: ((view: MissionView) => void) | undefined;
  currentDefault: WorkspaceProject["defaultModelSelection"];
  project: MissionProject;
  active: boolean;
  selected: RefObject<string>;
}) {
  const gt = useGT();
  const id = useId();
  const { environmentId, projectId, key: projectKey } = project;
  const access = useWorkspaceMissionAccess(active ? environmentId : null);
  const connectionId = active ? access.connection : null;
  // Keep results scoped to one uninterrupted selection even if a reconnect reuses the session ID.
  const connection = useMemo<MissionConnection | null>(
    () => (connectionId === null ? null : { connection: connectionId }),
    [connectionId],
  );
  const [identityCheck, setIdentityCheck] = useState<{
    connection: MissionConnection;
    result: IdentityResult;
  } | null>(null);
  const [objective, setObjective] = useState("");
  const [scope, setScope] = useState("");
  const [editorPrincipal, setEditorPrincipal] = useState<string | null>(null);
  const [attempt, setAttempt] = useState<MissionAttempt | null>(null);
  const submissionController = useRef<AbortController | null>(null);
  const [submission, setSubmission] = useState<{
    connection: MissionConnection;
    signal: AbortSignal;
  } | null>(null);
  const [createError, setCreateError] = useState<Failure | null>(null);
  const [receipt, setReceipt] = useState<(OpenedMission & { value: SlpOperationReceipt }) | null>(
    null,
  );
  const [taskWrites, setTaskWrites] = useState<PendingTaskWrite[]>([]);
  const [preparations, setPreparations] = useState<
    { principalId: string; command: SlpPrepareAssignmentInput }[]
  >([]);
  const stopRetries = useRef(new Map<string, TaskStopCommand>());
  const retryOwner = useRef<string | null>(null);
  const [stopReceipt, setStopReceipt] = useState<{
    connection: MissionConnection;
    principalId: string;
    command: TaskStopCommand;
    value: SlpOperationReceipt;
  } | null>(null);
  const [reference, setReference] = useState<OpenedMission | null>(null);
  const [opened, setOpened] = useState<OpenedMission | null>(null);
  const [readback, setReadback] = useState<{
    opened: OpenedMission;
    connection: MissionConnection;
    result: MissionResult<SlpMissionReadback>;
  } | null>(null);

  useLayoutEffect(() => {
    return () => submissionController.current?.abort();
  }, [connection]);

  useLayoutEffect(() => {
    if (connection === null) return;
    const controller = new AbortController();
    void readWorkspaceMissionIdentity(
      environmentId,
      { projectId, ...connection },
      controller.signal,
    ).then((result) => {
      if (controller.signal.aborted || selected.current !== projectKey) return;
      const verifiedResult: IdentityResult =
        result.status === "ok" && result.value.projectId !== projectId
          ? { status: "denied" }
          : result;
      if (verifiedResult.status === "ok") {
        const { principalId } = verifiedResult.value;
        if (retryOwner.current !== principalId || !verifiedResult.value.isEnrolled) {
          stopRetries.current.clear();
          setTaskWrites([]);
          retryOwner.current = principalId;
        }
        const missionId = restoreMissionReference(missionReferenceKey(project, principalId));
        setReference((previous) =>
          previous?.principalId === principalId ? previous : { principalId, missionId },
        );
      }
      setIdentityCheck({ connection, result: verifiedResult });
    });
    return () => controller.abort();
  }, [connection, environmentId, project, projectId, projectKey, selected]);

  const identityResult = identityCheck?.connection === connection ? identityCheck.result : null;
  const identity = identityResult?.status === "ok" ? identityResult.value : null;
  const principalId = identity?.principalId ?? null;

  useLayoutEffect(() => {
    if (connection === null || opened === null || opened.principalId !== principalId) return;
    const controller = new AbortController();
    void readWorkspaceMission(
      environmentId,
      {
        ...connection,
        target: { projectId, missionId: opened.missionId, taskId: null },
        principalId,
      },
      controller.signal,
    ).then((result) => {
      if (controller.signal.aborted || selected.current !== projectKey) return;
      const matches =
        result.status !== "ok" ||
        (result.value.mission.projectId === projectId &&
          result.value.mission.missionId === opened.missionId);
      if (matches && result.status === "ok") {
        for (const [key, command] of stopRetries.current) {
          if (
            command.target.missionId === opened.missionId &&
            (command.expectedVersion !== result.value.mission.version ||
              command.target.generation !== result.value.mission.generation)
          ) {
            stopRetries.current.delete(key);
          }
        }
        setTaskWrites((writes) =>
          writes.filter(
            ({ command, kind }) =>
              command.target.missionId !== opened.missionId ||
              (kind !== "confirm" &&
                command.expectedVersion === result.value.mission.version &&
                command.target.generation === result.value.mission.generation),
          ),
        );
        // A different task can advance the Mission while this reservation remains unbound.
        setPreparations((saved) =>
          saved.filter(
            ({ principalId: owner, command: { target } }) =>
              owner !== principalId ||
              target.missionId !== opened.missionId ||
              (target.generation === result.value.mission.generation &&
                !result.value.tasks.some((task) => task.taskId === target.taskId)),
          ),
        );
        saveMissionReference(missionReferenceKey(project, principalId), opened.missionId);
      }
      setReadback({ opened, connection, result: matches ? result : { status: "unavailable" } });
    });
    return () => controller.abort();
  }, [connection, environmentId, opened, principalId, project, projectId, projectKey, selected]);

  const draftOwner = attempt?.principalId ?? editorPrincipal;
  const wrongPrincipal = principalId !== null && draftOwner !== null && draftOwner !== principalId;
  const showDraft = draftOwner === null || draftOwner === principalId;
  const submitting = Boolean(
    submission && submission.connection === connection && !submission.signal.aborted,
  );
  const editable = identity !== null && !wrongPrincipal && attempt === null;
  const canCreate =
    active &&
    connection !== null &&
    identity?.isEnrolled === true &&
    access.canCreate &&
    !wrongPrincipal &&
    !submitting &&
    objective.trim().length > 0 &&
    scope.trim().length > 0;

  async function handleCreate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (
      !canCreate ||
      connection === null ||
      principalId === null ||
      selected.current !== projectKey
    ) {
      return;
    }
    if (submissionController.current && !submissionController.current.signal.aborted) return;

    const command: MissionCreateCommand = attempt?.command ?? {
      schemaVersion: 1,
      action: "slp.mission.create",
      commandId: randomUUID(),
      operationKey: randomUUID(),
      correlationId: randomUUID(),
      expectedVersion: 0,
      target: { projectId, missionId: randomUUID(), generation: 0, taskId: null, attemptId: null },
      payload: { objective: objective.trim(), scope: scope.trim() },
    };
    const controller = new AbortController();
    submissionController.current = controller;
    setAttempt({ command, principalId });
    setCreateError(null);
    setReceipt(null);
    setSubmission({ connection, signal: controller.signal });
    const result = await commitWorkspaceMission(
      environmentId,
      { ...connection, command, principalId },
      controller.signal,
    );
    if (controller.signal.aborted || selected.current !== projectKey) return;
    submissionController.current = null;
    setSubmission(null);
    if (result.status !== "ok") {
      setCreateError(result.status);
      // A denied retry may never have reached the original operation.
      if (result.status === "rejected" || (result.status === "denied" && attempt === null)) {
        setAttempt(null);
      }
      return;
    }
    if (
      result.value.projectId !== projectId ||
      result.value.missionId !== command.target.missionId ||
      result.value.action !== command.action ||
      result.value.version !== 1 ||
      result.value.generation !== 0
    ) {
      setCreateError("unavailable");
      return;
    }
    const created = { missionId: result.value.missionId, principalId };
    saveMissionReference(missionReferenceKey(project, principalId), created.missionId);
    setReference(created);
    setOpened(created);
    setReceipt({ ...created, value: result.value });
    setAttempt(null);
    setEditorPrincipal(null);
    setObjective("");
    setScope("");
  }

  const missionId = reference?.principalId === principalId ? reference.missionId : "";
  const openTarget = missionId.trim();
  const currentMission = opened?.principalId === principalId ? opened : null;
  const missionResult =
    readback?.connection === connection && readback.opened === currentMission
      ? readback.result
      : null;
  const confirmedStop =
    stopReceipt !== null &&
    currentMission !== null &&
    stopReceipt.connection === connection &&
    stopReceipt.principalId === principalId &&
    stopReceipt.value.projectId === projectId &&
    stopReceipt.value.missionId === currentMission.missionId &&
    currentMission.missionId === openTarget &&
    identity?.isEnrolled &&
    access.canCreate &&
    (missionResult === null ||
      missionResult.status === "unavailable" ||
      (missionResult.status === "ok" &&
        missionResult.value.mission.generation === stopReceipt.value.generation))
      ? stopReceipt
      : null;
  const stopMismatch =
    confirmedStop &&
    missionResult?.status === "ok" &&
    !matchesStoppedAssignment(missionResult.value, confirmedStop.command);
  const createMessage = wrongPrincipal
    ? gt("Return to the original sign-in to submit this Mission draft.")
    : access.denied || identityResult?.status === "denied"
      ? gt("This sign-in cannot access Missions in the selected project.")
      : identity && !identity.isEnrolled
        ? gt("This sign-in is not enrolled to create Missions in the selected project.")
        : identity && !access.canCreate
          ? gt("This sign-in lacks permission to create Missions.")
          : createError === "denied"
            ? gt("The server denied creation of this Mission draft.")
            : createError === "rejected"
              ? gt("The server rejected this Mission draft. Check the objective and scope.")
              : identity && ((attempt && !submitting) || createError === "unavailable")
                ? gt(
                    "The server could not confirm this Mission draft. Retry to reuse the same operation.",
                  )
                : null;

  return (
    <div hidden={!active}>
      {identity && !identity.isEnrolled ? (
        <dl className="mb-3 grid gap-1 text-sm">
          <dt>
            <T>Project ID</T>
          </dt>
          <dd className="select-text wrap-anywhere">{identity.projectId}</dd>
          <dt>
            <T>Mission principal ID</T>
          </dt>
          <dd className="select-text wrap-anywhere">{identity.principalId}</dd>
        </dl>
      ) : null}
      <div hidden={view !== "Overview"}>
        {identity && connection && (
          <ProjectProfile
            key={JSON.stringify([connection.connection, identity.principalId, access.canCreate])}
            environmentId={environmentId}
            projectId={projectId}
            principalId={identity.principalId}
            connection={connection.connection}
            current={currentDefault}
            canEdit={access.canCreate}
          />
        )}
        <form className="grid gap-3" onSubmit={(event) => void handleCreate(event)}>
          <div className="grid gap-2">
            <Label htmlFor={`${id}-objective`}>
              <T>Mission objective</T>
            </Label>
            <Textarea
              id={`${id}-objective`}
              value={showDraft ? objective : ""}
              maxLength={missionTextLimit}
              readOnly={!editable}
              onChange={(event) => {
                if (editable) {
                  setEditorPrincipal(principalId);
                  setObjective(event.target.value);
                }
              }}
            />
          </div>
          <div className="grid gap-2">
            <Label htmlFor={`${id}-scope`}>
              <T>Mission scope</T>
            </Label>
            <Textarea
              id={`${id}-scope`}
              value={showDraft ? scope : ""}
              maxLength={missionTextLimit}
              readOnly={!editable}
              onChange={(event) => {
                if (editable) {
                  setEditorPrincipal(principalId);
                  setScope(event.target.value);
                }
              }}
            />
          </div>
          <div>
            <Button type="submit" disabled={!canCreate}>
              {attempt && !submitting ? <T>Retry Mission draft</T> : <T>Create Mission draft</T>}
            </Button>
          </div>
        </form>
      </div>

      {createMessage && (view === "Overview" || !identity) ? (
        <p className="mt-3 text-sm text-destructive" role="alert">
          {createMessage}
        </p>
      ) : submitting ? (
        <p className="mt-3 text-sm text-muted-foreground" role="status">
          <T>Submitting Mission draft</T>
        </p>
      ) : !identity ? (
        <p className="mt-3 text-sm text-muted-foreground" role="status">
          {connection && !identityResult ? (
            <T>Checking Mission access</T>
          ) : (
            <T>Mission access is unavailable. Reconnect to the environment to continue.</T>
          )}
        </p>
      ) : null}

      {view === "Overview" &&
      currentMission &&
      receipt?.principalId === currentMission.principalId &&
      receipt.missionId === currentMission.missionId ? (
        <p className="mt-3 flex flex-wrap gap-x-2 text-sm" role="status">
          <T>Operation receipt</T>{" "}
          <code className="wrap-anywhere">{receipt.value.operationId}</code>
          {onViewChange && (
            <button
              type="button"
              className="underline focus-visible:ring-2 focus-visible:ring-ring"
              onClick={() => onViewChange("Activity")}
            >
              <T>View activity</T>
            </button>
          )}
        </p>
      ) : null}

      <form
        className="mt-4 grid gap-2 border-t border-border pt-4"
        onSubmit={(event) => {
          event.preventDefault();
          if (principalId && connection && selected.current === projectKey && isSlpId(openTarget)) {
            setOpened({ missionId: openTarget, principalId });
          }
        }}
      >
        <Label htmlFor={`${id}-mission-id`}>
          <T>Mission ID</T>
        </Label>
        <div className="flex flex-wrap items-start gap-2">
          <div className="min-w-40 flex-1">
            <Input
              id={`${id}-mission-id`}
              nativeInput
              value={missionId}
              maxLength={256}
              readOnly={!principalId}
              onChange={(event) => {
                if (principalId) setReference({ principalId, missionId: event.target.value });
              }}
            />
          </div>
          <Button
            type="submit"
            disabled={!active || !connection || !principalId || !isSlpId(openTarget)}
            variant="outline"
          >
            <T>Open Mission</T>
          </Button>
        </div>
      </form>
      {view === "Review" && connection && principalId && isSlpId(openTarget) && (
        <ParticipantReview
          key={JSON.stringify([
            environmentId,
            projectId,
            openTarget,
            connection.connection,
            principalId,
            access.canCreate,
          ])}
          environmentId={environmentId}
          projectId={projectId}
          missionId={openTarget}
          connection={connection.connection}
          principalId={principalId}
          canWrite={access.canCreate}
        />
      )}
      {view === "Tasks" && stopMismatch && (
        <p role="alert" className="mt-3 text-sm text-destructive">
          <T>The Mission snapshot does not confirm this Stop. Refresh before continuing.</T>
        </p>
      )}
      {view === "Tasks" && confirmedStop && missionResult && !stopMismatch && (
        <p role="status" className="mt-3 text-sm wrap-anywhere">
          <T>Stop request recorded</T> · {confirmedStop.command.target.taskId} ·{" "}
          <code>{confirmedStop.value.operationId}</code> · <T>Version</T>{" "}
          {confirmedStop.value.version}. <T>Process termination has not been verified.</T>
        </p>
      )}
      {missionResult?.status === "ok" ? (
        view === "Overview" ? (
          <MissionReadback mission={missionResult.value.mission} />
        ) : (
          <MissionDetails
            snapshot={missionResult.value}
            view={view}
            receipt={receipt?.principalId === principalId ? receipt.value : null}
            lead={
              view === "Review" &&
              connection &&
              currentMission &&
              identity?.isEnrolled &&
              access.canCreate &&
              currentMission.missionId === openTarget
                ? {
                    environmentId,
                    connection: connection.connection,
                    principalId: identity.principalId,
                    refresh() {
                      if (selected.current === projectKey) setOpened({ ...currentMission });
                    },
                  }
                : null
            }
            stop={
              view === "Tasks" &&
              connection &&
              currentMission &&
              identity?.isEnrolled &&
              access.canCreate &&
              currentMission.missionId === openTarget &&
              !stopMismatch
                ? {
                    environmentId,
                    connection: connection.connection,
                    principalId: identity.principalId,
                    retries: stopRetries,
                    pending: taskWrites.find(
                      ({ command }) => command.target.missionId === currentMission.missionId,
                    ),
                    saved: preparations
                      .filter(
                        ({ principalId: owner, command: { target } }) =>
                          owner === identity.principalId &&
                          target.missionId === currentMission.missionId &&
                          target.generation === missionResult.value.mission.generation,
                      )
                      .map(({ command }) => command),
                    remember(write, rejectedPreparationId) {
                      if (rejectedPreparationId) {
                        setPreparations((saved) =>
                          saved.filter(
                            (item) => item.command.assignmentId !== rejectedPreparationId,
                          ),
                        );
                      }
                      if (write?.kind === "prepare") {
                        const { command } = write;
                        setPreparations((saved) => [
                          { principalId: identity.principalId, command },
                          ...saved.filter(
                            (item) => item.command.assignmentId !== command.assignmentId,
                          ),
                        ]);
                      }
                      setTaskWrites((writes) => [
                        ...writes.filter(
                          ({ command }) => command.target.missionId !== currentMission.missionId,
                        ),
                        ...(write ? [write] : []),
                      ]);
                    },
                    refresh() {
                      if (selected.current === projectKey) setOpened({ ...currentMission });
                    },
                    onReceipt(command, value) {
                      if (selected.current !== projectKey) return;
                      setStopReceipt({
                        connection,
                        principalId: identity.principalId,
                        command,
                        value,
                      });
                      setOpened({ ...currentMission });
                    },
                  }
                : null
            }
          />
        )
      ) : currentMission ? (
        missionResult ? (
          <p className="mt-3 text-sm text-destructive" role="alert">
            {missionResult.status === "unavailable" ? (
              <T>Mission readback is unavailable. Try opening the Mission again.</T>
            ) : (
              <T>The server could not open this Mission in the selected project.</T>
            )}
          </p>
        ) : (
          <p className="mt-3 text-sm text-muted-foreground" role="status">
            <T>Loading Mission</T>
          </p>
        )
      ) : view !== "Overview" && identity ? (
        <p className="mt-3 text-sm">
          <T>Open a Mission by ID or create a draft in Overview.</T>
        </p>
      ) : null}
      {currentMission && missionResult && (
        <Button
          type="button"
          variant="outline"
          className="mt-3"
          onClick={() => setOpened({ ...currentMission })}
        >
          <T>Refresh Mission</T>
        </Button>
      )}
    </div>
  );
}

function matchesStoppedAssignment(snapshot: SlpMissionReadback, command: TaskStopCommand) {
  const { taskId, attemptId } = command.target;
  const tasks = snapshot.tasks.filter((task) => task.taskId === taskId);
  const attempts = snapshot.attempts.filter(
    (attempt) => attempt.taskId === taskId && attempt.attemptId === attemptId,
  );
  return (
    snapshot.mission.version > command.expectedVersion &&
    tasks.length === 1 &&
    tasks[0]?.currentAttemptId === attemptId &&
    tasks[0].status === "STOPPED" &&
    attempts.length === 1 &&
    attempts[0]?.assignmentId === command.payload.assignmentId &&
    attempts[0].engineerId === command.payload.engineerId
  );
}

function MissionReadback({ mission }: Pick<SlpMissionReadback, "mission">) {
  return (
    <dl className="mt-3 grid min-w-0 gap-2 rounded-md border border-border p-3 text-sm">
      <div>
        <dt className="text-muted-foreground">
          <T>Mission ID</T>
        </dt>
        <dd>
          <code className="wrap-anywhere">{mission.missionId}</code>
        </dd>
      </div>
      <div>
        <dt className="text-muted-foreground">
          <T>Status</T>
        </dt>
        <dd>{mission.status}</dd>
      </div>
      <div>
        <dt className="text-muted-foreground">
          <T>Mission objective</T>
        </dt>
        <dd className="whitespace-pre-wrap wrap-anywhere">{mission.objective}</dd>
      </div>
      <div>
        <dt className="text-muted-foreground">
          <T>Mission scope</T>
        </dt>
        <dd className="whitespace-pre-wrap wrap-anywhere">{mission.scope}</dd>
      </div>
    </dl>
  );
}
