import { useAtomValue } from "@effect/atom-react";
import {
  currentSession,
  type EnvironmentRpcInput,
  EnvironmentRpcUnavailableError,
  requestInSession,
  type RpcSession,
} from "@t3tools/client-runtime/rpc";
import {
  type AtomCommandResult,
  createEnvironmentRpcCommand,
  runAtomCommand,
} from "@t3tools/client-runtime/state/runtime";
import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  CommandId,
  EnvironmentAuthorizationError,
  type ModelSelection,
  ProjectId,
  type ServerProvider,
  type EnvironmentId,
  type SlpCommand,
  SlpCommandError,
  type SlpPromptUpdate,
  type SlpPrepareAssignmentInput,
  SlpMemoryError,
  type SlpMemoryQuery,
  type SlpMemoryRead,
  type SlpMemoryIngest,
  type SlpMemoryCorrect,
  type SlpMemoryReceipt,
  type SlpMemoryHit,
  type SlpMemoryQueryResult,
  type SlpMissionReadTarget,
  WS_METHODS,
} from "@t3tools/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { Atom, type AtomRegistry } from "effect/reactivity";

import { environmentCatalog } from "../../connection/catalog";
import { connectionAtomRuntime } from "../../connection/runtime";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import {
  type EnvironmentPresentation,
  readEnvironment,
  readEnvironmentProviders,
  useEnvironment,
} from "../../state/environments";
import { environmentSession, sessionHasScope } from "../../state/session";

export type MissionCreateCommand = Extract<SlpCommand, { action: "slp.mission.create" }>;
export type TaskStopCommand = Extract<SlpCommand, { action: "slp.task.stop" }>;
export type GraphCommand = Extract<SlpCommand, { action: "slp.graph.update" }>;
export type AssignCommand = Extract<SlpCommand, { action: "slp.task.assign" }>;
export type LeadReviewCommand = Extract<
  SlpCommand,
  { action: "slp.review.request" | "slp.task.revise" | "slp.task.accept" }
>;
export type ParticipantCommand = Extract<
  SlpCommand,
  { action: "slp.task.handback" | "slp.review.record" }
>;
export type OperatorCommand = Extract<
  SlpCommand,
  {
    action:
      | "slp.mission.stop"
      | "slp.mission.resume"
      | "slp.worker.pause"
      | "slp.message.send"
      | "slp.supervisor.request";
  }
>;
type WorkspaceCommand =
  | OperatorCommand
  | MissionCreateCommand
  | TaskStopCommand
  | GraphCommand
  | AssignCommand
  | LeadReviewCommand
  | ParticipantCommand;

export type MissionResult<T> =
  | { readonly status: "ok"; readonly value: T }
  | { readonly status: "denied" | "rejected" | "unavailable"; readonly detail?: string };

interface MissionAccess {
  readonly connection: string | null;
  readonly denied: boolean;
  readonly canCreate: boolean;
}

const unavailableAccess: MissionAccess = { connection: null, denied: false, canCreate: false };
const unavailableAccessAtom = Atom.make(unavailableAccess);
const missionAccess = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get): MissionAccess => {
    const generation = get(environmentCatalog.sessionGenerationAtom(environmentId));
    const session = get(environmentSession.sessionStateAtom(environmentId));
    if (
      generation === 0 ||
      session._tag !== "Success" ||
      session.waiting ||
      !session.value.sessionId
    ) {
      return unavailableAccess;
    }
    if (!sessionHasScope(session, AuthOrchestrationReadScope)) {
      return { ...unavailableAccess, denied: true };
    }
    return {
      connection: `${generation}:${session.value.sessionId}`,
      denied: false,
      canCreate: sessionHasScope(session, AuthOrchestrationOperateScope),
    };
  }),
);

function isAvailable(environment: EnvironmentPresentation | null) {
  return (
    environment !== null &&
    environment.entry.enabled &&
    environment.entry.unsupportedReason === undefined &&
    environment.connection.phase === "connected"
  );
}

