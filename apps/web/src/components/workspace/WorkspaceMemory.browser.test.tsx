import { EnvironmentId, ProjectId, type SlpMemoryHit } from "@t3tools/contracts";
import { beforeEach, expect, it, vi } from "vite-plus/test";
import { makeFixtureStore } from "../../../test/fixture-store";
import { act, render } from "../../../test/render";
import { useProjects } from "../../state/entities";
import { WorkspaceMemory } from "./WorkspaceMemory";
import {
  type MemoryResult,
  requestWorkspaceMemory,
  readWorkspaceMissionIdentity,
  useWorkspaceMissionAccess,
} from "./workspaceMissionClient";

vi.mock("../../state/entities", { spy: true });
vi.mock("./workspaceMissionClient", { spy: true });

const environmentId = EnvironmentId.make("memory-local");
const projectId = ProjectId.make("project-one");
const scopeId = "scope:private";
const principalId = "slp:principal:fixture";
const access = makeFixtureStore<ReturnType<typeof useWorkspaceMissionAccess>>({
  connection: null,
  denied: false,
  canCreate: false,
});
const digest = "sha256:" + "a".repeat(64);
const hit: typeof SlpMemoryHit.Type = {
  recordId: "record:first",
  version: 2,
  scopeId,
  kind: "observation",
  content: "Private content",
  sourceRefs: [
    {
      artifactId: "source:a",
      sourceDigest: digest,
      locator: "artifact:a",
      capturedAt: 1,
      grantRevision: 1,
    },
  ],
  contentRef: "note:a",
  contentDigest: digest,
  observedAt: 2,
  recordedAt: 3,
  conflictKey: "color",
  scopeRevision: 1,
  supersedesVersion: 1,
  effectiveFrom: null,
  effectiveTo: null,
  temporalStatus: "UNSPECIFIED",
  operationId: digest,
  acceptedDigest: digest,
  manifestRevision: 2,
};
const rpc = vi.mocked(requestWorkspaceMemory);
beforeEach(() => {
  const now = "2026-12-11T14:00:00.000Z";
  const project = {
    environmentId,
    id: projectId,
    title: "Same",
    workspaceRoot: "C:/fixture",
    defaultModelSelection: null,
    scripts: [],
    createdAt: now,
    updatedAt: now,
  };
  vi.mocked(useProjects).mockReturnValue([
    project,
    { ...project, environmentId: EnvironmentId.make("remote") },
    { ...project, id: ProjectId.make("archived"), archivedAt: now },
  ]);
  access.set({ connection: "1:alice", denied: false, canCreate: true });
  vi.mocked(useWorkspaceMissionAccess).mockImplementation(access.useValue);
  vi.mocked(readWorkspaceMissionIdentity).mockResolvedValue({
    status: "ok",
    value: { projectId, principalId, isEnrolled: false },
  });
  rpc.mockReset();
});

