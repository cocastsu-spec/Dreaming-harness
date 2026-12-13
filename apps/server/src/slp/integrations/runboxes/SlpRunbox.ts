// @effect-diagnostics-next-line nodeBuiltinImport:off -- Runbox receipt and branch identifiers use synchronous digests.
import { createHash, randomUUID } from "node:crypto";
// @effect-diagnostics-next-line nodeBuiltinImport:off -- The managed volume's free blocks are unavailable through Effect FileSystem.
import { statfs } from "node:fs/promises";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as KeyedLock from "@t3tools/shared/KeyedLock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";

import * as ServerConfig from "../../../config.ts";
import { GitVcsDriver, RepositoryHooks } from "../../../vcs/GitVcsDriver.ts";
import { withWorkspaceLease } from "../../../workspace/workspaceLease.ts";
import type { SlpIntegrationGitTarget } from "../SlpGitArtifact.ts";
import type {
  HostBudget,
  LeaseHandle,
  ResourceAuthority,
  ResourceLease,
} from "../../domain/allocations/ResourceAdmission.ts";
import { SlpResourceReservations } from "../../persistence/SlpResourceReservations.ts";
import { finishSlpMissionDrain } from "../../persistence/SlpMissionDrain.ts";
import { SlpNativeSendGate } from "../SlpNativeSendGate.ts";
import { startWindowsJob, type RunboxCommand } from "./WindowsJob.ts";

type Reservations = SlpResourceReservations["Service"];
type Job = Effect.Success<ReturnType<typeof startWindowsJob>>;
type Capacity = HostBudget["capacity"];

export interface RunboxOwner {
  readonly scope: Parameters<Reservations["inspectOwned"]>[0];
  readonly authority: ResourceAuthority;
  readonly repository: string;
}

export class SlpRunboxError extends Schema.TaggedError<SlpRunboxError>()("SlpRunboxError", {
  reason: Schema.Literals([
    "SCOPE_DENIED",
    "STALE_GENERATION",
    "RESOURCE_LIMIT_UNENFORCEABLE",
    "OUTCOME_UNCERTAIN",
    "VALIDATION_ERROR",
  ]),
}) {}

const fail = (reason: SlpRunboxError["reason"]) => new SlpRunboxError({ reason });
const encodeJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
const digest = (json: string) => "sha256:" + createHash("sha256").update(json).digest("hex");

const leaseHandle = (lease: ResourceLease): LeaseHandle => ({
  leaseId: lease.id,
  allocationId: lease.allocationId,
  hostEpoch: lease.hostEpoch,
  fencingToken: lease.fencingToken,
});

const probeKey = ({ cpuUnits, ramMiB, pids }: Capacity) =>
  digest(`slp-windows-job-v1:${cpuUnits}:${ramMiB}:${pids}`);

interface RunboxPaths {
  readonly root: string;
  readonly workspace: string;
  readonly runtime: string;
  readonly temp: string;
  readonly home: string;
  readonly browser: string;
  readonly artifacts: string;
}

interface RunboxManifest {
  readonly workspaceRef: string;
  readonly handle: LeaseHandle;
  readonly paths: RunboxPaths;
  readonly branch: string;
  readonly baseCommit: string;
  readonly profile: "WORKTREE" | "PROCESS";
  readonly manifestDigest: string;
  readonly effectiveLimits: Readonly<Partial<Capacity>>;
  readonly reservedPorts?: readonly [number, number];
}

interface TrackedRunbox {
  readonly scope: RunboxOwner["scope"];
  readonly principal: string;
  readonly repository: string;
  readonly paths: RunboxPaths;
  manifest?: RunboxManifest;
  running?: Job;
  uncertainStart?: boolean;
}

