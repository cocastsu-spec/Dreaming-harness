import { BearerConnectionTarget } from "@t3tools/client-runtime/connection";
import { EnvironmentId, ProviderInstanceId, RunId, ThreadId } from "@t3tools/contracts";
import * as Option from "effect/Option";
import { describe, expect, it, vi } from "vite-plus/test";

import { makeFixtureStore } from "../../../test/fixture-store";
import { act, render } from "../../../test/render";
import { useProjects, useQuietThreadShells, useThreadShell } from "../../state/entities";
import { type EnvironmentPresentation, useEnvironments } from "../../state/environments";
import { useEnvironmentShellHasSnapshot, useEnvironmentShellStatus } from "../../state/shell";
import { makeThreadFixture } from "../../test-fixtures";
import { WorkspaceOverviewPage } from "./WorkspaceOverviewPage";

vi.mock("../../state/entities", { spy: true });
vi.mock("../../state/environments", { spy: true });
vi.mock("../../state/shell", { spy: true });

const local = EnvironmentId.make("local-host");
const remote = EnvironmentId.make("remote-host");
const observedAt = "2026-11-27T14:23:08.000Z";
const worktreePath = "C:\\Nguồn thử\\Tính năng mới";

function environment(
  environmentId: EnvironmentId,
  phase: EnvironmentPresentation["connection"]["phase"] = "connected",
): EnvironmentPresentation {
  const label = "Build host";
  return {
    environmentId,
    label,
    displayUrl: null,
    relayManaged: false,
    connection: { phase, error: null, traceId: null },
    entry: {
      target: BearerConnectionTarget.make({ environmentId, label, connectionId: environmentId }),
      profile: Option.none(),
      enabled: true,
    },
    serverConfig: null,
    refusedRouteIds: [],
  };
}

function setEnvironments(...environments: EnvironmentPresentation[]) {
  vi.mocked(useEnvironments).mockReturnValue({
    isReady: true,
    networkStatus: "online",
    environments,
    presentationById: new Map(environments.map((item) => [item.environmentId, item])),
  });
}

function setThreads(...threads: ReturnType<typeof makeThreadFixture>[]) {
  vi.mocked(useQuietThreadShells).mockReturnValue(threads);
  vi.mocked(useThreadShell).mockImplementation(
    (ref) =>
      threads.find(
        (thread) => thread.environmentId === ref?.environmentId && thread.id === ref.threadId,
      ) ?? null,
  );
}

function setLiveSnapshot() {
  setEnvironments(environment(local));
  vi.mocked(useProjects).mockReturnValue([]);
  setThreads();
  vi.mocked(useEnvironmentShellHasSnapshot).mockReturnValue(true);
  vi.mocked(useEnvironmentShellStatus).mockReturnValue("live");
}

describe("Workspace overview", () => {
  it("uses host and thread IDs to distinguish duplicate names and preserves the worktree path", async () => {
    setLiveSnapshot();
    const id = ThreadId.make("matching-thread-id");
    setEnvironments(environment(local), environment(remote));
    setThreads(
      makeThreadFixture({ environmentId: local, id, title: "Build the project" }),
      makeThreadFixture({
        environmentId: remote,
        id,
        title: "Build the project",
        worktreePath,
        branch: "feature/summary",
      }),
    );

    await using screen = await render(<WorkspaceOverviewPage />);
    const localThread = screen.getByRole("link", { name: /Build the project.*local-host/u });
    const remoteThread = screen.getByRole("link", { name: /Build the project.*remote-host/u });
    await expect.element(localThread).toHaveAttribute("href", "/local-host/matching-thread-id");
    await expect.element(remoteThread).toHaveAttribute("href", "/remote-host/matching-thread-id");
    await expect.element(screen.getByText(worktreePath, { exact: true })).toBeVisible();
    await expect.element(screen.getByText("feature/summary", { exact: true })).toBeVisible();
  });

  it("retains source timestamps and marks execution as last known during catch-up", async () => {
    setLiveSnapshot();
    const shellStatus = makeFixtureStore<ReturnType<typeof useEnvironmentShellStatus>>("live");
    vi.mocked(useEnvironmentShellStatus).mockImplementation(shellStatus.useValue);
    const thread = makeThreadFixture({
      environmentId: local,
      updatedAt: observedAt,
      hasPendingApprovals: true,
      runtime: {
        status: "running",
        activeRunId: RunId.make("active-run"),
        providerInstanceId: ProviderInstanceId.make("codex"),
        providerName: null,
        lastError: null,
        updatedAt: observedAt,
      },
    });
    setThreads(thread);
    await using screen = await render(<WorkspaceOverviewPage />);
    await expect.element(screen.getByText("Running", { exact: true })).toBeVisible();
    await expect.element(screen.getByText("Pending Approval", { exact: true })).toBeVisible();

    await act(() => shellStatus.set("synchronizing"));
    await expect.element(screen.getByText("Running (last known)", { exact: true })).toBeVisible();
    await expect.element(screen.getByText("Connected", { exact: true })).toBeVisible();
    expect(screen.container.querySelector("time")?.dateTime).toBe(observedAt);
  });

  it("reserves the empty state for a live snapshot", async () => {
    setLiveSnapshot();
    setEnvironments(environment(local, "offline"));
    vi.mocked(useEnvironmentShellHasSnapshot).mockReturnValue(false);
    vi.mocked(useEnvironmentShellStatus).mockReturnValue("empty");
    await using screen = await render(<WorkspaceOverviewPage />);
    await expect
      .element(screen.getByText("Thread data unavailable", { exact: true }))
      .toBeVisible();
    await expect
      .element(screen.getByText("No visible threads", { exact: true }))
      .not.toBeInTheDocument();

    setEnvironments(environment(local));
    vi.mocked(useEnvironmentShellHasSnapshot).mockReturnValue(true);
    vi.mocked(useEnvironmentShellStatus).mockReturnValue("live");
    await screen.rerender(<WorkspaceOverviewPage />);
    await expect.element(screen.getByText("No visible threads", { exact: true })).toBeVisible();
  });
});
