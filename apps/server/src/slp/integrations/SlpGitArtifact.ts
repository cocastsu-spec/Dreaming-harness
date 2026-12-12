import { ProjectId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";

import { ServerConfig } from "../../config.ts";
import { ProjectStoreV2 } from "../../orchestration-v2/ProjectStore.ts";
import { GitVcsDriver } from "../../vcs/GitVcsDriver.ts";
import {
  slpProofDigest,
  type CapturedSlpArtifact,
  type SlpArtifactCapture,
} from "../domain/missions/MissionProof.ts";
import { isEvidenceCommit } from "../evidence/EvidenceScalars.ts";

export const makeSlpGitArtifactCapture = Effect.gen(function* () {
  const git = yield* GitVcsDriver;
  const projects = yield* ProjectStoreV2;
  const fs = yield* FileSystem.FileSystem;
  const { baseDir } = yield* ServerConfig;
  const capture: SlpArtifactCapture = Effect.fn("SlpGitArtifact.capture")(
    function* (input) {
      const { projectId, baseCommit, commit } = input;
      if (!isEvidenceCommit(baseCommit) || !isEvidenceCommit(commit)) return undefined;
      const project = yield* projects.get(ProjectId.make(projectId));
      if (Option.isNone(project) || project.value.archivedAt !== null) return undefined;
      const cwd = yield* fs.realPath(project.value.workspaceRoot);
      const execute = (args: readonly string[]) =>
        git.execute({
          operation: "slp.git-artifact.read",
          cwd,
          args: ["--no-replace-objects", "-c", "core.quotePath=true", ...args],
          timeoutMs: 10_000,
          maxOutputBytes: 8192,
        });
      const root = (yield* execute(["rev-parse", "--show-toplevel"])).stdout.trim();
      if (root === "" || (yield* fs.realPath(root)) !== cwd) return undefined;
      const candidate = (yield* execute([
        "rev-parse",
        "--verify",
        `${commit}^{commit}`,
      ])).stdout.trim();
      const base = (yield* execute([
        "rev-parse",
        "--verify",
        `${baseCommit}^{commit}`,
      ])).stdout.trim();
      if (candidate !== commit || base !== baseCommit) return undefined;
      yield* execute(["merge-base", "--is-ancestor", baseCommit, commit]);
      const tree = (yield* execute(["rev-parse", "--verify", `${commit}^{tree}`])).stdout.trim();
      if (!isEvidenceCommit(tree)) return undefined;
      const patchFile = yield* fs.makeTempFileScoped({
        directory: baseDir,
        prefix: "slp-artifact-",
      });
      yield* execute([
        "diff",
        "--binary",
        "--full-index",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        `--output=${patchFile}`,
        baseCommit,
        commit,
        "--",
      ]);
      const info = yield* fs.stat(patchFile);
      if (Number(info.size) > 8 * 1024 * 1024) return undefined;
      const patch = yield* fs.readFile(patchFile);
      return {
        manifest: {
          schemaVersion: 1,
          baseCommit,
          commit,
          tree,
          patchDigest: slpProofDigest(patch),
        },
        patch,
        workspaceRoot: project.value.workspaceRoot,
      } satisfies CapturedSlpArtifact;
    },
    Effect.scoped,
    Effect.orElseSucceed(() => undefined),
  );
  return capture;
});
