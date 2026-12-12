import { connectionStatusTitle } from "@t3tools/client-runtime/connection";
import {
  scopedProjectKey,
  scopedThreadKey,
  scopeThreadRef,
} from "@t3tools/client-runtime/environment";
import type { EnvironmentThreadShell } from "@t3tools/client-runtime/state/shell";
import type { EnvironmentId, ScopedThreadRef, TimestampFormat } from "@t3tools/contracts";
import { Link } from "@tanstack/react-router";
import { msg, T, useGT, useMessages } from "gt-react";
import { useState } from "react";

import { isElectron } from "../../env";
import { useClientSettings } from "../../hooks/useSettings";
import { workspaceAreaProps } from "../../lib/workspaceFocus";
import { useProjects, useQuietThreadShells, useThreadShell } from "../../state/entities";
import { type EnvironmentPresentation, useEnvironments } from "../../state/environments";
import { useEnvironmentShellHasSnapshot, useEnvironmentShellStatus } from "../../state/shell";
import { buildThreadRouteParams } from "../../threadRoutes";
import { formatDateTimeTimestamp } from "../../timestampFormat";
import { Badge } from "../ui/badge";
import { SidebarInset } from "../ui/sidebar";
import { WorkspacePageContainer } from "../WorkspacePageContainer";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import {
  EnvironmentTools,
  isEnvironmentView,
  WorkspaceNavigation,
  type WorkspaceView,
} from "./WorkspaceNavigation";
import { WorkspaceMission } from "./WorkspaceMission";

const executionLabels = {
  preparing: msg("Preparing"),
  queued: msg("Queued"),
  starting: msg("Starting"),
  running: msg("Running"),
  waiting: msg("Waiting"),
  idle: msg("Idle"),
  completed: msg("Completed"),
  interrupted: msg("Interrupted"),
  failed: msg("Failed"),
  cancelled: msg("Cancelled"),
  rolled_back: msg("Rolled back"),
} satisfies Record<NonNullable<EnvironmentThreadShell["runtime"]>["status"], string>;

function threadAttention(thread: EnvironmentThreadShell) {
  if (thread.hasPendingApprovals || thread.pendingSubagentRequest === "approval") {
    return msg("Pending Approval");
  }
  if (thread.hasPendingUserInput || thread.pendingSubagentRequest === "user_input") {
    return msg("Awaiting Input");
  }
  if ((thread.pendingGuestMessageCount ?? 0) > 0) return msg("Guest Request");
  return msg("No pending request");
}

function WorkspaceThreadRow({
  threadRef,
  projectTitle,
  live,
  timestampFormat,
}: {
  threadRef: ScopedThreadRef;
  projectTitle: string | undefined;
  live: boolean;
  timestampFormat: TimestampFormat;
}) {
  const thread = useThreadShell(threadRef);
  const gt = useGT();
  const messages = useMessages();
  if (thread === null || thread.archivedAt !== null || thread.deletedAt !== null) return null;

  const status = thread.runtime?.status;
  const execution =
    status === undefined ? gt("No recorded run") : messages(executionLabels[status]);
  const attention = messages(threadAttention(thread));

  return (
    <li className="flex min-w-0 flex-col gap-2 px-4 py-3">
      <div className="flex min-w-0 flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
        <Link
          className="min-w-0 rounded-sm font-medium break-words text-foreground underline-offset-4 outline-hidden hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
          to="/$environmentId/$threadId"
          params={buildThreadRouteParams(threadRef)}
          aria-label={gt("{title}, {environmentId}, thread {threadId}", {
            title: thread.title,
            environmentId: threadRef.environmentId,
            threadId: threadRef.threadId,
          })}
        >
          {thread.title}
        </Link>
        <span className="min-w-0 text-xs break-words text-muted-foreground">
          {projectTitle ?? gt("Project unavailable")}
        </span>
      </div>
      <dl className="grid min-w-0 grid-cols-2 gap-x-4 gap-y-2 text-xs sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)_minmax(0,2fr)]">
        <div>
          <dt className="text-muted-foreground">
            <T>Native execution</T>
          </dt>
          <dd>{live ? execution : gt("{status} (last known)", { status: execution })}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">
            <T>Attention</T>
          </dt>
          <dd>{live ? attention : gt("{status} (last known)", { status: attention })}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">
            <T>Thread updated</T>
          </dt>
          <dd>
            <time dateTime={thread.updatedAt}>
              {formatDateTimeTimestamp(thread.updatedAt, timestampFormat)}
            </time>
          </dd>
        </div>
        <div className="col-span-2 min-w-0 sm:col-span-1">
          <dt className="text-muted-foreground">
            <T>Worktree binding</T>
          </dt>
          <dd className="flex min-w-0 flex-col">
            {thread.worktreePath === null ? (
              <T>No linked worktree</T>
            ) : (
              <>
                <code className="whitespace-pre-wrap wrap-anywhere">{thread.worktreePath}</code>
                <span className="wrap-anywhere text-muted-foreground">
                  {thread.branch ?? gt("Unknown branch")}
                </span>
              </>
            )}
          </dd>
        </div>
      </dl>
    </li>
  );
}

