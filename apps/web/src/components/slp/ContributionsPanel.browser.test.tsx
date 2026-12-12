import type { SlpContributionSnapshot } from "@t3tools/contracts";
import { expect, it } from "vite-plus/test";

import "~/index.css";

import { render } from "../../../test/render";
import { ContributionRows } from "./ContributionsPanel.tsx";

const row: SlpContributionSnapshot = {
  id: "records",
  label: "Records",
  owner: "Dreaming SLP",
  state: "BLOCKED",
  reason: "MISSING_DEPENDENCY",
  dependencies: ["record-storage"],
  activeVersion: null,
  packagedVersion: 2,
  rollbackVersion: null,
  migration: "IDLE",
  sourceDigest: "sha256:" + "a".repeat(64),
  grantFence: 0,
  tools: [],
};

it("renders the unavailable dependency and only surfaces actions authorized for that environment", async () => {
  await using screen = await render(
    <ContributionRows rows={[row]} canManage={false} pending={null} onAction={() => undefined} />,
  );
  await expect.element(screen.getByText("Blocked", { exact: true })).toBeVisible();
  await expect.element(screen.getByText("Enable the required contribution before retrying.")).toBeVisible();
  await expect.element(screen.getByText("Ready", { exact: true })).not.toBeInTheDocument();
  await expect.element(screen.getByRole("button", { name: "Enable Records" })).not.toBeInTheDocument();
});

it("sends lifecycle changes for the displayed contribution and renders the backend version", async () => {
  const seen: string[] = [];
  await using screen = await render(
    <ContributionRows rows={[{ ...row, state: "READY", reason: null, activeVersion: 1 }]}
      canManage pending={null} onAction={(id, action) => seen.push(id + ":" + action)} />,
  );
  await expect.element(screen.getByText("Ready", { exact: true })).toBeVisible();
  await expect.element(screen.getByText("Version 1", { exact: true })).toBeVisible();
  await screen.getByRole("button", { name: "Upgrade Records" }).click();
  expect(seen).toEqual(["records:upgrade"]);
});
