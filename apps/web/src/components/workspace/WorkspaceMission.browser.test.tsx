import { BearerConnectionTarget } from "@t3tools/client-runtime/connection";
import {
  EnvironmentId,
  ProjectId,
  ThreadId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  AuthSettingsWriteScope,
  type SlpMissionReadback,
  type SlpMissionGraph,
  type SlpOperationReceipt,
} from "@t3tools/contracts";
import * as Option from "effect/Option";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";

import { makeFixtureStore } from "../../../test/fixture-store";
import { act, render } from "../../../test/render";
import { makeThreadFixture } from "../../test-fixtures";
import { useProjects, useQuietThreadShells, useThreadShell } from "../../state/entities";
import {
  type EnvironmentPresentation,
  useEnvironmentProviders,
  useEnvironments,
} from "../../state/environments";
import { useEnvironmentShellHasSnapshot, useEnvironmentShellStatus } from "../../state/shell";
import { useEnvironmentScope } from "../../state/session";
import { MissionDetails } from "./MissionDetails";
import { MissionOperator, type PendingOperatorCommand } from "./MissionOperator";
import { WorkspaceOverviewPage } from "./WorkspaceOverviewPage";
import {
  commitWorkspaceMission,
  listWorkspaceMissions,
  prepareWorkspaceAssignment,
  readWorkspacePrompts,
  saveWorkspacePrompt,
  saveProjectProfile,
  readWorkspaceMission,
  readWorkspaceMissionIdentity,
  useWorkspaceMissionAccess,
} from "./workspaceMissionClient";

vi.mock("../../state/session", { spy: true });
vi.mock("../../state/entities", { spy: true });
vi.mock("../../state/environments", { spy: true });
vi.mock("../../state/shell", { spy: true });
vi.mock("./workspaceMissionClient", { spy: true });

const local = EnvironmentId.make("w04c-fixture-local");
const remote = EnvironmentId.make("w04c-fixture-remote");
const projectId = ProjectId.make("w04c-shared-project-id");
const otherProjectId = ProjectId.make("other-project");
const principalId = "slp:principal:fixture-owner";
const objective = "Check the Unicode workspace";
const scope = "C:\\Nguồn thử\\Dự án mới";
const timestamp = "2026-12-11T14:00:00.000Z";

function environment(environmentId: EnvironmentId): EnvironmentPresentation {
  const label = "Build host";
  return {
    environmentId,
    label,
    displayUrl: null,
    relayManaged: false,
    connection: { phase: "connected", error: null, traceId: null },
    entry: {
      target: BearerConnectionTarget.make({ environmentId, label, connectionId: environmentId }),
      profile: Option.none(),
      enabled: true,
    },
    serverConfig: null,
    refusedRouteIds: [],
  };
}

function access(connection: string | null) {
  return { connection, denied: false, canCreate: connection !== null };
}

const accessState = makeFixtureStore(access(null));

type Screen = Awaited<ReturnType<typeof render>>;

async function selectProject(screen: Screen, environmentId: EnvironmentId, target = projectId) {
  const select = screen.getByRole("combobox", { name: "Project and environment" });
  await act(() => {
    const element = select.element() as HTMLSelectElement;
    const option = [...element.options].find(
      ({ text }) => text.includes(environmentId) && text.includes(target),
    );
    if (!option) throw new Error("Missing scoped project option");
    element.value = option.value;
    element.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

async function fillMission(screen: Screen) {
  await screen.getByRole("textbox", { name: "Mission objective" }).fill(objective);
  const form = screen
    .getByRole("textbox", { name: "Mission objective" })
    .element()
    .closest("form")!;
  await act(() => form.querySelector("summary")!.click());
  await screen.getByRole("textbox", { name: "Mission scope" }).fill(scope);
}

function draftFixture(missionId: string): SlpMissionReadback {
  return {
    mission: { projectId, missionId, objective, scope, version: 1, generation: 0, status: "DRAFT" },
    graph: null,
    tasks: [],
    attempts: [],
    completion: null,
    outputManifest: null,
    completionDrain: null,
  };
}

function mountedFixture({
  loseFirstReply = false,
  firstReply,
}: { loseFirstReply?: boolean; firstReply?: Promise<void> } = {}) {
  const drafts = new Map<string, SlpMissionReadback>();
  let firstCommand: Parameters<typeof commitWorkspaceMission>[1]["command"] | undefined;
  let receipt: SlpOperationReceipt | undefined;
  vi.mocked(commitWorkspaceMission).mockImplementation(async (environmentId, submission) => {
    expect(environmentId).toBe(local);
    expect(submission.principalId).toBe(principalId);
    const { command } = submission;
    if (firstCommand) {
      expect(command).toEqual(firstCommand);
      return { status: "ok", value: receipt! };
    }
    firstCommand = command;
    expect(command).toMatchObject({
      schemaVersion: 1,
      action: "slp.mission.create",
      expectedVersion: 0,
      target: { projectId, generation: 0, taskId: null, attemptId: null },
      payload: { objective, scope },
    });
    expect(command.commandId).toBeTruthy();
    expect(command.operationKey).toBeTruthy();
    expect(command.correlationId).toBeTruthy();
    receipt = {
      schemaVersion: 1,
      action: "slp.mission.create",
      operationId: "receipt-1",
      projectId,
      missionId: command.target.missionId,
      version: 1,
      generation: 0,
      eventSequence: 1,
      intentIds: [],
    };
    drafts.set(receipt.missionId, draftFixture(receipt.missionId));
    if (firstReply) await firstReply;
    return loseFirstReply ? { status: "unavailable" } : { status: "ok", value: receipt };
  });
  vi.mocked(readWorkspaceMission).mockImplementation(async (environmentId, input) => {
    expect(environmentId).toBe(local);
    expect(input.principalId).toBe(principalId);
    expect(input.target).toMatchObject({ projectId, taskId: null });
    const value = drafts.get(input.target.missionId);
    return value ? { status: "ok", value } : { status: "rejected" };
  });
  return drafts;
}

beforeEach(() => {
  for (const environmentId of [local, remote]) {
    localStorage.removeItem(
      `workspace:last-mission:${JSON.stringify([environmentId, projectId, principalId])}`,
    );
  }
  vi.mocked(useEnvironmentScope).mockReturnValue(false);
  vi.mocked(saveProjectProfile).mockReset();
  vi.mocked(useEnvironmentProviders).mockReturnValue(new Map());
  vi.mocked(commitWorkspaceMission).mockReset();
  vi.mocked(listWorkspaceMissions).mockResolvedValue({ status: "ok", value: { missions: [] } });
  vi.mocked(readWorkspacePrompts).mockReset();
  vi.mocked(prepareWorkspaceAssignment).mockReset();
  vi.mocked(saveWorkspacePrompt).mockReset();
  vi.mocked(readWorkspaceMission).mockReset().mockResolvedValue({ status: "rejected" });
  vi.mocked(readWorkspaceMissionIdentity).mockReset();
  accessState.set(access("1:fixture-session"));
  vi.mocked(useWorkspaceMissionAccess).mockImplementation(accessState.useValue);
  vi.mocked(readWorkspaceMissionIdentity).mockResolvedValue({
    status: "ok",
    value: { projectId, principalId, isEnrolled: true },
  });
  const environments = [environment(local), environment(remote)];
  vi.mocked(useEnvironments).mockReturnValue({
    isReady: true,
    networkStatus: "online",
    environments,
    presentationById: new Map(environments.map((item) => [item.environmentId, item])),
  });
  vi.mocked(useProjects).mockReturnValue(
    [
      { environmentId: local, id: otherProjectId },
      { environmentId: local, id: projectId },
      { environmentId: remote, id: projectId },
    ].map(({ environmentId, id }) => ({
      environmentId,
      id,
      title: "Same project name",
      workspaceRoot: scope,
      defaultModelSelection: null,
      scripts: [],
      createdAt: timestamp,
      updatedAt: timestamp,
    })),
  );
  vi.mocked(useQuietThreadShells).mockReturnValue([]);
  vi.mocked(useEnvironmentShellHasSnapshot).mockReturnValue(true);
  vi.mocked(useEnvironmentShellStatus).mockReturnValue("live");
});

describe("Workspace Mission drafts", () => {
  it("creates a draft and reopens its saved reference after the Workspace remounts", async () => {
    const drafts = mountedFixture();
    {
      await using screen = await render(<WorkspaceOverviewPage />);
      await selectProject(screen, local);
      await fillMission(screen);
      await screen.getByRole("button", { name: "Start Mission" }).click();
      await expect.element(screen.getByText("receipt-1", { exact: true })).toBeVisible();
      await expect.element(screen.getByText("DRAFT", { exact: true })).toBeVisible();
      await expect.element(screen.getByText(objective, { exact: true })).toBeVisible();

      await act(() => accessState.set(access(null)));

      await expect.element(screen.getByText("DRAFT", { exact: true })).not.toBeInTheDocument();

      const { promise, resolve } =
        Promise.withResolvers<Awaited<ReturnType<typeof readWorkspaceMissionIdentity>>>();
      vi.mocked(readWorkspaceMissionIdentity).mockReturnValueOnce(promise);
      await act(() => accessState.set(access("1:fixture-session")));

      await expect.element(screen.getByText("DRAFT", { exact: true })).not.toBeInTheDocument();
      expect(readWorkspaceMission).toHaveBeenCalledTimes(1);
      await act(() =>
        resolve({ status: "ok", value: { projectId, principalId, isEnrolled: true } }),
      );
      await expect.element(screen.getByText("DRAFT", { exact: true })).toBeVisible();
      expect(readWorkspaceMission).toHaveBeenCalledTimes(2);
    }

    vi.mocked(readWorkspaceMission).mockClear();
    await using reopened = await render(<WorkspaceOverviewPage />);
    await selectProject(reopened, local);

    await expect.element(reopened.getByText(objective, { exact: true })).toBeVisible();
    expect(drafts.size).toBe(1);
    expect(readWorkspaceMission).toHaveBeenCalledOnce();
    expect(commitWorkspaceMission).toHaveBeenCalledOnce();
  });

  it("hides saved and typed Mission IDs until the matching principal is verified", async () => {
    const other = "slp:principal:alternate";
    const savedKey = (owner: string) =>
      `workspace:last-mission:${JSON.stringify([local, projectId, owner])}`;
    localStorage.setItem(savedKey(principalId), "mission-owner");
    localStorage.setItem(savedKey(other), "mission-other");
    try {
      const { promise, resolve } =
        Promise.withResolvers<Awaited<ReturnType<typeof readWorkspaceMissionIdentity>>>();
      vi.mocked(readWorkspaceMissionIdentity).mockReturnValueOnce(promise);
      await using screen = await render(<WorkspaceOverviewPage />);
      await selectProject(screen, local);
      await screen.getByText("Open by Mission ID").click();
      const field = screen.getByRole("textbox", { name: "Mission ID" });
      await expect.element(field).toHaveValue("");
      await expect.element(screen.getByRole("button", { name: "Open Mission" })).toBeDisabled();
      await act(() =>
        resolve({ status: "ok", value: { projectId, principalId, isEnrolled: true } }),
      );
      await expect.element(field).toHaveValue("mission-owner");
      await field.fill("typed-private-id");
      await act(() => accessState.set(access(null)));
      await expect.element(field).toHaveValue("");
      vi.mocked(readWorkspaceMissionIdentity).mockResolvedValueOnce({
        status: "ok",
        value: { projectId, principalId: other, isEnrolled: true },
      });
      await act(() => accessState.set(access("2:other")));
      await expect.element(field).toHaveValue("mission-other");
      await act(() => accessState.set(access("3:owner")));
      await expect.element(field).toHaveValue("mission-owner");
      expect(readWorkspaceMission).not.toHaveBeenCalledWith(
        expect.anything(),
        expect.objectContaining({
          target: expect.objectContaining({ missionId: "typed-private-id" }),
        }),
        expect.anything(),
      );
    } finally {
      localStorage.removeItem(savedKey(other));
      localStorage.removeItem(savedKey(principalId));
    }
  });

  it("distinguishes same-host projects and hides the previous receipt on manual open", async () => {
    const drafts = mountedFixture();
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, local, otherProjectId);
    expect(readWorkspaceMissionIdentity).toHaveBeenCalledWith(
      local,
      expect.objectContaining({ projectId: otherProjectId }),
      expect.any(AbortSignal),
    );
    await selectProject(screen, local);
    await fillMission(screen);
    await screen.getByRole("button", { name: "Start Mission" }).click();
    await expect.element(screen.getByText("receipt-1", { exact: true })).toBeVisible();
    expect(vi.mocked(commitWorkspaceMission).mock.calls[0]?.[1].command.target.projectId).toBe(
      projectId,
    );
    const second = "manual-second-mission";
    drafts.set(second, draftFixture(second));
    await screen
      .getByRole("group")
      .filter({ hasText: "Open by Mission ID" })
      .getByText("Open by Mission ID")
      .click();
    await screen.getByRole("textbox", { name: "Mission ID" }).fill(second);
    await screen.getByRole("button", { name: "Open Mission" }).click();
    await expect.element(screen.getByText(second, { exact: true })).toBeVisible();
    await expect.element(screen.getByText("receipt-1", { exact: true })).not.toBeInTheDocument();
    expect(commitWorkspaceMission).toHaveBeenCalledOnce();
  });

  it("reuses the uncertain operation and unlocks the form on definitive rejection", async () => {
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "unavailable" })
      .mockResolvedValueOnce({ status: "rejected" });
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, local);
    await fillMission(screen);
    await screen.getByRole("button", { name: "Start Mission" }).click();
    const field = screen.getByRole("textbox", { name: "Mission objective" });
    await expect.element(field).toHaveAttribute("readonly");
    await screen.getByRole("button", { name: "Retry Mission start" }).click();
    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent("The server rejected this Mission. Check the objective and scope.");
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls).toHaveLength(2);
    expect(calls[1]?.[1].command).toEqual(calls[0]?.[1].command);
    await field.fill("Revised objective");
    await expect.element(field).toHaveValue("Revised objective");
    await expect.element(screen.getByRole("button", { name: "Start Mission" })).toBeEnabled();
    expect(commitWorkspaceMission).toHaveBeenCalledTimes(2);
  });

  it("keeps the input and replays the original operation after losing a committed reply", async () => {
    const drafts = mountedFixture({ loseFirstReply: true });
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, local);
    await fillMission(screen);
    await screen.getByRole("button", { name: "Start Mission" }).click();
    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent(
        "The server could not confirm this Mission. Retry to reuse the same operation.",
      );
    await expect.element(screen.getByRole("textbox", { name: "Mission scope" })).toHaveValue(scope);

    await act(() => accessState.set(access(null)));

    await expect
      .element(screen.getByRole("button", { name: "Retry Mission start" }))
      .toBeDisabled();
    await act(() => accessState.set(access("2:fixture-session")));

    await screen.getByRole("button", { name: "Retry Mission start" }).click();

    await expect.element(screen.getByText("DRAFT", { exact: true })).toBeVisible();
    expect(drafts.size).toBe(1);
    expect(commitWorkspaceMission).toHaveBeenCalledTimes(2);
  });

  it("shows an enrollment denial and retains the form without sending a write", async () => {
    vi.mocked(readWorkspaceMissionIdentity).mockResolvedValue({
      status: "ok",
      value: { projectId, principalId, isEnrolled: false },
    });
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, remote);
    await fillMission(screen);

    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent(
        "This sign-in is not enrolled to create Missions in the selected project.",
      );
    await expect
      .element(screen.getByRole("textbox", { name: "Mission objective" }))
      .toHaveValue(objective);
    await expect.element(screen.getByRole("button", { name: "Start Mission" })).toBeDisabled();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
  });

  it("keeps a pending draft on its original project, environment and principal", async () => {
    mountedFixture({ loseFirstReply: true });
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, local);
    await fillMission(screen);
    await screen.getByRole("button", { name: "Start Mission" }).click();
    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent(
        "The server could not confirm this Mission. Retry to reuse the same operation.",
      );

    await selectProject(screen, remote);
    await expect
      .element(screen.getByRole("textbox", { name: "Mission objective" }))
      .toHaveValue("");

    vi.mocked(readWorkspaceMissionIdentity).mockResolvedValue({
      status: "ok",
      value: { projectId, principalId: "slp:principal:different", isEnrolled: true },
    });
    await act(() => accessState.set(access("2:different-session")));
    await selectProject(screen, local);
    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent("Return to the original sign-in to submit this Mission.");
    await expect
      .element(screen.getByRole("textbox", { name: "Mission objective" }))
      .toHaveValue("");
    await expect
      .element(screen.getByRole("button", { name: "Retry Mission start" }))
      .toBeDisabled();
    expect(commitWorkspaceMission).toHaveBeenCalledOnce();

    vi.mocked(readWorkspaceMissionIdentity).mockResolvedValue({
      status: "ok",
      value: { projectId, principalId, isEnrolled: true },
    });
    await act(() => accessState.set(access("3:original-session")));

    await expect
      .element(screen.getByRole("textbox", { name: "Mission objective" }))
      .toHaveValue(objective);
  });

  it("ignores a late receipt after project selection changes and replays only on the original project", async () => {
    const { promise, resolve } = Promise.withResolvers<void>();
    const drafts = mountedFixture({ firstReply: promise });
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, local);
    await fillMission(screen);
    await screen.getByRole("button", { name: "Start Mission" }).click();
    await expect.element(screen.getByRole("status")).toHaveTextContent("Starting Mission");
    expect(drafts.size).toBe(1);

    const firstCall = vi.mocked(commitWorkspaceMission).mock.calls[0];
    await selectProject(screen, remote);
    expect(firstCall?.[2].aborted).toBe(true);
    await act(() => resolve());
    expect(readWorkspaceMission).not.toHaveBeenCalled();
    expect(
      localStorage.getItem(
        `workspace:last-mission:${JSON.stringify([local, projectId, principalId])}`,
      ),
    ).toBeNull();

    await selectProject(screen, local);
    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent(
        "The server could not confirm this Mission. Retry to reuse the same operation.",
      );
    await screen.getByRole("button", { name: "Retry Mission start" }).click();
    await expect.element(screen.getByText("DRAFT", { exact: true })).toBeVisible();
    expect(drafts.size).toBe(1);
    expect(commitWorkspaceMission).toHaveBeenCalledTimes(2);
  });
});

