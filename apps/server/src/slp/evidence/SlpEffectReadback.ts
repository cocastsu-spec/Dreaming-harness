import { NonNegativeInt, SlpId } from "@t3tools/contracts";
import * as Schema from "effect/Schema";

const decodeReadback = Schema.decodeUnknownSync(
  Schema.fromJsonString(
    Schema.Struct({
      environmentId: SlpId,
      projectId: SlpId,
      operationId: SlpId,
      businessKey: SlpId,
      rawRequests: NonNegativeInt,
      committed: NonNegativeInt,
    }),
  ),
  { onExcessProperty: "error" },
);

type TargetScope = Pick<ReturnType<typeof decodeReadback>, "environmentId" | "projectId" | "operationId" | "businessKey">;

/** The controller selects an operation. Only server configuration selects the target. */
export function makeSlpEffectReadback(endpoint: string) {
  const configured = new URL(endpoint);
  if (
    (configured.protocol !== "https:" &&
      (configured.protocol !== "http:" || !["localhost", "127.0.0.1", "[::1]"].includes(configured.hostname))) ||
    configured.username || configured.password || configured.search || configured.hash
  ) throw new Error("Invalid SLP effect readback endpoint");

  return async (scope: TargetScope) => {
    try {
      const url = new URL(configured);
      const { environmentId, projectId, operationId, businessKey } = scope;
      url.search = new URLSearchParams({ environmentId, projectId, operationId, businessKey }).toString();
      const response = await fetch(url, {
        headers: { accept: "application/json" },
        redirect: "error",
        signal: AbortSignal.timeout(3_000),
      });
      if (!response.ok || !response.body) {
        await response.body?.cancel();
        return null;
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder("utf-8", { fatal: true });
      let text = "";
      let size = 0;
      try {
        for (;;) {
          const { done, value } = await reader.read();
          if (done) break;
          size += value.byteLength;
          if (size > 4_096) {
            await reader.cancel();
            return null;
          }
          text += decoder.decode(value, { stream: true });
        }
        const readback = decodeReadback(text + decoder.decode());
        if (
          readback.environmentId !== environmentId || readback.projectId !== projectId ||
          readback.operationId !== operationId || readback.businessKey !== businessKey
        ) return null;
        return [{ businessKey, rawRequests: readback.rawRequests, committed: readback.committed }];
      } finally {
        reader.releaseLock();
      }
    } catch {
      return null;
    }
  };
}
