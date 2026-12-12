import type { EnvironmentId, ModelSelection } from "@t3tools/contracts";
import { T, useGT } from "gt-react";
import { useLayoutEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { useEnvironmentProviders } from "../../state/environments";
import { Button } from "../ui/button";
import { projectModelChoices, saveProjectProfile } from "./workspaceMissionClient";

function choiceKey(selection: ModelSelection) {
  return JSON.stringify([selection.instanceId, selection.model]);
}

export function ProjectProfile({
  environmentId,
  projectId,
  principalId,
  connection,
  current,
  canEdit,
}: {
  environmentId: EnvironmentId;
  projectId: string;
  principalId: string;
  connection: string;
  current: ModelSelection | null;
  canEdit: boolean;
}) {
  const gt = useGT();
  const choices = projectModelChoices(useEnvironmentProviders().get(environmentId));
  const [choice, setChoice] = useState("");
  const selection = choices.find((item) => choiceKey(item) === choice);
  const [message, setMessage] = useState("");
  const [pending, setPending] = useState(false);
  const controller = useRef<AbortController | null>(null);
  const retry = useRef<string | null>(null);
  useLayoutEffect(() => () => controller.current?.abort(), []);

  async function apply() {
    if (!selection || !canEdit || controller.current) return;
    const request = new AbortController();
    controller.current = request;
    setPending(true);
    setMessage("");
    const commandId = retry.current ?? randomUUID();
    retry.current = commandId;
    const result = await saveProjectProfile(
      environmentId,
      { projectId, principalId, connection, commandId, selection },
      request.signal,
    );
    if (request.signal.aborted) return;
    controller.current = null;
    setPending(false);
    if (result.status === "ok") {
      setMessage(
        gt("Project default confirmed for {provider} · {model}.", {
          provider: result.value.instanceId,
          model: result.value.model,
        }),
      );
      retry.current = null;
      setChoice("");
    } else if (result.status === "denied") {
      setMessage(gt("The server denied this project change."));
    } else {
      setMessage(gt("Project change unconfirmed. Apply again to retry the same request."));
    }
  }

  return (
    <div className="mb-4 grid gap-2 border-b border-border pb-4 text-sm">
      <p className="wrap-anywhere">
        <T>Project default</T> ·{" "}
        {current ? (
          <code>
            {current.instanceId} · {current.model}
          </code>
        ) : (
          <T>None set</T>
        )}
      </p>
      {current && !choices.some((item) => choiceKey(item) === choiceKey(current)) && (
        <p>
          <T>The current default is unavailable in the ready model catalog.</T>
        </p>
      )}
      {canEdit ? (
        <>
          <label className="grid gap-2">
            <T>Project provider and model</T>
            <select
              className="min-w-0 rounded-md border border-border bg-background px-3 py-2 focus-visible:ring-2 focus-visible:ring-ring"
              value={selection ? choice : ""}
              disabled={pending || !choices.length}
              onChange={(event) => {
                retry.current = null;
                setChoice(event.target.value);
                setMessage("");
              }}
            >
              <option value="">
                {choices.length ? gt("Select a project default") : gt("No ready models available")}
              </option>
              {choices.map((item) => (
                <option key={choiceKey(item)} value={choiceKey(item)}>
                  {item.instanceId} · {item.model}
                </option>
              ))}
            </select>
          </label>
          <p className="text-muted-foreground">
            <T>
              Applying replaces this project’s model and options. Accounts and running sessions stay
              unchanged.
            </T>
          </p>
          <div>
            <Button
              type="button"
              variant="outline"
              disabled={!selection || pending}
              onClick={() => void apply()}
            >
              {pending ? <T>Applying project default</T> : <T>Apply project default</T>}
            </Button>
          </div>
          {message && <p role="status">{message}</p>}
        </>
      ) : (
        <p>
          <T>This project default is read-only.</T>
        </p>
      )}
    </div>
  );
}
