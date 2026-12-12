import {
  ProviderDriverKind,
  ProviderInstanceId,
  UsageLimitSourceId,
  type ServerProvider,
  type SlpPolicyUpdate,
} from "@t3tools/contracts";
import { expect, it } from "vite-plus/test";

import "~/index.css";

import { render } from "../../../test/render";
import { AccountsList } from "./AccountsPanel.tsx";
import { PolicyForm } from "./ProjectAccountPolicy";

const checkedAt = "2026-12-04T18:00:00.000Z";
const now = Date.parse("2026-12-04T18:15:00.000Z");

function provider(id: string, displayName: string): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make(id),
    displayName,
    driver: ProviderDriverKind.make("codex"),
    status: "ready",
    enabled: true,
    installed: true,
    version: "1.0.0",
    checkedAt,
    auth: { status: "authenticated" },
    models: [],
    slashCommands: [],
    skills: [],
  };
}

it("keeps account rows distinct and sends only the selected account's refresh", async () => {
  const work = {
    ...provider("codex-work", "Work"),
    usageLimits: {
      checkedAt,
      windows: [{ id: "weekly", kind: "weekly" as const, label: "Weekly", usedPercent: 70 }],
    },
  };
  const accountIds: string[] = [];
  await using screen = await render(
    <AccountsList
      providers={[work, provider("codex-personal", "Personal")]}
      sources={[]}
      now={now}
      refreshProvider={async (instanceId) => {
        accountIds.push(instanceId);
        throw new Error("fixture source failed");
      }}
    />,
  );
  const workRow = screen.getByRole("article", { name: "Work, codex-work" });
  const personalRow = screen.getByRole("article", { name: "Personal, codex-personal" });
  await expect.element(workRow.getByText("30% remaining")).toBeVisible();
  await expect.element(workRow.getByText("Stale quota")).toBeVisible();
  await expect.element(workRow.getByText(/^Observed /)).toHaveAttribute("datetime", checkedAt);
  await expect.element(personalRow.getByText("Quota unknown")).toBeVisible();

  await workRow.getByRole("button", { name: "Refresh Work, codex-work" }).click();
  await expect.element(workRow.getByText("Refresh failed")).toBeVisible();
  await expect.element(workRow.getByText("30% remaining")).toBeVisible();
  await expect.element(workRow.getByText(/^Observed /)).toHaveAttribute("datetime", checkedAt);
  expect(accountIds).toEqual(["codex-work"]);
});

it("shows retained HTTP quota with its original observation time after reopening", async () => {
  await using screen = await render(
    <AccountsList
      providers={[]}
      now={now}
      sources={[
        {
          id: UsageLimitSourceId.make("quota-fixture"),
          kind: "http",
          label: "External quota",
          checkedAt: "2026-12-04T18:14:00.000Z",
          accounts: [],
          error: "Could not read the HTTP quota source.",
          lastKnownHttpQuota: {
            observedAt: checkedAt,
            accounts: [
              {
                id: "remote-account",
                label: "Published plan",
                windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 70 }],
              },
            ],
          },
        },
      ]}
    />,
  );
  await expect.element(screen.getByText("Published plan")).toBeVisible();
  await expect.element(screen.getByText("30% remaining")).toBeVisible();
  await expect.element(screen.getByText("Stale quota")).toBeVisible();
  await expect.element(screen.getByText(/^Observed /)).toHaveAttribute("datetime", checkedAt);
});

it("requires explicit policy save and preserves the selected provider priority and exclusions", async () => {
  const saves: SlpPolicyUpdate[] = [];
  const providers = ["codex-a", "codex-b"].map((id) => ({
    ...provider(id, "Same name"),
    models: [{ slug: "model-a", name: "Fixture model", isCustom: false, capabilities: null }],
  }));
  await using screen = await render(
    <PolicyForm
      providers={providers}
      snapshot={{ projectId: "project", principalId: "lead", environmentId: "env", policy: null }}
      pending={false}
      onSave={(input) => saves.push(input)}
    />,
  );
  const save = screen.getByRole("button", { name: "Save project policy" });
  await expect.element(save).toBeDisabled();
  await screen.getByRole("checkbox", { name: "codex-a", exact: true }).click();
  await screen.getByRole("checkbox", { name: "codex-b", exact: true }).click();
  await screen.getByRole("button", { name: "Move codex-b up" }).click();
  await screen.getByRole("checkbox", { name: "Exclude codex-a" }).click();
  await screen.getByRole("checkbox", { name: "model-a" }).click();
  await screen.getByRole("spinbutton").fill("2");
  expect(saves).toEqual([]);
  await save.click();
  expect(saves).toEqual([{
    projectId: "project", expectedPrincipalId: "lead", expectedRevision: null,
    orderedIds: ["codex-b", "codex-a"], excludedIds: ["codex-a"],
    allowedModels: ["model-a"], maxConcurrent: 2,
  }]);
});

it("keeps unavailable policy entries visible and allows an explicit pause at the saved revision", async () => {
  const saves: SlpPolicyUpdate[] = [];
  await using screen = await render(
    <PolicyForm providers={[]} pending={false} onSave={(input) => saves.push(input)}
      snapshot={{ projectId: "project", principalId: "lead", environmentId: "env",
        policy: { revision: 7, orderedIds: ["codex-old"], excludedIds: [], allowedModels: ["old"], maxConcurrent: 1 },
      }} />,
  );
  const save = screen.getByRole("button", { name: "Save project policy" });
  await expect.element(save).toBeDisabled();
  await screen.getByRole("checkbox", { name: "Exclude codex-old" }).click();
  await save.click();
  expect(saves[0]).toMatchObject({ expectedRevision: 7, excludedIds: ["codex-old"], allowedModels: ["old"] });
});