describe("Workspace navigation and profiles", () => {
  it("keeps a draft through keyboard navigation and traces its matching receipt", async () => {
    mountedFixture();
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, local);
    await fillMission(screen);
    const nav = screen.getByRole("navigation", { name: "Workspace views" });
    const tasks = nav.getByRole("button", { name: "Tasks" });
    (tasks.element() as HTMLButtonElement).focus();
    await userEvent.keyboard("{Enter}");
    await expect.element(tasks).toHaveAttribute("aria-pressed", "true");
    await expect
      .element(screen.getByText("Choose a project Mission or start one in Overview."))
      .toBeVisible();
    await nav.getByRole("button", { name: "Overview" }).click();
    await expect.element(screen.getByRole("textbox", { name: "Mission scope" })).toHaveValue(scope);
    await screen.getByRole("button", { name: "Start Mission" }).click();
    await screen.getByRole("button", { name: "View activity" }).click();
    await screen.getByText(/Mission creation receipt.*receipt-1/).click();
    await expect.element(screen.getByText(/Event sequence.*1/)).toBeVisible();
    for (const [name, empty] of [
      ["Agents", "No current Engineer assignments."],
      ["Tasks", "No tasks in this Mission."],
      ["Worktrees", "No current Mission worktree bindings."],
      ["Review", "No reviews have been requested."],
    ] as const) {
      await nav.getByRole("button", { name }).click();
      await expect.element(screen.getByText(empty)).toBeVisible();
    }
    await nav.getByRole("button", { name: "Activity" }).click();
    await selectProject(screen, remote);
    await expect.element(screen.getByText(/Mission creation receipt/)).not.toBeInTheDocument();
    expect(commitWorkspaceMission).toHaveBeenCalledOnce();
  });

  it("requires an explicit project choice, excludes retained models and retries the same request", async () => {
    const instanceId = ProviderInstanceId.make("fixture-provider");
    const provider: ServerProvider = {
      instanceId,
      driver: ProviderDriverKind.make("codex"),
      enabled: true,
      installed: true,
      status: "ready",
      auth: { status: "authenticated" },
      version: null,
      checkedAt: timestamp,
      models: [{ name: "Fixture", slug: "fixture", isCustom: false, capabilities: null }],
      slashCommands: [],
      skills: [],
    };
    vi.mocked(useEnvironmentProviders).mockReturnValue(
      new Map([
        [
          local,
          [
            provider,
            { ...provider, instanceId: ProviderInstanceId.make("retained"), modelsRetained: true },
          ],
        ],
      ]),
    );
    vi.mocked(saveProjectProfile)
      .mockResolvedValueOnce({ status: "unavailable" })
      .mockResolvedValueOnce({ status: "ok", value: { instanceId, model: "fixture" } });
    await using screen = await render(<WorkspaceOverviewPage />);
    await selectProject(screen, local);
    await screen.getByText("Project model settings").click();
    const apply = screen.getByRole("button", { name: "Apply project default" });
    await expect.element(apply).toBeDisabled();
    const picker = screen.getByRole("combobox", { name: "Project provider and model" });
    await act(() => {
      const element = picker.element() as HTMLSelectElement;
      expect(element.options.length).toBe(2);
      element.selectedIndex = 1;
      element.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(saveProjectProfile).not.toHaveBeenCalled();
    await apply.click();
    await expect.element(screen.getByText(/Project change unconfirmed/)).toBeVisible();
    await apply.click();
    const calls = vi.mocked(saveProjectProfile).mock.calls;
    expect(calls[0]?.[0]).toBe(local);
    expect(calls[0]?.[1]).toMatchObject({
      projectId,
      principalId,
      selection: { instanceId, model: "fixture" },
    });
    expect(calls[1]?.[1]).toEqual(calls[0]?.[1]);
    await expect.element(screen.getByText(/Project default confirmed/)).toBeVisible();
    await act(() => accessState.set({ ...access("1:fixture-session"), canCreate: false }));
    await expect.element(screen.getByText("This project default is read-only.")).toBeVisible();
    await expect.element(apply).not.toBeInTheDocument();
    await act(() => accessState.set(access(null)));
    await expect.element(screen.getByText(/Project default confirmed/)).not.toBeInTheDocument();
  });
});

it("requires an explicit environment and hides provider data without access or when offline", async () => {
  const environments = [
    environment(local),
    {
      ...environment(remote),
      connection: { phase: "connecting" as const, error: null, traceId: null },
    },
  ];
  vi.mocked(useEnvironments).mockReturnValue({
    isReady: true,
    networkStatus: "online",
    environments,
    presentationById: new Map(environments.map((item) => [item.environmentId, item])),
  });
  await using screen = await render(<WorkspaceOverviewPage />);
  await screen.getByRole("button", { name: "Accounts" }).click();
  const picker = screen.getByRole("combobox", { name: "Workspace environment" });
  async function choose(environmentId: EnvironmentId) {
    await act(() => {
      const element = picker.element() as HTMLSelectElement;
      element.value = environmentId;
      element.dispatchEvent(new Event("change", { bubbles: true }));
    });
  }
  await expect.element(picker).toHaveValue("");
  await choose(local);
  await expect.element(screen.getByText("Access to this view has not been granted.")).toBeVisible();
  await choose(remote);
  await expect
    .element(screen.getByText("Reconnect to the selected environment to view its data."))
    .toBeVisible();
  vi.mocked(useEnvironmentScope).mockReturnValue(true);
  await choose(local);
  await expect
    .element(screen.getByText("Waiting for account information from the environment."))
    .toBeVisible();
  await screen.getByRole("button", { name: "Skills" }).click();
  await expect.element(screen.getByText("No provider catalog is available.")).toBeVisible();
  await screen.getByRole("button", { name: "Bots" }).click();
  const link = screen.getByRole("link", { name: "Open scheduled tasks" });
  await expect.element(link).toBeVisible();
  expect(link.element().getAttribute("href")).toMatch(/scheduled-tasks.*w04c-fixture-local/);
});

it("keeps the expanded review on its attempt when a revision reuses an assignment", async () => {
  const attempts = ["first", "revised"].map((name, index) => ({
    taskId: "task-1",
    attemptId: "attempt:" + name,
    previousAttemptId: index ? "attempt:first" : null,
    engineerId: "engineer-1",
    workspaceRef: "workspace-1",
    assignmentId: "shared-assignment",
    graphVersion: 1,
    baseCommit: "a".repeat(40),
    contractVersion: 1,
    criterionVersion: 1,
    dependencies: [],
    revision: null,
    handback: null,
    acceptance: null,
    review: {
      reviewerId: "reviewer-1",
      artifactDigest: "sha256:" + "b".repeat(64),
      reviewId: "review:" + name,
      reviewedCommit: "c".repeat(40),
      criterionVersion: 1,
      dependencies: [],
      previewIndex: index + 1,
      requestedBy: "lead-1",
      requestedAt: timestamp,
      decision: null,
    },
  }));
  const snapshot = {
    ...draftFixture("mission-revision"),
    tasks: [{ taskId: "task-1", currentAttemptId: "attempt:revised", status: "REVIEW" }],
    attempts,
  };
  await using screen = await render(
    <MissionDetails view="Review" snapshot={snapshot} receipt={null} />,
  );
  await screen.getByText(/review:first/).click();
  await screen.rerender(
    <MissionDetails
      view="Review"
      snapshot={{ ...snapshot, attempts: [...attempts].reverse() }}
      receipt={null}
    />,
  );
  await expect.element(screen.getByText(/Attempt.*attempt:first/)).toBeVisible();
  await expect.element(screen.getByText(/Attempt.*attempt:revised/)).not.toBeVisible();
  await screen.rerender(<MissionDetails view="Activity" snapshot={snapshot} receipt={null} />);
  await expect.element(screen.getByText(/attempt:first.*shared-assignment/)).toBeVisible();
  await expect.element(screen.getByText(/attempt:revised.*shared-assignment/)).toBeVisible();
});

describe("Workspace Lead review", () => {
  const missionId = "mission:review";
  const engineerId = "engineer:one";
  const reviewerId = "reviewer:one";
  const taskId = "task:review";
  const attemptId = "attempt:first";
  const reviewId = "review:current";
  const commit = "b".repeat(40);
  const artifactDigest = "sha256:" + "c".repeat(64);
  const target = { projectId, missionId, taskId, attemptId, generation: 2 };
  const proof = { environmentRef: "env:one", evidenceRef: "proof:one", command: "check" };
  const draft = draftFixture(missionId);

  function snapshot(
    stage: "handback" | "pending" | "changes" | "pass" | "stale",
  ): SlpMissionReadback {
    const baseCommit = "a".repeat(40);
    const status =
      stage === "handback" ? "HANDBACK" : stage === "changes" ? "REVISION_REQUIRED" : "REVIEWING";
    const reviewed = {
      reviewId,
      reviewerId,
      artifactDigest,
      reviewedCommit: commit,
      criterionVersion: 1,
    };
    return {
      ...draft,
      mission: {
        ...draft.mission,
        status: "RUNNING",
        version: stage === "pending" ? 9 : 8,
        generation: 2,
      },
      graph: {
        projectId,
        missionId,
        graphVersion: 1,
        requiredTasks: [taskId],
        integrationCriteria: [],
        tasks: [
          {
            projectId,
            missionId,
            taskId,
            contractVersion: 1,
            criterionVersion: 1,
            criteriaIds: ["bytes"],
            dependencies: [],
          },
        ],
        criteria: [{ id: "bytes", expectedBehavior: "Exact bytes", oracleRef: "oracle:one" }],
      },
      tasks: [{ taskId, currentAttemptId: attemptId, status }],
      attempts: [
        {
          taskId,
          attemptId,
          previousAttemptId: null,
          engineerId,
          workspaceRef: "workspace:one",
          assignmentId: "assignment:one",
          graphVersion: 1,
          baseCommit,
          contractVersion: 1,
          criterionVersion: 1,
          dependencies: [],
          revision: null,
          acceptance: null,
          handback: {
            commit,
            artifactDigest,
            evidence: [proof],
            handbackId: "handback:one",
            submittedAt: timestamp,
            artifact: {
              schemaVersion: 1,
              baseCommit,
              commit,
              tree: "d".repeat(40),
              patchDigest: "sha256:" + "e".repeat(64),
            },
          },
          review:
            stage === "handback"
              ? null
              : {
                  ...reviewed,
                  requestedBy: principalId,
                  requestedAt: timestamp,
                  dependencies: [],
                  previewIndex: 1,
                  decision:
                    stage === "pending"
                      ? null
                      : {
                          ...reviewed,
                          decisionId: "decision:one",
                          applied: stage !== "stale",
                          recordedAt: timestamp,
                          checkoutRef: "checkout:one",
                          outputsRef: "outputs:one",
                          verdict: stage === "changes" ? "REQUEST_CHANGES" : "PASS",
                          findings:
                            stage === "changes"
                              ? [
                                  {
                                    findingId: "finding:one",
                                    criterionId: "bytes",
                                    severity: "BLOCKING",
                                    status: "OPEN",
                                    summary: "Handle empty input",
                                    evidenceRef: "proof:one",
                                  },
                                ]
                              : [],
                          criterionEvidence: [
                            {
                              ...proof,
                              criterionId: "bytes",
                              verdict: stage === "changes" ? "FAIL" : "PASS",
                            },
                          ],
                        },
                },
        },
      ],
    };
  }

  async function openParticipant(screen: Screen, actor: string, value: SlpMissionReadback) {
    vi.mocked(readWorkspaceMissionIdentity).mockResolvedValue({
      status: "ok",
      value: { projectId, principalId: actor, isEnrolled: false },
    });
    vi.mocked(readWorkspaceMission).mockResolvedValue({
      status: "ok",
      value: { ...value, graph: null },
    });
    await screen.getByRole("button", { name: "Review", exact: true }).click();
    await selectProject(screen, local);
    await screen.getByText("Open by Mission ID").click();
    await screen.getByRole("textbox", { name: "Mission ID" }).fill(missionId);
    await screen.getByRole("textbox", { name: "Assigned task ID" }).fill(taskId);
    await screen.getByRole("button", { name: "Open assigned task" }).click();
    expect(readWorkspaceMission).toHaveBeenCalledWith(
      local,
      {
        principalId: actor,
        connection: "1:fixture-session",
        target: { projectId, missionId, taskId },
      },
      expect.any(AbortSignal),
    );
  }

  async function fillProof(screen: Screen) {
    await screen.getByRole("textbox", { name: "Evidence reference" }).fill(proof.evidenceRef);
    await screen.getByRole("textbox", { name: "Environment reference" }).fill(proof.environmentRef);
    await screen.getByRole("textbox", { name: "Executed command" }).fill(proof.command);
  }

  it("D03 submits a scoped Engineer handback and retries the same operation", async () => {
    const source = snapshot("handback");
    const assigned = {
      ...source,
      tasks: [{ taskId, currentAttemptId: attemptId, status: "ASSIGNED" }],
      attempts: [{ ...source.attempts[0]!, handback: null, review: null }],
    };
    await using screen = await render(<WorkspaceOverviewPage />);
    await openParticipant(screen, engineerId, assigned);
    await screen.getByRole("textbox", { name: "Committed worktree HEAD" }).fill(commit);
    await fillProof(screen);
    await screen.getByRole("button", { name: "Check handback" }).click();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "unavailable" })
      .mockResolvedValueOnce({
        status: "ok",
        value: {
          schemaVersion: 1,
          projectId,
          missionId,
          generation: 2,
          version: 9,
          action: "slp.task.handback",
          operationId: "handback:one",
          eventSequence: 9,
          intentIds: [],
        },
      });
    await screen.getByRole("button", { name: "Confirm handback" }).click();
    vi.mocked(readWorkspaceMission).mockResolvedValue({
      status: "ok",
      value: { ...source, graph: null },
    });
    await screen.getByRole("button", { name: "Retry submission" }).click();
    await expect.element(screen.getByText("Submitted commit", { exact: false })).toBeVisible();
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls).toHaveLength(2);
    expect(calls[0]![1]).toEqual(calls[1]![1]);
    expect(calls[0]![1]).toMatchObject({
      principalId: engineerId,
      command: {
        action: "slp.task.handback",
        target,
        expectedVersion: 8,
        payload: { commit, evidence: [proof] },
      },
    });
    expect(readWorkspaceMission).toHaveBeenCalledTimes(2);
  });

  it("D03 binds independent reviewer findings to the exact submitted commit", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    await openParticipant(screen, reviewerId, snapshot("pending"));
    await screen.getByRole("textbox", { name: "Review checkout reference" }).fill("checkout:one");
    await screen.getByRole("textbox", { name: "Review outputs reference" }).fill("outputs:one");
    await screen.getByRole("textbox", { name: "Criterion ID" }).fill("bytes");
    await fillProof(screen);
    await screen
      .getByRole("textbox", { name: "Finding for failed criteria" })
      .fill("Handle empty input");
    const check = screen.getByRole("button", { name: "Check review" });
    await check.click();
    await expect.element(screen.getByText(/Use independent checkout/)).toBeVisible();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    await act(() => {
      const result = screen
        .getByRole("combobox", { name: "Criterion result" })
        .element() as HTMLSelectElement;
      result.value = "FAIL";
      result.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await check.click();
    vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "denied" });
    await screen.getByRole("button", { name: "Confirm review" }).click();
    await expect.element(screen.getByText(/server refused this submission/)).toBeVisible();
    expect(vi.mocked(commitWorkspaceMission).mock.calls[0]![1]).toMatchObject({
      principalId: reviewerId,
      command: {
        action: "slp.review.record",
        target,
        expectedVersion: 9,
        payload: {
          reviewId,
          artifactDigest,
          reviewedCommit: commit,
          criterionVersion: 1,
          verdict: "REQUEST_CHANGES",
          checkoutRef: "checkout:one",
          outputsRef: "outputs:one",
          criterionEvidence: [{ ...proof, criterionId: "bytes", verdict: "FAIL" }],
          findings: [
            {
              criterionId: "bytes",
              evidenceRef: proof.evidenceRef,
              status: "OPEN",
              severity: "BLOCKING",
              summary: "Handle empty input",
            },
          ],
        },
      },
    });
  });

  it("D03 hides participant commands for unrelated and superseded attempts", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    const current = snapshot("pending");
    await openParticipant(screen, "unrelated:actor", current);
    await expect.element(screen.getByText(/No current assignment or review/)).toBeVisible();
    vi.mocked(readWorkspaceMission).mockResolvedValue({
      status: "ok",
      value: {
        ...current,
        graph: null,
        tasks: [{ taskId, currentAttemptId: "attempt:new", status: "REVIEWING" }],
        attempts: [
          {
            ...current.attempts[0]!,
            review: { ...current.attempts[0]!.review!, reviewerId: "unrelated:actor" },
          },
        ],
      },
    });
    await screen.getByRole("button", { name: "Open assigned task" }).click();
    await expect.element(screen.getByText(/No current assignment or review/)).toBeVisible();
    await expect
      .element(screen.getByRole("button", { name: "Check review" }))
      .not.toBeInTheDocument();
    await expect
      .element(screen.getByRole("button", { name: "Check handback" }))
      .not.toBeInTheDocument();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
  });

  async function openReview(screen: Screen, value: SlpMissionReadback) {
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value });
    await screen.getByRole("button", { name: "Review", exact: true }).click();
    await selectProject(screen, local);
    await screen.getByText("Open by Mission ID").click();
    await screen.getByRole("textbox", { name: "Mission ID" }).fill(missionId);
    await screen.getByRole("button", { name: "Open Mission" }).click();
    await screen.getByText(/(handback:one|review:current).*task:review/).click();
  }

  it("D03 requests independent review and retries the exact handback after a lost reply", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    await openReview(screen, snapshot("handback"));
    const field = screen.getByRole("textbox", { name: "Reviewer principal ID" });
    const request = screen.getByRole("button", { name: "Request review" });
    for (const id of [engineerId, principalId]) {
      await field.fill(id);
      await expect.element(request).toBeDisabled();
    }
    await field.fill(reviewerId);
    await request.click();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "unavailable" })
      .mockResolvedValueOnce({
        status: "ok",
        value: {
          schemaVersion: 1,
          projectId,
          missionId,
          generation: 2,
          version: 9,
          action: "slp.review.request",
          operationId: reviewId,
          eventSequence: 9,
          intentIds: [],
        },
      });
    await screen.getByRole("button", { name: "Confirm review request" }).click();
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: snapshot("pending") });
    await screen.getByRole("button", { name: "Retry review action" }).click();
    await expect.element(screen.getByText(/review:current.*REVIEWING/)).toBeVisible();
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls).toHaveLength(2);
    expect(calls[0]?.[0]).toBe(local);
    expect(calls[0]?.[1]).toMatchObject({
      principalId,
      connection: "1:fixture-session",
      command: {
        action: "slp.review.request",
        expectedVersion: 8,
        target,
        payload: { reviewerId, artifactDigest },
        operationKey: expect.any(String),
      },
    });
    expect(calls[1]?.[1]).toEqual(calls[0]?.[1]);
    expect(readWorkspaceMission).toHaveBeenCalledTimes(2);
  });

  it("D03 routes a revision to the current Engineer and keeps prior reviews read-only", async () => {
    const current = snapshot("changes");
    const old = snapshot("pass").attempts[0]!;
    await using screen = await render(<WorkspaceOverviewPage />);
    await openReview(screen, {
      ...current,
      attempts: [
        { ...old, attemptId: "attempt:old", review: { ...old.review!, reviewId: "review:old" } },
        ...current.attempts,
      ],
    });
    await screen.getByText(/review:old.*Previous attempt/).click();
    await expect
      .element(screen.getByRole("checkbox", { name: /Queue one AI turn/ }))
      .not.toBeChecked();
    await expect.element(screen.getByText(/Handle empty input/)).toBeVisible();
    await expect
      .element(screen.getByRole("button", { name: "Accept handback" }))
      .not.toBeInTheDocument();
    await screen.getByRole("textbox", { name: "Revision reason" }).fill("Fix finding:one");
    await screen.getByRole("button", { name: "Route revision" }).click();
    await expect.element(screen.getByText(/Return to Engineer.*engineer:one/)).toBeVisible();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "rejected" });
    await screen.getByRole("button", { name: "Confirm revision" }).click();
    await expect.element(screen.getByText(/server rejected this review action/)).toBeVisible();
    const command = vi.mocked(commitWorkspaceMission).mock.calls[0]?.[1].command;
    expect(command).toMatchObject({
      action: "slp.task.revise",
      expectedVersion: 8,
      target,
      payload: { reason: "Fix finding:one", artifactDigest, newAttemptId: expect.any(String) },
    });
    if (command?.action === "slp.task.revise") {
      expect(command.payload.newAttemptId).not.toBe(attemptId);
      expect(command.payload).not.toHaveProperty("resumeThread");
    }
  });

  function revisionReceipt(intentIds: string[]): SlpOperationReceipt {
    return {
      schemaVersion: 1,
      action: "slp.task.revise",
      projectId,
      missionId,
      generation: 2,
      version: 9,
      operationId: "revision:one",
      eventSequence: 9,
      intentIds,
    };
  }

  async function prepareRevision(screen: Screen, resume: boolean) {
    await openReview(screen, snapshot("changes"));
    const option = screen.getByRole("checkbox", { name: /Queue one AI turn/ });
    await expect.element(option).not.toBeChecked();
    if (resume) await option.click();
    await screen.getByRole("textbox", { name: "Revision reason" }).fill("Fix finding:one");
    await screen.getByRole("button", { name: "Route revision" }).click();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    return screen.getByRole("button", {
      name: resume ? "Confirm revision and queue AI turn" : "Confirm revision",
      exact: true,
    });
  }

  it("D03 confirms one same-thread turn and retries the exact revision after a lost reply", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    const confirm = await prepareRevision(screen, true);
    await expect
      .element(screen.getByText(/Assignment.*assignment:one.*workspace:one/))
      .toBeVisible();
    await expect.element(screen.getByText(/Resume from reviewed commit.*b{40}/)).toBeVisible();
    await expect
      .element(screen.getByText(/Task.*task:review.*Attempt.*attempt:first/))
      .toBeVisible();
    await expect.element(screen.getByText(/same Engineer thread.*consume quota/)).toBeVisible();
    await expect.element(screen.getByText("Fix finding:one")).toBeVisible();
    const summary = screen.getByText(/Return to Engineer.*engineer:one.*New attempt/);
    await expect.element(summary).toBeVisible();
    const confirmed = summary.element().textContent;
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "unavailable" })
      .mockResolvedValueOnce({ status: "ok", value: revisionReceipt(["intent:one"]) });
    await confirm.click();
    await screen.getByRole("button", { name: "Retry review action" }).click();
    await vi.waitFor(() => expect(readWorkspaceMission).toHaveBeenCalledTimes(2));
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls).toHaveLength(2);
    const command = calls[0]![1].command;
    expect(command).toMatchObject({
      action: "slp.task.revise",
      target,
      expectedVersion: 8,
      payload: {
        newAttemptId: expect.any(String),
        artifactDigest,
        reason: "Fix finding:one",
        resumeThread: true,
      },
    });
    if (command.action === "slp.task.revise") {
      expect(confirmed).toContain(command.payload.newAttemptId);
    }
    expect(calls[1]![1]).toEqual(calls[0]![1]);
  });

  it("D03 keeps a mismatched intent count unconfirmed and never downgrades a rejected turn", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    const confirm = await prepareRevision(screen, true);
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "ok", value: revisionReceipt([]) })
      .mockResolvedValueOnce({ status: "ok", value: revisionReceipt(["intent:a", "intent:b"]) })
      .mockResolvedValueOnce({ status: "rejected" });
    await confirm.click();
    const retry = screen.getByRole("button", { name: "Retry review action" });
    await retry.click();
    await retry.click();
    await expect.element(screen.getByText(/server rejected this review action/)).toBeVisible();
    await expect.element(retry).not.toBeInTheDocument();
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls).toHaveLength(3);
    for (const call of calls) {
      expect(call[1].command.payload).toMatchObject({ resumeThread: true });
      expect(call[1]).toEqual(calls[0]![1]);
    }
    expect(readWorkspaceMission).toHaveBeenCalledTimes(1);
  });

  it("D03 requires zero intents for a record-only revision", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    const confirm = await prepareRevision(screen, false);
    await expect.element(screen.getByText(/without queuing an AI turn/)).toBeVisible();
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "ok", value: revisionReceipt(["intent:unexpected"]) })
      .mockResolvedValueOnce({ status: "ok", value: revisionReceipt([]) });
    await confirm.click();
    await screen.getByRole("button", { name: "Retry review action" }).click();
    await vi.waitFor(() => expect(readWorkspaceMission).toHaveBeenCalledTimes(2));
    expect(vi.mocked(commitWorkspaceMission).mock.calls).toHaveLength(2);
  });

  it("D03 hides continuation for unapplied changes and an older applied review", async () => {
    const current = snapshot("changes");
    const attempt = current.attempts[0]!;
    const review = attempt.review!;
    await using screen = await render(<WorkspaceOverviewPage />);
    await openReview(screen, {
      ...current,
      attempts: [
        {
          ...attempt,
          attemptId: "attempt:old",
          review: {
            ...review,
            reviewId: "review:old",
            decision: { ...review.decision!, reviewId: "review:old" },
          },
        },
        { ...attempt, review: { ...review, decision: { ...review.decision!, applied: false } } },
      ],
    });
    await screen.getByText(/review:old.*Previous attempt/).click();
    await expect.element(screen.getByRole("textbox", { name: "Revision reason" })).toBeVisible();
    await expect
      .element(screen.getByRole("checkbox", { name: /Queue one AI turn/ }))
      .not.toBeInTheDocument();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
  });

  it("D03 keeps record-only routing when attempt dependencies differ from the review", async () => {
    const current = snapshot("changes");
    const attempt = current.attempts[0]!;
    await using screen = await render(<WorkspaceOverviewPage />);
    await openReview(screen, {
      ...current,
      attempts: [
        {
          ...attempt,
          dependencies: [
            {
              taskId: "task:removed",
              attemptId: "attempt:removed",
              contractVersion: 1,
              criterionVersion: 1,
              acceptedCommit: commit,
              artifactDigest,
            },
          ],
        },
      ],
    });
    await expect
      .element(screen.getByRole("checkbox", { name: /Queue one AI turn/ }))
      .not.toBeInTheDocument();
    await screen.getByRole("textbox", { name: "Revision reason" }).fill("Refresh dependencies");
    await screen.getByRole("button", { name: "Route revision" }).click();
    await expect.element(screen.getByText(/without queuing an AI turn/)).toBeVisible();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
  });

  it("D03 accepts only a matching applied PASS and invalidates confirmation on reconnect", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    await openReview(screen, snapshot("stale"));
    const accept = screen.getByRole("button", { name: "Accept handback" });
    const confirm = screen.getByRole("button", { name: "Confirm acceptance" });
    await expect.element(screen.getByText(/PASS.*Not applied/)).toBeVisible();
    await expect.element(accept).not.toBeInTheDocument();
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: snapshot("pass") });
    await screen.getByRole("button", { name: "Refresh Mission" }).click();
    await accept.click();
    await expect.element(confirm).toBeVisible();
    await act(() => accessState.set(access(null)));
    await expect.element(confirm).not.toBeInTheDocument();
    await act(() => accessState.set(access("2:reconnected")));
    await screen.getByText(/review:current.*REVIEWING/).click();
    await expect.element(confirm).not.toBeInTheDocument();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    await accept.click();
    vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "denied" });
    await confirm.click();
    await expect.element(screen.getByText(/server denied this review action/)).toBeVisible();
    expect(vi.mocked(commitWorkspaceMission).mock.calls[0]?.[1]).toMatchObject({
      connection: "2:reconnected",
      principalId,
      command: {
        action: "slp.task.accept",
        expectedVersion: 8,
        target,
        payload: { reviewId, artifactDigest },
      },
    });
  });
});

