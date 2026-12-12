// @effect-diagnostics nodeBuiltinImport:off -- Native SQLite backup, streaming hashes, and private filesystem publication.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, createWriteStream } from "node:fs";
import { lstat, mkdir, mkdtemp, open, opendir, realpath, rename, rm, writeFile } from "node:fs/promises";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import * as SQLite from "node:sqlite";
import { pipeline } from "node:stream/promises";
import { promisify } from "node:util";

import * as Schema from "effect/Schema";

import packageJson from "../../../package.json" with { type: "json" };
import { parseThreadSegmentFromAttachmentId, PENDING_ATTACHMENT_THREAD_SEGMENT } from "../../attachmentStore.ts";
import { migrationManifest } from "../../persistence/Migrations.ts";
import { restoreFence, restoreFenceName } from "./RestoreFence.ts";

const databaseName = "statev2.sqlite";
const manifestName = "restore-set.json";
const artifactRoots = ["attachments", "browser-artifacts"] as const;
const maxManifestBytes = 8 * 1024 * 1024;
const maxSnapshotFiles = 20_000;
const excluded = [
  "Basic Memory content and index",
  "external worktrees and dirty diff bytes",
  "external skill packages and provider session files",
  "OS secret store, local profiles, and runtime configuration",
  "unclaimed attachment uploads",
  "post-snapshot revocations and writes",
] as const;

const SnapshotFile = Schema.Struct({
  path: Schema.String,
  sha256: Schema.String.check(Schema.isPattern(/^[a-f0-9]{64}$/u)),
  bytes: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
});
type SnapshotFile = typeof SnapshotFile.Type;
const Manifest = Schema.Struct({
  format: Schema.Literal(1),
  capturedAt: Schema.String,
  productVersion: Schema.String,
  schemaVersion: Schema.Int,
  dispatchDisabled: Schema.Literal(true),
  revocationHistory: Schema.Literal("unknown"),
  excluded: Schema.Array(Schema.String),
  files: Schema.Array(SnapshotFile),
});
type Manifest = typeof Manifest.Type;
const decodeManifest = Schema.decodeUnknownSync(Manifest);

type FailureCode =
  | "INVALID_PATH"
  | "UNPROTECTED_DIRECTORY"
  | "TARGET_EXISTS"
  | "MISSING_FILE"
  | "INVALID_MANIFEST"
  | "DIGEST_MISMATCH"
  | "INCOMPATIBLE_SCHEMA"
  | "SNAPSHOT_UNAVAILABLE";

export class RecoveryError extends Error {
  readonly code: FailureCode;

  constructor(code: FailureCode, detail: string) {
    super(`${code}: ${detail}`);
    this.name = "RecoveryError";
    this.code = code;
  }
}

const isErrorCode = (error: unknown, code: string) =>
  error instanceof Error && "code" in error && error.code === code;
const fileInfo = (path: string) => lstat(path).catch((error: unknown) => {
  if (!isErrorCode(error, "ENOENT")) throw error;
});

export function absoluteRecoveryPath(path: string): string {
  if (!isAbsolute(path) || path.trim() !== path || path.includes("\0")) {
    throw new RecoveryError("INVALID_PATH", "Use an explicit absolute filesystem path.");
  }
  return resolve(path);
}

async function directory(path: string): Promise<void> {
  if (!(await fileInfo(path))?.isDirectory() || relative(path, await realpath(path)) !== "") {
    throw new RecoveryError("INVALID_PATH", `Expected a real, unaliased directory at ${path}.`);
  }
}

const runFile = promisify(execFile);
const windowsPrivacyCheck = String.raw`
  $ErrorActionPreference = 'Stop'
  $owner = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  $trusted = @($owner, 'S-1-5-18', 'S-1-5-32-544')
  $acl = Get-Acl -LiteralPath $env:SLP_RECOVERY_ACL_PATH
  if ($trusted -notcontains $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value) { exit 1 }
  $descriptor = [Security.AccessControl.RawSecurityDescriptor]::new($acl.Sddl)
  if ($null -eq $descriptor.DiscretionaryAcl) { exit 1 }
  foreach ($ace in $descriptor.DiscretionaryAcl) {
    if ($ace.AceType -notin @('AccessAllowed', 'AccessDenied')) { exit 1 }
    if ($ace.AceType -eq 'AccessAllowed' -and $trusted -notcontains $ace.SecurityIdentifier.Value) { exit 1 }
  }
`;

