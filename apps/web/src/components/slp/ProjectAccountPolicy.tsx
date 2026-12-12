import { useAtomValue } from "@effect/atom-react";
import { createEnvironmentRpcCommand, squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import {
  AuthOrchestrationOperateScope,
  AuthProvidersManageScope,
  EnvironmentAuthorizationError,
  SlpCommandError,
  WS_METHODS,
  type EnvironmentId,
  type ServerProvider,
  type SlpPolicyReadback,
  type SlpPolicyUpdate,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { T, useGT } from "gt-react";
import { useLayoutEffect, useRef, useState } from "react";

import { environmentCatalog } from "../../connection/catalog";
import { connectionAtomRuntime } from "../../connection/runtime";
import { useProjects } from "../../state/entities";
import { useEnvironmentScope, useEnvironmentSessionId } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";

const readPolicy = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "slp:read-account-policy",
  tag: WS_METHODS.slpReadAccountPolicy,
});
const savePolicy = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "slp:set-account-policy",
  tag: WS_METHODS.slpSetAccountPolicy,
});
const options = { reportFailure: false, reportDefect: false };
type Catalog = readonly ServerProvider[];

export function ProjectAccountPolicy({ environmentId, providers }: {
  environmentId: EnvironmentId;
  providers: Catalog;
}) {
  const projects = useProjects().filter((p) =>
    p.environmentId === environmentId && !p.isScratch && !p.archivedAt);
  const [id, setId] = useState("");
  const project = projects.find((p) => p.id === id);
  const generation = useAtomValue(environmentCatalog.sessionGenerationAtom(environmentId));
  const session = useEnvironmentSessionId(environmentId);
  const manage = useEnvironmentScope(environmentId, AuthProvidersManageScope);
  const operate = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  return (
    <section className="grid gap-3 rounded-lg border border-border p-4 text-sm">
      <h2 className="font-medium"><T>Project account policy</T></h2>
      {!session || !generation ? <p><T>Account policy unavailable while disconnected.</T></p>
        : !manage || !operate ? <p><T>Provider management and orchestration permissions are required.</T></p>
        : (
          <>
            <label className="grid gap-1">
              <T>Policy project</T>
              <select className="min-w-0 rounded border bg-background p-2" value={project?.id ?? ""}
                onChange={(event) => setId(event.target.value)}>
                <option value=""><T>Choose an active project</T></option>
                {projects.map((p) => <option key={p.id} value={p.id}>{p.title} · {p.id}</option>)}
              </select>
            </label>
            {project && (
              <>
                <p className="wrap-anywhere">
                  <T>Current project model</T> · {project.defaultModelSelection
                    ? <code>{project.defaultModelSelection.instanceId} / {project.defaultModelSelection.model}</code>
                    : <T>None set</T>}
                </p>
                <PolicyRequest key={JSON.stringify([environmentId, generation, session, project.id])}
                  environmentId={environmentId} projectId={project.id} providers={providers} />
              </>
            )}
          </>
        )}
    </section>
  );
}

function PolicyRequest({ environmentId, projectId, providers }: {
  environmentId: EnvironmentId;
  projectId: string;
  providers: Catalog;
}) {
  const gt = useGT();
  const read = useAtomCommand(readPolicy, options);
  const save = useAtomCommand(savePolicy, options);
  const [snapshot, setSnapshot] = useState<SlpPolicyReadback | null>(null);
  const [message, setMessage] = useState("");
  const [loadId, setLoadId] = useState(0);
  const [conflict, setConflict] = useState(false);
  const [pending, setPending] = useState(false);
  const request = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => request.current?.abort(), []);

  async function submit(update?: SlpPolicyUpdate) {
    if (request.current) return;
    const controller = new AbortController();
    request.current = controller;
    const { signal } = controller;
    setPending(true);
    setMessage("");
    try {
      const result = update
        ? await save({ environmentId, input: update }, { signal })
        : await read({ environmentId, input: { projectId } }, { signal });
      if (signal.aborted) return;
      if (result._tag === "Failure") throw squashAtomCommandFailure(result);
      const value = result.value;
      if (value.projectId !== projectId || value.environmentId !== environmentId ||
        (update && value.principalId !== update.expectedPrincipalId)) throw new Error("Scope changed");
      setSnapshot(value);
      setConflict(false);
      setLoadId((id) => id + 1);
      if (update) setMessage(gt("Policy saved."));
    } catch (error) {
      if (signal.aborted) return;
      const code = Schema.is(SlpCommandError)(error) ? error.code : null;
      if (Schema.is(EnvironmentAuthorizationError)(error) || code === "SCOPE_DENIED") {
        setSnapshot(null);
        setMessage(gt("Access denied. An enrolled project Lead with both permissions is required."));
      } else if (code === "VERSION_CONFLICT") {
        setConflict(true);
        setMessage(gt("Another edit was saved. Reload the policy before editing again."));
      } else if (code === "VALIDATION_ERROR") {
        setMessage(gt("Check the provider order, model selection and concurrency."));
      } else {
        setMessage(gt("Policy unavailable or save unconfirmed. Reload to verify the current revision."));
      }
    } finally {
      if (!signal.aborted) {
        request.current = null;
        setPending(false);
      }
    }
  }

  return (
    <>
      <Button className="justify-self-start" variant="outline" disabled={pending}
        onClick={() => void submit()}>
        {snapshot ? <T>Reload policy and discard edits</T> : <T>Load account policy</T>}
      </Button>
      {message && <p role="status">{message}</p>}
      {snapshot && <PolicyForm key={loadId} snapshot={snapshot}
        providers={providers} pending={pending || conflict} onSave={(value) => void submit(value)} />}
    </>
  );
}