export function useWorkspaceMissionAccess(environmentId: EnvironmentId | null) {
  const environment = useEnvironment(environmentId);
  return useAtomValue(
    environmentId !== null && isAvailable(environment)
      ? missionAccess(environmentId)
      : unavailableAccessAtom,
  );
}

interface ScopedConnection {
  readonly connection: string;
}

interface PrincipalConnection extends ScopedConnection {
  readonly principalId: string;
}

function staleConnection(environmentId: EnvironmentId) {
  return new EnvironmentRpcUnavailableError({
    environmentId,
    message: "The Mission connection changed.",
  });
}

function requireConnection(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  input: ScopedConnection,
  forWrite = false,
): Effect.Effect<void, EnvironmentRpcUnavailableError | SlpCommandError> {
  const access = registry.get(missionAccess(environmentId));
  if (!isAvailable(readEnvironment(environmentId)) || access.connection !== input.connection) {
    return Effect.fail(staleConnection(environmentId));
  }
  if (forWrite && !access.canCreate) {
    return Effect.fail(new SlpCommandError({ code: "SCOPE_DENIED" }));
  }
  return Effect.void;
}

type MissionRpcTag =
  | typeof WS_METHODS.projectsMutate
  | typeof WS_METHODS.slpListMissions
  | typeof WS_METHODS.slpReadAttemptDiff
  | typeof WS_METHODS.slpReadAccountPolicy
  | typeof WS_METHODS.slpReadPromptConfig
  | typeof WS_METHODS.slpSavePrompt
  | typeof WS_METHODS.slpPrepareAssignment
  | typeof WS_METHODS.slpReadIdentity
  | typeof WS_METHODS.slpCommit
  | typeof WS_METHODS.slpReadMission;

const requestMission = Effect.fnUntraced(function* <Tag extends MissionRpcTag>(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  input: ScopedConnection,
  tag: Tag,
  payload: EnvironmentRpcInput<Tag>,
  expectedSession?: RpcSession,
) {
  const session = yield* currentSession();
  if (expectedSession !== undefined && session !== expectedSession) {
    return yield* staleConnection(environmentId);
  }
  yield* requireConnection(
    registry,
    environmentId,
    input,
    tag === WS_METHODS.slpSavePrompt ||
      tag === WS_METHODS.slpPrepareAssignment ||
      tag === WS_METHODS.slpCommit ||
      tag === WS_METHODS.projectsMutate,
  );
  const result = yield* Effect.exit(requestInSession(session, tag, payload));
  if (session !== (yield* currentSession())) return yield* staleConnection(environmentId);
  yield* requireConnection(registry, environmentId, input);
  if (result._tag === "Failure") return yield* Effect.failCause(result.cause);
  return result.value;
});

const readIdentity = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-identity",
  tag: WS_METHODS.slpReadIdentity,
  execute: (input: ScopedConnection & { readonly projectId: string }, registry, environmentId) =>
    requestMission(registry, environmentId, input, WS_METHODS.slpReadIdentity, {
      projectId: input.projectId,
    }),
});

type WriteInput<T> = PrincipalConnection & { readonly command: T };

function missionWrite<
  Tag extends typeof WS_METHODS.slpCommit | typeof WS_METHODS.slpPrepareAssignment,
>(tag: Tag) {
  return Effect.fnUntraced(function* (
    input: WriteInput<EnvironmentRpcInput<Tag> & { target: { projectId: string } }>,
    registry: AtomRegistry.AtomRegistry,
    environmentId: EnvironmentId,
  ) {
    // Resolve the principal and send the write on the same authenticated RPC session.
    const session = yield* currentSession();
    const { projectId } = input.command.target;
    const identity = yield* requestMission(
      registry,
      environmentId,
      input,
      WS_METHODS.slpReadIdentity,
      { projectId },
      session,
    );
    // Handback and review are authorized by the server against the exact assigned attempt.
    // All other writes, including preparation, still require Lead enrollment.
    const participant =
      tag === WS_METHODS.slpCommit &&
      "action" in input.command &&
      (input.command.action === "slp.task.handback" ||
        input.command.action === "slp.review.record");
    if (
      identity.projectId !== projectId ||
      identity.principalId !== input.principalId ||
      (!participant && !identity.isEnrolled)
    ) {
      return yield* new SlpCommandError({ code: "SCOPE_DENIED" });
    }
    return yield* requestMission(registry, environmentId, input, tag, input.command, session);
  });
}

