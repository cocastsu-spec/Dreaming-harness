// @effect-diagnostics nodeBuiltinImport:off - The checksum test uses a real temporary installer fixture.
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it } from "vite-plus/test";

import {
  desktopArtifactSha256,
  verifyDesktopArtifactChecksum,
} from "./desktop-artifact-integrity.ts";

it("verifies the final installer and rejects it after one byte changes", async () => {
  const directory = await mkdtemp(join(tmpdir(), "dreaming-slp-checksum-"));
  try {
    const filename = "Dreaming-SLP thử nghiệm.exe";
    const installer = join(directory, filename);
    const expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    await writeFile(installer, "abc");
    await writeFile(`${installer}.sha256`, `${expected}  ${filename}\n`);
    expect(await desktopArtifactSha256(installer)).toBe(expected);
    await expect(verifyDesktopArtifactChecksum(installer)).resolves.toBeUndefined();

    await writeFile(installer, "abd");
    await expect(verifyDesktopArtifactChecksum(installer)).rejects.toThrow("does not match");
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
