// @effect-diagnostics nodeBuiltinImport:off -- Check the marker before configuring the datastore.
import { lstat } from "node:fs/promises";
import { join } from "node:path";

import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

export const restoreFenceName = "slp-restore-fence.json";
export const restoreFence = {
  version: 1,
  dispatchDisabled: true,
  sensitiveAccessDisabled: true,
  reason: "REVOCATION_HISTORY_UNKNOWN",
} as const;

export class RestoreFencedError extends Schema.TaggedError<RestoreFencedError>()(
  "RestoreFencedError",
  { stateDir: Schema.String },
) {
  override get message(): string {
    return `REVOCATION_HISTORY_UNKNOWN: ${this.stateDir} is quarantined. Dispatch and sensitive access require an authorized reconciliation of current rights.`;
  }
}

export const requireUnfencedState = (stateDir: string) =>
  Effect.tryPromise({
    try: async () => {
      try {
        await lstat(join(stateDir, restoreFenceName));
      } catch (error) {
        if (error instanceof Error && "code" in error && error.code === "ENOENT") return;
        throw error;
      }
      throw new RestoreFencedError({ stateDir });
    },
    catch: () => new RestoreFencedError({ stateDir }),
  });