function WorkspaceEnvironmentSection({
  environment,
  threads,
  projectTitles,
  timestampFormat,
}: {
  environment: EnvironmentPresentation;
  threads: readonly EnvironmentThreadShell[];
  projectTitles: ReadonlyMap<string, string>;
  timestampFormat: TimestampFormat;
}) {
  const { environmentId } = environment;
  const gt = useGT();
  const messages = useMessages();
  const shellStatus = useEnvironmentShellStatus(environmentId);
  const hasSnapshot = useEnvironmentShellHasSnapshot(environmentId);
  const connected = environment.connection.phase === "connected";
  const live = connected && shellStatus === "live" && hasSnapshot;
  const synchronizing =
    shellStatus === "synchronizing" || environment.connection.phase === "connecting";
  const freshness = live
    ? gt("Live thread data")
    : hasSnapshot
      ? gt("Last known thread data")
      : synchronizing
        ? gt("Synchronizing thread data")
        : gt("Thread data unavailable");

  return (
    <section
      aria-label={gt("{label}, {environmentId}", { label: environment.label, environmentId })}
      className="min-w-0 rounded-lg border border-border"
    >
      <header className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 py-3">
        <div className="min-w-0">
          <h3 className="font-medium wrap-anywhere">{environment.label}</h3>
          <p className="font-mono text-xs wrap-anywhere text-muted-foreground">{environmentId}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2" aria-live="polite">
          <Badge variant="outline">{connectionStatusTitle(environment.connection, messages)}</Badge>
          <Badge variant={live ? "success" : "secondary"}>{freshness}</Badge>
        </div>
      </header>
      {threads.length > 0 ? (
        <ul className="divide-y divide-border border-t border-border">
          {threads.map((thread) => {
            const threadRef = scopeThreadRef(environmentId, thread.id);
            const projectTitle = projectTitles.get(
              scopedProjectKey({ environmentId, projectId: thread.projectId }),
            );
            return (
              <WorkspaceThreadRow
                key={scopedThreadKey(threadRef)}
                threadRef={threadRef}
                projectTitle={projectTitle}
                live={live}
                timestampFormat={timestampFormat}
              />
            );
          })}
        </ul>
      ) : live ? (
        <p className="border-t border-border px-4 py-3 text-sm text-muted-foreground">
          <T>No visible threads</T>
        </p>
      ) : null}
    </section>
  );
}

export function WorkspaceOverviewPage() {
  const gt = useGT();
  const [view, setView] = useState<WorkspaceView>("Overview");
  const timestampFormat = useClientSettings((settings) => settings.timestampFormat);
  const { environments, isReady } = useEnvironments();
  const projects = useProjects();
  const threads = useQuietThreadShells();
  const enabledEnvironments = environments.filter(
    ({ entry }) => entry.enabled && entry.unsupportedReason === undefined,
  );
  const projectTitles = new Map(
    projects.map(({ environmentId, id, title }) => [
      scopedProjectKey({ environmentId, projectId: id }),
      title,
    ]),
  );
  const threadsByEnvironment = new Map<EnvironmentId, EnvironmentThreadShell[]>();
  for (const thread of threads) {
    if (thread.archivedAt !== null || thread.deletedAt !== null) continue;
    const rows = threadsByEnvironment.get(thread.environmentId);
    if (rows) rows.push(thread);
    else threadsByEnvironment.set(thread.environmentId, [thread]);
  }
  const contentArea = workspaceAreaProps("workspace-overview", 1, gt("Workspace"));

  return (
    <SidebarInset className="h-dvh min-h-0 overflow-hidden">
      <WorkspacePageHeader electron={isElectron} className="border-b">
        <h1 className="truncate text-sm font-medium">
          <T>Workspace</T>
        </h1>
      </WorkspacePageHeader>
      <div {...contentArea} className="min-h-0 flex-1 overflow-y-auto">
        <WorkspacePageContainer width="wide">
          <WorkspaceNavigation view={view} onSelect={setView} />
          <div hidden={isEnvironmentView(view)}>
            <WorkspaceMission
              environments={enabledEnvironments}
              projects={projects}
              view={isEnvironmentView(view) ? "Overview" : view}
              onViewChange={setView}
            />
          </div>
          {isEnvironmentView(view) && (
            <EnvironmentTools environments={enabledEnvironments} view={view} threads={threads} />
          )}
          {(view === "Overview" || view === "Worktrees") && (
            <>
              <h2 className="text-lg font-semibold">
                <T>Native threads and worktree bindings</T>
              </h2>
              {enabledEnvironments.map((environment) => (
                <WorkspaceEnvironmentSection
                  key={environment.environmentId}
                  environment={environment}
                  threads={threadsByEnvironment.get(environment.environmentId) ?? []}
                  projectTitles={projectTitles}
                  timestampFormat={timestampFormat}
                />
              ))}
            </>
          )}
          {enabledEnvironments.length === 0 ? (
            isReady ? (
              <p className="text-sm text-muted-foreground">
                <T>Waiting for a workspace environment.</T>{" "}
                <Link
                  className="rounded-sm text-foreground underline underline-offset-4 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
                  to="/settings/connections"
                >
                  <T>Open environment settings</T>
                </Link>
              </p>
            ) : (
              <p className="text-sm text-muted-foreground" role="status">
                <T>Loading environments</T>
              </p>
            )
          ) : null}
        </WorkspacePageContainer>
      </div>
    </SidebarInset>
  );
}
