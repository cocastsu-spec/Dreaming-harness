import { useAtomRefresh, useAtomValue } from "@effect/atom-react";
import {
  createEnvironmentCommand,
  createEnvironmentQueryAtomFamily,
} from "@t3tools/client-runtime/state/runtime";
import { executeConnectedEnvironmentHttpRequest } from "@t3tools/client-runtime/state/environmentHttpAuth";
import {
  AuthEnvironmentMaintainScope,
  AuthOrchestrationOperateScope,
  AuthSettingsWriteScope,
  type EnvironmentId,
  type SlpContributionAction,
  type SlpContributionOutcome,
  type SlpContributionRequest,
  type SlpContributionSnapshot,
  type SlpContributionToolGrant,
  type ThreadId,
} from "@t3tools/contracts";
import { AsyncResult } from "effect/reactivity";
import { msg, T, useGT, useMessages } from "gt-react";
import { useState } from "react";

import { connectionAtomRuntime } from "../../connection/runtime";
import { randomUUID } from "../../lib/utils";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "../ui/select";

const snapshotAtom = createEnvironmentQueryAtomFamily(connectionAtomRuntime, {
  label: "environment-data:slp:contributions",
  staleTimeMs: 10_000,
  execute: (_input: null) => executeConnectedEnvironmentHttpRequest({
    group: "slpContributions",
    method: "GET",
    url: (urls) => urls.snapshot(),
    timeoutMs: 10_000,
    request: ({ client, headers }) => client.snapshot({ headers }),
  }),
});
const changeContribution = createEnvironmentCommand(connectionAtomRuntime, {
  label: "environment-data:slp:change-contribution",
  execute: (payload: SlpContributionRequest) => executeConnectedEnvironmentHttpRequest({
    group: "slpContributions",
    method: "POST",
    url: (urls) => urls.command(),
    timeoutMs: 30_000,
    request: ({ client, headers }) => client.command({ headers, payload }),
  }),
});
const setToolGrant = createEnvironmentCommand(connectionAtomRuntime, {
  label: "environment-data:slp:contribution-tool-grant",
  execute: (payload: SlpContributionToolGrant) => executeConnectedEnvironmentHttpRequest({
    group: "slpContributions",
    method: "POST",
    url: (urls) => urls.setToolGrant(),
    timeoutMs: 10_000,
    request: ({ client, headers }) => client.setToolGrant({ headers, payload }),
  }),
});

const states = {
  DISABLED: msg("Disabled"),
  BLOCKED: msg("Blocked"),
  READY: msg("Ready"),
  DRAINING: msg("Draining"),
  DEGRADED: msg("Degraded"),
  REMOVED: msg("Removed"),
} satisfies Record<SlpContributionSnapshot["state"], string>;

const outcomes = {
  APPLIED: msg("Change applied"),
  NO_CHANGE: msg("No change needed"),
  UNKNOWN_CONTRIBUTION: msg("This contribution is absent from the packaged release."),
  MISSING_DEPENDENCY: msg("Enable the required contribution before retrying."),
  DEPENDENT_ACTIVE: msg("Disable the dependent contribution first."),
  BACKEND_UNAVAILABLE: msg("The worker could not pass its backend probe."),
  ROLLBACK_DATA_WRITTEN: msg("Rollback is blocked because records were created after the upgrade."),
  INVOCATION_UNCERTAIN: msg("A write outcome needs reconciliation before changing versions."),
  OPERATION_CONFLICT: msg("This operation key was already used for a different request."),
  INTERRUPTED: msg("An interrupted migration left the previous version available."),
} satisfies Record<SlpContributionOutcome, string>;

const actionLabels = {
  enable: msg("Enable"),
  disable: msg("Disable"),
  remove: msg("Remove"),
  upgrade: msg("Upgrade"),
  rollback: msg("Rollback"),
} satisfies Record<SlpContributionAction, string>;

function actionsOf(row: SlpContributionSnapshot): readonly SlpContributionAction[] {
  switch (row.state) {
    case "DRAINING":
      return [];
    case "READY":
      return [
        "disable",
        ...(row.packagedVersion > (row.activeVersion ?? 0) ? ["upgrade" as const] : []),
        ...(row.rollbackVersion !== null ? ["rollback" as const] : []),
        "remove",
      ];
    case "REMOVED":
      return ["enable"];
    default:
      return ["enable", "remove"];
  }
}

