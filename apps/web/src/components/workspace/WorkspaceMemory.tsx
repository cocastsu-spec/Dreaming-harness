import {
  type EnvironmentId,
  SlpId,
  SlpMemoryKind,
  SlpMemoryHit,
  type SlpMemoryReceipt,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { T, useGT } from "gt-react";
import { type FormEvent, useLayoutEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { useProjects } from "../../state/entities";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Textarea } from "../ui/textarea";
import {
  type MemoryAction,
  type MemoryResult,
  readWorkspaceMissionIdentity,
  requestWorkspaceMemory,
  useWorkspaceMissionAccess,
} from "./workspaceMissionClient";

const isMemoryHit = Schema.is(SlpMemoryHit);
const validId = Schema.is(SlpId);
const validKind = Schema.is(SlpMemoryKind);
const selectStyle =
  "min-w-0 rounded-md border border-border bg-background px-3 py-2 focus-visible:ring-2 focus-visible:ring-ring";
type Hit = typeof SlpMemoryHit.Type;
type Receipt = typeof SlpMemoryReceipt.Type;
type Write = Extract<MemoryAction, { type: "ingest" | "correct" }>;
type Target = {
  environmentId: EnvironmentId;
  projectId: string;
  connection: string;
  canWrite: boolean;
};

export function WorkspaceMemory({ environmentId }: { environmentId: EnvironmentId }) {
  const access = useWorkspaceMissionAccess(environmentId);
  const gt = useGT();
  const projects = useProjects().filter(
    (p) => p.environmentId === environmentId && !p.isScratch && !p.archivedAt && validId(p.id),
  );
  const [selected, setSelected] = useState("");
  const project = projects.find((p) => p.id === selected);
  if (!access.connection)
    return (
      <p role="status">
        {access.denied ? (
          <T>Memory access denied.</T>
        ) : (
          <T>Waiting for an authenticated connection.</T>
        )}
      </p>
    );
  if (!projects.length)
    return (
      <p role="status">
        <T>Open a project in this environment to use Memory.</T>
      </p>
    );
  return (
    <>
      <label className="grid gap-2">
        <T>Memory project</T>
        <select
          className={selectStyle}
          value={project?.id ?? ""}
          onChange={(e) => setSelected(e.target.value)}
        >
          <option value="">{gt("Select a project")}</option>
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              {p.title} · {p.id}
            </option>
          ))}
        </select>
      </label>
      {project && (
        <MemoryScope
          key={JSON.stringify([environmentId, project.id, access.connection, access.canCreate])}
          environmentId={environmentId}
          projectId={project.id}
          connection={access.connection}
          canWrite={access.canCreate}
        />
      )}
    </>
  );
}

function MemoryScope(target: Target) {
  const { environmentId, projectId, connection } = target;
  const [scopeId, setScopeId] = useState("");
  const [principal, setPrincipal] = useState<string | null>(null);
  useLayoutEffect(() => {
    const controller = new AbortController();
    void readWorkspaceMissionIdentity(environmentId, { projectId, connection }, controller.signal)
      .then((result) => {
        if (!controller.signal.aborted)
          setPrincipal(
            result.status === "ok" && result.value.projectId === projectId
              ? result.value.principalId
              : "",
          );
      })
      .catch(() => {
        if (!controller.signal.aborted) setPrincipal("");
      });
    return () => controller.abort();
  }, [environmentId, projectId, connection]);
  if (!principal)
    return (
      <p role="status">
        {principal === null ? (
          <T>Checking the project identity…</T>
        ) : (
          <T>Project identity unavailable. Reselect the project to retry.</T>
        )}
      </p>
    );
  return (
    <>
      <label className="grid gap-2">
        <T>Memory scope ID</T>
        <Input
          autoComplete="off"
          maxLength={256}
          value={scopeId}
          onChange={(e) => setScopeId(e.target.value)}
        />
      </label>
      <p className="text-muted-foreground">
        <T>
          Use the scope and source IDs supplied by the project operator. The server checks each
          request.
        </T>
      </p>
      {scopeId && !validId(scopeId) && (
        <p role="alert">
          <T>Enter a valid scope ID without spaces.</T>
        </p>
      )}
      {validId(scopeId) && (
        <MemoryRecords key={scopeId} {...target} scopeId={scopeId} principalId={principal} />
      )}
    </>
  );
}

