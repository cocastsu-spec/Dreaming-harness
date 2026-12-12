// @effect-diagnostics nodeBuiltinImport:off - Validate and read the same no-follow file descriptor.
import { createHash } from "node:crypto";
import { constants, type BigIntStats } from "node:fs";
import { chmod, lstat, mkdir, open, opendir, realpath, writeFile } from "node:fs/promises";
import * as Path from "node:path";
import { parseDocument } from "yaml";

export interface SkillLimits {
  readonly maxEntries: number;
  readonly maxBytes: number;
  readonly maxDepth: number;
}

export const defaultSkillLimits: SkillLimits = { maxEntries: 256, maxBytes: 8 * 1024 * 1024, maxDepth: 12 };

export type SkillFileEntry =
  | { readonly path: string; readonly kind: "directory"; readonly mode: 0o755 }
  | { readonly path: string; readonly kind: "file"; readonly mode: 0o644 | 0o755; readonly bytes: number; readonly sha256: string };

export const skillDigest = (bytes: string | Uint8Array) => createHash("sha256").update(bytes).digest("hex");
const comparePath = (left: string, right: string) => left < right ? -1 : left > right ? 1 : 0;
const reservedWindowsName = /^(?:con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:\.|$)/iu;

export function skillPathSegment(value: string) {
  if (value === "" || value === "." || value === ".." || value.length > 240 ||
      value !== value.normalize("NFC") || /[/\\<>:"|?*\u0000-\u001f]/u.test(value) ||
      /[. ]$/u.test(value) || reservedWindowsName.test(value) || /~[0-9]+(?:\.|$)/u.test(value)) {
    throw new Error(`Invalid skill path segment ${JSON.stringify(value)}.`);
  }
  return value;
}

const skillNamePattern = /^[a-z0-9]+(?:-[a-z0-9]+)*$/u;
function validateSkillName(name: string) {
  if (name.length > 64 || !skillNamePattern.test(name)) throw new Error("Invalid native skill name.");
  return name;
}

export function canonicalSkillManifest(name: string, files: ReadonlyArray<SkillFileEntry>) {
  const paths = new Set<string>();
  const entries = Array.from(files, (entry): SkillFileEntry => {
    const path = entry.path.split("/").map(skillPathSegment).join("/");
    const knownPath = path.toUpperCase().normalize("NFC");
    if (paths.has(knownPath)) throw new Error(`Duplicate skill path ${JSON.stringify(path)}.`);
    paths.add(knownPath);
    return entry.kind === "file" ? { path, kind: "file", mode: entry.mode, bytes: entry.bytes, sha256: entry.sha256 }
      : { path, kind: "directory", mode: 0o755 };
  }).sort((left, right) => comparePath(left.path, right.path));
  const manifest = { version: 1, name: validateSkillName(name), entries } as const;
  const json = JSON.stringify(manifest);
  return {
    manifest,
    json,
    manifestDigest: `sha256:${skillDigest(json)}`,
    packageDigest: `sha256:${skillDigest(`t3-slp-skill-package-v1\0${json}`)}`,
  };
}

export interface ReadSkillPackage extends ReturnType<typeof canonicalSkillManifest> {
  readonly content: ReadonlyMap<string, Uint8Array>;
}

const sameFile = (left: BigIntStats, right: BigIntStats) =>
  left.dev === right.dev && left.ino !== 0n && left.ino === right.ino;
const sameFileRevision = (left: BigIntStats, right: BigIntStats) =>
  sameFile(left, right) && left.size === right.size && left.mode === right.mode &&
  left.mtimeNs === right.mtimeNs && left.ctimeNs === right.ctimeNs;

async function requireUnaliasedEntry(path: string, directory: boolean) {
  const info = await lstat(path, { bigint: true });
  if ((directory ? !info.isDirectory() : !info.isFile() || info.nlink !== 1n) ||
      info.ino === 0n || Path.relative(path, await realpath(path)) !== "") {
    throw new Error("Skill bundle contains an aliased or unsupported entry.");
  }
  return info;
}

export async function requireSkillDirectory(directory: string) {
  const absolute = Path.resolve(directory);
  await requireUnaliasedEntry(absolute, true);
  return absolute;
}

async function readFile(path: string, before: BigIntStats, maxBytes: number) {
  if (before.size > BigInt(maxBytes)) throw new Error("Skill package exceeds its byte limit.");
  const handle = await open(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | (constants.O_NONBLOCK ?? 0));
  try {
    const current = await handle.stat({ bigint: true });
    if (!current.isFile() || current.nlink !== 1n || !sameFileRevision(before, current)) {
      throw new Error("Skill file changed before it could be read.");
    }
    const contents = Buffer.alloc(Number(before.size) + 1);
    let offset = 0;
    while (offset < contents.length) {
      const { bytesRead } = await handle.read(contents, offset, contents.length - offset, offset);
      if (bytesRead === 0) break;
      offset += bytesRead;
    }
    const after = await requireUnaliasedEntry(path, false);
    if (offset !== Number(before.size) || !sameFileRevision(before, after) ||
        !sameFileRevision(before, await handle.stat({ bigint: true }))) {
      throw new Error("Skill file changed while reading it.");
    }
    return contents.subarray(0, offset);
  } finally {
    await handle.close();
  }
}

function readInstructions(content: Uint8Array, files: ReadonlyMap<string, Uint8Array>) {
  const decoded = new TextDecoder("utf-8", { fatal: true }).decode(content);
  const frontmatter = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/u.exec(decoded);
  if (frontmatter === null) throw new Error("SKILL.md requires native name and description frontmatter.");
  const document = parseDocument(frontmatter[1]!, { uniqueKeys: true });
  if (document.errors.length > 0 || document.warnings.length > 0) throw new Error("Invalid SKILL.md frontmatter.");
  const metadata: unknown = document.toJS({ maxAliasCount: 0 });
  if (typeof metadata !== "object" || metadata === null || !("name" in metadata) ||
      typeof metadata.name !== "string" || !("description" in metadata) ||
      typeof metadata.description !== "string" || metadata.description.trim() === "" || metadata.description.length > 1024) {
    throw new Error("SKILL.md requires native name and description frontmatter.");
  }

  const body = decoded.slice(frontmatter[0].length);
  for (const match of body.matchAll(/\[[^\]\r\n]+\]\(\s*(?:<([^>\r\n]+)>|([^\s)]+))/gu)) {
    const href = match[1] ?? match[2]!;
    if (href.startsWith("#") || /^(?:https?:|mailto:)/iu.test(href)) continue;
    const target = decodeURIComponent(href.split(/[?#]/u, 1)[0]!).replace(/^\.\//u, "");
    const resolved = target.split("/").map(skillPathSegment).join("/");
    if (!files.has(resolved)) throw new Error(`SKILL.md refers to a missing package resource ${JSON.stringify(resolved)}.`);
  }
  return metadata.name;
}

export async function readSkillPackage(directory: string, limits: SkillLimits): Promise<ReadSkillPackage> {
  for (const value of [limits.maxEntries, limits.maxBytes, limits.maxDepth]) {
    if (!Number.isSafeInteger(value) || value < 1) throw new Error("Invalid skill package limits.");
  }
  const root = await requireSkillDirectory(directory);
  const files: SkillFileEntry[] = [];
  const content = new Map<string, Uint8Array>();
  let total = 0;

  const walk = async (folder: string, parts: ReadonlyArray<string>): Promise<void> => {
    const before = await requireUnaliasedEntry(folder, true);
    for await (const candidate of await opendir(folder)) {
      if (files.length >= limits.maxEntries || parts.length >= limits.maxDepth) {
        throw new Error("Skill package exceeds its entry or depth limit.");
      }
      const name = skillPathSegment(candidate.name);
      const path = Path.join(folder, name);
      const entryParts = [...parts, name];
      const relative = entryParts.join("/");
      if (candidate.isDirectory()) {
        files.push({ path: relative, kind: "directory", mode: 0o755 });
        await walk(path, entryParts);
      } else {
        const status = await requireUnaliasedEntry(path, false);
        const bytes = await readFile(path, status, limits.maxBytes - total);
        const mode = process.platform !== "win32" && (status.mode & 0o111n) !== 0n ? 0o755 : 0o644;
        files.push({ path: relative, kind: "file", mode, bytes: bytes.byteLength, sha256: skillDigest(bytes) });
        content.set(relative, bytes);
        total += bytes.byteLength;
      }
    }
    if (!sameFileRevision(before, await requireUnaliasedEntry(folder, true))) {
      throw new Error("Skill directory changed while reading it.");
    }
  };
  await walk(root, []);
  const skill = content.get("SKILL.md");
  if (skill === undefined) throw new Error("Skill package requires a root SKILL.md.");
  return { ...canonicalSkillManifest(readInstructions(skill, content), files), content };
}

/** The destination must already be reserved by the registry. Files are never replaced. */
export async function writeSkillPackage(root: string, pkg: ReadSkillPackage, limits: SkillLimits) {
  await requireSkillDirectory(root);
  for (const entry of pkg.manifest.entries) {
    const path = Path.join(root, ...entry.path.split("/"));
    if (entry.kind === "directory") {
      await mkdir(path, { mode: 0o700 });
    } else {
      await writeFile(path, pkg.content.get(entry.path)!, { flag: "wx", mode: 0o600 });
      await chmod(path, entry.mode === 0o755 ? 0o500 : 0o400);
    }
  }
  const verified = await readSkillPackage(root, limits);
  if (verified.json !== pkg.json) throw new Error("Materialized skill package does not match its manifest.");
}
