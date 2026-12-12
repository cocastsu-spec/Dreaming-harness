// @effect-diagnostics-next-line nodeBuiltinImport:off -- Use the same synchronous SHA-256 as the evidence bundle.
import { createHash } from "node:crypto";
// @effect-diagnostics-next-line nodeBuiltinImport:off -- Publication needs file and directory sync and a same-volume rename.
import { constants } from "node:fs";
// @effect-diagnostics-next-line nodeBuiltinImport:off -- Bound reads on a file handle and sync staged contents before publication.
import { lstat, mkdtemp, open, rename, rm } from "node:fs/promises";
// @effect-diagnostics-next-line nodeBuiltinImport:off -- Resolve the configured archive root using native path semantics.
import { isAbsolute, join, resolve } from "node:path";

import { createEvidenceBundle, openEvidenceBundle } from "./EvidenceBundle.ts";
import { isEvidenceDigest, isEvidenceId } from "./EvidenceScalars.ts";

type Actor = Parameters<typeof createEvidenceBundle>[0];
type Publication = {
  readonly readers: Parameters<typeof createEvidenceBundle>[1];
  readonly execution: Parameters<typeof createEvidenceBundle>[2];
  readonly artifacts: Parameters<typeof createEvidenceBundle>[3];
};

interface ArchiveScope {
  readonly environmentId: string;
  readonly projectId: string;
  readonly executionId: string;
}

interface ArchiveOptions {
  /**
   * An existing service-private directory outside worktrees and served assets.
   * On Windows the installer must provision and maintain its service-only DACL.
   */
  readonly privateRoot: string;
  readonly canaries: readonly string[];
  /** Consult the current authority under the authenticated principal and environment. */
  readonly hasProjectAccess: (
    principalId: string,
    environmentId: string,
    projectId: string,
  ) => boolean | Promise<boolean>;
}

const mib = 1024 * 1024;
const maxArtifactBytes = 4 * mib;
const maxTotalArtifactBytes = 8 * mib;
const maxBundleBytes = 16 * mib;
const maxRecordBytes = 512;

function checkPublicationSize({ readers, execution, artifacts }: Publication) {
  if (readers.length > 64 || artifacts.length > 64) {
    throw new Error("Evidence archive item limit exceeded");
  }
  let total = 0;
  for (const artifact of artifacts) {
    if (!(artifact?.bytes instanceof Uint8Array)) throw new Error("Invalid evidence bytes");
    total += artifact.bytes.byteLength;
    if (artifact.bytes.byteLength > maxArtifactBytes || total > maxTotalArtifactBytes) {
      throw new Error("Evidence archive artifact size limit exceeded");
    }
  }

  // Stop oversized metadata before the bundle creates its JSON and base64 copies.
  let remaining = 256 * 1024;
  const metadata = artifacts.map(({ id, producer, mediaType, digest, redactionChecked }) => ({
    id,
    producer,
    mediaType,
    digest,
    redactionChecked,
  }));
  JSON.stringify({ readers, execution, metadata }, (key, value: unknown) => {
    remaining -= key.length + (typeof value === "string" ? value.length : 0) + 16;
    if (remaining < 0) throw new Error("Evidence archive metadata limit exceeded");
    return value;
  });
}

async function entryStatus(path: string) {
  try {
    return await lstat(path);
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return null;
    throw error;
  }
}

async function readBounded(path: string, limit: number) {
  const entry = await entryStatus(path);
  if (!entry) throw new Error("Evidence archive file missing");
  if (!entry.isFile()) throw new Error("Invalid evidence archive file");
  const file = await open(
    path,
    process.platform === "win32"
      ? "r"
      : constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    const status = await file.stat();
    if (!status.isFile()) throw new Error("Invalid evidence archive file");
    const { size } = status;
    if (size > limit) throw new Error("Evidence archive file size limit exceeded");
    const bytes = Buffer.alloc(size + 1);
    let offset = 0;
    while (offset < bytes.length) {
      const { bytesRead } = await file.read(bytes, offset, bytes.length - offset, offset);
      if (bytesRead === 0) break;
      offset += bytesRead;
    }
    if (offset !== size) throw new Error("Evidence archive file size changed");
    return bytes.subarray(0, size);
  } finally {
    await file.close();
  }
}

async function writeStaged(path: string, bytes: Buffer) {
  const file = await open(path, "wx", 0o600);
  try {
    await file.writeFile(bytes);
    await file.sync();
  } finally {
    await file.close();
  }
}

async function syncDirectory(path: string) {
  // Windows Node cannot open directory handles for fsync. Staged files still flush before rename.
  if (process.platform === "win32") return;
  const directory = await open(path, "r");
  try {
    await directory.sync();
  } finally {
    await directory.close();
  }
}