function instant(value: number) {
  const time = new Date(value);
  return Number.isNaN(time.getTime()) ? String(value) : time.toISOString();
}

function RecordDetails({ row }: { row: Hit | Receipt }) {
  return (
    <article className="grid min-w-0 gap-2 rounded-md border border-border p-3 wrap-anywhere">
      <h4 className="font-medium">
        {row.kind} · <code>{row.recordId}</code> · v{row.version}
      </h4>
      {isMemoryHit(row) && <p className="whitespace-pre-wrap">{row.content}</p>}
      <p>
        <T>Observed</T> {instant(row.observedAt)} · <T>Recorded</T> {instant(row.recordedAt)}
      </p>
      <p>
        {row.effectiveFrom === null ? (
          <T>Effective time unspecified</T>
        ) : (
          <>
            <T>Effective from</T> {instant(row.effectiveFrom)}
            {row.effectiveTo !== null && (
              <>
                {" "}
                · <T>Until (exclusive)</T> {instant(row.effectiveTo)}
              </>
            )}
          </>
        )}
      </p>
      {row.conflictKey && (
        <p>
          <T>Conflict key</T> · {row.conflictKey}
        </p>
      )}
      <details>
        <summary className="cursor-pointer">
          <T>Sources and receipt</T>
        </summary>
        <ul>
          {row.sourceRefs.map((ref) => (
            <li key={ref.artifactId} className="my-2">
              {ref.artifactId} · {ref.locator} · {instant(ref.capturedAt)} · <T>Grant revision</T>{" "}
              {ref.grantRevision}
              {ref.producerRunId && <> · {ref.producerRunId}</>}
              <br />
              <code>{ref.sourceDigest}</code>
            </li>
          ))}
        </ul>
        <p>
          <T>Operation</T> · <code>{row.operationId}</code>
        </p>
        <p>
          <T>Accepted digest</T> · <code>{row.acceptedDigest}</code>
        </p>
        <p>
          <T>Manifest revision</T> {row.manifestRevision} · <T>Scope revision</T>{" "}
          {row.scopeRevision}
        </p>
      </details>
    </article>
  );
}

