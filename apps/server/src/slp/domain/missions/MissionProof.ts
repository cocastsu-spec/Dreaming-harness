// @effect-diagnostics-next-line nodeBuiltinImport:off -- Hash retained manifests and evidence bytes.
import { createHash } from "node:crypto";
import type { SlpArtifactManifest } from "@t3tools/contracts";

export const slpProofDigest = (value: Uint8Array | string) =>
  "sha256:" + createHash("sha256").update(value).digest("hex");

export interface CapturedSlpArtifact {
  readonly manifest: SlpArtifactManifest;
  readonly patch: Uint8Array;
  readonly workspaceRoot?: string;
}

export type SlpArtifactCapture = (input: {
  readonly projectId: string;
  readonly baseCommit: string;
  readonly commit: string;
}) => import("effect/Effect").Effect<CapturedSlpArtifact | undefined>;