function readRecord(bytes: Buffer, expectedScopeKey: string) {
  const record: unknown = JSON.parse(bytes.toString("utf8"));
  if (
    typeof record !== "object" ||
    record === null ||
    Object.keys(record).length !== 3 ||
    !("schemaVersion" in record) ||
    record.schemaVersion !== 1 ||
    !("scopeKey" in record) ||
    !("digest" in record) ||
    !isEvidenceDigest(record.digest)
  ) {
    throw new Error("Invalid evidence archive record");
  }
  if (record.scopeKey !== expectedScopeKey) throw new Error("Evidence archive scope mismatch");
  return record.digest;
}

/** An internal store for callers supplying an authenticated actor and server-resolved scope. */
export function createEvidenceArchive({ privateRoot, canaries, hasProjectAccess }: ArchiveOptions) {
  if (!isAbsolute(privateRoot)) throw new Error("Evidence archive root must be absolute");
  if (canaries.length > 16 || canaries.some((canary) => canary.length > 256)) {
    throw new Error("Evidence archive canary limit exceeded");
  }
  const redactionCanaries = [...canaries];
  const root = resolve(privateRoot);

  async function authorize(actor: Actor, scope: ArchiveScope) {
    const { principalId, role } = actor;
    const { environmentId, projectId, executionId } = scope;
    if (![principalId, environmentId, projectId, executionId].every(isEvidenceId)) {
      throw new Error("Invalid evidence archive identity");
    }
    if ((await hasProjectAccess(principalId, environmentId, projectId)) !== true) {
      throw new Error("Evidence archive project access denied");
    }
    const status = await entryStatus(root);
    if (!status?.isDirectory() || (process.platform !== "win32" && (status.mode & 0o077) !== 0)) {
      throw new Error("Evidence archive root must be a private directory");
    }
    const key = createHash("sha256")
      .update(JSON.stringify([environmentId, projectId, executionId]))
      .digest("hex");
    return { actor: { principalId, role }, key, executionId, destination: join(root, key) };
  }

  return {
    async publish(actor: Actor, scope: ArchiveScope, publication: Publication) {
      const authorized = await authorize(actor, scope);
      const { readers, execution, artifacts } = publication;
      if (execution.executionId !== authorized.executionId) {
        throw new Error("Evidence archive execution identity mismatch");
      }
      checkPublicationSize(publication);
      const bundle = createEvidenceBundle(
        authorized.actor,
        readers,
        execution,
        artifacts,
        redactionCanaries,
      );
      if (bundle.bytes.length > maxBundleBytes) {
        throw new Error("Evidence archive bundle size limit exceeded");
      }
      const { key, destination } = authorized;
      if (await entryStatus(destination)) throw new Error("Evidence archive entry already exists");

      const stage = await mkdtemp(join(root, ".stage-"));
      let committed = false;
      try {
        const record = Buffer.from(
          JSON.stringify({ schemaVersion: 1, scopeKey: key, digest: bundle.digest }),
        );
        await writeStaged(join(stage, "record.json"), record);
        await writeStaged(join(stage, "bundle.json"), bundle.bytes);
        await syncDirectory(stage);
        try {
          // Each published directory is nonempty, so a concurrent rename cannot replace it.
          await rename(stage, destination);
        } catch (error) {
          if (await entryStatus(destination)) {
            throw new Error("Evidence archive entry already exists");
          }
          throw error;
        }
        committed = true;
        await syncDirectory(root);
      } finally {
        if (!committed) {
          // An abandoned stage has no archive key and remains invisible to readers.
          await rm(stage, { recursive: true, force: true }).catch(() => undefined);
        }
      }
      return { digest: bundle.digest };
    },

    /** Forward only the generic read failure across an authenticated boundary. */
    async read(actor: Actor, scope: ArchiveScope) {
      try {
        const authorized = await authorize(actor, scope);
        const status = await entryStatus(authorized.destination);
        if (!status) throw new Error("Evidence archive entry missing");
        if (!status.isDirectory()) throw new Error("Invalid evidence archive directory");
        const digest = readRecord(
          await readBounded(join(authorized.destination, "record.json"), maxRecordBytes),
          authorized.key,
        );
        const bytes = await readBounded(join(authorized.destination, "bundle.json"), maxBundleBytes);
        const evidence = openEvidenceBundle(authorized.actor, bytes, digest);
        if (evidence.execution.executionId !== authorized.executionId) {
          throw new Error("Evidence archive execution identity mismatch");
        }
        return { ...evidence, digest };
      } catch (cause) {
        throw new Error("Evidence archive read unavailable", { cause });
      }
    },
  };
}