const commitMission = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-commit",
  tag: WS_METHODS.slpCommit,
  execute: missionWrite(WS_METHODS.slpCommit),
});

const prepareAssignment = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:assignment-prepare",
  tag: WS_METHODS.slpPrepareAssignment,
  execute: missionWrite(WS_METHODS.slpPrepareAssignment),
});

const readMission = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-read",
  tag: WS_METHODS.slpReadMission,
  execute: Effect.fn("workspace.mission.read")(function* (
    input: PrincipalConnection & SlpMissionReadTarget,
    registry: AtomRegistry.AtomRegistry,
    environmentId: EnvironmentId,
  ) {
    const session = yield* currentSession();
    const { projectId, missionId, taskId } = input;
    const identity = yield* requestMission(
      registry,
      environmentId,
      input,
      WS_METHODS.slpReadIdentity,
      { projectId },
      session,
    );
    if (identity.projectId !== projectId || identity.principalId !== input.principalId) {
      return yield* new SlpCommandError({ code: "SCOPE_DENIED" });
    }
    return yield* requestMission(
      registry,
      environmentId,
      input,
      WS_METHODS.slpReadMission,
      { projectId, missionId, taskId },
      session,
    );
  }),
});

const isAuthorizationError = Schema.is(EnvironmentAuthorizationError);
const isSlpError = Schema.is(SlpCommandError);

function missionResult<T>(result: AtomCommandResult<T, unknown>): MissionResult<T> {
  if (result._tag === "Success") return { status: "ok", value: result.value };
  const error = Option.getOrNull(Cause.findErrorOption(result.cause));
  if (isAuthorizationError(error)) return { status: "denied" };
  if (isSlpError(error)) {
    if (error.code === "SCOPE_DENIED" || error.code === "ROLE_DENIED") {
      return { status: "denied" };
    }
    if (error.code !== "STORE_ERROR")
      return { status: "rejected", detail: error.detail ?? error.code };
  }
  return { status: "unavailable" };
}

function options(signal: AbortSignal) {
  return { signal, reportFailure: false, reportDefect: false };
}

export async function readWorkspaceMissionIdentity(
  environmentId: EnvironmentId,
  input: ScopedConnection & { readonly projectId: string },
  signal: AbortSignal,
) {
  return missionResult(
    await runAtomCommand(appAtomRegistry, readIdentity, { environmentId, input }, options(signal)),
  );
}

function projectRequest<
  Tag extends
    | typeof WS_METHODS.slpSavePrompt
    | typeof WS_METHODS.slpReadPromptConfig
    | typeof WS_METHODS.slpReadAccountPolicy
    | typeof WS_METHODS.slpListMissions
    | typeof WS_METHODS.slpReadAttemptDiff,
>(tag: Tag, toPayload: (input: EnvironmentRpcInput<Tag>) => EnvironmentRpcInput<Tag>) {
  return Effect.fnUntraced(function* (
    input: PrincipalConnection & EnvironmentRpcInput<Tag>,
    registry: AtomRegistry.AtomRegistry,
    environmentId: EnvironmentId,
  ) {
    const session = yield* currentSession();
    const { projectId } = input;
    const identity = yield* requestMission(
      registry,
      environmentId,
      input,
      WS_METHODS.slpReadIdentity,
      { projectId },
      session,
    );
    if (
      identity.projectId !== projectId ||
      identity.principalId !== input.principalId ||
      !identity.isEnrolled
    ) {
      return yield* new SlpCommandError({ code: "SCOPE_DENIED" });
    }
    return yield* requestMission(registry, environmentId, input, tag, toPayload(input), session);
  });
}

