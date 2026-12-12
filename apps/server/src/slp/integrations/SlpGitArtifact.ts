import { ProjectId, SlpCommandError, type SlpIntegrationResult } from "@t3tools/contracts";
import * as Deferred from "effect/Deferred";
import * as Fiber from "effect/Fiber";
import * as Path from "effect/Path";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";

import { ServerConfig } from "../../config.ts";
import { ProjectStoreV2 } from "../../orchestration-v2/ProjectStore.ts";
import { GitVcsDriver, RepositoryHooks } from "../../vcs/GitVcsDriver.ts";
import {
  slpProofDigest,
  type CapturedSlpArtifact,
  type SlpArtifactCapture,
} from "../domain/missions/MissionProof.ts";
import { isEvidenceCommit } from "../evidence/EvidenceScalars.ts";

export interface SlpIntegrationGitTarget {
  readonly operationId: string;
  readonly planId: string;
  readonly lineageId: string;
  readonly projectId: string;
  readonly missionId: string;
  readonly version: number;
  readonly generation: number;
  readonly graphVersion: number;
  readonly sourceGraphVersion: number;
  readonly leadId: string;
  readonly engineerId: string;
  readonly taskId: string;
  readonly attemptId: string;
  readonly assignmentId: string;
  readonly workspaceRef: string;
  readonly bindingId: string;
  readonly environmentId: string;
  readonly leaseId: string;
  readonly allocationId: string;
  readonly hostEpoch: number;
  readonly serverEpoch: string;
  readonly fencingToken: number;
  readonly manifestDigest: string;
  readonly intentId: string;
  readonly runId: string;
  readonly reviewId: string;
  readonly repository: string;
  readonly worktree: string;
  readonly branch: string;
  readonly baseCommit: string;
  readonly commit: string;
  readonly tree: string;
  readonly artifactDigest: string;
  readonly reviewDigest: string;
  readonly graphDigest: string;
  readonly sourceGraphDigest: string;
  readonly acceptedHeads: SlpIntegrationResult["acceptedHeads"];
}

export interface SlpIntegrationGitProof {
  readonly receipt: string;
}
export type SlpIntegrationGitVerifier = (
  target: SlpIntegrationGitTarget,
) => Effect.Effect<SlpIntegrationGitProof, SlpCommandError, Scope.Scope>;

const activeProofs = new WeakMap<
  SlpIntegrationGitProof,
  { identity: string; closed: Effect.Effect<void> }
>();
export const isIntegrationGitProofActive = (proof: SlpIntegrationGitProof) =>
  activeProofs.has(proof);
export const matchesIntegrationGitProof = (
  target: SlpIntegrationGitTarget,
  proof?: SlpIntegrationGitProof,
) => proof !== undefined && activeProofs.get(proof)?.identity === JSON.stringify(target);
const stale = () => new SlpCommandError({ code: "STALE_EVIDENCE" });

export function whileIntegrationGitProofHeld<A, E, R>(
  proof: SlpIntegrationGitProof,
  effect: Effect.Effect<A, E, R>,
) {
  const active = activeProofs.get(proof);
  return active
    ? Effect.raceFirst(effect, active.closed.pipe(Effect.andThen(Effect.fail(stale()))))
    : Effect.fail(stale());
}

