import {
  AuthProvidersManageScope,
  AuthSettingsWriteScope,
  type EnvironmentId,
  SlpId,
  type SlpMissionReadback,
  type SlpOperationReceipt,
  type SlpPromptUpdate,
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

import { useEnvironmentScope } from "../../state/session";
import { randomUUID } from "../../lib/utils";
import type { useProjects } from "../../state/entities";
import { type EnvironmentPresentation, useEnvironmentProviders } from "../../state/environments";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Label } from "../ui/label";
import { Textarea } from "../ui/textarea";
import { MissionDetails, type MissionView } from "./MissionDetails";
import { MissionPicker } from "./MissionPicker";
import { MissionPrompts } from "./MissionPrompts";
import type { PendingTaskWrite } from "./TaskPlanning";
import { ParticipantReview } from "./ParticipantReview";
import { MissionOperator, type PendingOperatorCommand } from "./MissionOperator";
import { ProjectProfile } from "./ProjectProfile";
import {
  commitWorkspaceMission,
  type MissionCreateCommand,
  type MissionResult,
  type TaskStopCommand,
  readWorkspaceMission,
  readWorkspaceMissionIdentity,
  readMissionProfilePolicy,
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
  readonly workspaceRoot: string;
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
      workspaceRoot: project.workspaceRoot,
    });
  }
  const activeKey = choices.some((project) => project.key === selectedKey) ? selectedKey : "";

  return (
    <section
      aria-labelledby={`${pickerId}-title`}
      className="grid gap-4 rounded-lg border border-border p-4"
    >
      <h2 id={`${pickerId}-title`} className="text-lg font-semibold">
        {view === "Overview" ? <T>Missions</T> : <T>Mission snapshot</T>}
      </h2>
      {choices.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          <T>Open a project to start a Mission.</T>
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
  const [scope, setScope] = useState(project.workspaceRoot);
  const canReadPolicy = useEnvironmentScope(
    active ? environmentId : null,
    AuthProvidersManageScope,
  );
  const canEditPrompts = useEnvironmentScope(active ? environmentId : null, AuthSettingsWriteScope);
  const [policyCheck, setPolicyCheck] = useState<{
    connection: MissionConnection;
    principalId: string;
    result: Awaited<ReturnType<typeof readMissionProfilePolicy>>;
  } | null>(null);
  const allowedPolicy =
    policyCheck?.connection === connection && policyCheck.result.status === "ok"
      ? policyCheck.result.value.policy
      : undefined;
  const profiles = (useEnvironmentProviders().get(environmentId) ?? []).filter(
    (provider) =>
      (!canReadPolicy ||
        (!!allowedPolicy &&
          allowedPolicy.orderedIds.includes(provider.instanceId) &&
          !allowedPolicy.excludedIds.includes(provider.instanceId))) &&
      provider.driver === "codex" &&
      provider.enabled &&
      provider.installed &&
      provider.status === "ready" &&
      provider.auth.status === "authenticated" &&
      provider.availability !== "unavailable",
  );
  const [profileId, setProfileId] = useState("");
  const requestedProfile = profiles.find((provider) => provider.instanceId === profileId);
  const operatorRetries = useRef(new Map<string, PendingOperatorCommand>());
  const promptRetries = useRef(new Map<string, SlpPromptUpdate>());
  const [editorPrincipal, setEditorPrincipal] = useState<string | null>(null);
  const [attempt, setAttempt] = useState<MissionAttempt | null>(null);
  const submissionController = useRef<AbortController | null>(null);
  const [submission, setSubmission] = useState<{
    connection: MissionConnection;
    signal: AbortSignal;
  } | null>(null);
  const [createError, setCreateError] = useState<Failure | null>(null);
  const [createDetail, setCreateDetail] = useState<string | null>(null);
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
    observedAt: string;
    lastGood: SlpMissionReadback | undefined;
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
          operatorRetries.current.clear();
          promptRetries.current.clear();
          setTaskWrites([]);
          setPreparations([]);
          retryOwner.current = principalId;
        }
        const missionId = restoreMissionReference(missionReferenceKey(project, principalId));
        if (missionId)
          setOpened((previous) =>
            previous?.principalId === principalId ? previous : { missionId, principalId },
          );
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
    if (!connection || !principalId || !canReadPolicy || !identity?.isEnrolled) return;
    const controller = new AbortController();
    void readMissionProfilePolicy(
      environmentId,
      { ...connection, principalId, projectId },
      controller.signal,
    ).then((result) => {
      if (!controller.signal.aborted) setPolicyCheck({ connection, principalId, result });
    });
    return () => controller.abort();
  }, [connection, principalId, canReadPolicy, identity?.isEnrolled, environmentId, projectId]);

  useLayoutEffect(() => {
    if (connection === null || opened === null || opened.principalId !== principalId) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    let reading = false;
    async function refresh() {
      if (reading || controller.signal.aborted || !connection || !opened || !principalId) return;
      reading = true;
      clearTimeout(timer);
      const result = await readWorkspaceMission(
        environmentId,
        {
          ...connection,
          target: { projectId, missionId: opened.missionId, taskId: null },
          principalId,
        },
        controller.signal,
      );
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
            ({ command }) =>
              command.target.missionId !== opened.missionId ||
              (command.expectedVersion === result.value.mission.version &&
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
      const observedAt = new Date().toISOString();
      setReadback((previous) => {
        const retained =
          matches &&
          result.status === "unavailable" &&
          previous?.connection === connection &&
          previous.opened.principalId === principalId &&
          previous.opened.missionId === opened.missionId &&
          previous.lastGood?.mission.projectId === projectId
            ? previous
            : undefined;
        return {
          opened,
          connection,
          observedAt: retained?.observedAt ?? observedAt,
          result: matches ? result : { status: "unavailable" },
          lastGood: matches && result.status === "ok" ? result.value : retained?.lastGood,
        };
      });

      reading = false;
      if (!controller.signal.aborted) timer = setTimeout(refresh, 3000);
    }
    function visible() {
      if (document.visibilityState === "visible") void refresh();
    }
    void refresh();
    window.addEventListener("focus", visible);
    document.addEventListener("visibilitychange", visible);
    return () => {
      controller.abort();
      clearTimeout(timer);
      window.removeEventListener("focus", visible);
      document.removeEventListener("visibilitychange", visible);
    };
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
    (!profileId || requestedProfile !== undefined || attempt !== null) &&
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
      payload: {
        objective: objective.trim(),
        scope: scope.trim(),
        ...(requestedProfile ? { requestedProfileId: requestedProfile.instanceId } : {}),
      },
    };
    const controller = new AbortController();
    submissionController.current = controller;
    setAttempt({ command, principalId });
    setCreateError(null);
    setCreateDetail(null);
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
      setCreateDetail(result.detail ?? null);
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
    setScope(project.workspaceRoot);
  }

  const missionId = reference?.principalId === principalId ? reference.missionId : "";
  const openTarget = missionId.trim();
  const currentMission = opened?.principalId === principalId ? opened : null;
  const missionResult =
    readback?.connection === connection &&
    readback.opened.missionId === currentMission?.missionId &&
    readback.opened.principalId === principalId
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
    ? gt("Return to the original sign-in to submit this Mission.")
    : access.denied || identityResult?.status === "denied"
      ? gt("This sign-in cannot access Missions in the selected project.")
      : identity && !identity.isEnrolled
        ? gt("This sign-in is not enrolled to create Missions in the selected project.")
        : identity && !access.canCreate
          ? gt("This sign-in lacks permission to create Missions.")
          : createError === "denied"
            ? gt("The server denied creation of this Mission.")
            : createError === "rejected"
              ? (createDetail ??
                gt("The server rejected this Mission. Check the objective and scope."))
              : identity && ((attempt && !submitting) || createError === "unavailable")
                ? gt(
                    "The server could not confirm this Mission. Retry to reuse the same operation.",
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
          <details className="mb-4 text-sm">
            <summary className="cursor-pointer">
              <T>Project model settings</T>
            </summary>
            <ProjectProfile
              key={JSON.stringify([connection.connection, identity.principalId, access.canCreate])}
              environmentId={environmentId}
              projectId={projectId}
              principalId={identity.principalId}
              connection={connection.connection}
              current={currentDefault}
              canEdit={access.canCreate}
            />
          </details>
        )}
        {identity?.isEnrolled && connection && (
          <MissionPrompts
            key={JSON.stringify([connection.connection, principalId])}
            environmentId={environmentId}
            projectId={projectId}
            connection={connection.connection}
            principalId={identity.principalId}
            canEdit={access.canCreate && canEditPrompts}
            retries={promptRetries}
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
          <label className="grid gap-2 text-sm">
            <T>Mission profile and account</T>
            <select
              className="w-full min-w-0 max-w-full rounded-md border border-border bg-background px-3 py-2 focus-visible:ring-2 focus-visible:ring-ring"
              value={profileId}
              disabled={!editable}
              onChange={(event) => setProfileId(event.target.value)}
            >
              <option value="">{gt("Use the project account policy")}</option>
              {profiles.map((provider) => (
                <option key={provider.instanceId} value={provider.instanceId}>
                  {provider.displayName ?? provider.instanceId} ·{" "}
                  {provider.auth.label ?? provider.auth.email ?? gt("Account label unavailable")}
                </option>
              ))}
            </select>
          </label>
          <p className="text-xs text-muted-foreground">
            <T>Project model</T> · {currentDefault?.model ?? gt("Provider default")}
          </p>
          <details className="text-sm">
            <summary className="cursor-pointer">
              <T>Project scope</T>
            </summary>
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
          </details>
          <div>
            <Button type="submit" disabled={!canCreate}>
              {attempt && !submitting ? <T>Retry Mission start</T> : <T>Start Mission</T>}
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
          <T>Starting Mission</T>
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

      {connection && principalId && identity?.isEnrolled && (
        <MissionPicker
          key={JSON.stringify([connection.connection, principalId])}
          environmentId={environmentId}
          projectId={projectId}
          principalId={principalId}
          connection={connection.connection}
          missionId={currentMission?.missionId ?? ""}
          onOpen={(id) => {
            const chosen = { principalId, missionId: id };
            setReference(chosen);
            setOpened(chosen);
          }}
        />
      )}
      <details className="mt-3 text-sm">
        <summary className="cursor-pointer">
          <T>Open by Mission ID</T>
        </summary>
        <form
          className="mt-2 grid gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (
              principalId &&
              connection &&
              selected.current === projectKey &&
              isSlpId(openTarget)
            ) {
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
      </details>
      {view === "Review" &&
        (missionResult?.status === "ok"
          ? !missionResult.value.authority
          : identity?.isEnrolled === false || missionResult?.status === "denied") &&
        connection &&
        principalId &&
        isSlpId(openTarget) && (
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
        <>
          {view === "Overview" && <MissionReadback mission={missionResult.value.mission} />}
          {missionResult.value.authority && currentMission && principalId && connection && (
            <MissionOperator
              key={JSON.stringify([principalId, currentMission.missionId, connection.connection])}
              snapshot={missionResult.value}
              environmentId={environmentId}
              principalId={principalId}
              connection={connection.connection}
              view={view}
              retries={operatorRetries}
              canWrite={
                !!identity?.isEnrolled &&
                access.canCreate &&
                currentMission.missionId === openTarget
              }
              refresh={() => setOpened({ ...currentMission })}
            />
          )}
          {readback && (
            <p className="mt-3 text-xs text-muted-foreground">
              <T>Read from server</T> ·{" "}
              <time dateTime={readback.observedAt}>
                {new Date(readback.observedAt).toLocaleTimeString()}
              </time>
            </p>
          )}
          {view !== "Overview" && (
            <MissionDetails
              snapshot={missionResult.value}
              diffAccess={
                connection && principalId
                  ? { environmentId, principalId, connection: connection.connection }
                  : undefined
              }
              view={view}
              receipt={receipt?.principalId === principalId ? receipt.value : null}
              lead={
                !missionResult.value.authority &&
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
          )}
        </>
      ) : currentMission ? (
        missionResult ? (
          <>
            {" "}
            <p className="mt-3 text-sm text-destructive" role="alert">
              {missionResult.status === "unavailable" ? (
                <T>Mission state is unavailable. Checking again automatically.</T>
              ) : (
                <T>The server could not open this Mission in the selected project.</T>
              )}
            </p>
            {missionResult.status === "unavailable" &&
              readback?.lastGood?.authority &&
              principalId &&
              connection && (
                <>
                  <p>
                    <T>Last confirmed Mission state</T> · {readback.lastGood.mission.status} ·{" "}
                    {new Date(readback.observedAt).toLocaleTimeString()}
                  </p>
                  <MissionOperator
                    key={JSON.stringify([
                      principalId,
                      currentMission.missionId,
                      connection.connection,
                    ])}
                    snapshot={readback.lastGood}
                    environmentId={environmentId}
                    principalId={principalId}
                    connection={connection.connection}
                    view="Overview"
                    stopOnly
                    retries={operatorRetries}
                    canWrite={
                      !!identity?.isEnrolled &&
                      access.canCreate &&
                      currentMission.missionId === openTarget
                    }
                    refresh={() => setOpened({ ...currentMission })}
                  />
                </>
              )}
          </>
        ) : (
          <p className="mt-3 text-sm text-muted-foreground" role="status">
            <T>Loading Mission</T>
          </p>
        )
      ) : view !== "Overview" && identity ? (
        <p className="mt-3 text-sm">
          <T>Choose a project Mission or start one in Overview.</T>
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
    <section
      className="mt-4 grid min-w-0 gap-3 rounded-md border border-border p-4 text-sm"
      aria-label={mission.objective}
    >
      <header className="flex flex-wrap items-baseline justify-between gap-2">
        <h3 className="min-w-0 whitespace-pre-wrap wrap-anywhere text-base font-semibold">
          {mission.objective}
        </h3>
        <span className="rounded bg-muted px-2 py-1 text-xs font-medium">{mission.status}</span>
      </header>
      <dl className="grid gap-x-6 gap-y-2 sm:grid-cols-2">
        <div className="min-w-0">
          <dt className="text-xs text-muted-foreground">
            <T>Mission scope</T>
          </dt>
          <dd className="whitespace-pre-wrap wrap-anywhere">{mission.scope}</dd>
        </div>
        <div className="min-w-0">
          <dt className="text-xs text-muted-foreground">
            <T>Mission ID</T>
          </dt>
          <dd>
            <code className="wrap-anywhere">{mission.missionId}</code>
          </dd>
        </div>
      </dl>
    </section>
  );
}
