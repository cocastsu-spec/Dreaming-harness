import { useAtomValue } from "@effect/atom-react";
import { toServerClock } from "@t3tools/client-runtime/clock";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import {
  AuthOrchestrationReadScope,
  type EnvironmentId,
  type ProviderInstanceId,
  type ServerProvider,
  type UsageLimitSourceSnapshot,
} from "@t3tools/contracts";
import { normalizeAccountQuota, type SlpAccountQuota } from "@t3tools/contracts/slpAccounts";
import { formatDuration } from "@t3tools/shared/usageLimitsCopy";
import { T, useGT, useMessages } from "gt-react";
import { useEffect, useState } from "react";

import { environmentPresentations } from "../../state/presentation";
import { localEnvironmentIdAtom } from "../../state/primaryEnvironment";
import { serverEnvironment } from "../../state/server";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { CockpitAccounts, desktopCockpit } from "./CockpitAccounts";
import { ProjectAccountPolicy } from "./ProjectAccountPolicy";

function AccountQuota({ quota }: { readonly quota: SlpAccountQuota }) {
  const gt = useGT();
  const m = useMessages();
  return (
    <div className="mt-3 space-y-2 text-sm">
      {quota.state === "unknown" ? (
        <p className="text-muted-foreground">
          <T>Quota unknown</T>
        </p>
      ) : null}
      {quota.state === "stale" ? (
        <p className="text-muted-foreground">
          <T>Stale quota</T>
        </p>
      ) : null}
      {quota.issue === "source-error" ? (
        <p className="text-muted-foreground">
          <T>The quota source could not be read.</T>
        </p>
      ) : null}
      {quota.issue === "unsupported" ? (
        <p className="text-muted-foreground">
          <T>This provider does not report quota.</T>
        </p>
      ) : null}
      {quota.zeroSpendCap ? (
        <p className="text-muted-foreground">
          <T>Monthly spend cap is zero.</T>
        </p>
      ) : null}
      {quota.observedAt !== null && quota.ageMs !== null ? (
        <p className="text-muted-foreground">
          <time dateTime={quota.observedAt} title={new Date(quota.observedAt).toLocaleString()}>
            {gt("Observed {age} ago", { age: formatDuration(quota.ageMs, m) })}
          </time>
        </p>
      ) : null}
      {quota.windows.length > 0 ? (
        <ul className="divide-y divide-border rounded-md border border-border">
          {quota.windows.map((window) => (
            <li className="space-y-1 px-3 py-2" key={window.id}>
              <div className="flex flex-wrap items-baseline justify-between gap-x-4">
                <span>{window.label}</span>
                <span className="font-medium tabular-nums">
                  {gt("{percent}% remaining", {
                    percent: Number(window.remainingPercent.toFixed(2)),
                  })}
                </span>
              </div>
              {window.modelIds?.length ? (
                <p className="text-xs text-muted-foreground">{window.modelIds.join(", ")}</p>
              ) : null}
              {window.resetsAt !== undefined ? (
                <p className="text-xs text-muted-foreground">
                  <time dateTime={window.resetsAt}>
                    {gt("Reported reset {reset}", {
                      reset: new Date(window.resetsAt).toLocaleString(),
                    })}
                  </time>
                  {window.resetElapsed ? (
                    <>
                      {" "}
                      · <T>Awaiting a new observation</T>
                    </>
                  ) : null}
                </p>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

function NativeAccount({
  provider,
  now,
  refreshProvider,
}: {
  readonly provider: ServerProvider;
  readonly now: number;
  readonly refreshProvider?: ((id: ProviderInstanceId) => Promise<void>) | undefined;
}) {
  const gt = useGT();
  const [refresh, setRefresh] = useState<"idle" | "running" | "failed">("idle");
  const name = provider.displayName ?? provider.instanceId;
  const accountLabel = name === provider.instanceId ? name : `${name}, ${provider.instanceId}`;
  const quota = normalizeAccountQuota(provider.usageLimits, now, refresh === "failed");
  const auth = provider.auth.status;
  const onRefresh = async () => {
    if (refreshProvider === undefined || refresh === "running") return;
    setRefresh("running");
    try {
      await refreshProvider(provider.instanceId);
      setRefresh("idle");
    } catch {
      setRefresh("failed");
    }
  };

  return (
    <article aria-label={accountLabel} className="min-w-0 rounded-lg border border-border p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <h3 className="break-words font-semibold">{name}</h3>
          <p className="break-words text-sm text-muted-foreground">
            {provider.driver}
            {name === provider.instanceId ? null : ` · ${provider.instanceId}`}
          </p>
        </div>
        {refreshProvider !== undefined && provider.enabled ? (
          <Button
            aria-label={gt("Refresh {account}", { account: accountLabel })}
            disabled={refresh === "running"}
            onClick={() => void onRefresh()}
            size="sm"
            variant="outline"
          >
            {refresh === "running" ? <T>Refreshing…</T> : <T>Refresh</T>}
          </Button>
        ) : null}
      </div>
      <p className="mt-2 text-sm text-muted-foreground">
        {!provider.enabled ? (
          <T>Disabled</T>
        ) : auth === "authenticated" ? (
          <T>Authenticated</T>
        ) : auth === "unauthenticated" ? (
          <T>Sign-in needed</T>
        ) : (
          <T>Authentication unknown</T>
        )}
      </p>
      {refresh === "failed" ? (
        <p role="status" className="mt-2 text-sm text-destructive">
          <T>Refresh failed</T>
        </p>
      ) : null}
      <AccountQuota quota={quota} />
      {provider.models.length > 0 && !provider.modelsIncomplete && !provider.modelsRetained ? (
        <details className="mt-3 text-sm">
          <summary className="cursor-pointer">
            <T>Available models</T>
          </summary>
          <ul className="mt-1 space-y-1 text-muted-foreground">
            {provider.models.map((model) => (
              <li key={model.slug}>{model.name}</li>
            ))}
          </ul>
        </details>
      ) : null}
    </article>
  );
}

function QuotaSource({
  source,
  now,
}: {
  readonly source: UsageLimitSourceSnapshot;
  readonly now: number;
}) {
  const quotaAccounts = source.quotaAccounts ?? source.lastKnownHttpQuota?.accounts;
  const quotaObservedAt =
    source.quotaAccounts === undefined
      ? (source.lastKnownHttpQuota?.observedAt ?? source.checkedAt)
      : source.checkedAt;
  return (
    <section className="space-y-3">
      <h3 className="font-semibold">{source.label}</h3>
      {source.error !== undefined ? (
        <p className="text-sm text-muted-foreground">
          <T>The quota source could not be read.</T>
        </p>
      ) : null}
      <div className="grid gap-3 lg:grid-cols-2">
        {source.accounts.map((account) => (
          <article key={account.id} className="min-w-0 rounded-lg border border-border p-4">
            <h4 className="break-words font-medium">{account.id}</h4>
            <p className="text-sm text-muted-foreground">{account.driver}</p>
            <AccountQuota
              quota={normalizeAccountQuota(account.usageLimits, now, source.error !== undefined)}
            />
          </article>
        ))}
        {quotaAccounts?.map((account) => (
          <article key={account.id} className="min-w-0 rounded-lg border border-border p-4">
            <h4 className="break-words font-medium">{account.label}</h4>
            <AccountQuota
              quota={normalizeAccountQuota(
                { checkedAt: quotaObservedAt, windows: account.windows },
                now,
                source.error !== undefined,
              )}
            />
          </article>
        ))}
      </div>
    </section>
  );
}

export function AccountsList({
  providers,
  sources,
  now,
  refreshProvider,
}: {
  readonly providers: readonly ServerProvider[];
  readonly sources: readonly UsageLimitSourceSnapshot[];
  readonly now: number;
  readonly refreshProvider?: ((id: ProviderInstanceId) => Promise<void>) | undefined;
}) {
  return (
    <div className="space-y-5">
      <section className="space-y-3">
        <h2 className="text-sm font-medium">
          <T>Provider instances</T>
        </h2>
        {providers.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            <T>No provider instances reported.</T>
          </p>
        ) : null}
        <div className="grid gap-3 lg:grid-cols-2">
          {providers.map((provider) => (
            <NativeAccount
              key={provider.instanceId}
              provider={provider}
              now={now}
              refreshProvider={refreshProvider}
            />
          ))}
        </div>
      </section>
      {sources.length > 0 ? (
        <section className="space-y-3">
          <h2 className="text-sm font-medium">
            <T>External quota sources</T>
          </h2>
          {sources.map((source) => (
            <QuotaSource key={source.id} source={source} now={now} />
          ))}
        </section>
      ) : null}
    </div>
  );
}

export function AccountsPanel({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const presentation = useAtomValue(
    environmentPresentations.presentationsWithProvidersAtom,
    (state) => state.get(environmentId),
  );
  const localEnvironmentId = useAtomValue(localEnvironmentIdAtom);
  const canRefresh = useEnvironmentScope(environmentId, AuthOrchestrationReadScope);
  const refreshProviders = useAtomCommand(serverEnvironment.refreshProviders, {
    reportFailure: false,
  });
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const interval = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(interval);
  }, []);
  const config = presentation?.serverConfig;
  const cockpit =
    canRefresh &&
    environmentId === localEnvironmentId &&
    presentation?.connection.phase === "connected" &&
    presentation.entry.enabled &&
    presentation.entry.unsupportedReason === undefined &&
    typeof window !== "undefined"
      ? desktopCockpit()
      : null;
  return (
    <div key={environmentId} className="space-y-5">
      {cockpit && <CockpitAccounts bridge={cockpit} environmentId={environmentId} />}
      {config && presentation?.connection.phase === "connected" && presentation.entry.enabled &&
        presentation.entry.unsupportedReason === undefined && (
          <ProjectAccountPolicy environmentId={environmentId} providers={config.providers} />
        )}
      {config == null ? (
        <p role="status" className="text-sm text-muted-foreground">
          <T>Waiting for account information from the environment.</T>
        </p>
      ) : (
        <AccountsList
          now={toServerClock(environmentId, now)}
          providers={config.providers}
          sources={config.usageLimitSources ?? []}
          refreshProvider={
            canRefresh && presentation?.connection.phase === "connected"
              ? async (instanceId) => {
                  const result = await refreshProviders({ environmentId, input: { instanceId } });
                  if (result._tag === "Failure") throw squashAtomCommandFailure(result);
                  setNow(Date.now());
                }
              : undefined
          }
        />
      )}
    </div>
  );
}
