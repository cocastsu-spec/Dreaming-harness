import { createHash } from "node:crypto";

import { SlpMemoryError as MemoryError } from "@t3tools/contracts";
import type { SlpMemorySourceRef as SourceRef } from "@t3tools/contracts";
import type * as Effect from "effect/Effect";

import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";

export {
  SlpId as Id,
  SlpMemoryDigest as Digest,
  SlpMemoryError as MemoryError,
  SlpMemoryKind as Kind,
  SlpMemoryRecordRef as RecordRef,
  SlpMemoryRevision as Revision,
  SlpMemorySourceRef as SourceRef,
} from "@t3tools/contracts";

export const failure = (code: MemoryError["code"]) => new MemoryError({ code });

export const digest = (bytes: string | Uint8Array) =>
  "sha256:" + createHash("sha256").update(bytes).digest("hex");

export interface MemoryScope {
  readonly id: string;
  readonly projectId: string;
  readonly audience: "private" | "project";
  readonly ownerPrincipalId: string | null;
  readonly revision: number;
}

export type MemoryAction = "read" | "write" | "adjudicate";

export interface MemoryAuthority {
  readonly scope: (
    actor: SlpAuthenticatedContext,
    id: string,
    action: MemoryAction,
  ) => Effect.Effect<MemoryScope | undefined, MemoryError>;
  readonly source: (
    actor: SlpAuthenticatedContext,
    artifactId: string,
    scope: MemoryScope,
    action: MemoryAction,
  ) => Effect.Effect<SourceRef | undefined, MemoryError>;
}

export interface MemoryBackend {
  /** A matched accepted note, or authoritative not-found from the pinned public API. */
  readonly read: (
    ref: string,
  ) => Effect.Effect<
    { readonly note: string; readonly acceptedDigest: string } | undefined,
    MemoryError
  >;
  /** Create-only. Writes may commit before returning a tool or transport error. */
  readonly write: (ref: string, note: string) => Effect.Effect<void, MemoryError>;
}

const noteHeader = "SLP memory revision v1\n\n";
export const encodeNote = (content: string) => noteHeader + JSON.stringify(content);
export const decodeNote = (note: string): string | undefined => {
  if (!note.startsWith(noteHeader)) return undefined;
  try {
    const decoded: unknown = JSON.parse(note.slice(noteHeader.length));
    return typeof decoded === "string" && encodeNote(decoded) === note ? decoded : undefined;
  } catch {
    return undefined;
  }
};