const listMissions = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-list",
  tag: WS_METHODS.slpListMissions,
  execute: projectRequest(WS_METHODS.slpListMissions, ({ projectId }) => ({ projectId })),
});
const readAttemptDiff = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-diff",
  tag: WS_METHODS.slpReadAttemptDiff,
  execute: projectRequest(
    WS_METHODS.slpReadAttemptDiff,
    ({ projectId, missionId, taskId, attemptId, commit, artifactDigest, offset }) => ({
      projectId,
      missionId,
      taskId,
      attemptId,
      commit,
      artifactDigest,
      ...(offset === undefined ? {} : { offset }),
    }),
  ),
});

export async function listWorkspaceMissions(
  environmentId: EnvironmentId,
  input: PrincipalConnection & { projectId: string },
  signal: AbortSignal,
) {
  return missionResult(
    await runAtomCommand(appAtomRegistry, listMissions, { environmentId, input }, options(signal)),
  );
}

export type AttemptDiffInput = EnvironmentRpcInput<typeof WS_METHODS.slpReadAttemptDiff>;
export async function readWorkspaceDiff(
  environmentId: EnvironmentId,
  access: PrincipalConnection,
  target: AttemptDiffInput,
  signal: AbortSignal,
): Promise<MissionResult<string>> {
  let offset = 0;
  let buffer: Uint8Array<ArrayBuffer> | undefined;
  let digest: string | undefined;
  while (!signal.aborted) {
    const result = missionResult(
      await runAtomCommand(
        appAtomRegistry,
        readAttemptDiff,
        { environmentId, input: { ...access, ...target, offset } },
        options(signal),
      ),
    );
    if (result.status !== "ok") return result;
    const page = result.value;
    if (
      page.commit !== target.commit ||
      page.artifactDigest !== target.artifactDigest ||
      page.offset !== offset ||
      page.byteLength < 0 ||
      page.byteLength > 8 * 1024 * 1024 ||
      (digest && digest !== page.patchDigest)
    )
      return { status: "unavailable" };
    digest = page.patchDigest;
    buffer ??= new Uint8Array(page.byteLength);
    if (buffer.length !== page.byteLength) return { status: "unavailable" };
    let bytes: Uint8Array;
    try {
      bytes = Uint8Array.from(atob(page.patchBase64), (char) => char.charCodeAt(0));
    } catch {
      return { status: "unavailable" };
    }
    if (offset + bytes.length > buffer.length) return { status: "unavailable" };
    buffer.set(bytes, offset);
    offset += bytes.length;
    if (page.nextOffset === null) {
      if (offset !== buffer.length) return { status: "unavailable" };
      const hash = await crypto.subtle.digest("SHA-256", buffer);
      const sha256 = Array.from(new Uint8Array(hash), (byte) =>
        byte.toString(16).padStart(2, "0"),
      ).join("");
      return digest === "sha256:" + sha256
        ? { status: "ok", value: new TextDecoder().decode(buffer) }
        : { status: "unavailable" };
    }
    if (!bytes.length || page.nextOffset !== offset || offset >= buffer.length)
      return { status: "unavailable" };
  }
  return { status: "unavailable" };
}

const readPolicy = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-account-policy",
  tag: WS_METHODS.slpReadAccountPolicy,
  execute: projectRequest(WS_METHODS.slpReadAccountPolicy, ({ projectId }) => ({ projectId })),
});

export async function readMissionProfilePolicy(
  environmentId: EnvironmentId,
  input: PrincipalConnection & { projectId: string },
  signal: AbortSignal,
) {
  const result = missionResult(
    await runAtomCommand(appAtomRegistry, readPolicy, { environmentId, input }, options(signal)),
  );
  if (
    result.status === "ok" &&
    (result.value.environmentId !== environmentId ||
      result.value.projectId !== input.projectId ||
      result.value.principalId !== input.principalId)
  )
    return { status: "unavailable" } as const;
  return result;
}