describe("Workspace task planning", () => {
  const missionId = "mission:plan";
  const engineerId = "slp:principal:" + "a".repeat(64);
  const graph: SlpMissionGraph = {
    projectId,
    missionId,
    graphVersion: 1,
    tasks: ["one", "two"].map((id) => ({
      projectId,
      missionId,
      taskId: "task:" + id,
      contractVersion: 1,
      criterionVersion: 1,
      criteriaIds: ["criterion:bytes"],
      dependencies: [],
    })),
    requiredTasks: ["task:one", "task:two"],
    criteria: [
      { id: "criterion:bytes", expectedBehavior: "Exact fixture bytes", oracleRef: "oracle:bytes" },
    ],
    integrationCriteria: [],
  };
  const draft = draftFixture(missionId);
  const planned = { ...draft, graph, mission: { ...draft.mission, version: 2 } };
  const prepared = {
    state: "PREPARED",
    workspaceRef: "workspace:one",
    operationKey: "prepared-key",
  } as const;
  const receipt: SlpOperationReceipt = {
    schemaVersion: 1,
    operationId: "operation:graph",
    projectId,
    missionId,
    version: 2,
    generation: 0,
    eventSequence: 2,
    intentIds: [],
    action: "slp.graph.update",
  };

  async function openPlan(screen: Screen, snapshot: SlpMissionReadback) {
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: snapshot });
    await screen.getByRole("button", { name: "Tasks", exact: true }).click();
    await selectProject(screen, local);
    await screen.getByText("Open by Mission ID").click();
    await screen.getByRole("textbox", { name: "Mission ID" }).fill(missionId);
    await screen.getByRole("button", { name: "Open Mission" }).click();
  }

  it("D02 shows blocked prerequisites and prepares only independent tasks", async () => {
    const child = {
      ...graph.tasks[0]!,
      taskId: "after-both",
      dependencies: graph.tasks.map(({ taskId, contractVersion }) => ({ taskId, contractVersion })),
    };
    await using screen = await render(<WorkspaceOverviewPage />);
    await openPlan(screen, {
      ...planned,
      graph: {
        ...graph,
        tasks: [child, ...graph.tasks],
        requiredTasks: [...graph.requiredTasks, child.taskId],
      },
    });
    await expect.element(screen.getByText(/after-both.*Blocked/)).toBeVisible();
    await expect
      .element(screen.getByText(/Waiting for current acceptance of task:one, task:two/))
      .toBeVisible();
    const picker = screen.getByRole("combobox", { name: "Task to assign" });
    await expect.element(picker).toHaveValue("task:one");
    expect(
      [...(picker.element() as HTMLSelectElement).options].map((option) => option.value),
    ).toEqual(["task:one", "task:two"]);
    vi.mocked(prepareWorkspaceAssignment).mockResolvedValue({ status: "rejected" });
    await screen.getByRole("textbox", { name: "Engineer principal ID" }).fill(engineerId);
    await screen.getByRole("button", { name: "Prepare assignment" }).click();
    await expect.element(screen.getByText(/server rejected this request/)).toBeVisible();
    await expect
      .element(screen.getByRole("button", { name: "Resume preparation" }))
      .not.toBeInTheDocument();
    expect(vi.mocked(prepareWorkspaceAssignment).mock.calls[0]?.[1].command.target.taskId).toBe(
      "task:one",
    );
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
  });

  it("D02 requires current acceptance and matching transitive pins before assignment", async () => {
    const [root, middle] = [graph.tasks[0]!, graph.tasks[1]!];
    const pin = (taskId: string) => ({
      taskId,
      attemptId: "attempt:" + taskId,
      contractVersion: 1,
      criterionVersion: 1,
      acceptedCommit: "a".repeat(40),
      artifactDigest: "sha256:" + "b".repeat(64),
    });
    const leaf = {
      ...middle,
      taskId: "leaf",
      dependencies: [{ taskId: middle.taskId, contractVersion: 1 }],
    };
    const snapshot = (version: number): SlpMissionReadback => ({
      ...planned,
      mission: { ...planned.mission, status: "RUNNING", version },
      graph: {
        ...graph,
        tasks: [
          leaf,
          { ...middle, dependencies: [{ taskId: root.taskId, contractVersion: 1 }] },
          root,
        ],
        requiredTasks: [leaf.taskId],
      },
      tasks: [root, middle].map(({ taskId }) => ({
        taskId,
        status: "ACCEPTED",
        currentAttemptId: pin(taskId).attemptId,
      })),
      attempts: [root, middle].map(({ taskId }) => {
        const dependencies =
          taskId === root.taskId
            ? []
            : [
                {
                  ...pin(root.taskId),
                  ...(version === 4 ? { artifactDigest: "sha256:" + "c".repeat(64) } : {}),
                },
              ];
        return {
          taskId,
          attemptId: pin(taskId).attemptId,
          contractVersion: 1,
          criterionVersion: 1,
          previousAttemptId: null,
          engineerId,
          assignmentId: "assign:" + taskId,
          workspaceRef: "workspace:" + taskId,
          graphVersion: 1,
          baseCommit: "a".repeat(40),
          dependencies,
          revision: null,
          handback: null,
          review: null,
          acceptance:
            version === 2 && taskId === root.taskId
              ? null
              : {
                  ...pin(taskId),
                  projectId,
                  missionId,
                  leadId: principalId,
                  acceptedAt: timestamp,
                  acceptanceId: "accept:" + taskId,
                  reviewId: "review:" + taskId,
                  dependencies,
                  ...(version === 3 && taskId === middle.taskId ? { attemptId: "superseded" } : {}),
                },
        };
      }),
    });
    await using screen = await render(<WorkspaceOverviewPage />);
    await openPlan(screen, snapshot(2));
    const prepare = screen.getByRole("button", { name: "Prepare assignment" });
    for (const version of [2, 3, 4]) {
      await expect
        .element(screen.getByText(new RegExp("Version " + version + " · Generation")))
        .toBeVisible();
      await expect.element(screen.getByText(/leaf.*Blocked/)).toBeVisible();
      await expect.element(prepare).not.toBeInTheDocument();
      await expect
        .element(screen.getByRole("button", { name: "Create task graph" }))
        .not.toBeInTheDocument();
      vi.mocked(readWorkspaceMission).mockResolvedValue({
        status: "ok",
        value: snapshot(version + 1),
      });
      await screen.getByRole("button", { name: "Refresh Mission" }).click();
    }
    await expect.element(screen.getByText(/leaf.*Unassigned/)).toBeVisible();
    await expect.element(prepare).toBeVisible();
    expect(prepareWorkspaceAssignment).not.toHaveBeenCalled();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
  });

  it("D02 creates two independent required tasks and reads the graph before any attempt", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    await openPlan(screen, draft);
    for (const [index, taskId] of graph.requiredTasks.entries()) {
      const row = screen.getByRole("group", { name: "Task " + (index + 1) });
      await row.getByRole("textbox", { name: "Task ID", exact: true }).fill(taskId);
      await row.getByRole("textbox", { name: "Criterion ID" }).fill("criterion:bytes");
      await row.getByRole("textbox", { name: "Expected behavior" }).fill("Exact fixture bytes");
      await row.getByRole("textbox", { name: "Oracle reference" }).fill("oracle:bytes");
    }
    const dependencies = screen.getByRole("textbox", { name: /Earlier task IDs/ });
    await dependencies.fill("task:two");
    const create = screen.getByRole("button", { name: "Create task graph" });
    await create.click();
    await expect.element(screen.getByText(/only earlier tasks/)).toBeVisible();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    await dependencies.fill("");
    vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "ok", value: receipt });
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: planned });
    await create.click();
    await expect.element(screen.getByText(/task:two.*Unassigned/)).toBeVisible();
    expect(vi.mocked(commitWorkspaceMission).mock.calls[0]?.[1].command).toMatchObject({
      action: "slp.graph.update",
      expectedVersion: 1,
      target: { projectId, missionId, generation: 0, taskId: null, attemptId: null },
      payload: graph,
    });
    expect(readWorkspaceMission).toHaveBeenCalledTimes(2);
    expect(prepareWorkspaceAssignment).not.toHaveBeenCalled();
  });

  it("D02 hides graph writes without enrollment and discards late preparation on scope change", async () => {
    vi.mocked(readWorkspaceMissionIdentity).mockResolvedValueOnce({
      status: "ok",
      value: { projectId, principalId, isEnrolled: false },
    });
    await using screen = await render(<WorkspaceOverviewPage />);
    await openPlan(screen, draft);
    await expect.element(screen.getByText("No tasks in this Mission.")).toBeVisible();
    await expect
      .element(screen.getByRole("button", { name: "Create task graph" }))
      .not.toBeInTheDocument();
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: planned });
    await act(() => accessState.set(access("2:fixture-session")));
    const { promise, resolve } =
      Promise.withResolvers<Awaited<ReturnType<typeof prepareWorkspaceAssignment>>>();
    vi.mocked(prepareWorkspaceAssignment).mockReturnValue(promise);
    await screen.getByRole("textbox", { name: "Engineer principal ID" }).fill(engineerId);
    await screen.getByRole("button", { name: "Prepare assignment" }).click();
    await screen.getByRole("textbox", { name: "Mission ID" }).fill("mission:other");
    expect(vi.mocked(prepareWorkspaceAssignment).mock.calls[0]?.[2].aborted).toBe(true);
    await act(() => resolve({ status: "ok", value: prepared }));
    await expect
      .element(screen.getByRole("button", { name: "Confirm assignment" }))
      .not.toBeInTheDocument();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
  });

  it("D02 preserves preparation on capacity retry and reports denied and rejected writes", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    await openPlan(screen, planned);
    vi.mocked(prepareWorkspaceAssignment)
      .mockResolvedValueOnce({
        status: "ok",
        value: { state: "RETRYABLE", reason: "ACCOUNT_UNAVAILABLE" },
      })
      .mockResolvedValueOnce({ status: "denied" })
      .mockResolvedValue({ status: "ok", value: prepared });
    await screen.getByRole("textbox", { name: "Engineer principal ID" }).fill(engineerId);
    const prepare = screen.getByRole("button", { name: "Prepare assignment" });
    await prepare.click();
    await expect.element(screen.getByText(/account is unavailable/)).toBeVisible();
    await screen.getByRole("button", { name: "Retry preparation" }).click();
    await expect.element(screen.getByText(/server denied this request/)).toBeVisible();
    const calls = vi.mocked(prepareWorkspaceAssignment).mock.calls;
    expect(calls[1]?.[1]).toEqual(calls[0]?.[1]);
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    await prepare.click();
    const dismiss = screen.getByRole("button", { name: "Dismiss preparation" });
    await dismiss.click();
    const resume = screen.getByRole("button", { name: "Resume preparation" });
    vi.mocked(prepareWorkspaceAssignment).mockResolvedValueOnce({
      status: "ok",
      value: { state: "RETRYABLE", reason: "OUTCOME_UNCERTAIN" },
    });
    await resume.click();
    await expect.element(screen.getByText(/Workspace preparation is unconfirmed/)).toBeVisible();
    await dismiss.click();
    await resume.click();
    await expect.element(screen.getByText(/Workspace reference.*workspace:one/)).toBeVisible();
    expect(calls[3]?.[1]).toEqual(calls[2]?.[1]);
    expect(calls[4]?.[1]).toEqual(calls[2]?.[1]);
    vi.mocked(readWorkspaceMission).mockResolvedValue({
      status: "ok",
      value: { ...planned, mission: { ...planned.mission, version: 3 } },
    });
    await screen.getByRole("button", { name: "Refresh Mission" }).click();
    await expect.element(resume).toBeVisible();
    const confirm = screen.getByRole("button", { name: "Confirm assignment" });
    await expect.element(confirm).not.toBeInTheDocument();
    vi.mocked(prepareWorkspaceAssignment).mockResolvedValueOnce({
      status: "ok",
      value: { ...prepared, workspaceRef: "workspace:renewed" },
    });
    await resume.click();
    expect(calls[5]?.[1].command).toEqual({ ...calls[2]?.[1].command, expectedVersion: 3 });
    await expect.element(screen.getByText(/Workspace reference.*workspace:renewed/)).toBeVisible();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "rejected" });
    await confirm.click();
    expect(vi.mocked(commitWorkspaceMission).mock.calls[0]?.[1].command).toMatchObject({
      expectedVersion: 3,
      payload: { workspaceRef: "workspace:renewed" },
    });
    await expect.element(screen.getByText(/server rejected this request/)).toBeVisible();
    expect(readWorkspaceMission).toHaveBeenCalledTimes(2);
    await screen.getByRole("checkbox", { name: /previous reservation expired/ }).click();
    await prepare.click();
    expect(calls[6]?.[1].command.assignmentId).not.toBe(calls[5]?.[1].command.assignmentId);
    expect(calls[6]?.[1].command.target.attemptId).not.toBe(calls[5]?.[1].command.target.attemptId);
    expect(commitWorkspaceMission).toHaveBeenCalledTimes(1);
  });

  it("D02 confirms the prepared workspace and retries the exact assignment after a lost reply", async () => {
    await using screen = await render(<WorkspaceOverviewPage />);
    await openPlan(screen, planned);
    vi.mocked(prepareWorkspaceAssignment).mockResolvedValue({ status: "ok", value: prepared });
    await screen.getByRole("textbox", { name: "Engineer principal ID" }).fill(engineerId);
    await screen.getByRole("button", { name: "Prepare assignment" }).click();
    await expect.element(screen.getByText(/Workspace reference.*workspace:one/)).toBeVisible();
    const [environmentId, request] = vi.mocked(prepareWorkspaceAssignment).mock.calls[0]!;
    expect(environmentId).toBe(local);
    expect(request).toMatchObject({
      principalId,
      connection: "1:fixture-session",
      command: {
        engineerId,
        expectedVersion: 2,
        target: { projectId, missionId, generation: 0, taskId: "task:one" },
      },
    });
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    const { target, assignmentId } = request.command;
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "unavailable" })
      .mockResolvedValue({
        status: "ok",
        value: { ...receipt, action: "slp.task.assign", version: 3 },
      });
    await screen.getByRole("button", { name: "Confirm assignment" }).click();
    const retry = screen.getByRole("button", { name: "Retry assignment" });
    await expect.element(retry).toBeVisible();
    await act(() => accessState.set(access(null)));
    await expect.element(retry).not.toBeInTheDocument();
    await act(() => accessState.set(access("2:fixture-session")));
    await expect.element(retry).toBeVisible();
    const { taskId, attemptId } = target;
    vi.mocked(readWorkspaceMission).mockResolvedValue({
      status: "ok",
      value: {
        ...planned,
        mission: { ...planned.mission, version: 3, status: "RUNNING" },
        tasks: [{ taskId, currentAttemptId: attemptId, status: "ASSIGNED" }],
        attempts: [
          {
            taskId,
            attemptId,
            assignmentId,
            engineerId,
            workspaceRef: prepared.workspaceRef,
            previousAttemptId: null,
            graphVersion: 1,
            contractVersion: 1,
            criterionVersion: 1,
            baseCommit: "a".repeat(40),
            dependencies: [],
            revision: null,
            handback: null,
            review: null,
            acceptance: null,
          },
        ],
      },
    });
    await retry.click();
    await expect.element(screen.getByText(/task:one.*ASSIGNED/)).toBeVisible();
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls[0]?.[1].command).toMatchObject({
      action: "slp.task.assign",
      operationKey: prepared.operationKey,
      expectedVersion: 2,
      target,
      payload: { assignmentId, engineerId, workspaceRef: prepared.workspaceRef },
    });
    expect(calls[1]?.[1]).toEqual({ ...calls[0]?.[1], connection: "2:fixture-session" });
    expect(prepareWorkspaceAssignment).toHaveBeenCalledTimes(1);
    expect(vi.mocked(readWorkspaceMission).mock.calls.at(-1)?.[1].target).toEqual({
      projectId,
      missionId,
      taskId: null,
    });
  });
});