export const makeSlpRunbox = Effect.fn("SlpRunbox.make")(function* (
  reservations: Reservations,
  gate: SlpNativeSendGate["Service"],
  git: GitVcsDriver["Service"],
  managedRoot: string,
) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const serviceScope = yield* Scope.Scope;
  const hostEnv = yield* HostProcess.Environment;
  const hostId = "local:" + (yield* HostProcess.Hostname);
  const lock = yield* KeyedLock.make<string>();
  const tracked = new Map<string, TrackedRunbox>();
  const workspaceLeases = new Map<string, string>();

  const fromOs = Effect.mapError(() => fail("OUTCOME_UNCERTAIN"));
  const fromLimit = Effect.mapError(() => fail("RESOURCE_LIMIT_UNENFORCEABLE"));

  const samePath = (a: string, b: string) => path.relative(a, b) === "";
  const contains = (parent: string, child: string) => {
    const relative = path.relative(parent, child);
    return (
      relative === "" ||
      (!path.isAbsolute(relative) && relative !== ".." && !relative.startsWith(".." + path.sep))
    );
  };
  const exactDirectory = Effect.fn("SlpRunbox.exactDirectory")(function* (expected: string) {
    const [actual, info] = yield* Effect.all([fs.realPath(expected), fs.stat(expected)]).pipe(
      fromOs,
    );
    if (!samePath(expected, actual) || info.type !== "Directory")
      return yield* fail("SCOPE_DENIED");
    return actual;
  });
  const runboxRoot = Effect.fn("SlpRunbox.root")(function* () {
    const parent = yield* fs.realPath(path.dirname(managedRoot)).pipe(fromOs);
    const root = path.join(parent, path.basename(managedRoot));
    if (!(yield* fs.exists(root).pipe(fromOs))) {
      yield* fs.makeDirectory(root, { recursive: true }).pipe(fromOs);
    }
    return yield* exactDirectory(root);
  });
  const allocationLayout = Effect.fn("SlpRunbox.allocationLayout")(function* (
    scope: RunboxOwner["scope"], lease: ResourceLease, repository: string,
  ) {
    const root = yield* runboxRoot();
    if (contains(repository, root) || contains(root, repository)) return yield* fail("SCOPE_DENIED");
    const identity = yield* encodeJson([
      scope.projectId, scope.missionId, scope.environmentId, scope.generation, lease.id, lease.allocationId,
    ]).pipe(fromOs);
    const key = digest(identity).slice(7, 31);
    const allocation = path.join(root, key);
    const paths = {
      root: allocation, workspace: path.join(allocation, "src"), runtime: path.join(allocation, "runtime"),
      temp: path.join(allocation, "temp"), home: path.join(allocation, "home"),
      browser: path.join(allocation, "browser"), artifacts: path.join(allocation, "artifacts"),
    };
    return { paths, branch: "slp-runbox/" + key };
  });
  const readAvailableDiskMiB = runboxRoot().pipe(
    Effect.flatMap((root) =>
      Effect.tryPromise({
        try: () => statfs(root),
        catch: () => fail("OUTCOME_UNCERTAIN"),
      }),
    ),
    Effect.map(({ bavail, bsize }) => Math.floor((bavail * bsize) / 2 ** 20)),
    Effect.orElseSucceed(() => 0),
  );

  const environment = (paths: Pick<RunboxPaths, "home" | "runtime" | "browser" | "temp">) => ({
    SystemRoot: hostEnv.SystemRoot || hostEnv.SYSTEMROOT || hostEnv.windir || "C:\\Windows",
    WINDIR: hostEnv.SystemRoot || hostEnv.SYSTEMROOT || hostEnv.windir || "C:\\Windows",
    HOME: paths.home,
    USERPROFILE: paths.home,
    APPDATA: paths.runtime,
    LOCALAPPDATA: paths.runtime,
    XDG_CONFIG_HOME: paths.runtime,
    XDG_DATA_HOME: paths.runtime,
    TEMP: paths.temp,
    TMP: paths.temp,
    TMPDIR: paths.temp,
    SLP_RUNTIME_ROOT: paths.runtime,
    SLP_BROWSER_ROOT: paths.browser,
  });

  const probeJob = Effect.fn("SlpRunbox.probeJob")(function* (
    capacity: Capacity,
    directory: string,
  ) {
    const env = environment({
      home: directory,
      runtime: directory,
      browser: directory,
      temp: directory,
    });
    const job = yield* startWindowsJob(
      {
        ...capacity,
        cwd: directory,
        command: null,
        stopPath: path.join(directory, randomUUID()),
      },
      env,
    ).pipe(fromLimit);
    yield* job.wait.pipe(fromLimit);
    return { cpuUnits: job.cpuUnits, ramMiB: job.ramMiB, pids: job.pids };
  });
  const probe = Effect.fn("SlpRunbox.probe")(function* (capacity: Capacity) {
    const root = yield* runboxRoot();
    yield* Effect.scoped(
      fs.makeTempDirectoryScoped({ directory: root, prefix: "probe-" }).pipe(
        fromOs,
        Effect.flatMap((directory) => probeJob(capacity, directory)),
      ),
    );
    return {
      profile: "PROCESS",
      digest: probeKey(capacity),
      capabilities: [],
      enforceableLimits: ["cpuUnits", "ramMiB", "pids"],
    } as const satisfies HostBudget["probes"][number];
  });

  const owned = Effect.fn("SlpRunbox.owned")(function* (owner: RunboxOwner, leaseId: string) {
    const lease = yield* reservations
      .inspectOwned(owner.scope, leaseId, owner.authority.principal)
      .pipe(fromOs);
    if (lease === undefined || lease.hostId !== hostId) return yield* fail("SCOPE_DENIED");
    return lease;
  });

  const inspect = Effect.fn("SlpRunbox.inspect")(function* (owner: RunboxOwner, leaseId: string) {
    return yield* lock.withLock(
      leaseId,
      Effect.gen(function* () {
        const lease = yield* owned(owner, leaseId);
        const local = tracked.get(leaseId);
        if (local?.manifest === undefined) return { lease, manifest: undefined };
        yield* Effect.forEach(Object.values(local.paths), exactDirectory);
        return { lease, manifest: local.manifest };
      }),
    );
  });

  const provision = Effect.fn("SlpRunbox.provision")(function* (
    owner: RunboxOwner,
    leaseId: string,
  ) {
    return yield* lock.withLock(
      leaseId,
      Effect.gen(function* () {
        const lease = yield* owned(owner, leaseId);
        const repository = yield* fs.realPath(owner.repository).pipe(fromOs);
        const previous = tracked.get(leaseId);
        if (previous !== undefined && !samePath(previous.repository, repository)) {
          return yield* fail("SCOPE_DENIED");
        }
        if (previous?.manifest !== undefined) {
          if (
            !(yield* reservations
              .canUse(owner.scope, previous.manifest.handle, owner.authority)
              .pipe(fromOs))
          ) {
            return yield* fail("STALE_GENERATION");
          }
          yield* Effect.forEach(Object.values(previous.paths), exactDirectory);
          return previous.manifest;
        }
        const { profile } = lease.request.requirements;
        if (profile !== "WORKTREE" && profile !== "PROCESS") {
          return yield* fail("RESOURCE_LIMIT_UNENFORCEABLE");
        }
        if (
          profile === "PROCESS" &&
          (process.platform !== "win32" ||
            lease.enforcementProbeDigest !== probeKey(lease.capacity) ||
            lease.request.requirements.capabilities.length !== 0 ||
            lease.request.accountGrantRef !== undefined)
        ) {
          return yield* fail("RESOURCE_LIMIT_UNENFORCEABLE");
        }
        if (previous !== undefined || lease.state !== "RESERVED")
          return yield* fail("STALE_GENERATION");
        const commit = yield* git
          .resolveCommit({ cwd: repository, revision: lease.request.baseCommit })
          .pipe(fromOs);
        if (commit.commitSha !== lease.request.baseCommit) return yield* fail("VALIDATION_ERROR");
        const { paths, branch } = yield* allocationLayout(owner.scope, lease, repository);
        const allocation = paths.root;
        const handle = leaseHandle(lease);
        const workspace = yield* reservations
          .beginProvisioning(owner.scope, handle, owner.authority)
          .pipe(fromOs);
        if (workspace === undefined) return yield* fail("STALE_GENERATION");

        yield* fs.makeDirectory(allocation).pipe(fromOs);
        yield* exactDirectory(allocation);
        const entry: TrackedRunbox = {
          paths,
          repository,
          scope: { ...owner.scope },
          principal: lease.principal,
        };
        tracked.set(leaseId, entry);
        yield* Effect.forEach(
          [paths.runtime, paths.temp, paths.home, paths.browser, paths.artifacts],
          (dir) => fs.makeDirectory(dir).pipe(fromOs, Effect.andThen(exactDirectory(dir))),
        );
        const effectiveLimits =
          profile === "PROCESS" ? yield* probeJob(lease.capacity, paths.temp) : {};
        yield* withWorkspaceLease(
          repository,
          git.createWorktree({
            cwd: repository,
            path: paths.workspace,
            refName: lease.request.baseCommit,
            newRefName: branch,
          }),
        ).pipe(Effect.provideService(RepositoryHooks, { _tag: "none" }), fromOs);
        yield* exactDirectory(paths.workspace);
        const head = yield* git
          .resolveCommit({ cwd: paths.workspace, revision: "HEAD" })
          .pipe(fromOs);
        const status = yield* git.statusDetailsLocal(paths.workspace).pipe(fromOs);
        if (head.commitSha !== lease.request.baseCommit || status.branch !== branch) {
          return yield* fail("OUTCOME_UNCERTAIN");
        }
        const evidence = {
          workspaceRef: `workspace:${randomUUID()}`,
          handle,
          paths,
          branch,
          baseCommit: head.commitSha,
          profile,
          effectiveLimits,
          ...(lease.request.requirements.portRange === undefined
            ? {}
            : { reservedPorts: lease.request.requirements.portRange }),
        };
        const encodedEvidence = yield* encodeJson(evidence).pipe(fromOs);
        const manifest: RunboxManifest = { ...evidence, manifestDigest: digest(encodedEvidence) };
        const encodedManifest = yield* encodeJson(manifest).pipe(fromOs);
        yield* fs
          .writeFileString(path.join(allocation, "manifest.json"), encodedManifest)
          .pipe(fromOs);
        const activation = yield* reservations
          .activate(
            owner.scope,
            {
              ...handle,
              profile,
              manifestDigest: manifest.manifestDigest,
              effectiveLimits,
              enforcementProbeDigest: lease.enforcementProbeDigest,
              effectiveCapabilities: [],
            },
            owner.authority,
          )
          .pipe(fromOs);
        if (activation.state !== "ACTIVE") return yield* fail(activation.reason);
        entry.manifest = manifest;
        workspaceLeases.set(manifest.workspaceRef, leaseId);
        return manifest;
      }),
    );
  });

  // Stop takes the allocation lock before the Mission gate. These checks only read owner state.
  const readAssignmentWorkspace = Effect.fn("SlpRunbox.readAssignmentWorkspace")(function* (
    entry: TrackedRunbox,
    lease: ResourceLease,
    repository: string,
    draining = false,
    expectedHead?: string,
  ) {
    const manifest = entry.manifest;
    if (
      manifest?.profile !== "WORKTREE" ||
      lease.hostId !== hostId ||
      lease.request.accountGrantRef === undefined ||
      lease.request.baseCommit !== manifest.baseCommit ||
      lease.allocationEvidence?.manifestDigest !== manifest.manifestDigest ||
      (!draining && !(yield* reservations
        .canUse(entry.scope, leaseHandle(lease), {
          principal: lease.principal,
          hostEpoch: lease.hostEpoch,
          jobGeneration: lease.request.jobGeneration,
          authorityRevision: lease.request.authorityRevision,
        })
        .pipe(fromOs)))
    )
      return undefined;

    if (!samePath(entry.repository, yield* fs.realPath(repository).pipe(fromOs))) return undefined;
    yield* exactDirectory(entry.paths.root);
    yield* exactDirectory(entry.paths.workspace);
    const manifestPath = path.join(entry.paths.root, "manifest.json");
    if (
      !samePath(manifestPath, yield* fs.realPath(manifestPath).pipe(fromOs)) ||
      (yield* fs.stat(manifestPath).pipe(fromOs)).type !== "File" ||
      (yield* fs.readFileString(manifestPath).pipe(fromOs)) !==
        (yield* encodeJson(manifest).pipe(fromOs))
    )
      return undefined;

    const [origin, checkout, registered] = yield* Effect.all([
      git.execute({
        operation: "slp.runbox.repositoryIdentity",
        cwd: entry.repository,
        args: ["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-common-dir"],
      }),
      git.execute({
        operation: "slp.runbox.checkoutIdentity",
        cwd: entry.paths.workspace,
        args: [
          "rev-parse",
          "--path-format=absolute",
          "--show-toplevel",
          "--git-common-dir",
          "HEAD",
        ],
      }),
      git.execute({
        operation: "slp.runbox.listWorktrees",
        cwd: entry.repository,
        args: ["worktree", "list", "--porcelain", "-z"],
      }),
    ]).pipe(fromOs);
    if (origin.stdoutTruncated || checkout.stdoutTruncated || registered.stdoutTruncated)
      return undefined;
    const [originRoot, originCommon] = origin.stdout.trimEnd().split(/\r?\n/);
    const [checkoutRoot, checkoutCommon, head] = checkout.stdout.trimEnd().split(/\r?\n/);
    if (
      !originRoot ||
      !originCommon ||
      !checkoutRoot ||
      !checkoutCommon ||
      !samePath(entry.repository, originRoot) ||
      !samePath(entry.paths.workspace, checkoutRoot) ||
      !samePath(originCommon, checkoutCommon) ||
      !head || (!draining && head !== (expectedHead ?? manifest.baseCommit))
    )
      return undefined;
    const isRegistered = registered.stdout.split("\0\0").some((record) => {
      const [directory, ...fields] = record.split("\0");
      return (
        directory?.startsWith("worktree ") &&
        samePath(directory.slice("worktree ".length), entry.paths.workspace) &&
        fields.includes("HEAD " + head) &&
        fields.includes("branch refs/heads/" + manifest.branch) &&
        !fields.some((field) => field === "prunable" || field.startsWith("prunable "))
      );
    });
    if (isRegistered) return manifest;
  });

  const rehydrateAssignment = Effect.fn("SlpRunbox.rehydrateAssignment")(
    function* (owner: RunboxOwner, leaseId: string, boundWorkspaceRef: string | null) {
      return yield* lock.withLock(leaseId, Effect.gen(function* () {
        const lease = yield* owned(owner, leaseId);
        const receipt = lease.allocationEvidence;
        if ((lease.state !== "DRAINING" && lease.state !== "QUARANTINED") ||
            receipt?.profile !== "WORKTREE" || lease.request.requirements.profile !== "WORKTREE" ||
            receipt.leaseId !== leaseId || receipt.allocationId !== lease.allocationId ||
            receipt.hostEpoch !== lease.hostEpoch || receipt.fencingToken >= lease.fencingToken) return false;
        const repository = yield* fs.realPath(owner.repository).pipe(fromOs);
        const { paths, branch } = yield* allocationLayout(owner.scope, lease, repository);
        yield* exactDirectory(paths.root);
        const manifestFile = path.join(paths.root, "manifest.json");
        if (!samePath(manifestFile, yield* fs.realPath(manifestFile).pipe(fromOs))) return false;
        const { workspaceRef } = yield* Schema.decodeEffect(Schema.fromJsonString(Schema.Struct({
          workspaceRef: Schema.String,
        })))(yield* fs.readFileString(manifestFile).pipe(fromOs)).pipe(fromOs);
        if (boundWorkspaceRef !== null && workspaceRef !== boundWorkspaceRef) return false;
        const evidence: Omit<RunboxManifest, "manifestDigest"> = {
          workspaceRef,
          handle: {
            leaseId, allocationId: receipt.allocationId, hostEpoch: receipt.hostEpoch,
            fencingToken: receipt.fencingToken,
          },
          paths, branch, baseCommit: lease.request.baseCommit, profile: receipt.profile,
          effectiveLimits: receipt.effectiveLimits,
          ...(lease.request.requirements.portRange === undefined ? {} : { reservedPorts: lease.request.requirements.portRange }),
        };
        if (digest(yield* encodeJson(evidence).pipe(fromOs)) !== receipt.manifestDigest) return false;
        const manifest = { ...evidence, manifestDigest: receipt.manifestDigest } satisfies RunboxManifest;
        const entry = { repository, scope: owner.scope, paths, principal: lease.principal, manifest };
        yield* Effect.forEach(Object.values(paths), exactDirectory);
        if (!(yield* readAssignmentWorkspace(entry, lease, repository, true))) return false;
        const prior = tracked.get(leaseId);
        const claimed = workspaceLeases.get(workspaceRef);
        if ((claimed !== undefined && claimed !== leaseId) ||
            (prior !== undefined && prior.manifest?.manifestDigest !== receipt.manifestDigest)) return false;
        if (boundWorkspaceRef === null) {
          const [role] = yield* gate.sql`UPDATE slp_resource_reservations SET
            lease_json=json_set(lease_json,'$.roleWorkspaceRef',${workspaceRef})
            WHERE lease_id=${lease.id} AND allocation_id=${lease.allocationId}
              AND principal=${lease.principal} AND role_actor_id=principal AND assignment_id IS NULL
              AND json_extract(lease_json,'$.allocationEvidence.manifestDigest')=${manifest.manifestDigest}
              AND state IN ('QUARANTINED','DRAINING') RETURNING lease_id`;
          if (!role) return false;
        }
        // Rebuilding lookups confers no current execution authority and never rewrites the checkout.
        if (!prior) tracked.set(leaseId, entry);
        workspaceLeases.set(workspaceRef, leaseId);
        return true;
      }));
    },
    Effect.orElseSucceed(() => false),
  );

  // Revisions keep the same assignment and worktree. The store binds the current attempt.
  const verifyReviewHead = Effect.fn("SlpRunbox.verifyReviewHead")(
    function* (input: {
      readonly projectId: string;
      readonly missionId: string;
      readonly generation: number;
      readonly environmentId: string;
      readonly assignmentId: string;
      readonly engineerId: string;
      readonly taskId: string;
      readonly workspaceRef: string;
      readonly baseCommit: string;
      readonly commit: string;
      readonly repository: string;
    }) {
      const leaseId = workspaceLeases.get(input.workspaceRef);
      if (!leaseId) return false;
      const entry = tracked.get(leaseId);
      if (!entry || entry.principal !== input.engineerId ||
          entry.scope.projectId !== input.projectId || entry.scope.missionId !== input.missionId ||
          entry.scope.generation !== input.generation || entry.scope.environmentId !== input.environmentId ||
          entry.manifest?.workspaceRef !== input.workspaceRef ||
          entry.manifest.baseCommit !== input.baseCommit) return false;
      const lease = yield* reservations.inspectOwned(entry.scope, leaseId, input.engineerId);
      if (!lease || lease.request.jobId !== input.assignmentId || lease.request.taskId !== input.taskId)
        return false;
      return (yield* readAssignmentWorkspace(entry, lease, input.repository, false, input.commit)) !== undefined;
    },
    Effect.orElseSucceed(() => false),
  );

  const verifyIntegrationWorkspace = Effect.fn("SlpRunbox.verifyIntegrationWorkspace")(
    function* (
      input: Parameters<typeof verifyReviewHead>[0] &
        Pick<
          SlpIntegrationGitTarget,
          "attemptId" | "allocationId" | "leaseId" | "hostEpoch" | "fencingToken" | "manifestDigest" | "worktree" | "branch"
        >,
    ) {
      const entry = tracked.get(input.leaseId);
      const manifest = entry?.manifest;
      if (
        !manifest ||
        workspaceLeases.get(input.workspaceRef) !== input.leaseId ||
        !samePath(manifest.paths.workspace, input.worktree) ||
        manifest.branch !== input.branch ||
        manifest.manifestDigest !== input.manifestDigest ||
        manifest.handle.allocationId !== input.allocationId ||
        manifest.handle.hostEpoch !== input.hostEpoch
      )
        return false;
      const lease = yield* reservations.inspectOwned(entry.scope, input.leaseId, input.engineerId);
      return lease?.fencingToken === input.fencingToken && lease.request.attemptId === input.attemptId && (yield* verifyReviewHead(input));
    },
    Effect.orElseSucceed(() => false),
  );
  const resolveAssignment = Effect.fn("SlpRunbox.resolveAssignment")(
    function* (input: {
      readonly scope: RunboxOwner["scope"];
      readonly repository: string;
      readonly workspaceRef: string;
      readonly engineerId: string;
      readonly taskId: string;
      readonly attemptId: string;
    }) {
      const leaseId = workspaceLeases.get(input.workspaceRef);
      if (leaseId === undefined) return undefined;
      const entry = tracked.get(leaseId);
      if (entry?.manifest?.workspaceRef !== input.workspaceRef) return undefined;
      const lease = yield* reservations.inspectOwned(input.scope, leaseId, input.engineerId);
      if (
        lease === undefined ||
        lease.request.taskId !== input.taskId ||
        lease.request.attemptId !== input.attemptId
      )
        return undefined;
      const manifest = yield* readAssignmentWorkspace(entry, lease, input.repository);
      if (manifest !== undefined) return { manifest, lease };
    },
    Effect.orElseSucceed(() => undefined),
  );

  const readPreparedAssignmentWorkspace = Effect.fn("SlpRunbox.readPreparedAssignmentWorkspace")(
    function* (
      scope: RunboxOwner["scope"],
      leaseId: string,
      principal: string,
      repository: string,
    ) {
      const entry = tracked.get(leaseId);
      const lease = yield* reservations.inspectOwned(scope, leaseId, principal);
      if (entry === undefined || lease === undefined) return undefined;
      return yield* readAssignmentWorkspace(entry, lease, repository);
    },
    Effect.orElseSucceed(() => undefined),
  );

  const verifyAssignment = Effect.fn("SlpRunbox.verifyAssignment")(
    function* (input: {
      readonly projectId: string;
      readonly environmentId: string;
      readonly repository: string;
      readonly worktreePath: string;
      readonly branch: string | undefined;
      readonly bindingId: string;
      readonly resourceLeaseRef: string;
      readonly accountUseGrantRef: string;
      readonly grantRevision: number;
      readonly baseCommit: string;
      readonly manifestDigest: string;
    }) {
      const entry = tracked.get(input.resourceLeaseRef);
      const manifest = entry?.manifest;
      if (
        entry === undefined ||
        manifest === undefined ||
        entry.scope.projectId !== input.projectId ||
        entry.scope.environmentId !== input.environmentId ||
        manifest.paths.workspace !== input.worktreePath ||
        manifest.branch !== input.branch ||
        manifest.baseCommit !== input.baseCommit ||
        manifest.manifestDigest !== input.manifestDigest ||
        !(yield* reservations.canDispatch({ ...input, ...entry.scope }))
      )
        return false;
      const lease = yield* reservations.inspectOwned(
        entry.scope,
        input.resourceLeaseRef,
        entry.principal,
      );
      return (
        lease !== undefined &&
        (yield* readAssignmentWorkspace(entry, lease, input.repository)) !== undefined
      );
    },
    Effect.orElseSucceed(() => false),
  );

  const start = Effect.fn("SlpRunbox.start")(function* (
    owner: RunboxOwner,
    handle: LeaseHandle,
    command: RunboxCommand,
  ) {
    return yield* lock.withLock(
      handle.leaseId,
      Effect.gen(function* () {
        const lease = yield* owned(owner, handle.leaseId);
        const entry = tracked.get(handle.leaseId);
        if (entry?.manifest === undefined) return yield* fail("STALE_GENERATION");
        if (entry.manifest.profile !== "PROCESS")
          return yield* fail("RESOURCE_LIMIT_UNENFORCEABLE");
        if (entry.running !== undefined || entry.uncertainStart === true)
          return yield* fail("OUTCOME_UNCERTAIN");
        if (
          !path.isAbsolute(command.executable) ||
          command.executable.toLowerCase().endsWith(".exe") === false
        ) {
          return yield* fail("VALIDATION_ERROR");
        }
        const executable = yield* fs.realPath(command.executable).pipe(fromOs);
        const stat = yield* fs.stat(executable).pipe(fromOs);
        if (stat.type !== "File") return yield* fail("VALIDATION_ERROR");
        yield* Effect.forEach(Object.values(entry.paths), exactDirectory);
        if (!(yield* reservations.canUse(owner.scope, handle, owner.authority).pipe(fromOs))) {
          return yield* fail("STALE_GENERATION");
        }
        const signal = path.join(entry.paths.artifacts, randomUUID());
        const limits = entry.manifest.effectiveLimits;
        if (
          limits.cpuUnits === undefined ||
          limits.ramMiB === undefined ||
          limits.pids === undefined
        ) {
          return yield* fail("RESOURCE_LIMIT_UNENFORCEABLE");
        }
        const running = yield* startWindowsJob(
          {
            cpuUnits: limits.cpuUnits,
            ramMiB: limits.ramMiB,
            pids: limits.pids,
            cwd: entry.paths.workspace,
            command: { executable, argv: command.argv },
            startPath: signal + ".start",
            stopPath: signal + ".stop",
            notBefore: lease.lastAuthorityAt,
            expiry: lease.expiry,
          },
          environment(entry.paths),
          Effect.sync(() => {
            // From the spawn attempt until owned Job readback, Stop must assume a process exists.
            entry.uncertainStart = true;
          }),
        ).pipe(Effect.provideService(Scope.Scope, serviceScope), fromLimit);
        entry.running = running;
        entry.uncertainStart = false;
        return yield* gate.withMission(
          owner.scope.projectId,
          owner.scope.missionId,
          Effect.gen(function* () {
            if (!(yield* reservations.canUse(owner.scope, handle, owner.authority).pipe(fromOs))) {
              return yield* fail("STALE_GENERATION");
            }
            yield* exactDirectory(entry.paths.artifacts);
            const pid = yield* running.resume.pipe(
              Effect.onError(() => running.stop.pipe(Effect.ignore)),
              Effect.uninterruptible,
              fromOs,
            );
            return {
              pid,
              wait: running.wait.pipe(
                Effect.tap(() =>
                  lock.withLock(
                    handle.leaseId,
                    Effect.sync(() => {
                      if (entry.running === running) delete entry.running;
                    }),
                  ),
                ),
              ),
            };
          }),
        );
      }),
    );
  });

  const stop = Effect.fn("SlpRunbox.stop")(function* (
    owner: RunboxOwner,
    leaseId: string,
    terminal?: Parameters<Reservations["release"]>[2],
  ) {
    return yield* lock.withLock(
      leaseId,
      Effect.gen(function* () {
        const lease = yield* owned(owner, leaseId);
        const existing = tracked.get(leaseId);
        if (terminal !== undefined) {
          const handle = existing?.manifest?.handle;
          if (
            lease.state !== "DRAINING" ||
            existing?.manifest?.workspaceRef !== terminal.workspaceRef ||
            existing.principal !== lease.principal ||
            existing.scope.projectId !== owner.scope.projectId ||
            existing.scope.missionId !== owner.scope.missionId ||
            existing.scope.environmentId !== owner.scope.environmentId ||
            existing.scope.generation !== owner.scope.generation ||
            handle?.leaseId !== leaseId ||
            handle.allocationId !== lease.allocationId ||
            handle.hostEpoch !== lease.hostEpoch ||
            handle.fencingToken >= lease.fencingToken ||
            !(yield* readAssignmentWorkspace(existing, lease, owner.repository, true))
          ) return yield* fail("OUTCOME_UNCERTAIN");
        }
        const fenced = yield* reservations.fence(owner.scope, leaseId).pipe(fromOs);
        if (fenced === undefined) return yield* fail("SCOPE_DENIED");
        if (fenced.state === "RELEASED") return { lease: fenced, dirtyRetained: undefined };
        if (existing === undefined || existing.uncertainStart === true)
          return yield* fail("OUTCOME_UNCERTAIN");
        yield* exactDirectory(existing.paths.artifacts);
        if (existing.running !== undefined) {
          yield* existing.running.stop.pipe(fromOs);
          delete existing.running;
        }
        const workspaceExists = yield* fs.exists(existing.paths.workspace).pipe(fromOs);
        if (terminal !== undefined && !workspaceExists) return yield* fail("OUTCOME_UNCERTAIN");
        let dirtyRetained = false;
        if (workspaceExists) {
          yield* exactDirectory(existing.paths.workspace);
          const status = yield* git.statusDetailsLocal(existing.paths.workspace).pipe(fromOs);
          if (!status.isRepo) return yield* fail("OUTCOME_UNCERTAIN");
          dirtyRetained = status.hasWorkingTreeChanges;
        }
        // Retain all allocation files, including ignored files and any partially provisioned work.
        const drainRecord = yield* encodeJson([
          lease.allocationId,
          fenced.fencingToken,
          existing.paths,
          dirtyRetained,
        ]).pipe(fromOs);
        const release = yield* reservations
          .release(owner.scope, {
            ...leaseHandle(fenced),
            digest: digest(drainRecord),
            provisioningFenced: true,
            processesStopped: true,
            inputFenced: true,
            artifactsRetained: true,
          }, terminal)
          .pipe(fromOs);
        if (release?.state !== "RELEASED") return yield* fail("OUTCOME_UNCERTAIN");
        if (existing.manifest !== undefined) workspaceLeases.delete(existing.manifest.workspaceRef);
        tracked.delete(leaseId);
        return { lease: release, dirtyRetained };
      }),
    );
  });

  const reconcileStop = Effect.fn("SlpRunbox.reconcileStop")(function* (
    stopId: string,
    environmentId: string,
  ) {
    const proof = yield* reservations.terminalAssignment(stopId, environmentId);
    if (proof === undefined) return false;
    const { projectId, missionId, generation, repository, workspaceRef, lease } = proof;
    yield* stop({
      scope: { projectId, missionId, generation, environmentId },
      repository,
      authority: {
        principal: lease.principal,
        hostEpoch: lease.hostEpoch,
        jobGeneration: generation,
        authorityRevision: lease.request.authorityRevision,
      },
    }, lease.id, { stopId, workspaceRef, repository, leaseJson: proof.leaseJson });
    yield* finishSlpMissionDrain(gate.sql, { projectId, missionId, generation: generation + 1 });
    return true;
  });

  return {
    rehydrateAssignment,
    reconcileStop,
    hostId,
    readAvailableDiskMiB,
    probe,
    provision,
    inspect,
    start,
    stop,
    resolveAssignment,
    verifyReviewHead,
    verifyIntegrationWorkspace,
    readPreparedAssignmentWorkspace,
    verifyAssignment,
  };
});

export class SlpRunbox extends Context.Service<
  SlpRunbox,
  Effect.Success<ReturnType<typeof makeSlpRunbox>>
>()("t3/slp/integrations/runboxes/SlpRunbox") {}

export const layer = Layer.effect(
  SlpRunbox,
  Effect.gen(function* () {
    const reservations = yield* SlpResourceReservations;
    const gate = yield* SlpNativeSendGate;
    const git = yield* GitVcsDriver;
    const config = yield* ServerConfig.ServerConfig;
    const path = yield* Path.Path;
    return yield* makeSlpRunbox(
      reservations,
      gate,
      git,
      path.join(config.stateDir, "slp-runboxes"),
    );
  }),
);