async function requirePrivateDirectory(path: string): Promise<void> {
  await directory(path);
  if (process.platform === "win32") {
    try {
      await runFile(join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe"),
        ["-NoProfile", "-NonInteractive", "-Command", windowsPrivacyCheck], {
          env: { ...process.env, SLP_RECOVERY_ACL_PATH: path },
          timeout: 8_000,
          maxBuffer: 16_384,
          windowsHide: true,
        },
      );
      return;
    } catch {
      // Unreadable ACLs and unsupported filesystems cannot prove confidentiality.
    }
  } else {
    const info = await lstat(path);
    if (info.uid === process.geteuid?.() && (info.mode & 0o077) === 0) return;
  }
  throw new RecoveryError("UNPROTECTED_DIRECTORY", `Restrict ${path} to your account before using recovery.`);
}

async function regularFile(root: string, name: string): Promise<string> {
  const path = join(root, name);
  const info = await fileInfo(path);
  if (info === undefined) throw new RecoveryError("MISSING_FILE", name);
  if (!info.isFile() || info.nlink > 1 || relative(path, await realpath(path)) !== "") {
    throw new RecoveryError("INVALID_PATH", `Expected a regular, unaliased file at ${name}.`);
  }
  return path;
}

function validArtifactPath(name: string): boolean {
  const [root, ...segments] = name.split("/");
  return artifactRoots.some((candidate) => root === candidate) && segments.length > 0 &&
    segments.every((segment) =>
      !/[<>:"\\|?*\x00-\x1f]/u.test(segment) && !/[. ]$/u.test(segment) && segment.length > 0 &&
      !/^(?:con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:\.|$)/iu.test(segment),
    );
}

async function describeFile(root: string, name: string): Promise<SnapshotFile> {
  const hash = createHash("sha256");
  let bytes = 0;
  const path = await regularFile(root, name);
  for await (const chunk of createReadStream(path)) {
    hash.update(chunk);
    bytes += chunk.length;
  }
  return { path: name, sha256: hash.digest("hex"), bytes };
}

async function copySnapshotFile(source: string, destination: string, name: string): Promise<void> {
  const input = await regularFile(source, name);
  const output = join(destination, name);
  await mkdir(dirname(output), { recursive: true, mode: 0o700 });
  await pipeline(createReadStream(input), createWriteStream(output, { flags: "wx", mode: 0o600, flush: true }));
}

async function* artifactFiles(stateDir: string, name: string): AsyncGenerator<string> {
  const path = join(stateDir, name);
  await directory(path);
  for await (const entry of await opendir(path)) {
    const child = `${name}/${entry.name}`;
    if (name === "attachments" && entry.isFile() && (entry.name.endsWith(".part") ||
      parseThreadSegmentFromAttachmentId(entry.name) === PENDING_ATTACHMENT_THREAD_SEGMENT)) continue;
    if (!validArtifactPath(child)) throw new RecoveryError("INVALID_PATH", child);
    if (entry.isDirectory()) yield* artifactFiles(stateDir, child);
    else yield child;
  }
}

function inspectDatabase(path: string): number {
  const db = new SQLite.DatabaseSync(path, { readOnly: true, timeout: 5_000 });
  try {
    const result = db.prepare("PRAGMA integrity_check(1)").get();
    if (result?.integrity_check !== "ok") {
      throw new RecoveryError("DIGEST_MISMATCH", "SQLite integrity check failed.");
    }
    const ledgerExists = db.prepare("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'effect_sql_migrations'").get();
    const ledger = ledgerExists === undefined ? [] : db.prepare(
      "SELECT migration_id, name FROM effect_sql_migrations ORDER BY migration_id LIMIT ?",
    ).all(migrationManifest.length + 1);
    const last = ledger.at(-1)?.migration_id;
    if (typeof last !== "number" || ledger.some((row, index) => {
      const known = migrationManifest[index];
      return known?.[0] !== row.migration_id || known[1] !== row.name;
    })) {
      throw new RecoveryError("INCOMPATIBLE_SCHEMA", "This build cannot verify the database migration history.");
    }
    return last;
  } finally {
    db.close();
  }
}

async function captureDatabase(source: string, target: string): Promise<number> {
  if (typeof SQLite.backup !== "function") {
    throw new RecoveryError("SNAPSHOT_UNAVAILABLE", "This Node runtime lacks the native SQLite backup API.");
  }
  const sourceDb = new SQLite.DatabaseSync(source, { readOnly: true, timeout: 5_000 });
  try {
    await SQLite.backup(sourceDb, target);
  } finally {
    sourceDb.close();
  }
  // The backup must be independently readable from one file, without a copied WAL.
  const stagedDb = new SQLite.DatabaseSync(target, { timeout: 5_000 });
  try {
    stagedDb.exec("PRAGMA journal_mode = DELETE");
  } finally {
    stagedDb.close();
  }
  return inspectDatabase(target);
}

async function writeReceipt(root: string, name: string, body: object): Promise<void> {
  const receipt = JSON.stringify(body, null, 2) + "\n";
  if (Buffer.byteLength(receipt) > maxManifestBytes) {
    throw new RecoveryError("INVALID_MANIFEST", "Snapshot manifest exceeds the size limit.");
  }
  await writeFile(join(root, name), receipt, { flag: "wx", mode: 0o600, flush: true });
}

async function prepareDestination(rawTarget: string): Promise<string> {
  const target = absoluteRecoveryPath(rawTarget);
  if (await fileInfo(target)) throw new RecoveryError("TARGET_EXISTS", target);
  await requirePrivateDirectory(dirname(target));
  return target;
}

async function publish(stage: string, target: string): Promise<void> {
  if (await fileInfo(target)) throw new RecoveryError("TARGET_EXISTS", target);
  try {
    await rename(stage, target);
  } catch (error) {
    if (await fileInfo(target)) throw new RecoveryError("TARGET_EXISTS", target);
    throw error;
  }
}

async function withStage<A>(target: string, work: (stage: string) => Promise<A>): Promise<A> {
  const stage = await mkdtemp(join(dirname(target), ".slp-recovery-"));
  try {
    await requirePrivateDirectory(stage);
    return await work(stage);
  } finally {
    await rm(stage, { recursive: true, force: true });
  }
}

async function verifyFileDigests(root: string, manifest: Manifest): Promise<void> {
  for (const expected of manifest.files) {
    const actual = await describeFile(root, expected.path);
    if (actual.sha256 !== expected.sha256 || actual.bytes !== expected.bytes) {
      throw new RecoveryError("DIGEST_MISMATCH", expected.path);
    }
  }
}

async function verifySchema(root: string, manifest: Manifest): Promise<void> {
  const schemaVersion = inspectDatabase(await regularFile(root, databaseName));
  if (manifest.schemaVersion !== schemaVersion) {
    throw new RecoveryError("INCOMPATIBLE_SCHEMA", "Snapshot manifest and SQLite ledger disagree.");
  }
}

export async function validateBackupSource(stateDir: string): Promise<void> {
  await directory(stateDir);
  await regularFile(stateDir, databaseName);
}

export async function backupOffline(input: { stateDir: string; snapshot: string }): Promise<Manifest> {
  const snapshot = await prepareDestination(input.snapshot);
  const nested = relative(input.stateDir, snapshot);
  if (nested === "" || (!isAbsolute(nested) && nested !== ".." && !nested.startsWith(`..${sep}`))) {
    throw new RecoveryError("INVALID_PATH", "Place the snapshot outside the source userdata directory.");
  }
  const dbPath = await regularFile(input.stateDir, databaseName);
  return withStage(snapshot, async (stage) => {
    const capturedAt = new Date().toISOString();
    const schemaVersion = await captureDatabase(dbPath, join(stage, databaseName));
    const files = [await describeFile(stage, databaseName)];
    for (const root of artifactRoots) {
      if (!(await fileInfo(join(input.stateDir, root)))) continue;
      for await (const name of artifactFiles(input.stateDir, root)) {
        if (files.length >= maxSnapshotFiles) throw new RecoveryError("INVALID_MANIFEST", "Snapshot exceeds the file limit.");
        await copySnapshotFile(input.stateDir, stage, name);
        files.push(await describeFile(stage, name));
      }
    }
    const manifest = { format: 1, productVersion: packageJson.version, capturedAt, schemaVersion,
      dispatchDisabled: true, revocationHistory: "unknown", excluded,
      files: files.sort((a, b) => a.path.localeCompare(b.path)) } satisfies Manifest;
    await writeReceipt(stage, manifestName, manifest);
    await publish(stage, snapshot);
    return manifest;
  });
}

async function readManifest(snapshot: string): Promise<Manifest> {
  await requirePrivateDirectory(snapshot);
  const path = await regularFile(snapshot, manifestName);
  const manifestFile = await open(path, "r");
  let manifest: Manifest;
  try {
    const { size } = await manifestFile.stat();
    if (size > maxManifestBytes) throw new Error("manifest too large");
    const buffer = Buffer.alloc(size + 1);
    const { bytesRead } = await manifestFile.read(buffer, 0, buffer.length, 0);
    if (bytesRead !== size) throw new Error("manifest size changed");
    manifest = decodeManifest(JSON.parse(buffer.toString("utf8", 0, bytesRead)));
  } catch {
    throw new RecoveryError("INVALID_MANIFEST", "Snapshot manifest is unreadable or unsupported.");
  } finally {
    await manifestFile.close();
  }
  const names = new Set(manifest.files.map(({ path: name }) => name.toLowerCase()));
  if (manifest.files.length > maxSnapshotFiles || !names.has(databaseName) || names.size !== manifest.files.length ||
    manifest.files.some(({ path: name }) => name !== databaseName && !validArtifactPath(name))) {
    throw new RecoveryError("INVALID_MANIFEST", "Snapshot contains missing, duplicate, or invalid file paths.");
  }
  return manifest;
}

export async function verifySnapshot(rawSnapshot: string): Promise<Manifest> {
  const snapshot = absoluteRecoveryPath(rawSnapshot);
  await requirePrivateDirectory(dirname(snapshot));
  const manifest = await readManifest(snapshot);
  await verifyFileDigests(snapshot, manifest);
  // Open only a private copy so SQLite never loads an unmanifested adjacent WAL file.
  return withStage(snapshot, async (stage) => {
    await copySnapshotFile(snapshot, stage, databaseName);
    const staged = await describeFile(stage, databaseName);
    if (!manifest.files.some(({ path, sha256, bytes }) => path === databaseName && sha256 === staged.sha256 && bytes === staged.bytes)) {
      throw new RecoveryError("DIGEST_MISMATCH", databaseName);
    }
    await verifySchema(stage, manifest);
    return manifest;
  });
}

export async function restoreSnapshot(input: { snapshot: string; targetHome: string }): Promise<Manifest> {
  const target = await prepareDestination(input.targetHome);
  const snapshot = absoluteRecoveryPath(input.snapshot);
  const manifest = await readManifest(snapshot);
  return withStage(target, async (stage) => {
    const stateDir = join(stage, "userdata");
    for (const { path: name } of manifest.files) await copySnapshotFile(snapshot, stateDir, name);
    await verifyFileDigests(stateDir, manifest);
    await verifySchema(stateDir, manifest);
    await writeReceipt(stateDir, restoreFenceName, restoreFence);
    await publish(stage, target);
    return manifest;
  });
}