describe("Workspace Engineer Stop", () => {
  const missionId = "mission:stop";
  const receipt: SlpOperationReceipt = {
    schemaVersion: 1,
    action: "slp.task.stop",
    operationId: "operation:stop",
    projectId,
    missionId,
    version: 9,
    generation: 2,
    eventSequence: 12,
    intentIds: ["interrupt:one"],
  };

  function snapshot(stopped = false): SlpMissionReadback {
    const draft = draftFixture(missionId);
    return {
      ...draft,
      mission: { ...draft.mission, version: stopped ? 9 : 8, generation: 2, status: "RUNNING" },
      tasks: [
        {
          taskId: "task:one",
          currentAttemptId: "attempt:one",
          status: stopped ? "STOPPED" : "ASSIGNED",
        },
        { taskId: "task:two", currentAttemptId: "attempt:two", status: "IN_PROGRESS" },
      ],
      attempts: ["old", "one", "two"].map((id) => ({
        taskId: id === "two" ? "task:two" : "task:one",
        attemptId: "attempt:" + id,
        previousAttemptId: id === "one" ? "attempt:old" : null,
        assignmentId: "assignment:" + id,
        engineerId: "engineer:" + id,
        workspaceRef: "workspace:" + id,
        graphVersion: 1,
        contractVersion: 1,
        criterionVersion: 1,
        baseCommit: "a".repeat(40),
        dependencies: [],
        revision: null,
        handback: null,
        review: null,
        acceptance: null,
      })),
    };
  }

  async function openTasks(screen: Screen) {
    await screen.getByRole("button", { name: "Tasks", exact: true }).click();
    await selectProject(screen, local);
    await screen.getByText("Open by Mission ID").click();
    await screen.getByRole("textbox", { name: "Mission ID" }).fill(missionId);
    await screen.getByRole("button", { name: "Open Mission" }).click();
    await screen.getByText(/task:one.*ASSIGNED/).click();
  }

  it("D02 hides Stop without enrollment or operate access and reports a server denial", async () => {
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: snapshot() });
    vi.mocked(readWorkspaceMissionIdentity).mockResolvedValueOnce({
      status: "ok",
      value: { projectId, principalId, isEnrolled: false },
    });
    vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "denied" });
    await using screen = await render(<WorkspaceOverviewPage />);
    await openTasks(screen);
    const stop = screen.getByRole("button", { name: "Stop Engineer" });
    await expect.element(stop).not.toBeInTheDocument();
    await act(() => accessState.set({ ...access("2:read"), canCreate: false }));
    await screen.getByText(/task:one.*ASSIGNED/).click();
    await expect.element(stop).not.toBeInTheDocument();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    await act(() => accessState.set(access("3:write")));
    await screen.getByText(/task:one.*ASSIGNED/).click();
    await stop.click();
    await screen.getByRole("button", { name: "Confirm Stop" }).click();
    await expect.element(screen.getByText(/server denied this Stop request/)).toBeVisible();
    expect(commitWorkspaceMission).toHaveBeenCalledOnce();
    expect(readWorkspaceMission).toHaveBeenCalledTimes(3);

    const valid = snapshot();
    const task = valid.tasks[0]!;
    const attempt = valid.attempts[1]!;
    const graph = {
      projectId,
      missionId,
      graphVersion: 1,
      tasks: valid.tasks.map(({ taskId }) => ({
        projectId,
        missionId,
        taskId,
        contractVersion: 1,
        criterionVersion: 1,
        criteriaIds: [],
        dependencies: [],
      })),
      requiredTasks: [],
      criteria: [],
      integrationCriteria: [],
    };
    const invalid: Partial<SlpMissionReadback>[] = [
      { tasks: [...valid.tasks, { ...task, currentAttemptId: "attempt:old" }] },
      { attempts: [...valid.attempts, { ...attempt, engineerId: "engineer:other" }] },
      { graph: { ...graph, projectId: otherProjectId } },
      {
        graph: {
          ...graph,
          tasks: [{ ...graph.tasks[0]!, missionId: "mission:other" }, graph.tasks[1]!],
        },
      },
      { graph: { ...graph, tasks: [...graph.tasks, graph.tasks[0]!] } },
      {
        completion: {
          graphVersion: 1,
          outputManifestDigest: "sha256:" + "a".repeat(64),
          integrationEvidence: [],
          requiredTasks: [],
          acceptanceId: "acceptance:done",
          leadId: principalId,
          acceptedAt: timestamp,
        },
      },
      {
        attempts: [
          {
            ...attempt,
            review: {
              reviewerId: "reviewer:one",
              artifactDigest: "sha256:" + "b".repeat(64),
              reviewId: "review:one",
              reviewedCommit: "c".repeat(40),
              criterionVersion: 1,
              dependencies: [],
              previewIndex: 1,
              requestedBy: principalId,
              requestedAt: timestamp,
              decision: null,
            },
          },
        ],
      },
    ];
    for (const patch of invalid) {
      vi.mocked(readWorkspaceMission).mockResolvedValueOnce({
        status: "ok",
        value: { ...valid, ...patch },
      });
      await screen.getByRole("button", { name: "Refresh Mission" }).click();
      await expect.element(screen.getByText(/task assignments are inconsistent/)).toBeVisible();
      await expect.element(stop).not.toBeInTheDocument();
    }
    expect(commitWorkspaceMission).toHaveBeenCalledOnce();
    expect(readWorkspaceMission).toHaveBeenCalledTimes(3 + invalid.length);
  });

  it("D02 confirms only the current Engineer and refreshes Tasks after the Stop receipt", async () => {
    vi.mocked(readWorkspaceMission)
      .mockResolvedValueOnce({ status: "ok", value: snapshot() })
      .mockResolvedValueOnce({
        status: "ok",
        value: { ...snapshot(), mission: snapshot(true).mission },
      })
      .mockResolvedValue({ status: "ok", value: snapshot(true) });
    vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "ok", value: receipt });
    await using screen = await render(<WorkspaceOverviewPage />);
    await openTasks(screen);
    const stop = screen.getByRole("button", { name: "Stop Engineer" });
    await stop.click();
    await expect
      .element(screen.getByText(/Stop Engineer engineer:one on task task:one, attempt attempt:one/))
      .toBeVisible();
    await screen.getByRole("button", { name: "Cancel", exact: true }).click();
    expect(commitWorkspaceMission).not.toHaveBeenCalled();
    await stop.click();
    await screen.getByRole("button", { name: "Confirm Stop" }).click();
    await expect.element(screen.getByText(/snapshot does not confirm this Stop/)).toBeVisible();
    await expect.element(screen.getByText("operation:stop")).not.toBeInTheDocument();
    await screen.getByText(/task:one.*ASSIGNED/).click();
    await expect.element(stop).not.toBeInTheDocument();
    await screen.getByRole("button", { name: "Refresh Mission" }).click();
    await expect.element(screen.getByText("operation:stop")).toBeVisible();
    await expect
      .element(screen.getByText(/Process termination has not been verified/))
      .toBeVisible();
    await expect.element(screen.getByText(/task:one.*STOPPED/)).toBeVisible();
    await expect.element(screen.getByText(/task:two.*IN_PROGRESS/)).toBeVisible();
    expect(commitWorkspaceMission).toHaveBeenCalledExactlyOnceWith(
      local,
      {
        connection: "1:fixture-session",
        principalId,
        command: {
          schemaVersion: 1,
          action: "slp.task.stop",
          commandId: expect.any(String),
          correlationId: expect.any(String),
          operationKey: expect.any(String),
          expectedVersion: 8,
          target: {
            projectId,
            missionId,
            generation: 2,
            taskId: "task:one",
            attemptId: "attempt:one",
          },
          payload: {
            assignmentId: "assignment:one",
            engineerId: "engineer:one",
            reason: expect.any(String),
          },
        },
      },
      expect.any(AbortSignal),
    );
    expect(readWorkspaceMission).toHaveBeenCalledTimes(3);
    await screen.getByText(/task:one.*STOPPED/).click();
    await expect.element(stop).not.toBeInTheDocument();
    await selectProject(screen, remote);
    await expect.element(screen.getByText("operation:stop")).not.toBeInTheDocument();
  });

  it("D02 reuses the same Stop on reconnect and ignores late and mismatched receipts", async () => {
    const late = Promise.withResolvers<Awaited<ReturnType<typeof commitWorkspaceMission>>>();
    vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: snapshot() });
    vi.mocked(commitWorkspaceMission)
      .mockReturnValueOnce(late.promise)
      .mockResolvedValueOnce({ status: "unavailable" })
      .mockResolvedValueOnce({ status: "ok", value: { ...receipt, missionId: "foreign" } })
      .mockResolvedValueOnce({ status: "rejected" });
    await using screen = await render(<WorkspaceOverviewPage />);
    await openTasks(screen);
    const stop = screen.getByRole("button", { name: "Stop Engineer" });
    const confirm = screen.getByRole("button", { name: "Confirm Stop" });
    await stop.click();
    await confirm.click();
    await expect.element(confirm).toBeDisabled();
    await act(() => accessState.set(access(null)));
    await act(() => late.resolve({ status: "ok", value: receipt }));
    await act(() => accessState.set(access("2:reconnected")));
    await screen.getByText(/task:one.*ASSIGNED/).click();
    await expect.element(screen.getByText("operation:stop")).not.toBeInTheDocument();
    await stop.click();
    await confirm.click();
    const retry = screen.getByRole("button", { name: "Retry Stop" });
    await retry.click();
    await expect.element(screen.getByText("operation:stop")).not.toBeInTheDocument();
    await retry.click();
    await expect.element(screen.getByText(/server rejected this Stop request/)).toBeVisible();
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls).toHaveLength(4);
    expect(calls[0]?.[2].aborted).toBe(true);
    for (const [, input] of calls.slice(1)) {
      expect(input.connection).toBe("2:reconnected");
      expect(input.command).toEqual(calls[0]?.[1].command);
    }
    expect(readWorkspaceMission).toHaveBeenCalledTimes(2);
  });
});