function toggle(ids: readonly string[], id: string) {
  return ids.includes(id) ? ids.filter((value) => value !== id) : [...ids, id];
}

export function PolicyForm({ snapshot, providers, pending, onSave }: {
  snapshot: SlpPolicyReadback;
  providers: Catalog;
  pending: boolean;
  onSave: (input: SlpPolicyUpdate) => void;
}) {
  const gt = useGT();
  const { policy } = snapshot;
  const [ordered, order] = useState<readonly string[]>(policy?.orderedIds ?? []);
  const [excluded, exclude] = useState<readonly string[]>(policy?.excludedIds ?? []);
  const [models, allow] = useState<readonly string[]>(policy?.allowedModels ?? []);
  const [limit, setLimit] = useState(String(policy?.maxConcurrent ?? 1));
  const native = providers.filter((p) => p.driver === "codex" || p.driver === "pi");
  const current = native.filter((p) => p.enabled && p.installed && p.status === "ready" &&
    p.auth.status === "authenticated" && p.availability !== "unavailable" &&
    !p.modelsIncomplete && !p.modelsRetained);
  const ids = new Set([...ordered, ...native.map((p) => p.instanceId)]);
  const catalog = new Set<string>(current.filter((p) => ordered.includes(p.instanceId))
    .flatMap((p) => p.models.map((model) => model.slug)));
  const maxConcurrent = Number(limit);
  const valid = ordered.length > 0 && models.length > 0 && Number.isSafeInteger(maxConcurrent) &&
    maxConcurrent >= 1 && ordered.every((id) => excluded.includes(id) || current.some((p) => p.instanceId === id)) &&
    models.every((model) => catalog.has(model) ||
      (excluded.length === ordered.length && policy?.allowedModels.includes(model)));
  const changed = !policy || policy.maxConcurrent !== maxConcurrent ||
    JSON.stringify([ordered, excluded, models]) !== JSON.stringify([policy.orderedIds, policy.excludedIds, policy.allowedModels]);

  return (
    <fieldset disabled={pending} className="grid min-w-0 gap-3">
      <legend className="mb-2 font-medium">{policy
        ? gt("Policy revision {revision}", { revision: policy.revision })
        : <T>No policy saved</T>}</legend>
      <p><T>Select native provider instances in priority order. Excluded instances stay in the list but receive no new assignments.</T></p>
      <p className="text-muted-foreground"><T>The server checks identity, model access and quota again before granting work.</T></p>
      {!ids.size && <p><T>No native provider instances available.</T></p>}
      {[...ids].map((id) => {
        const index = ordered.indexOf(id);
        const ready = current.some((p) => p.instanceId === id);
        return (
          <div key={id} className="flex flex-wrap items-center gap-3">
            <label className="wrap-anywhere">
              <input type="checkbox" checked={index >= 0} disabled={!ready && index < 0}
                onChange={() => {
                  order(toggle(ordered, id));
                  exclude(excluded.filter((value) => value !== id));
                }} /> {index >= 0 && index + 1 + ". "}<code>{id}</code>
            </label>
            {!ready && <T>Unavailable</T>}
            {index >= 0 && (
              <label>
                <input type="checkbox" checked={excluded.includes(id)}
                  onChange={() => exclude(toggle(excluded, id))} /> {gt("Exclude {id}", { id })}
              </label>
            )}
            {index > 0 && <Button variant="outline" size="sm" type="button"
              aria-label={gt("Move {id} up", { id })} onClick={() => {
                const next = ordered.filter((item) => item !== id);
                next.splice(index - 1, 0, id);
                order(next);
              }}><T>Move up</T></Button>}
          </div>
        );
      })}
      <h3 className="font-medium"><T>Allowed models</T></h3>
      {!catalog.size && <p><T>No current models from the selected providers.</T></p>}
      {[...new Set([...catalog, ...models])].map((model) => (
        <label key={model} className="wrap-anywhere">
          <input type="checkbox" checked={models.includes(model)}
            onChange={() => allow(toggle(models, model))} /> {model} {!catalog.has(model) && <T>Unavailable</T>}
        </label>
      ))}
      <label className="grid gap-1">
        <T>Maximum concurrent assignments</T>
        <input type="number" min={1} step={1} className="w-28 rounded border bg-background p-2"
          value={limit} onChange={(event) => setLimit(event.target.value)} />
      </label>
      <p><T>Saving replaces the project policy and blocks new work under previous grants. Sign-ins and the project default stay unchanged.</T></p>
      <Button className="justify-self-start" type="button" disabled={!valid || !changed || pending}
        onClick={() => onSave({
          projectId: snapshot.projectId, expectedPrincipalId: snapshot.principalId,
          expectedRevision: policy?.revision ?? null, orderedIds: ordered, excludedIds: excluded,
          allowedModels: models, maxConcurrent,
        })}><T>Save project policy</T></Button>
    </fieldset>
  );
}