const readPrompts = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-prompts",
  tag: WS_METHODS.slpReadPromptConfig,
  execute: projectRequest(WS_METHODS.slpReadPromptConfig, ({ projectId }) => ({ projectId })),
});
const savePrompt = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:mission-save-prompt",
  tag: WS_METHODS.slpSavePrompt,
  execute: projectRequest(
    WS_METHODS.slpSavePrompt,
    ({ projectId, role, instruction, operationKey, expectedVersion }) => ({
      projectId,
      role,
      instruction,
      operationKey,
      expectedVersion,
    }),
  ),
});

export async function readWorkspacePrompts(
  environmentId: EnvironmentId,
  input: PrincipalConnection & { projectId: string },
  signal: AbortSignal,
) {
  const result = missionResult(
    await runAtomCommand(appAtomRegistry, readPrompts, { environmentId, input }, options(signal)),
  );
  if (result.status === "ok" && result.value.projectId !== input.projectId)
    return { status: "unavailable" } as const;
  return result;
}

export async function saveWorkspacePrompt(
  environmentId: EnvironmentId,
  input: PrincipalConnection & { payload: SlpPromptUpdate },
  signal: AbortSignal,
) {
  const result = missionResult(
    await runAtomCommand(
      appAtomRegistry,
      savePrompt,
      {
        environmentId,
        input: { ...input.payload, connection: input.connection, principalId: input.principalId },
      },
      options(signal),
    ),
  );
  if (
    result.status === "ok" &&
    (result.value.role !== input.payload.role ||
      result.value.instruction !== input.payload.instruction ||
      result.value.version !== input.payload.expectedVersion + 1)
  )
    return { status: "unavailable" } as const;
  return result;
}

export async function prepareWorkspaceAssignment(
  environmentId: EnvironmentId,
  input: WriteInput<SlpPrepareAssignmentInput>,
  signal: AbortSignal,
) {
  return missionResult(
    await runAtomCommand(
      appAtomRegistry,
      prepareAssignment,
      { environmentId, input },
      options(signal),
    ),
  );
}

export async function commitWorkspaceMission(
  environmentId: EnvironmentId,
  input: PrincipalConnection & { readonly command: WorkspaceCommand },
  signal: AbortSignal,
) {
  return missionResult(
    await runAtomCommand(appAtomRegistry, commitMission, { environmentId, input }, options(signal)),
  );
}

export async function readWorkspaceMission(
  environmentId: EnvironmentId,
  input: PrincipalConnection & { readonly target: SlpMissionReadTarget },
  signal: AbortSignal,
) {
  return missionResult(
    await runAtomCommand(
      appAtomRegistry,
      readMission,
      {
        environmentId,
        input: { ...input.target, connection: input.connection, principalId: input.principalId },
      },
      options(signal),
    ),
  );
}

export function projectModelChoices(providers: readonly ServerProvider[] | undefined) {
  return (providers ?? []).flatMap((provider) => {
    if (
      !provider.enabled ||
      !provider.installed ||
      provider.status !== "ready" ||
      provider.auth.status !== "authenticated" ||
      provider.availability === "unavailable" ||
      provider.modelsIncomplete ||
      provider.modelsRetained
    )
      return [];
    return provider.models.map(({ slug }) => ({
      instanceId: provider.instanceId,
      model: slug,
    }));
  });
}

interface ProfileInput extends PrincipalConnection {
  readonly commandId: string;
  readonly projectId: string;
  readonly selection: Pick<ModelSelection, "instanceId" | "model">;
}

interface ProfileCommand extends PrincipalConnection {
  readonly type: "project.update";
  readonly projectId: ProjectId;
  readonly commandId: CommandId;
  readonly defaultModelSelection: ProfileInput["selection"];
}