it("preserves a Mission prompt pin while saving a new project default", async () => {
  vi.mocked(useEnvironmentScope).mockImplementation(
    (_id, scope) => scope === AuthSettingsWriteScope,
  );
  const pin = {
    role: "Lead",
    version: 1,
    digest: "sha256:" + "a".repeat(64),
    instruction: "Plan the work.",
  } as const;
  vi.mocked(readWorkspacePrompts).mockResolvedValue({
    status: "ok",
    value: { projectId, templates: [pin] },
  });
  vi.mocked(saveWorkspacePrompt).mockResolvedValue({
    status: "ok",
    value: {
      ...pin,
      version: 2,
      digest: "sha256:" + "b".repeat(64),
      instruction: "Keep the exact commit.",
    },
  });
  vi.mocked(listWorkspaceMissions).mockResolvedValue({
    status: "ok",
    value: {
      missions: [
        {
          missionId: "mission-pins",
          objective: "Review pinned work",
          status: "RUNNING",
          version: 3,
          generation: 0,
          updatedAt: timestamp,
        },
      ],
    },
  });
  vi.mocked(readWorkspaceMission).mockResolvedValue({
    status: "ok",
    value: {
      ...draftFixture("mission-pins"),
      authority: {
        contractVersion: 1,
        operatorId: principalId,
        startPlan: {
          operationId: "planned",
          ownsExecution: true,
          requestedProfileId: null,
          policyRevision: null,
        },
        actors: [],
        participants: [],
        lineages: [],
        launches: [],
        promptPins: [pin],
      },
    },
  });
  await using screen = await render(<WorkspaceOverviewPage />);
  await selectProject(screen, local);
  await screen.getByRole("combobox", { name: "Project Missions" }).selectOptions("mission-pins");
  await screen.getByText("Pinned role instructions").click();
  await screen.getByText("Role prompt defaults").click();
  await screen
    .getByText(/Lead · Version 1/)
    .first()
    .click();
  await screen.getByRole("textbox", { name: "Lead instructions" }).fill("Keep the exact commit.");
  await screen.getByRole("button", { name: "Save Lead template" }).click();
  await expect.element(screen.getByText("Saved version 2")).toBeVisible();
  expect(saveWorkspacePrompt).toHaveBeenCalledWith(
    local,
    expect.objectContaining({
      principalId,
      payload: {
        projectId,
        role: "Lead",
        expectedVersion: 1,
        operationKey: expect.any(String),
        instruction: "Keep the exact commit.",
      },
    }),
    expect.any(AbortSignal),
  );
  const pinned = screen.getByText("Pinned role instructions").element().closest("details")!;
  expect(pinned.textContent).toContain(pin.digest);
  expect(pinned.textContent).not.toContain("b".repeat(64));
});

