import type { EnvironmentId } from "@t3tools/contracts";
import { T, useGT } from "gt-react";
import { useEffect, useState } from "react";
import { listWorkspaceMissions } from "./workspaceMissionClient";

export function MissionPicker({
  environmentId,
  projectId,
  principalId,
  connection,
  missionId,
  onOpen,
}: {
  environmentId: EnvironmentId;
  projectId: string;
  principalId: string;
  connection: string;
  missionId: string;
  onOpen: (id: string) => void;
}) {
  const gt = useGT();
  const [list, setList] = useState<Awaited<ReturnType<typeof listWorkspaceMissions>> | null>(null);
  // The Mission query is project-scoped and must catch up to starts from other clients.
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    let busy = false;
    async function read() {
      if (busy || controller.signal.aborted) return;
      clearTimeout(timer);
      busy = true;
      const result = await listWorkspaceMissions(
        environmentId,
        { projectId, principalId, connection },
        controller.signal,
      );
      if (controller.signal.aborted) return;
      setList(result);
      busy = false;
      timer = setTimeout(read, 5000);
    }
    void read();
    window.addEventListener("focus", read);
    return () => {
      controller.abort();
      clearTimeout(timer);
      window.removeEventListener("focus", read);
    };
  }, [environmentId, projectId, principalId, connection, missionId]);
  const rows = list?.status === "ok" ? list.value.missions : [];
  return (
    <div className="mt-4 grid gap-2 border-t border-border pt-4 text-sm">
      <label className="grid gap-2 font-medium">
        <T>Project Missions</T>
        <select
          className="w-full min-w-0 max-w-full rounded border border-border bg-background p-2 focus-visible:ring-2 focus-visible:ring-ring font-normal"
          disabled={!rows.length}
          value={rows.some((item) => item.missionId === missionId) ? missionId : ""}
          onChange={(e) => {
            if (e.target.value) onOpen(e.target.value);
          }}
        >
          <option value="">
            {!list
              ? gt("Loading Missions")
              : !rows.length
                ? gt("No Missions available")
                : gt("Choose a Mission")}
          </option>
          {rows.map((item) => (
            <option key={item.missionId} value={item.missionId}>
              {item.objective} · {item.status} · {item.missionId}
            </option>
          ))}
        </select>
      </label>
      {list && list.status !== "ok" && (
        <p role="status">
          <T>Project Mission history is unavailable.</T>
        </p>
      )}
    </div>
  );
}