export function ContributionRows({
  rows, canManage, pending, onAction,
}: {
  readonly rows: readonly SlpContributionSnapshot[];
  readonly canManage: boolean;
  readonly pending: SlpContributionRequest | null;
  readonly onAction: (id: string, action: SlpContributionAction) => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  return (
    <ul className="divide-y divide-border">
      {rows.map((row) => (
        <li key={row.id} className="space-y-2 px-4 py-3" aria-label={row.label}>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <h4 className="text-sm font-medium">{row.label}</h4>
              <Badge variant={row.state === "READY" ? "success" : "secondary"}>{messages(states[row.state])}</Badge>
              {row.activeVersion !== null && <span className="text-xs text-muted-foreground">{gt("Version {version}", { version: row.activeVersion })}</span>}
            </div>
            {canManage && (
              <div className="flex flex-wrap gap-1">
                {actionsOf(row).map((action) => (
                  <Button
                    key={action}
                    size="sm"
                    variant="outline"
                    disabled={pending !== null}
                    aria-label={gt("{action} {module}", { action: messages(actionLabels[action]), module: row.label })}
                    onClick={() => onAction(row.id, action)}
                  >
                    {messages(actionLabels[action])}
                  </Button>
                ))}
              </div>
            )}
          </div>
          {row.dependencies.length > 0 && (
            <p className="text-xs text-muted-foreground">
              {gt("Requires {dependencies}", {
                dependencies: row.dependencies.map((id) => rows.find((entry) => entry.id === id)?.label ?? id).join(", "),
              })}
            </p>
          )}
          {row.reason !== null && <p className="text-sm">{messages(outcomes[row.reason])}</p>}
          {row.migration === "PREPARING" && <p className="text-sm"><T>Preparing a data copy</T></p>}
          {row.migration === "INTERRUPTED" && <p className="text-sm">{messages(outcomes.INTERRUPTED)}</p>}
          {row.tools.length > 0 && (
            <p className="text-xs text-muted-foreground">
              {gt("Tools available with a grant {tools}", { tools: row.tools.map((tool) => tool.name).join(", ") })}
            </p>
          )}
        </li>
      ))}
    </ul>
  );
}

function ToolGrantControls({
  environmentId, rows, threads,
}: {
  readonly environmentId: EnvironmentId;
  readonly rows: readonly SlpContributionSnapshot[];
  readonly threads: readonly { readonly id: ThreadId; readonly title: string }[];
}) {
  const gt = useGT();
  const [threadId, setThread] = useState<ThreadId | null>(null);
  const [toolId, setTool] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState<"APPLIED" | "DENIED" | null>(null);
  const send = useAtomCommand(setToolGrant);
  const tools = rows.flatMap((row) => row.tools.map((tool) => ({ ...tool, label: row.label })));
  if (tools.length === 0 || threads.length === 0) return null;
  const thread = threads.find((item) => item.id === threadId);
  const tool = tools.find((item) => item.id === toolId);
  const change = async (enabled: boolean) => {
    if (thread === undefined || tool === undefined) return;
    setPending(true);
    setStatus(null);
    const result = await send({ environmentId, input: { threadId: thread.id, toolId: tool.id, enabled } });
    setStatus(result._tag === "Success" ? result.value.status : "DENIED");
    setPending(false);
  };
  return (
    <div className="space-y-2 border-t border-border px-4 py-3">
      <h4 className="text-sm font-medium"><T>Assignment tool access</T></h4>
      <div className="flex flex-wrap items-center gap-2">
        <Select value={thread?.id ?? null} onValueChange={(id) => setThread(threads.find((item) => item.id === id)?.id ?? null)}>
          <SelectTrigger aria-label={gt("Assignment thread")}><SelectValue placeholder={gt("Assignment thread")} /></SelectTrigger>
          <SelectContent>
            {threads.map((item) => <SelectItem key={item.id} value={item.id}>{item.title}</SelectItem>)}
          </SelectContent>
        </Select>
        <Select value={tool?.id ?? null} onValueChange={(id) => setTool(id)}>
          <SelectTrigger aria-label={gt("Contribution tool")}><SelectValue placeholder={gt("Contribution tool")} /></SelectTrigger>
          <SelectContent>
            {tools.map((item) => <SelectItem key={item.id} value={item.id}>{item.label} · {item.name}</SelectItem>)}
          </SelectContent>
        </Select>
        <Button size="sm" variant="outline" disabled={pending || !thread || !tool} onClick={() => void change(true)}><T>Grant</T></Button>
        <Button size="sm" variant="outline" disabled={pending || !thread || !tool} onClick={() => void change(false)}><T>Revoke</T></Button>
      </div>
      {status !== null && (
        <p className="text-sm" role="status">
          {status === "APPLIED" ? <T>Tool access updated.</T> : <T>The selected thread has no active assignment or the tool is unavailable.</T>}
        </p>
      )}
    </div>
  );
}

function ConnectedContributions({
  environmentId, threads, canManage, canGrant,
}: {
  readonly environmentId: EnvironmentId;
  readonly threads: readonly { readonly id: ThreadId; readonly title: string }[];
  readonly canManage: boolean;
  readonly canGrant: boolean;
}) {
  const gt = useGT();
  const messages = useMessages();
  const atom = snapshotAtom({ environmentId, input: null });
  const current = useAtomValue(atom);
  const refresh = useAtomRefresh(atom);
  const send = useAtomCommand(changeContribution);
  const [pending, setPending] = useState<SlpContributionRequest | null>(null);
  const [retry, setRetry] = useState<SlpContributionRequest | null>(null);
  const [result, setResult] = useState<SlpContributionOutcome | null>(null);
  const change = async (request: SlpContributionRequest) => {
    setPending(request);
    setRetry(null);
    setResult(null);
    const reply = await send({ environmentId, input: request });
    if (reply._tag === "Success") setResult(reply.value.outcome);
    else setRetry(request);
    setPending(null);
    refresh();
  };

  return (
    <section className="border-t border-border" aria-label={gt("Contributions")}>
      <header className="flex items-center justify-between gap-2 px-4 py-3">
        <h4 className="text-sm font-medium"><T>Contributions</T></h4>
        <Button size="sm" variant="outline" onClick={refresh}><T>Refresh status</T></Button>
      </header>
      {AsyncResult.isSuccess(current) ? (
        <>
          <ContributionRows rows={current.value} canManage={canManage} pending={pending}
            onAction={(id, action) => void change({ id, action, key: randomUUID() })} />
          {canGrant && <ToolGrantControls environmentId={environmentId} rows={current.value} threads={threads} />}
        </>
      ) : (
        <p className="px-4 pb-3 text-sm text-muted-foreground" role="status">
          {AsyncResult.isFailure(current) ? <T>Contribution status is unavailable.</T> : <T>Loading contribution status</T>}
        </p>
      )}
      {pending !== null && <p className="px-4 pb-3 text-sm" role="status"><T>Applying contribution change</T></p>}
      {result !== null && <p className="px-4 pb-3 text-sm" role="status">{messages(outcomes[result])}</p>}
      {retry !== null && (
        <div className="flex flex-wrap items-center gap-2 px-4 pb-3 text-sm" role="status">
          <T>Could not confirm the change.</T>
          {canManage && <Button size="sm" variant="outline" onClick={() => void change(retry)}><T>Retry request</T></Button>}
        </div>
      )}
    </section>
  );
}

export function ContributionsPanel({
  environmentId, connected, threads,
}: {
  readonly environmentId: EnvironmentId;
  readonly connected: boolean;
  readonly threads: readonly { readonly id: ThreadId; readonly title: string }[];
}) {
  const canRead = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const canManage = useEnvironmentScope(environmentId, AuthEnvironmentMaintainScope);
  const canOperate = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  if (!connected || !canRead) return null;
  return <ConnectedContributions environmentId={environmentId} threads={threads}
    canManage={canManage} canGrant={canManage && canOperate} />;
}