it("routes Human messages by stable recipient and catches up after a remote change", async () => {
  const missionId = "mission-chat";
  const shells = ["eng-2", "eng-1"].map((id, index) =>
    makeThreadFixture({
      environmentId: local,
      projectId,
      id: ThreadId.make("native-" + id),
      hasPendingApprovals: index === 0,
      hasPendingUserInput: index === 1,
    }),
  );
  vi.mocked(useThreadShell).mockImplementation(
    (ref) =>
      shells.find(
        (thread) => thread.id === ref?.threadId && thread.environmentId === ref.environmentId,
      ) ?? null,
  );
  const authority = {
    contractVersion: 1 as const,
    operatorId: principalId,
    startPlan: {
      operationId: "planned",
      ownsExecution: true,
      requestedProfileId: null,
      policyRevision: null,
    },
    actors: shells.map((shell, index) => ({
      actorId: index === 0 ? "eng-2" : "eng-1",
      ordinal: index === 0 ? 2 : 1,
      role: "Engineer" as const,
      threadId: shell.id,
      taskId: null,
      attemptId: null,
      assignmentId: null,
      generation: 0,
      plannedOperationId: null,
    })),
    participants: [
      { role: "Engineer" as const, actorId: "eng-2", ordinal: 2 },
      { role: "Engineer" as const, actorId: "eng-1", ordinal: 1 },
    ],
    lineages: [],
    launches: [],
    promptPins: [],
  };
  const snapshot = { ...draftFixture(missionId), authority };
  vi.mocked(listWorkspaceMissions).mockResolvedValue({
    status: "ok",
    value: {
      missions: [
        {
          missionId,
          objective,
          status: "RUNNING",
          version: 1,
          generation: 0,
          updatedAt: timestamp,
        },
      ],
    },
  });
  vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "ok", value: snapshot });
  const receipt: SlpOperationReceipt = {
    schemaVersion: 1,
    projectId,
    missionId,
    action: "slp.message.send",
    operationId: "sent-receipt",
    generation: 0,
    version: 2,
    eventSequence: 2,
    intentIds: [],
    actor: {
      actorId: principalId,
      role: "Human",
      taskId: null,
      attemptId: null,
      threadId: null,
      providerInstanceId: null,
      providerSessionId: null,
    },
  };
  vi.mocked(commitWorkspaceMission)
    .mockResolvedValueOnce({
      status: "ok",
      value: { ...receipt, operationId: "unrelated-later-message", version: 6 },
    })
    .mockResolvedValueOnce({ status: "ok", value: receipt });
  await using screen = await render(<WorkspaceOverviewPage />);
  await selectProject(screen, local);
  await screen.getByRole("combobox", { name: "Project Missions" }).selectOptions(missionId);
  await expect
    .element(screen.getByRole("link", { name: "Respond to Engineer 2 approval" }))
    .toHaveAttribute("href", "/" + local + "/native-eng-2");
  await expect
    .element(screen.getByRole("link", { name: "Answer Engineer 1 request" }))
    .toHaveAttribute("href", "/" + local + "/native-eng-1");
  const recipient = screen.getByRole("combobox", { name: "Recipient" });
  await recipient.selectOptions("eng-2");
  await screen
    .getByRole("textbox", { name: "Message", exact: true })
    .fill("Inspect the second worktree.");
  const send = screen.getByRole("button", { name: "Send message" });
  (send.element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  await expect.element(screen.getByText(/receipt is unconfirmed/)).toBeVisible();
  await expect.element(screen.getByText(/Recorded by the server/)).not.toBeInTheDocument();
  await expect
    .element(screen.getByRole("textbox", { name: "Message", exact: true }))
    .toHaveValue("Inspect the second worktree.");
  await screen.getByRole("button", { name: "Retry slp.message.send" }).click();
  await expect
    .element(screen.getByRole("textbox", { name: "Message", exact: true }))
    .toHaveValue("");
  await expect
    .element(screen.getByRole("button", { name: "Retry slp.message.send" }))
    .not.toBeInTheDocument();
  await expect.element(screen.getByText(/Recorded by the server.*sent-receipt/)).toBeVisible();
  const calls = vi.mocked(commitWorkspaceMission).mock.calls;
  expect(calls[0]?.[1].command).toEqual(calls[1]?.[1].command);
  expect(calls[0]?.[1].command.payload).toEqual({
    recipientId: "eng-2",
    text: "Inspect the second worktree.",
  });
  vi.mocked(readWorkspaceMission).mockResolvedValue({
    status: "ok",
    value: {
      ...snapshot,
      mission: { ...snapshot.mission, version: 3 },
      authority: { ...authority, participants: authority.participants.toReversed() },
      incidents: [
        {
          incidentId: "incident",
          generation: 0,
          taskId: null,
          reason: "Waiting for approval",
          state: "OPEN",
          recommendation: null,
          evidenceRefs: [],
        },
      ],
    },
  });
  await act(() => window.dispatchEvent(new Event("focus")));
  await expect.element(screen.getByText(/Waiting for approval/)).toBeVisible();
  await expect.element(recipient).toHaveValue("eng-2");
  await screen.getByRole("button", { name: "Review", exact: true }).click();
  await expect
    .element(screen.getByRole("textbox", { name: "Assigned task ID" }))
    .not.toBeInTheDocument();
  await screen.getByRole("button", { name: "Tasks", exact: true }).click();
  await expect
    .element(screen.getByText(/Prepare assignment|Plan task graph/))
    .not.toBeInTheDocument();
  vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "unavailable" });
  await act(() => window.dispatchEvent(new Event("focus")));
  await expect.element(screen.getByText(/Last confirmed Mission state/)).toBeVisible();
  await expect
    .element(screen.getByRole("button", { name: "Stop Mission", exact: true }))
    .toBeVisible();
  await expect.element(recipient).not.toBeInTheDocument();
  vi.mocked(readWorkspaceMission).mockResolvedValue({ status: "denied" });
  await act(() => window.dispatchEvent(new Event("focus")));
  await expect.element(screen.getByText(/Last confirmed Mission state/)).not.toBeInTheDocument();
  await expect
    .element(screen.getByRole("button", { name: "Stop Mission", exact: true }))
    .not.toBeInTheDocument();
});