async function select(screen: Awaited<ReturnType<typeof render>>) {
  const picker = screen.getByRole("combobox", { name: "Memory project" });
  await act(() => {
    const element = picker.element() as HTMLSelectElement;
    expect([...element.options].map((o) => o.value)).toEqual(["", projectId]);
    element.value = projectId;
    element.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

it("queries the trusted project, shows conflicting versions, and clears data on a denied read", async () => {
  access.set({ connection: "1:alice", denied: false, canCreate: false });
  rpc
    .mockResolvedValueOnce({
      status: "ok",
      value: {
        hits: [
          hit,
          {
            ...hit,
            recordId: "record:other",
            version: 1,
            content: "Other candidate",
            effectiveFrom: 1,
            temporalStatus: "SPECIFIED",
            supersedesVersion: null,
          },
        ],
        conflicts: [
          {
            conflictKey: "color",
            candidates: [
              { recordId: hit.recordId, version: 2 },
              { recordId: "record:other", version: 1 },
            ],
          },
        ],
      },
    })
    .mockResolvedValueOnce({ status: "error", code: "SCOPE_DENIED" });
  await using screen = await render(<WorkspaceMemory environmentId={environmentId} />);
  await select(screen);
  await screen.getByRole("textbox", { name: "Memory scope ID" }).fill(scopeId);
  await screen.getByRole("textbox", { name: "Filter by conflict key" }).fill("color");
  await screen.getByRole("button", { name: "Query memory" }).click();
  expect(rpc.mock.calls[0]?.slice(0, 3)).toEqual([
    environmentId,
    { connection: "1:alice", principalId },
    { type: "query", payload: { projectId, scopeId, conflictKey: "color" } },
  ]);
  await expect.element(screen.getByText("Private content")).toBeVisible();
  await expect.element(screen.getByText(/record:other v1/)).toBeVisible();
  await expect.element(screen.getByText("Effective time unspecified")).toBeVisible();
  await expect.element(screen.getByRole("button", { name: "Save memory" })).not.toBeInTheDocument();
  await screen.getByRole("button", { name: /Read latest version.*rd:first/ }).click();
  expect(rpc.mock.calls[1]?.[2]).toEqual({
    type: "read",
    payload: { projectId, scopeId, recordId: hit.recordId },
  });
  await expect.element(screen.getByText("The server denied access to this memory.")).toBeVisible();
  await expect.element(screen.getByText("Private content")).not.toBeInTheDocument();
});

it("requires distinct source IDs and retries the original write without changing its key or timestamp", async () => {
  rpc.mockResolvedValue({ status: "error", code: "OUTCOME_UNCERTAIN" });
  await using screen = await render(<WorkspaceMemory environmentId={environmentId} />);
  await select(screen);
  await screen.getByRole("textbox", { name: "Memory scope ID" }).fill(scopeId);
  await screen.getByRole("textbox", { name: "Content", exact: true }).fill("a note");
  const sources = screen.getByRole("textbox", { name: /Source IDs,/ });
  await sources.fill("source:a,source:a");
  await screen.getByRole("button", { name: "Save memory" }).click();
  expect(rpc).not.toHaveBeenCalled();
  await sources.fill("source:a");
  await screen.getByRole("button", { name: "Save memory" }).click();
  await screen.getByRole("button", { name: "Retry the same write" }).click();
  expect(rpc).toHaveBeenCalledTimes(2);
  expect(rpc.mock.calls[0]?.[2]).toMatchObject({
    type: "ingest",
    payload: {
      projectId,
      scopeId,
      content: "a note",
      sourceIds: ["source:a"],
      operationKey: expect.any(String),
      observedAt: expect.any(Number),
    },
  });
  expect(rpc.mock.calls[1]?.[2]).toEqual(rpc.mock.calls[0]?.[2]);
});

it("corrects only the version opened by read and discards a late response after reconnect", async () => {
  const pending = Promise.withResolvers<MemoryResult>();
  rpc.mockResolvedValueOnce({ status: "ok", value: hit }).mockReturnValueOnce(pending.promise);
  await using screen = await render(<WorkspaceMemory environmentId={environmentId} />);
  await select(screen);
  await screen.getByRole("textbox", { name: "Memory scope ID" }).fill(scopeId);
  await screen.getByRole("textbox", { name: "Record ID" }).fill(hit.recordId);
  await screen.getByRole("button", { name: "Read latest", exact: true }).click();
  await screen.getByRole("button", { name: "Correct this version" }).click();
  await screen.getByRole("textbox", { name: "Content", exact: true }).fill("replacement");
  await screen.getByRole("textbox", { name: /Source IDs,/ }).fill("source:b");
  await screen.getByRole("button", { name: "Save correction" }).click();
  expect(rpc.mock.calls[1]?.[2]).toMatchObject({
    type: "correct",
    payload: {
      projectId,
      scopeId,
      recordId: hit.recordId,
      expectedVersion: 2,
      content: "replacement",
      sourceIds: ["source:b"],
    },
  });
  await act(() => access.set({ connection: "2:bob", denied: false, canCreate: false }));
  expect(rpc.mock.calls[1]?.[3].aborted).toBe(true);
  await act(async () => {
    pending.resolve({ status: "ok", value: hit });
    await pending.promise;
  });
  await expect.element(screen.getByText("Private content")).not.toBeInTheDocument();
  await expect.element(screen.getByRole("textbox", { name: "Memory scope ID" })).toHaveValue("");
});