const executeProfile = Effect.fn("workspace.project.profile")(function* (
  input: ProfileCommand,
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
) {
  const session = yield* currentSession();
  const { projectId, defaultModelSelection: selection } = input;
  const identity = yield* requestMission(
    registry,
    environmentId,
    input,
    WS_METHODS.slpReadIdentity,
    { projectId },
    session,
  );
  if (identity.projectId !== projectId || identity.principalId !== input.principalId) {
    return yield* new SlpCommandError({ code: "SCOPE_DENIED" });
  }
  const advertised = projectModelChoices(readEnvironmentProviders(environmentId)).find(
    (choice) => choice.instanceId === selection.instanceId && choice.model === selection.model,
  );
  if (!advertised) return yield* staleConnection(environmentId);
  return yield* requestMission(
    registry,
    environmentId,
    input,
    WS_METHODS.projectsMutate,
    {
      type: "project.update",
      projectId,
      commandId: input.commandId,
      defaultModelSelection: advertised,
    },
    session,
  );
});

const updateProfile = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:project-profile",
  tag: WS_METHODS.projectsMutate,
  execute: (input: ProfileCommand, registry, environmentId) =>
    executeProfile(input, registry, environmentId).pipe(
      Effect.mapError((error) => {
        if (!isSlpError(error)) return error;
        if (error.code !== "SCOPE_DENIED" && error.code !== "ROLE_DENIED") {
          return staleConnection(environmentId);
        }
        return new EnvironmentAuthorizationError({
          message: "Project profile access denied.",
          requiredScope: AuthOrchestrationOperateScope,
        });
      }),
    ),
});

export async function saveProjectProfile(
  environmentId: EnvironmentId,
  input: ProfileInput,
  signal: AbortSignal,
): Promise<MissionResult<Pick<ModelSelection, "instanceId" | "model">>> {
  // The runtime authorizes the project mutation before the session-bound identity check.
  const command: ProfileCommand = {
    type: "project.update",
    projectId: ProjectId.make(input.projectId),
    commandId: CommandId.make(input.commandId),
    defaultModelSelection: input.selection,
    connection: input.connection,
    principalId: input.principalId,
  };
  const result = missionResult(
    await runAtomCommand(
      appAtomRegistry,
      updateProfile,
      { environmentId, input: command },
      options(signal),
    ),
  );
  if (result.status !== "ok") return result;
  const saved = result.value.defaultModelSelection;
  if (
    result.value.id !== input.projectId ||
    saved?.instanceId !== input.selection.instanceId ||
    saved.model !== input.selection.model ||
    saved.options !== undefined
  ) {
    return { status: "unavailable" };
  }
  return { status: "ok", value: saved };
}

type MemoryTag =
  | typeof WS_METHODS.slpMemoryQuery
  | typeof WS_METHODS.slpMemoryRead
  | typeof WS_METHODS.slpMemoryIngest
  | typeof WS_METHODS.slpMemoryCorrect;

export type MemoryAction =
  | { type: "query"; payload: typeof SlpMemoryQuery.Type }
  | { type: "read"; payload: typeof SlpMemoryRead.Type }
  | { type: "ingest"; payload: typeof SlpMemoryIngest.Type }
  | { type: "correct"; payload: typeof SlpMemoryCorrect.Type };

export type MemoryResult =
  | {
      status: "ok";
      value:
        | typeof SlpMemoryQueryResult.Type
        | typeof SlpMemoryHit.Type
        | typeof SlpMemoryReceipt.Type;
    }
  | { status: "error"; code: SlpMemoryError["code"] | "UNAVAILABLE" };

type MemoryInput = PrincipalConnection & { payload: MemoryAction["payload"] };
const isMemoryError = Schema.is(SlpMemoryError);

