import type { EnvironmentId, SlpPromptUpdate, SlpPromptVersion } from "@t3tools/contracts";
import { T, useGT } from "gt-react";
import { type RefObject, useEffect, useId, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { Button } from "../ui/button";
import { Label } from "../ui/label";
import { Textarea } from "../ui/textarea";
import { readWorkspacePrompts, saveWorkspacePrompt } from "./workspaceMissionClient";

interface Props {
  environmentId: EnvironmentId;
  connection: string;
  principalId: string;
  projectId: string;
  canEdit: boolean;
  retries: RefObject<Map<string, SlpPromptUpdate>>;
}

export function MissionPrompts(props: Props) {
  const gt = useGT();
  const { environmentId, connection, principalId, projectId } = props;
  const [open, setOpen] = useState(false);
  const [reload, setReload] = useState(0);
  const [templates, setTemplates] = useState<readonly SlpPromptVersion[]>([]);
  const [error, setError] = useState(false);
  // Fetch the server's defaults when the editor opens or the operator reloads a conflict.
  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    void readWorkspacePrompts(
      environmentId,
      { connection, principalId, projectId },
      controller.signal,
    ).then((result) => {
      if (controller.signal.aborted) return;
      setError(result.status !== "ok");
      setTemplates(result.status === "ok" ? result.value.templates : []);
    });
    return () => controller.abort();
  }, [open, reload, environmentId, connection, principalId, projectId]);
  return (
    <details
      onToggle={(event) => setOpen(event.currentTarget.open)}
      className="mb-4 rounded-md border border-border p-3 text-sm"
    >
      <summary className="cursor-pointer font-medium">
        <T>Role prompt defaults</T>
      </summary>
      {open && (
        <div className="mt-3 grid gap-3">
          <p className="text-muted-foreground">
            <T>New Missions pin these instructions when they start.</T>
          </p>
          {error && (
            <p role="alert">
              <T>Could not read the project’s prompt settings.</T>
            </p>
          )}
          {!error && !templates.length && (
            <p role="status">
              <T>Loading templates</T>
            </p>
          )}
          {templates.map((template) => (
            <PromptEditor
              key={template.role}
              {...props}
              template={template}
              onSaved={(saved) =>
                setTemplates((previous) =>
                  previous.map((item) => (item.role === saved.role ? saved : item)),
                )
              }
            />
          ))}
          <div>
            <Button type="button" variant="outline" onClick={() => setReload((x) => x + 1)}>
              {gt("Reload defaults")}
            </Button>
          </div>
        </div>
      )}
    </details>
  );
}

function PromptEditor({
  template,
  environmentId,
  connection,
  principalId,
  projectId,
  retries,
  canEdit,
  onSaved,
}: Props & {
  template: SlpPromptVersion;
  onSaved: (saved: SlpPromptVersion) => void;
}) {
  const gt = useGT();
  const id = useId();
  const key = JSON.stringify([principalId, projectId, template.role]);
  const uncertain = retries.current.get(key);
  const [draft, setDraft] = useState<{ instruction: string; version: number } | null>(
    uncertain ? { instruction: uncertain.instruction, version: uncertain.expectedVersion } : null,
  );
  const [feedback, setFeedback] = useState("");
  const [pending, setPending] = useState(false);
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  const instruction = draft?.instruction ?? template.instruction;
  const bytes = new TextEncoder().encode(instruction).length;
  const conflict = !!draft && draft.version !== template.version;
  async function save() {
    if (!canEdit || !draft || conflict || request.current || !instruction.trim() || bytes > 4000)
      return;
    const controller = new AbortController();
    request.current = controller;
    setPending(true);
    setFeedback("");
    const previous = retries.current.get(key);
    const payload: SlpPromptUpdate =
      previous?.instruction === instruction && previous.expectedVersion === draft.version
        ? previous
        : {
            projectId,
            role: template.role,
            expectedVersion: draft.version,
            instruction,
            operationKey: randomUUID(),
          };
    retries.current.set(key, payload);
    const result = await saveWorkspacePrompt(
      environmentId,
      { connection, principalId, payload },
      controller.signal,
    );
    if (controller.signal.aborted) return;
    request.current = null;
    setPending(false);
    if (result.status === "ok") {
      retries.current.delete(key);
      setDraft(null);
      setFeedback(gt("Saved version {version}", { version: result.value.version }));
      onSaved(result.value);
    } else {
      if (result.status !== "unavailable") retries.current.delete(key);
      setFeedback(
        result.status === "unavailable"
          ? gt("Save unconfirmed. Retry to check the same request.")
          : gt("Save rejected. Reload defaults to check the current version."),
      );
    }
  }
  return (
    <details className="rounded border border-border p-3">
      <summary className="cursor-pointer font-medium">
        {template.role} · <T>Version</T> {template.version}
      </summary>
      <div className="mt-2 grid gap-2">
        <p className="text-xs text-muted-foreground">
          <T>Digest</T> · <code className="break-all">{template.digest}</code>
        </p>
        <Label htmlFor={id}>{gt("{role} instructions", { role: template.role })}</Label>
        <Textarea
          id={id}
          rows={6}
          readOnly={!canEdit || pending}
          value={instruction}
          onChange={(e) => {
            setDraft({ instruction: e.target.value, version: draft?.version ?? template.version });
            setFeedback("");
          }}
        />
        <p className="text-xs text-muted-foreground">{gt("{bytes} of 4,000 bytes", { bytes })}</p>
        {conflict && (
          <div className="grid gap-2">
            <p role="alert">
              <T>The saved template changed while you were editing.</T>
            </p>
            <details>
              <summary className="cursor-pointer">
                <T>Compare saved instructions</T>
              </summary>
              <p className="whitespace-pre-wrap">{template.instruction}</p>
            </details>
          </div>
        )}
        <div className="flex gap-2">
          <Button
            type="button"
            disabled={
              !canEdit || !draft || pending || conflict || !instruction.trim() || bytes > 4000
            }
            onClick={() => void save()}
          >
            {gt("Save {role} template", { role: template.role })}
          </Button>
          {draft && (
            <Button
              type="button"
              variant="outline"
              disabled={pending}
              onClick={() => {
                retries.current.delete(key);
                setDraft(null);
                setFeedback("");
              }}
            >
              <T>Use saved instructions</T>
            </Button>
          )}
        </div>
        {feedback && <p role="status">{feedback}</p>}
      </div>
    </details>
  );
}
