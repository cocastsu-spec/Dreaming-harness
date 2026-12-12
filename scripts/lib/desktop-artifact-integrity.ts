// @effect-diagnostics nodeBuiltinImport:off - Package verification streams the final installer through Node's SHA-256 implementation.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { readFile } from "node:fs/promises";
import { basename } from "node:path";

export async function desktopArtifactSha256(file: string): Promise<string> {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(file)) {
    hash.update(chunk);
  }
  return hash.digest("hex");
}

export async function verifyDesktopArtifactChecksum(installer: string): Promise<void> {
  const sidecar = await readFile(`${installer}.sha256`, "utf8");
  const match = /^([\da-f]{64})  ([^\r\n]+)\r?\n$/iu.exec(sidecar);
  if (!match || match[2] !== basename(installer)) {
    throw new Error("Invalid installer checksum file.");
  }
  const actual = await desktopArtifactSha256(installer);
  if (actual !== match[1]?.toLowerCase()) {
    throw new Error("Installer SHA-256 does not match its checksum file.");
  }
}