// Git's prepared verify-only transaction holds both the checkout HEAD and its branch until SQLite commits.
export const makeSlpIntegrationGitVerifier = Effect.gen(function* () {
  const git = yield* GitVcsDriver;
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const verify: SlpIntegrationGitVerifier = Effect.fn("SlpGitArtifact.verifyIntegration")(
    function* (target) {
      const { commit, tree, baseCommit, branch, acceptedHeads } = target;
      if (
        ![commit, tree, baseCommit, ...acceptedHeads.map((h) => h.acceptedCommit)].every(
          isEvidenceCommit,
        ) ||
        !acceptedHeads.length
      )
        return yield* stale();
      const cwd = yield* fs.realPath(target.worktree);
      const repository = yield* fs.realPath(target.repository);
      if (
        path.relative(cwd, repository) === "" ||
        path.relative(cwd, target.worktree) !== "" ||
        path.relative(repository, target.repository) !== ""
      )
        return yield* stale();
      const execute = (where: string, args: readonly string[]) =>
        git
          .execute({
            operation: "slp.integration.git",
            cwd: where,
            args: ["--no-replace-objects", ...args],
            timeoutMs: 10000,
            maxOutputBytes: 65536,
          })
          .pipe(Effect.map((r) => r.stdout.trimEnd()));
      // A capture token only exists while the native reference transaction is alive. EOF and interruption abort it.
      const prepared = yield* Deferred.make<boolean>();
      const release = yield* Deferred.make<void>();
      const identity = JSON.stringify(target);
      let proof: SlpIntegrationGitProof | undefined;
      const fence = yield* git
        .execute({
          operation: "slp.integration.holdHead",
          cwd,
          args: ["--no-replace-objects", "update-ref", "--stdin"],
          timeoutMs: 120_000,
          stdin: Stream.concat(
            Stream.make("start\nverify HEAD " + commit + "\nprepare\n"),
            Stream.fromEffect(Deferred.await(release).pipe(Effect.as("abort\n"))),
          ),
          progress: {
            onStdoutLine: (line) =>
              line === "prepare: ok"
                ? Deferred.succeed(prepared, true).pipe(Effect.asVoid)
                : Effect.void,
          },
        })
        .pipe(
          Effect.ensuring(
            Effect.gen(function* () {
              if (proof) activeProofs.delete(proof);
              yield* Deferred.succeed(prepared, false);
            }),
          ),
          Effect.provideService(RepositoryHooks, { _tag: "none" }),
          Effect.forkScoped,
        );
      yield* Effect.addFinalizer(() =>
        Effect.gen(function* () {
          if (proof) activeProofs.delete(proof);
          yield* Deferred.succeed(release, undefined);
          yield* Fiber.await(fence).pipe(Effect.timeout("3 seconds"), Effect.ignore);
        }),
      );
      if (!(yield* Deferred.await(prepared).pipe(Effect.timeout("5 seconds"))))
        return yield* stale();
      const root = yield* execute(repository, [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
      ]);
      const checkout = yield* execute(cwd, [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
        "HEAD",
        "HEAD^{tree}",
      ]);
      const [rootPath, common] = root.split(/\r?\n/),
        [stagePath, stageCommon, head, observedTree] = checkout.split(/\r?\n/);
      const branchRef = yield* execute(cwd, ["symbolic-ref", "HEAD"]);
      if (
        !rootPath ||
        !stagePath ||
        !common ||
        !stageCommon ||
        path.relative(rootPath, repository) !== "" ||
        path.relative(stagePath, cwd) !== "" ||
        path.relative(common, stageCommon) !== "" ||
        head !== commit ||
        observedTree !== tree ||
        branchRef !== "refs/heads/" + branch
      )
        return yield* stale();
      const records = yield* execute(repository, ["worktree", "list", "--porcelain", "-z"]);
      if (
        !records.split("\0\0").some((record) => {
          const [directory, ...fields] = record.split("\0");
          return (
            directory?.startsWith("worktree ") &&
            path.relative(directory.slice(9), cwd) === "" &&
            fields.includes("branch refs/heads/" + branch) &&
            fields.includes("HEAD " + commit) &&
            !fields.some((f) => f.startsWith("prunable"))
          );
        })
      )
        return yield* stale();
      for (const ancestor of [baseCommit, ...acceptedHeads.map((h) => h.acceptedCommit)])
        yield* execute(cwd, ["merge-base", "--is-ancestor", ancestor, commit]);
      const commonDirectory = yield* fs.realPath(common);
      if (fence.pollUnsafe() !== undefined) return yield* stale();
      proof = Object.freeze({
        receipt: JSON.stringify({
          ...target,
          git: {
            repository,
            worktree: cwd,
            commonDirectory,
            branchRef,
            head,
            tree: observedTree,
            verifiedSourceCommits: acceptedHeads.map((pin) => pin.acceptedCommit),
          },
        }),
      });
      activeProofs.set(proof, { identity, closed: Fiber.await(fence).pipe(Effect.asVoid) });
      return proof;
    },
    (effect) => effect.pipe(Effect.timeout("60 seconds"), Effect.mapError(stale)),
  );
  return verify;
});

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
