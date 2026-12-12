import { AuthProvidersManageScope, type EnvironmentId } from "@t3tools/contracts";
import { useEnvironmentScope } from "../../state/session";
import { AddManagedCodexAccountDialog } from "../settings/CodexSetupSection";
import { T, useGT } from "gt-react";
import { useEffect, useState } from "react";

import { Button } from "../ui/button";
import { Input } from "../ui/input";

interface CockpitSnapshot {
  ok: boolean;
  version: string;
  accounts: Array<{
    id: string;
    label: string;
    plan: string;
    current: boolean;
    windows: Array<{ label: string; remaining: number; resetAt?: number }>;
  }>;
  error?: string;
}

interface CockpitBridge {
  list(): Promise<CockpitSnapshot>;
  open(): Promise<boolean>;
}

export function desktopCockpit() {
  const bridge = (window as Window & { dreamingCockpit?: CockpitBridge }).dreamingCockpit;
  return typeof bridge?.list === "function" && typeof bridge.open === "function" ? bridge : null;
}

function resetTime(value: number | undefined) {
  if (value === undefined || !Number.isFinite(value) || value <= 0) return null;
  const time = new Date(value < 1e11 ? value * 1000 : value);
  return Number.isFinite(time.getTime()) ? time : null;
}

export function CockpitAccounts({ bridge, environmentId }: {
  readonly bridge: CockpitBridge;
  readonly environmentId: EnvironmentId;
}) {
  const canManage = useEnvironmentScope(environmentId, AuthProvidersManageScope);
  const [selected, setSelected] = useState<string | null>(null);
  const gt = useGT();
  const [snapshot, setSnapshot] = useState<CockpitSnapshot | null>(null);
  const [query, setQuery] = useState("");
  const [refresh, setRefresh] = useState(0);
  const [loading, setLoading] = useState(true);
  const [opening, setOpening] = useState(false);
  const [openFailed, setOpenFailed] = useState(false);

  useEffect(() => {
    const refreshOnFocus = () => setRefresh((value) => value + 1);
    window.addEventListener("focus", refreshOnFocus);
    return () => window.removeEventListener("focus", refreshOnFocus);
  }, []);

  useEffect(() => {
    let active = true;
    setLoading(true);
    void bridge.list().then(
      (result) => {
        if (!active) return;
        setSnapshot(result.ok ? result : null);
        setLoading(false);
      },
      () => {
        if (!active) return;
        setSnapshot(null);
        setLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [bridge, refresh]);

  async function openCockpit() {
    setOpening(true);
    setOpenFailed(false);
    try {
      setOpenFailed(!(await bridge.open()));
    } catch {
      setOpenFailed(true);
    } finally {
      setOpening(false);
    }
  }

  const search = query.trim().toLocaleLowerCase();
  const accounts = (snapshot?.accounts ?? [])
    .filter(({ label, plan }) =>
      [label, plan].some((text) => text.toLocaleLowerCase().includes(search)),
    )
    .sort((a, b) => Number(b.current) - Number(a.current));

  return (
    <section aria-label="Cockpit" className="space-y-3 rounded-lg border border-border p-4 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="font-semibold">
          Cockpit · Codex {snapshot && <span>({accounts.length}/{snapshot.accounts.length})</span>}
          {snapshot?.version && (
            <span className="ml-2 text-xs font-normal text-muted-foreground">
              {snapshot.version}
            </span>
          )}
        </h2>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={loading}
            onClick={() => setRefresh((value) => value + 1)}
          >
            {loading ? <T>Refreshing…</T> : <T>Refresh Cockpit</T>}
          </Button>
          <Button type="button" size="sm" disabled={opening} onClick={() => void openCockpit()}>
            <T>Open Cockpit</T>
          </Button>
        </div>
      </div>
      <p className="text-muted-foreground">
        <T>
          Manage accounts in Cockpit. Quotas are cached. To use a profile here, sign in separately
          with the same ChatGPT account. Your organization’s access policy still applies.
        </T>
      </p>
      {canManage && selected && (
        <AddManagedCodexAccountDialog
          key={selected}
          initialName={selected}
          environmentId={environmentId}
          onClose={() => setSelected(null)}
        />
      )}
      {openFailed && (
        <p role="alert" className="text-destructive">
          <T>Could not open Cockpit. Check that it is installed on this device.</T>
        </p>
      )}
      {!snapshot ? (
        <p role="status" className="text-muted-foreground">
          {loading ? <T>Reading Cockpit accounts…</T> : <T>Cockpit accounts are unavailable.</T>}
        </p>
      ) : snapshot.accounts.length === 0 ? (
        <p role="status">
          <T>No accounts reported. Open Cockpit to sign in.</T>
        </p>
      ) : (
        <>
          <Input
            nativeInput
            type="search"
            aria-label={gt("Search Cockpit accounts")}
            placeholder={gt("Search by account or plan")}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
          {accounts.length === 0 && (
            <p role="status">
              <T>No Cockpit accounts match this search.</T>
            </p>
          )}
          <ul className="grid max-h-96 gap-3 overflow-y-auto lg:grid-cols-2" aria-busy={loading}>
            {accounts.map((account) => (
              <li key={account.id} className="min-w-0 space-y-3 rounded-md bg-muted/40 p-3">
                <div className="flex flex-wrap items-center gap-2">
                  <h3 className="font-medium wrap-anywhere">{account.label}</h3>
                  <span className="text-xs text-muted-foreground">{account.plan}</span>
                  {canManage && (
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      className="ml-auto"
                      onClick={() => setSelected("Cockpit " + account.id.slice(0, 6))}
                    >
                      <T>Sign in here</T>
                    </Button>
                  )}
                  {account.current && (
                    <span className="rounded-full bg-primary/10 px-2 py-0.5 text-xs font-medium">
                      <T>Current in Cockpit</T>
                    </span>
                  )}
                </div>
                {account.windows.length === 0 && (
                  <p className="text-muted-foreground">
                    <T>Quota unknown</T>
                  </p>
                )}
                {account.windows.map(({ label, remaining, resetAt }, index) => {
                  const reset = resetTime(resetAt);
                  const valid = Number.isFinite(remaining) && remaining >= 0 && remaining <= 100;
                  return (
                    <div className="grid gap-1" key={label + index}>
                      <div className="flex flex-wrap justify-between gap-x-2">
                        <span>{label}</span>
                        <span className="font-medium tabular-nums">
                          {valid ? (
                            gt("{percent}% remaining", { percent: Number(remaining.toFixed(2)) })
                          ) : (
                            <T>Quota unknown</T>
                          )}
                        </span>
                      </div>
                      {valid && (
                        <progress
                          aria-label={gt("{window} quota remaining", { window: label })}
                          className="h-1.5 w-full overflow-hidden rounded-full accent-primary"
                          value={remaining}
                          max={100}
                        />
                      )}
                      {reset && (
                        <time
                          className="text-xs text-muted-foreground"
                          dateTime={reset.toISOString()}
                        >
                          {gt("Reported reset {reset}", { reset: reset.toLocaleString() })}
                        </time>
                      )}
                    </div>
                  );
                })}
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}