it("offers a scoped Stop in STOPPING only if the current recovery allows it", async () => {
  const missionId = "mission-recovery";
  const snapshot = draftFixture(missionId);
  const props = {
    environmentId: local,
    principalId,
    connection: "1:scope",
    view: "Overview" as const,
    retries: { current: new Map() },
    refresh: vi.fn(),
  };
  const renderRecovery = (
    ref: string | null,
    allowedActions: readonly ("stop" | "resume")[],
    canWrite = true,
  ) => (
    <MissionOperator
      {...props}
      canWrite={canWrite}
      snapshot={{
        ...snapshot,
        mission: { ...snapshot.mission, status: "STOPPING", version: 4, generation: 2 },
        recovery: ref
          ? { recoveryRef: ref, reason: "Worker termination unconfirmed", allowedActions }
          : null,
      }}
    />
  );
  const stopLabel = { name: "Stop Mission", exact: true } as const;
  const confirmLabel = { name: "Confirm Mission Stop", exact: true } as const;
  await using screen = await render(renderRecovery(null, []));
  await expect.element(screen.getByRole("button", stopLabel)).not.toBeInTheDocument();
  await screen.rerender(renderRecovery("recovery:1", ["resume"]));
  await expect.element(screen.getByRole("button", stopLabel)).not.toBeInTheDocument();
  await screen.rerender(renderRecovery("recovery:1", ["stop"], false));
  await expect.element(screen.getByRole("button", stopLabel)).not.toBeInTheDocument();
  await screen.rerender(renderRecovery("recovery:1", ["stop"]));
  await expect.element(screen.getByText("Worker termination unconfirmed")).toBeVisible();
  await expect
    .element(screen.getByRole("button", { name: "Resume Mission" }))
    .not.toBeInTheDocument();
  (screen.getByRole("button", stopLabel).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  await expect.element(screen.getByRole("button", confirmLabel)).toBeVisible();
  await screen.rerender(renderRecovery("recovery:2", ["stop"]));
  await expect.element(screen.getByRole("button", confirmLabel)).not.toBeInTheDocument();
  expect(commitWorkspaceMission).not.toHaveBeenCalled();
  await screen.getByRole("button", stopLabel).click();
  vi.mocked(commitWorkspaceMission).mockResolvedValue({ status: "denied" });
  (screen.getByRole("button", confirmLabel).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  expect(commitWorkspaceMission).toHaveBeenCalledExactlyOnceWith(
    local,
    {
      connection: "1:scope",
      principalId,
      command: expect.objectContaining({
        action: "slp.mission.stop",
        expectedVersion: 4,
        target: { projectId, missionId, taskId: null, attemptId: null, generation: 2 },
      }),
    },
    expect.any(AbortSignal),
  );
  await expect.element(screen.getByText(/server declined this action/)).toBeVisible();
  await expect.element(screen.getByText(/Recorded by the server/)).not.toBeInTheDocument();
});

it.each([
  { start: "RUNNING", afterReconnect: "STOPPING", wrongFence: 2, expectedFence: 3 },
  { start: "STOPPING", afterReconnect: "STOPPED", wrongFence: 3, expectedFence: 2 },
] as const)(
  "keeps the original $start Stop fence on replay after reconnect",
  async ({ start, afterReconnect, wrongFence, expectedFence }) => {
    const missionId = "mission-scoped-stop";
    const snapshot = draftFixture(missionId);
    const retries = { current: new Map<string, PendingOperatorCommand>() };
    const panel = (status: "RUNNING" | "STOPPING" | "STOPPED", connection: string) => (
      <MissionOperator
        key={connection}
        environmentId={local}
        principalId={principalId}
        connection={connection}
        view="Overview"
        canWrite
        retries={retries}
        refresh={() => {}}
        snapshot={{
          ...snapshot,
          mission: {
            ...snapshot.mission,
            status,
            generation: connection === "initial" ? 2 : expectedFence,
            version: connection === "initial" ? 4 : 5,
          },
          recovery:
            status === "STOPPING"
              ? {
                  recoveryRef: "recovery:current",
                  reason: "Worker still draining",
                  allowedActions: ["stop"],
                }
              : null,
        }}
      />
    );
    const reply = (generation: number): SlpOperationReceipt => ({
      schemaVersion: 1,
      projectId,
      missionId,
      action: "slp.mission.stop",
      operationId: "operation:stop",
      generation,
      version: 5,
      eventSequence: 6,
      intentIds: [],
      actor: {
        actorId: principalId,
        role: "Human",
        taskId: null,
        attemptId: null,
        threadId: null,
        providerInstanceId: null,
        providerSessionId: null,
      },
    });
    vi.mocked(commitWorkspaceMission)
      .mockResolvedValueOnce({ status: "ok", value: reply(wrongFence) })
      .mockResolvedValueOnce({ status: "ok", value: reply(wrongFence) })
      .mockResolvedValueOnce({ status: "ok", value: reply(expectedFence) });
    await using screen = await render(panel(start, "initial"));
    await screen.getByRole("button", { name: "Stop Mission", exact: true }).click();
    await screen.getByRole("button", { name: "Confirm Mission Stop", exact: true }).click();
    const retry = screen.getByRole("button", { name: "Retry slp.mission.stop" });
    const confirmed = screen.getByText(/Recorded by the server/);
    await expect.element(retry).toBeVisible();
    await expect.element(confirmed).not.toBeInTheDocument();
    await screen.rerender(panel(afterReconnect, "reconnected"));
    await retry.click();
    await expect.element(screen.getByText(/receipt is unconfirmed/)).toBeVisible();
    await expect.element(confirmed).not.toBeInTheDocument();
    await retry.click();
    await expect.element(confirmed).toHaveTextContent("Recorded by the server · operation:stop");
    await expect.element(retry).not.toBeInTheDocument();
    const calls = vi.mocked(commitWorkspaceMission).mock.calls;
    expect(calls.map(([, input]) => input.connection)).toEqual([
      "initial",
      "reconnected",
      "reconnected",
    ]);
    expect(calls[0]?.[1].command).toMatchObject({ expectedVersion: 4, target: { generation: 2 } });
    expect(calls[1]?.[1].command).toEqual(calls[0]?.[1].command);
    expect(calls[2]?.[1].command).toEqual(calls[0]?.[1].command);
  },
);
