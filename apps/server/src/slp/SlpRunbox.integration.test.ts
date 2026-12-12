import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as PlatformError from "effect/PlatformError";
import * as Layer from "effect/Layer";
import * as Schedule from "effect/Schedule";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import { it } from "vite-plus/test";

import * as ServerConfig from "../config.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as Sqlite from "../persistence/Sqlite.ts";
import * as SqlClient from "effect/sql/SqlClient";
import { makeSlpNativeSendGate } from "./integrations/SlpNativeSendGate.ts";
import { makeSlpRuntimeBindings } from "./persistence/SlpRuntimeBindings.ts";
import { makeSlpResourceReservations } from "./persistence/SlpResourceReservations.ts";
import { makeSlpRunbox, type RunboxOwner } from "./integrations/runboxes/SlpRunbox.ts";

const layers = Layer.mergeAll(GitVcsDriver.layer, Sqlite.layerMemory).pipe(
  Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "slp-runbox-config-" })),
  Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);

const capacity = { cpuUnits: 1, ramMiB: 64, pids: 3, diskMiB: 0, gpuSlots: 0 };

it.skipIf(process.platform !== "win32")(
  "uses two real T3 worktrees and fenced Job processes with separate cwd, runtime and browser data",
  async () => {
    await Effect.runPromise(
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const sql = yield* SqlClient.SqlClient;
        const git = yield* GitVcsDriver.GitVcsDriver;
        const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const root = yield* fs.makeTempDirectoryScoped({ prefix: "slp-runbox-" });
        const repo = path.join(root, "fixture repo");
        yield* fs.makeDirectory(repo);
        const runGit = (args: readonly string[]) =>
          spawner.string(ChildProcess.make("git", args, { cwd: repo }));
        yield* runGit(["init", "-q"]);
        yield* fs.writeFileString(path.join(repo, "fixture.txt"), "base");
        yield* runGit(["add", "fixture.txt"]);
        yield* runGit([
          "-c",
          "user.name=Runbox Fixture",
          "-c",
          "user.email=fixture@example.invalid",
          "commit",
          "-qm",
          "baseline",
        ]);
        const commit = (yield* runGit(["rev-parse", "HEAD"])).trim();
        yield* fs.writeFileString(path.join(repo, "fixture.txt"), "original checkout dirty");
        const gate = yield* makeSlpNativeSendGate(makeSlpRuntimeBindings(sql));
        const reservations = makeSlpResourceReservations(sql, randomUUID(), gate.withMission);
        const runbox = yield* makeSlpRunbox(reservations, gate, git, path.join(root, "runboxes"));
        const probe = yield* runbox.probe(capacity);
        assert.equal(probe.profile, "PROCESS");
        assert.deepEqual(probe.enforceableLimits, ["cpuUnits", "ramMiB", "pids"]);

        const mk = (id: string): RunboxOwner => ({
          scope: {
            projectId: "project-fixture",
            missionId: "mission-" + id,
            generation: 0,
            environmentId: "local",
          },
          authority: {
            principal: "fixture:" + id,
            hostEpoch: 1,
            jobGeneration: 0,
            authorityRevision: 1,
          },
          repository: repo,
        });
        const offer = (owner: RunboxOwner, id: string, profile: "PROCESS" | "CONTAINER") => ({
          scope: owner.scope,
          leaseId: "lease:" + id,
          allocationId: "allocation:" + id,
          request: {
            jobId: "job:" + id,
            missionId: owner.scope.missionId,
            taskId: "task:" + id,
            attemptId: "attempt:" + id,
            phase: "test",
            baseCommit: commit,
            candidateDigest: "sha256:" + "0".repeat(64),
            jobGeneration: 0,
            authorityRevision: 1,
            operationKey: "offer:" + id,
            deadline: Date.now() + 90_000,
            priority: "normal" as const,
            requirements: { profile, capabilities: [], capacity, resourceKeys: ["test:" + id] },
          },
        });
        const host = {
          hostId: runbox.hostId,
          hostEpoch: 1,
          capacity: { ...capacity, cpuUnits: 2, ramMiB: 128, pids: 6 },
          reservedForUser: { cpuUnits: 0, ramMiB: 0, pids: 0, diskMiB: 0, gpuSlots: 0 },
          maxBackgroundLeases: 0,
          observedAt: Date.now(),
          validUntil: Date.now() + 90_000,
          leaseDurationMs: 75_000,
          probes: [probe],
        };
        const a = mk("a");
        const b = mk("b");
        assert.deepEqual(
          yield* reservations.reserve(offer(a, "strict", "CONTAINER"), a.authority, host),
          { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" },
        );
        const [one, two] = yield* Effect.all(
          [
            reservations.reserve(offer(a, "a", "PROCESS"), a.authority, host),
            reservations.reserve(offer(b, "b", "PROCESS"), b.authority, host),
          ],
          { concurrency: "unbounded" },
        );
        assert.equal(one.state, "RESERVED");
        assert.equal(two.state, "RESERVED");
        if (one.state !== "RESERVED" || two.state !== "RESERVED") throw new Error("missing leases");

        const [left, right] = yield* Effect.all(
          [runbox.provision(a, one.lease.id), runbox.provision(b, two.lease.id)],
          { concurrency: "unbounded" },
        );
        assert.deepEqual(yield* runbox.provision(a, one.lease.id), left);
        assert.equal((yield* runbox.inspect(a, one.lease.id)).lease.state, "ACTIVE");
        assert.equal((yield* Effect.exit(runbox.inspect(b, one.lease.id)))._tag, "Failure");
        assert.notEqual(left.paths.workspace, right.paths.workspace);
        assert.notEqual(left.paths.runtime, right.paths.runtime);
        assert.notEqual(left.paths.browser, right.paths.browser);
        assert.notEqual(left.paths.temp, right.paths.temp);
        const script =
          'const fs = require("node:fs"); const p = require("node:path");' +
          'const child = require("node:child_process").spawn(process.execPath,["-e","setInterval(()=>{},1000)"],{windowsHide:true,stdio:"ignore"});' +
          'const arg = process.argv[1]; fs.writeFileSync("fixture.txt", arg);' +
          'for(const key of ["SLP_RUNTIME_ROOT","SLP_BROWSER_ROOT","USERPROFILE"]) fs.writeFileSync(p.join(process.env[key],"profile.txt"),arg);' +
          'child.on("spawn",()=>fs.writeFileSync(p.join(process.env.TEMP,"marker"), JSON.stringify([process.cwd(),child.pid])));' +
          "setInterval(()=>{},1000);";
        const firstValue = 'one "quote" \\ Đ';
        const [first, second] = yield* Effect.all(
          [
            runbox.start(a, left.handle, {
              executable: process.execPath,
              argv: ["-e", script, firstValue],
            }),
            runbox.start(b, right.handle, {
              executable: process.execPath,
              argv: ["-e", script, "two"],
            }),
          ],
          { concurrency: "unbounded" },
        );
        assert.notEqual(first.pid, second.pid);
        const waitFor = (cwd: string) =>
          fs
            .readFileString(path.join(cwd, "marker"))
            .pipe(Effect.retry({ times: 100, schedule: Schedule.spaced("25 millis") }));
        const [leftCwd, leftChild] = JSON.parse(yield* waitFor(left.paths.temp)) as [
          string,
          number,
        ];
        const [rightCwd, rightChild] = JSON.parse(yield* waitFor(right.paths.temp)) as [
          string,
          number,
        ];
        assert.equal(leftCwd, left.paths.workspace);
        assert.equal(rightCwd, right.paths.workspace);
        assert.doesNotThrow(() => process.kill(leftChild, 0));
        assert.doesNotThrow(() => process.kill(rightChild, 0));
        for (const dir of [left.paths.home, left.paths.runtime, left.paths.browser]) {
          assert.equal(yield* fs.readFileString(path.join(dir, "profile.txt")), firstValue);
        }
        for (const dir of [right.paths.home, right.paths.runtime, right.paths.browser]) {
          assert.equal(yield* fs.readFileString(path.join(dir, "profile.txt")), "two");
        }
        const stopped = yield* runbox.stop(a, one.lease.id);
        assert.equal(stopped.lease.state, "RELEASED");
        assert.equal(stopped.dirtyRetained, true);
        assert.equal(
          yield* fs.readFileString(path.join(left.paths.workspace, "fixture.txt")),
          firstValue,
        );
        assert.equal(
          yield* fs.readFileString(path.join(repo, "fixture.txt")),
          "original checkout dirty",
        );
        assert.equal(
          yield* fs.readFileString(path.join(right.paths.workspace, "fixture.txt")),
          "two",
        );
        assert.throws(() => process.kill(first.pid, 0));
        assert.throws(() => process.kill(leftChild, 0));
        assert.equal(
          (yield* Effect.exit(
            runbox.start(a, left.handle, {
              executable: process.execPath,
              argv: ["-e", "throw new Error('stale launch')"],
            }),
          ))._tag,
          "Failure",
        );
        assert.doesNotThrow(() => process.kill(second.pid, 0));
        assert.doesNotThrow(() => process.kill(rightChild, 0));
        assert.equal((yield* runbox.stop(b, two.lease.id)).lease.state, "RELEASED");
        assert.throws(() => process.kill(rightChild, 0));

        const reuse = (id: string) => {
          const request = offer(a, id, "PROCESS");
          return {
            ...request,
            request: {
              ...request.request,
              requirements: { ...request.request.requirements, resourceKeys: ["reuse-slot"] },
            },
          };
        };
        const oversized = reuse("oversized");
        assert.equal((yield* reservations.reserve(oversized, a.authority, host)).state, "RESERVED");
        const unopened = yield* runbox.provision(a, oversized.leaseId);
        const canary = path.join(unopened.paths.workspace, "launched.txt");
        const output = path.join(unopened.paths.artifacts, "retained.txt");
        yield* fs.writeFileString(output, "keep this artifact");
        let spawnAttempts = 0;
        const observeSpawner = ChildProcessSpawner.make((command) =>
          Effect.sync(() => ++spawnAttempts).pipe(Effect.andThen(spawner.spawn(command))),
        );
        const markerProgram = 'require("node:fs").writeFileSync(process.argv[1],"launched")';
        const refusal = yield* runbox
          .start(a, unopened.handle, {
            executable: process.execPath,
            argv: ["-e", markerProgram, canary, "x".repeat(12_000)],
          })
          .pipe(
            Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, observeSpawner),
            Effect.flip,
          );
        assert.equal(refusal.reason, "RESOURCE_LIMIT_UNENFORCEABLE");
        assert.equal(spawnAttempts, 0);
        assert.equal(yield* fs.exists(canary), false);

        const next = reuse("after-oversized");
        assert.equal((yield* reservations.reserve(next, a.authority, host)).state, "QUEUED");
        assert.equal((yield* runbox.stop(a, oversized.leaseId)).lease.state, "RELEASED");
        assert.equal((yield* runbox.inspect(a, oversized.leaseId)).lease.state, "RELEASED");
        assert.equal(yield* fs.readFileString(output), "keep this artifact");
        assert.equal((yield* reservations.reserve(next, a.authority, host)).state, "RESERVED");

        const unknown = yield* runbox.provision(a, next.leaseId);
        const unknownSpawner = ChildProcessSpawner.make(() =>
          Effect.sync(() => ++spawnAttempts).pipe(
            Effect.andThen(
              Effect.fail(
                PlatformError.systemError({
                  _tag: "Unknown",
                  module: "ChildProcess",
                  method: "spawn",
                  description: "Fixture lost spawn acknowledgement",
                }),
              ),
            ),
          ),
        );
        yield* runbox
          .start(a, unknown.handle, { executable: process.execPath, argv: ["--version"] })
          .pipe(
            Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, unknownSpawner),
            Effect.flip,
          );
        assert.equal(spawnAttempts, 1);
        const refusedStop = yield* runbox.stop(a, next.leaseId).pipe(Effect.flip);
        assert.equal(refusedStop.reason, "OUTCOME_UNCERTAIN");
        assert.equal((yield* runbox.inspect(a, next.leaseId)).lease.state, "DRAINING");
        assert.equal(
          (yield* reservations.reserve(reuse("after-unknown"), a.authority, host)).state,
          "QUEUED",
        );
      }).pipe(Effect.scoped, Effect.provide(layers)),
    );
  },
  90_000,
);
