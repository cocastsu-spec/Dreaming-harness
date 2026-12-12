// @effect-diagnostics nodeBuiltinImport:off -- Shares the synchronous principal hash and native path semantics with the archive.
import { createHash } from "node:crypto";
import { join } from "node:path";
import { SlpId } from "@t3tools/contracts";
import * as Schema from "effect/Schema";

const decodeReaders = Schema.decodeUnknownSync(
  Schema.fromJsonString(
    Schema.Array(
      Schema.Struct({
        projectId: SlpId,
        proofKeyThumbprint: Schema.String.check(Schema.isPattern(/^[A-Za-z0-9_-]{43}$/u)),
      }),
    ),
  ),
  { onExcessProperty: "error" },
);

export function slpEvidencePrincipalId(thumbprint: string): string {
  return `slp:principal:${createHash("sha256").update(JSON.stringify(["proof-key", thumbprint])).digest("hex")}`;
}

export function slpEvidenceArchiveRoot(secretsDir: string): string {
  return join(secretsDir, "slp-evidence");
}

export function slpEvidenceReaders(readersJson: string | undefined) {
  const projects = new Map<string, Set<string>>();
  try {
    for (const { projectId, proofKeyThumbprint } of decodeReaders(readersJson ?? "[]")) {
      const readers = projects.get(projectId) ?? new Set<string>();
      readers.add(slpEvidencePrincipalId(proofKeyThumbprint));
      projects.set(projectId, readers);
    }
  } catch {
    projects.clear();
  }
  return (projectId: string): readonly string[] => [...(projects.get(projectId) ?? [])];
}
