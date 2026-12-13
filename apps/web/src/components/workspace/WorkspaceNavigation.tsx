import type { EnvironmentThreadShell } from "@t3tools/client-runtime/state/shell";
import { AuthOrchestrationReadScope, AuthSettingsWriteScope } from "@t3tools/contracts";
import { Link } from "@tanstack/react-router";
import { msg, T, useGT, useMessages } from "gt-react";
import { useState } from "react";

import { type EnvironmentPresentation, useEnvironmentProviders } from "../../state/environments";
import { useEnvironmentScope } from "../../state/session";
import { AccountsPanel } from "../slp/AccountsPanel";
import { ContributionsPanel } from "../slp/ContributionsPanel";
import type { MissionView } from "./MissionDetails";
import { WorkspaceMemory } from "./WorkspaceMemory";

export const workspaceLabels = {
  Overview: msg("Overview"),
  Agents: msg("Agents"),
  Tasks: msg("Tasks"),
  Worktrees: msg("Worktrees"),
  Review: msg("Review"),
  Activity: msg("Activity"),
  Accounts: msg("Accounts"),
  Tools: msg("Tools"),
  Bots: msg("Bots"),
  Memory: msg("Memory"),
  Skills: msg("Skills"),
  Learning: msg("Learning"),
};

export type WorkspaceView = keyof typeof workspaceLabels;
type EnvironmentView = Exclude<WorkspaceView, MissionView>;

export function isEnvironmentView(view: WorkspaceView): view is EnvironmentView {
  return (
    view === "Accounts" ||
    view === "Tools" ||
    view === "Bots" ||
    view === "Memory" ||
    view === "Skills" ||
    view === "Learning"
  );
}

export function WorkspaceNavigation({
  view,
  onSelect,
}: {
  view: WorkspaceView;
  onSelect: (next: WorkspaceView) => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  return (
    <nav
      aria-label={gt("Workspace views")}
      className="flex flex-wrap gap-1 border-b border-border pb-3"
    >
      {(Object.keys(workspaceLabels) as WorkspaceView[]).map((name) => (
        <button
          key={name}
          type="button"
          className="rounded-md px-3 py-2 text-sm hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring aria-pressed:bg-secondary aria-pressed:font-semibold"
          aria-pressed={view === name}
          onClick={() => onSelect(name)}
        >
          {messages(workspaceLabels[name])}
        </button>
      ))}
    </nav>
  );
}

export function EnvironmentTools({
  environments,
  view,
  threads,
}: {
  environments: readonly EnvironmentPresentation[];
  view: EnvironmentView;
  threads: readonly EnvironmentThreadShell[];
}) {
  const [selected, setSelected] = useState("");
  const messages = useMessages();
  const gt = useGT();
  const environment = environments.find((item) => item.environmentId === selected);
  return (
    <section className="grid gap-4 rounded-lg border border-border p-4 text-sm">
      <h2 className="text-lg font-semibold">{messages(workspaceLabels[view])}</h2>
      <label className="grid gap-2">
        <T>Workspace environment</T>
        <select
          className="min-w-0 rounded-md border border-border bg-background px-3 py-2 focus-visible:ring-2 focus-visible:ring-ring"
          value={environment?.environmentId ?? ""}
          onChange={(event) => setSelected(event.target.value)}
        >
          <option value="">{gt("Select an environment")}</option>
          {environments.map(({ environmentId, label }) => (
            <option key={environmentId} value={environmentId}>
              {label} · {environmentId}
            </option>
          ))}
        </select>
      </label>
      {environment &&
        (environment.connection.phase === "connected" ? (
          <EnvironmentPanel
            key={environment.environmentId}
            environment={environment}
            view={view}
            threads={threads.filter(
              (thread) =>
                thread.environmentId === environment.environmentId &&
                thread.archivedAt === null &&
                thread.deletedAt === null,
            )}
          />
        ) : (
          <p role="status">
            <T>Reconnect to the selected environment to view its data.</T>
          </p>
        ))}
    </section>
  );
}

function EnvironmentPanel({
  environment,
  view,
  threads,
}: {
  environment: EnvironmentPresentation;
  view: EnvironmentView;
  threads: readonly EnvironmentThreadShell[];
}) {
  const { environmentId } = environment;
  const allowed = useEnvironmentScope(
    environmentId,
    view === "Tools" ? AuthSettingsWriteScope : AuthOrchestrationReadScope,
  );
  const providers = useEnvironmentProviders().get(environmentId);
  if (!allowed)
    return (
      <p role="status">
        <T>Access to this view has not been granted.</T>
      </p>
    );
  switch (view) {
    case "Accounts":
      return <AccountsPanel environmentId={environmentId} />;
    case "Tools":
      return <ContributionsPanel environmentId={environmentId} connected threads={threads} />;
    case "Bots":
      return (
        <div className="grid gap-2">
          <p>
            <T>
              Mission bot controls are unavailable. Native scheduled tasks are managed separately.
            </T>
          </p>
          <Link
            className="underline focus-visible:ring-2 focus-visible:ring-ring"
            to="/settings/scheduled-tasks"
            search={{ environmentId }}
          >
            <T>Open scheduled tasks</T>
          </Link>
        </div>
      );
    case "Memory":
      return <WorkspaceMemory environmentId={environmentId} />;
    case "Learning":
      return (
        <p>
          <T>This environment does not expose learning proposals to Workspace.</T>
        </p>
      );
    case "Skills":
      return (
        <>
          <p>
            <T>Provider skills are listed below. Mission skill pins are unavailable.</T>
          </p>
          {!providers?.length && (
            <p>
              <T>No provider catalog is available.</T>
            </p>
          )}
          {providers?.map((provider) => (
            <div key={provider.instanceId} className="grid gap-2 wrap-anywhere">
              <h3 className="font-medium">
                {provider.displayName ?? provider.driver} · {provider.instanceId}
              </h3>
              {provider.catalogDigest !== provider.loadedCatalogDigest ? (
                <p>
                  <T>The current skill catalog has not loaded.</T>
                </p>
              ) : provider.skills.length ? (
                <ul className="grid gap-2">
                  {provider.skills.map((skill) => (
                    <li key={skill.path}>
                      {skill.displayName ?? skill.name} ·{" "}
                      {skill.enabled ? <T>Enabled in provider</T> : <T>Disabled in provider</T>}
                      <p className="text-muted-foreground">
                        {skill.shortDescription ?? skill.description}
                      </p>
                    </li>
                  ))}
                </ul>
              ) : (
                <p>
                  <T>No provider skills reported.</T>
                </p>
              )}
            </div>
          ))}
        </>
      );
  }
}