// Keep connection and principal metadata local. The server strictly decodes only the RPC payload.
function memoryExecute<Tag extends MemoryTag>(tag: Tag) {
  return Effect.fnUntraced(function* (
    input: MemoryInput & { payload: EnvironmentRpcInput<Tag> },
    registry: AtomRegistry.AtomRegistry,
    environmentId: EnvironmentId,
  ) {
    const session = yield* currentSession();
    const { projectId } = input.payload;
    const identity = yield* requestMission(
      registry,
      environmentId,
      input,
      WS_METHODS.slpReadIdentity,
      { projectId },
      session,
    ).pipe(
      Effect.mapError((error) =>
        isSlpError(error) ? new SlpMemoryError({ code: "SCOPE_DENIED" }) : error,
      ),
    );
    if (identity.projectId !== projectId || identity.principalId !== input.principalId) {
      return yield* new SlpMemoryError({ code: "SCOPE_DENIED" });
    }
    const write = tag === WS_METHODS.slpMemoryIngest || tag === WS_METHODS.slpMemoryCorrect;
    const check = () =>
      requireConnection(registry, environmentId, input, write).pipe(
        Effect.mapError(() => staleConnection(environmentId)),
      );
    yield* check();
    if (session !== (yield* currentSession())) return yield* staleConnection(environmentId);
    const result = yield* Effect.exit(requestInSession(session, tag, input.payload));
    if (session !== (yield* currentSession())) return yield* staleConnection(environmentId);
    yield* check();
    if (result._tag === "Failure") return yield* Effect.failCause(result.cause);
    return result.value;
  });
}

const memoryQuery = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:memory-query",
  tag: WS_METHODS.slpMemoryQuery,
  execute: memoryExecute(WS_METHODS.slpMemoryQuery),
});
const memoryRead = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:memory-read",
  tag: WS_METHODS.slpMemoryRead,
  execute: memoryExecute(WS_METHODS.slpMemoryRead),
});
const memoryIngest = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:memory-ingest",
  tag: WS_METHODS.slpMemoryIngest,
  execute: memoryExecute(WS_METHODS.slpMemoryIngest),
});
const memoryCorrect = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "workspace:memory-correct",
  tag: WS_METHODS.slpMemoryCorrect,
  execute: memoryExecute(WS_METHODS.slpMemoryCorrect),
});

export async function requestWorkspaceMemory(
  environmentId: EnvironmentId,
  access: PrincipalConnection,
  action: MemoryAction,
  signal: AbortSignal,
): Promise<MemoryResult> {
  const target = { environmentId, input: { ...access, payload: action.payload } };
  const invoke = () => {
    switch (action.type) {
      case "query":
        return runAtomCommand(appAtomRegistry, memoryQuery, target, options(signal));
      case "read":
        return runAtomCommand(appAtomRegistry, memoryRead, target, options(signal));
      case "ingest":
        return runAtomCommand(appAtomRegistry, memoryIngest, target, options(signal));
      case "correct":
        return runAtomCommand(appAtomRegistry, memoryCorrect, target, options(signal));
    }
  };
  const result = await invoke();
  if (result._tag === "Success") {
    const value = result.value;
    // A history hit can be older than the read endpoint, which always returns the latest revision.
    const target = action.payload;
    const valid =
      "hits" in value
        ? action.type === "query" &&
          value.hits.every((row) => row.scopeId === target.scopeId) &&
          value.conflicts.every((group) =>
            group.candidates.every((ref) =>
              value.hits.some(
                (row) =>
                  row.recordId === ref.recordId &&
                  row.version === ref.version &&
                  row.conflictKey === group.conflictKey,
              ),
            ),
          )
        : value.scopeId === target.scopeId &&
          (action.type === "read"
            ? "content" in value && value.recordId === action.payload.recordId
            : action.type === "correct"
              ? value.recordId === action.payload.recordId &&
                value.supersedesVersion === action.payload.expectedVersion &&
                value.version === action.payload.expectedVersion + 1
              : action.type === "ingest" &&
                value.version === 1 &&
                value.supersedesVersion === null);
    return valid ? { status: "ok", value } : { status: "error", code: "UNAVAILABLE" };
  }
  const cause: Cause.Cause<unknown> = result.cause;
  const error = Option.getOrNull(Cause.findErrorOption(cause));
  return {
    status: "error",
    code: isMemoryError(error)
      ? error.code
      : isAuthorizationError(error)
        ? "SCOPE_DENIED"
        : "UNAVAILABLE",
  };
}