function MemoryRecords({
  environmentId,
  projectId,
  connection,
  scopeId,
  principalId,
  canWrite,
}: Target & { scopeId: string; principalId: string }) {
  const gt = useGT();
  const active = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<MemoryResult | null>(null);
  const [retry, setRetry] = useState<Write | null>(null);
  const [editing, setEditing] = useState<Hit | null>(null);
  const [invalid, setInvalid] = useState("");
  const [draft, setDraft] = useState(0);
  const target = { projectId, scopeId };
  useLayoutEffect(() => () => active.current?.abort(), []);
  async function send(action: MemoryAction) {
    if (active.current || (retry && action !== retry)) return;
    const controller = new AbortController();
    active.current = controller;
    setBusy(true);
    setInvalid("");
    setResult(null);
    const response: MemoryResult = await requestWorkspaceMemory(
      environmentId,
      { connection, principalId },
      action,
      controller.signal,
    ).catch(() => ({ status: "error" as const, code: "UNAVAILABLE" as const }));
    if (controller.signal.aborted) return;
    active.current = null;
    setBusy(false);
    const write = action.type === "ingest" || action.type === "correct";
    if (response.status === "error") {
      const uncertain = [
        "OUTCOME_UNCERTAIN",
        "STORE_ERROR",
        "BACKEND_UNAVAILABLE",
        "UNAVAILABLE",
      ].includes(response.code);
      setRetry(uncertain && write ? action : null);
      if (response.code === "SCOPE_DENIED" || response.code === "VERSION_CONFLICT") {
        setEditing(null);
        setDraft((n) => n + 1);
      }
    } else {
      setRetry(null);
      setEditing(null);
      if (write) setDraft((n) => n + 1);
    }
    setResult(response);
  }
  function query(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const asOf = String(data.get("asOf") || "");
    const knownAt = String(data.get("knownAt") || "");
    const conflictKey = String(data.get("conflictKey") || "").trim();
    if (
      (conflictKey && !validId(conflictKey)) ||
      [asOf, knownAt].some((v) => v && !(Date.parse(v) >= 0))
    ) {
      setInvalid(gt("Check the conflict key and time filters."));
      return;
    }
    void send({
      type: "query",
      payload: {
        ...target,
        ...(asOf && { asOf: Date.parse(asOf) }),
        ...(knownAt && { knownAt: Date.parse(knownAt) }),
        ...(conflictKey && { conflictKey }),
      },
    });
  }
  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canWrite || retry || active.current) return;
    const data = new FormData(event.currentTarget);
    const content = String(data.get("content") || "");
    const sourceIds = String(data.get("sources") || "")
      .split(",")
      .map((id) => id.trim());
    const kind = String(data.get("kind") || "observation");
    const conflictKey = String(data.get("conflictKey") || "").trim();
    const from = String(data.get("from") || "");
    const to = String(data.get("to") || "");
    if (
      !validKind(kind) ||
      !content.trim() ||
      new TextEncoder().encode(content).length > 32768 ||
      !sourceIds.every((id) => validId(id)) ||
      new Set(sourceIds).size !== sourceIds.length ||
      sourceIds.length > 16 ||
      (conflictKey && !validId(conflictKey))
    ) {
      setInvalid(
        gt("Use 1–16 distinct source IDs, a valid optional conflict key and up to 32 KiB of text."),
      );
      return;
    }
    if (
      (from && !(Date.parse(from) >= 0)) ||
      (to && !(from && Date.parse(from) < Date.parse(to))) ||
      (editing && editing.effectiveFrom !== null && !(Date.parse(from) > editing.effectiveFrom))
    ) {
      setInvalid(
        gt("Choose a start later than the previous revision and an optional end after the start."),
      );
      return;
    }
    const fields = {
      ...target,
      content,
      sourceIds,
      operationKey: randomUUID(),
      observedAt: Date.now(),
      ...(from && { effectiveFrom: Date.parse(from) }),
      ...(to && { effectiveTo: Date.parse(to) }),
    };
    void send(
      editing
        ? {
            type: "correct",
            payload: { ...fields, recordId: editing.recordId, expectedVersion: editing.version },
          }
        : { type: "ingest", payload: { ...fields, kind, ...(conflictKey && { conflictKey }) } },
    );
  }
  const value = result?.status === "ok" ? result.value : null;
  const read = (recordId: string) => void send({ type: "read", payload: { ...target, recordId } });
  return (
    <div className="grid min-w-0 gap-4" aria-busy={busy}>
      <p className="text-muted-foreground">
        <T>
          Enter times in local time. Results show UTC. Blank filters return the latest revisions.
        </T>
      </p>
      <fieldset disabled={busy || !!retry || !!editing} className="grid min-w-0 gap-3">
        <form
          className="grid gap-2 sm:grid-cols-2"
          onSubmit={query}
          onChange={() => {
            setResult(null);
            setInvalid("");
          }}
        >
          <label>
            <T>Effective at</T>
            <Input type="datetime-local" name="asOf" step="0.001" />
          </label>
          <label>
            <T>Known at</T>
            <Input type="datetime-local" name="knownAt" step="0.001" />
          </label>
          <label>
            <T>Filter by conflict key</T>
            <Input name="conflictKey" maxLength={256} />
          </label>
          <Button className="self-end" type="submit">
            <T>Query memory</T>
          </Button>
        </form>
        <form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            const id = String(new FormData(e.currentTarget).get("recordId") || "").trim();
            if (validId(id)) read(id);
            else setInvalid(gt("Check the record ID."));
          }}
        >
          <label className="grow">
            <T>Record ID</T>
            <Input name="recordId" required maxLength={256} />
          </label>
          <Button type="submit" variant="outline">
            <T>Read latest</T>
          </Button>
        </form>
      </fieldset>
      {busy && (
        <p role="status">
          <T>Waiting for Memory…</T>
        </p>
      )}
      {invalid && <p role="alert">{invalid}</p>}
      {result?.status === "error" && (
        <p role="alert">
          {result.code === "SCOPE_DENIED" ? (
            <T>The server denied access to this memory.</T>
          ) : result.code === "VERSION_CONFLICT" ? (
            <T>The record changed. Read the latest version before correcting it.</T>
          ) : result.code === "NOT_FOUND" ? (
            <T>Record not found.</T>
          ) : (
            <>
              <T>Memory request not confirmed.</T> <code>{result.code}</code>
            </>
          )}
        </p>
      )}
      {retry && (
        <div className="grid gap-2">
          <p>
            <T>The write may have taken effect. Retry sends the same operation key and content.</T>{" "}
            <code>{retry.payload.operationKey}</code>
          </p>
          <Button type="button" onClick={() => void send(retry)} disabled={busy}>
            <T>Retry the same write</T>
          </Button>
          <Button
            variant="outline"
            type="button"
            disabled={busy}
            onClick={() => {
              setRetry(null);
              setEditing(null);
              setDraft((n) => n + 1);
              setResult(null);
            }}
          >
            <T>Discard local retry</T>
          </Button>
        </div>
      )}
      {value &&
        ("hits" in value ? (
          <>
            <h3 className="font-semibold">
              <T>Query results</T>
            </h3>
            {value.conflicts.map((c) => (
              <p
                role="status"
                className="wrap-anywhere text-amber-700 dark:text-amber-300"
                key={c.conflictKey}
              >
                <T>Conflicting records</T> · {c.conflictKey} ·{" "}
                {c.candidates.map((x) => x.recordId + " v" + x.version).join(", ")}
              </p>
            ))}
            {value.hits.length === 0 && (
              <p role="status">
                <T>No visible records match these filters.</T>
              </p>
            )}
            {value.hits.map((row) => (
              <div key={row.recordId} className="grid gap-2">
                <RecordDetails row={row} />
                <Button type="button" variant="outline" onClick={() => read(row.recordId)}>
                  <T>Read latest version</T> · {row.recordId.slice(-8)}
                </Button>
              </div>
            ))}
          </>
        ) : (
          <>
            <h3 role="status" className="font-semibold">
              {isMemoryHit(value) ? <T>Latest record</T> : <T>Write confirmed</T>}
            </h3>
            <RecordDetails row={value} />
            {isMemoryHit(value) ? (
              canWrite &&
              !editing && (
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    setEditing(value);
                    setInvalid("");
                  }}
                >
                  <T>Correct this version</T>
                </Button>
              )
            ) : (
              <Button type="button" variant="outline" onClick={() => read(value.recordId)}>
                <T>Read saved record</T>
              </Button>
            )}
          </>
        ))}
      {canWrite ? (
        <form key={editing?.recordId ?? draft} onSubmit={save}>
          <fieldset
            disabled={busy || !!retry}
            className="grid min-w-0 gap-3 rounded-md border border-border p-3"
          >
            <legend className="font-semibold">
              {editing ? (
                <>
                  <T>Correct version</T> {editing.version}
                </>
              ) : (
                <T>Add a memory</T>
              )}
            </legend>
            {!editing && (
              <div className="grid gap-2 sm:grid-cols-2">
                <label>
                  <T>Kind</T>
                  <select name="kind" className={selectStyle}>
                    {SlpMemoryKind.literals.map((k) => (
                      <option key={k} value={k}>
                        {k}
                      </option>
                    ))}
                  </select>
                </label>
                <label>
                  <T>Conflict key (optional)</T>
                  <Input name="conflictKey" maxLength={256} />
                </label>
              </div>
            )}
            <p className="text-muted-foreground">
              <T>
                Observation time is set when you submit. Leaving this scope clears the draft and any
                pending retry.
              </T>
            </p>
            <label>
              <T>Content</T>
              <Textarea
                name="content"
                required
                maxLength={32768}
                defaultValue={editing?.content ?? ""}
              />
            </label>
            <label>
              <T>Source IDs, separated by commas</T>
              <Input name="sources" required autoComplete="off" />
            </label>
            <div className="grid gap-2 sm:grid-cols-2">
              <label>
                {editing?.effectiveFrom != null ? (
                  <T>Effective from (required)</T>
                ) : (
                  <T>Effective from (optional)</T>
                )}
                <Input
                  type="datetime-local"
                  name="from"
                  required={editing?.effectiveFrom != null}
                  step="0.001"
                />
              </label>
              <label>
                <T>Effective until (exclusive)</T>
                <Input type="datetime-local" name="to" step="0.001" />
              </label>
            </div>
            <div className="flex flex-wrap gap-2">
              <Button type="submit">{editing ? <T>Save correction</T> : <T>Save memory</T>}</Button>
              {editing && (
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    setEditing(null);
                    setInvalid("");
                  }}
                >
                  <T>Cancel correction</T>
                </Button>
              )}
            </div>
          </fieldset>
        </form>
      ) : (
        <p>
          <T>This session lacks permission to request writes.</T>
        </p>
      )}
    </div>
  );
}
