import { assert, it } from "@effect/vitest";
import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSessionId,
  AuthProvidersManageScope,
  clientRpcRequiredScopes,
  type SlpCommandError,
  WS_METHODS,
  WsRpcGroup,
  type SlpEvidencePublication,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";

import type { AuthenticatedSession } from "../auth/EnvironmentAuth.ts";
import { RPC_REQUIRED_SCOPES } from "../auth/RpcAuthorization.ts";
import {
  makeSlpAuthenticatedHandler,
  parseSlpProjectEnrollment,
  slpPrincipalId,
} from "./SlpAuthenticatedHandler.ts";
import type { AccountPoolPolicy } from "./domain/accounts/AccountPoolPolicy.ts";
import type { SlpAuthenticatedContext } from "./persistence/SlpCommandUow.ts";

const projectId = "project:one";
const missionId = "mission:one";
const receipt = {
  schemaVersion: 1 as const,
  projectId,
  missionId,
  action: "slp.mission.create" as const,
  version: 1,
  generation: 0,
  eventSequence: 1,
  intentIds: [],
  operationId: "operation:one",
};
const payload = {
  schemaVersion: 1,
  commandId: "command:create",
  correlationId: "corr:create",
  operationKey: "key:create",
  expectedVersion: 0,
  action: "slp.mission.create",
  target: { projectId, missionId, generation: 0, taskId: null, attemptId: null },
  payload: { objective: "Owner fixture", scope: "test" },
};
const session = (id: string, key?: string): AuthenticatedSession => ({
  sessionId: AuthSessionId.make(id),
  subject: "one-time-token",
  method: key ? "dpop-access-token" : "bearer-access-token",
  scopes: [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
  ...(key ? { proofKeyThumbprint: key } : {}),
});

it("keeps desktop ownership across verified exchanges within one environment", () => {
  const first = { ...session("desktop-one"), subject: "desktop-bootstrap", verifiedDesktopBootstrap: true as const };
  const next = { ...first, sessionId: AuthSessionId.make("desktop-two") };
  const owner = slpPrincipalId(first, "local-a");
  assert.equal(slpPrincipalId(next, "local-a"), owner);
  assert.notEqual(slpPrincipalId(next, "local-b"), owner);
  assert.notEqual(slpPrincipalId(next), owner);
  const ordinary = { ...session("desktop-one"), subject: "desktop-bootstrap" };
  assert.equal(slpPrincipalId(ordinary, "local-a"), slpPrincipalId(ordinary));
  assert.notEqual(slpPrincipalId(ordinary, "local-a"), owner);
  const proof = session("remote", "verified-key");
  assert.equal(slpPrincipalId(proof, "local-a"), slpPrincipalId(proof));
});

it("places SLP commands and readbacks behind the T3 RPC scope registry", () => {
  for (const method of [WS_METHODS.slpReadAccountPolicy, WS_METHODS.slpSetAccountPolicy]) {
    assert.isTrue(WsRpcGroup.requests.has(method));
    assert.equal(RPC_REQUIRED_SCOPES[method], AuthProvidersManageScope);
    assert.deepEqual(clientRpcRequiredScopes(method, {}), [
      AuthProvidersManageScope, AuthOrchestrationOperateScope,
    ]);
  }
  for (const method of [
    WS_METHODS.slpCommit,
    WS_METHODS.slpPrepareAssignment,
    WS_METHODS.slpPublishEvidence,
  ]) {
    assert.isTrue(WsRpcGroup.requests.has(method));
    assert.equal(RPC_REQUIRED_SCOPES[method], AuthOrchestrationOperateScope);
  }
  for (const method of [WS_METHODS.slpReadMission, WS_METHODS.slpReadIdentity]) {
    assert.isTrue(WsRpcGroup.requests.has(method));
    assert.equal(RPC_REQUIRED_SCOPES[method], AuthOrchestrationReadScope);
  }
});

it.effect("SLP transport authorizes exact projects and stable authenticated principals", () =>
  Effect.gen(function* () {
    const original = session("session:1", "verified-key");
    const successor = session("session:2", "verified-key");
    const stranger = session("session:3", "different-key");
    const bearer = session("session:4");
    const replacementBearer = session("session:5");
    const recognized = [original, bearer].map((actor) => ({
      projectId,
      principalId: slpPrincipalId(actor),
    }));
    const enrolled = parseSlpProjectEnrollment(JSON.stringify(recognized));
    const controllers = parseSlpProjectEnrollment(
      JSON.stringify([...recognized, { projectId, principalId: slpPrincipalId(stranger) }]),
    );
    const seen: SlpAuthenticatedContext[] = [];
    const uow = {
      commit: (_input: unknown, actor: SlpAuthenticatedContext) =>
        Effect.sync(() => {
          seen.push(actor);
          return receipt;
        }),
      readMission: () => Effect.die("read not used"),
      prepareAssignment: (_input: unknown, actor: SlpAuthenticatedContext) =>
        Effect.sync(() => {
          seen.push(actor);
          return { state: "RETRYABLE", reason: "RESOURCE_UNAVAILABLE" } as const;
        }),
      publishEvidence: (input: unknown, actor: SlpAuthenticatedContext) =>
        Effect.sync(() => {
          seen.push(actor);
          return {
            evidenceRef: "proof:fixture",
            bundleDigest: (input as SlpEvidencePublication).bundleDigest,
          };
        }),
    };
    const handler = (caller: AuthenticatedSession, leads = enrolled) =>
      makeSlpAuthenticatedHandler(
        caller,
        uow,
        (project) => Effect.succeed(project === projectId),
        leads,
        controllers,
      );
    assert.equal((yield* handler(original).readIdentity({ projectId })).isEnrolled, true);
    assert.equal((yield* handler(stranger).readIdentity({ projectId })).isEnrolled, false);
    assert.equal(
      (yield* handler(successor).readIdentity({ projectId })).principalId,
      slpPrincipalId(original),
    );
    assert.equal((yield* Effect.flip(handler(stranger).commit(payload))).code, "SCOPE_DENIED");
    assert.equal(
      (yield* Effect.flip(handler(replacementBearer).commit(payload))).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(handler(successor, parseSlpProjectEnrollment(undefined)).commit(payload)))
        .code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(
        handler(original).commit({
          ...payload,
          target: { ...payload.target, projectId: "project:two" },
        }),
      )).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(
        handler(original).commit({ ...payload, payload: { ...payload.payload, role: "Lead" } }),
      )).code,
      "VALIDATION_ERROR",
    );
    yield* handler(original).commit(payload);
    yield* handler(successor).commit(payload);
    assert.lengthOf(seen, 2);
    assert.deepEqual(seen[0], seen[1]);
    const proof: SlpEvidencePublication = {
      projectId,
      missionId,
      generation: 0,
      bundleDigest: `sha256:${"a".repeat(64)}`,
      bundleBase64: "YQ==",
      subject: {
        kind: "mission-integration",
        criterionId: "criterion:one",
        graphVersion: 1,
        outputManifestDigest: `sha256:${"b".repeat(64)}`,
      },
    };
    assert.equal(
      (yield* Effect.flip(handler(replacementBearer).publishEvidence(proof))).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(handler(original).publishEvidence(proof))).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(
        handler(stranger).publishEvidence({ ...proof, projectId: "project:two" }),
      )).code,
      "SCOPE_DENIED",
    );
    assert.equal((yield* handler(stranger).publishEvidence(proof)).evidenceRef, "proof:fixture");
    assert.equal(seen[2]?.role, "TestController");
    const preparation = {
      target: {
        projectId,
        missionId,
        generation: 0,
        taskId: "task:fixture",
        attemptId: "attempt:one",
      },
      expectedVersion: 1,
      assignmentId: "assignment:fixture",
      engineerId: "engineer:fixture",
    };
    assert.equal(
      (yield* Effect.flip(handler(stranger).prepareAssignment(preparation))).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(
        handler(original).prepareAssignment({
          ...preparation,
          target: { ...preparation.target, projectId: "project:two" },
        }),
      )).code,
      "SCOPE_DENIED",
    );
    assert.equal(
      (yield* Effect.flip(
        handler(original).prepareAssignment({
          ...preparation,
          target: { ...preparation.target, repository: "path:caller" },
        }),
      )).code,
      "VALIDATION_ERROR",
    );
    assert.equal(
      (yield* Effect.flip(handler(successor).prepareAssignment(preparation))).code,
      "ROLE_DENIED",
    );
    assert.equal(seen[0]?.role, "Human");
    assert.lengthOf(seen, 3);
  }),
);

it.effect("limits policy writes to an active project's enrolled provider manager and checks revisions", () =>
  Effect.gen(function* () {
    const environmentId = "environment:one";
    const caller: AuthenticatedSession = {
      ...session("lead"),
      scopes: [AuthOrchestrationOperateScope, AuthProvidersManageScope],
    };
    const principalId = slpPrincipalId(caller, environmentId);
    const leads = parseSlpProjectEnrollment(JSON.stringify([{ projectId, principalId }]));
    const unused = () => Effect.die("Unexpected Mission action");
    const commands = { commit: unused, prepareAssignment: unused, readMission: unused, publishEvidence: unused };
    let stored: AccountPoolPolicy | undefined;
    let writes = 0;
    let race = false;
    const accounts = {
      getPolicy: () => Effect.sync(() => stored),
      policyModels: (id: string) => Effect.succeed(id === "codex-a" ? ["model-a"] : undefined),
      setPolicy: (policy: AccountPoolPolicy, revision: number | null) => Effect.sync(() => {
        writes++;
        if (race || (stored?.revision ?? null) !== revision) return false;
        assert.deepEqual(policy.scope, { projectId, environmentId });
        stored = policy;
        return true;
      }),
    };
    const handler = (actor = caller, active = true, enrolled = leads, available = true) =>
      makeSlpAuthenticatedHandler(actor, commands, () => Effect.succeed(active), enrolled,
        new Set(), environmentId, available ? accounts : undefined);
    const create = {
      projectId, expectedPrincipalId: principalId, expectedRevision: null,
      orderedIds: ["codex-a"], excludedIds: [], allowedModels: ["model-a"], maxConcurrent: 1,
    };
    const succeeds = <A>(label: string, action: Effect.Effect<A, SlpCommandError>) =>
      Effect.gen(function* () {
        const result = yield* Effect.result(action);
        if (result._tag === "Failure") return assert.fail(label + " failed with " + result.failure.code);
        return result.success;
      });
    const rejects = (label: string, action: Effect.Effect<unknown, SlpCommandError>,
      expected: SlpCommandError["code"]) => Effect.gen(function* () {
      const result = yield* Effect.result(action);
      if (result._tag === "Success") {
        return assert.fail(`${label} expected ${expected}, got success ${JSON.stringify(result.success)}`);
      }
      assert.strictEqual(result.failure.code, expected, label);
    });
    for (const [reason, denied] of [
      ["missing providers:manage", handler(session("lead"))],
      ["missing orchestration:operate", handler({ ...caller, scopes: [AuthProvidersManageScope] })],
      ["inactive project", handler(caller, false)],
      ["not enrolled", handler(caller, true, new Set<string>())],
    ] as const) {
      yield* rejects("read " + reason, denied.readAccountPolicy({ projectId }), "SCOPE_DENIED");
      yield* rejects("save " + reason, denied.setAccountPolicy(create), "SCOPE_DENIED");
    }
    const missing = handler(caller, true, leads, false);
    yield* rejects("read without account authority", missing.readAccountPolicy({ projectId }), "RESOURCE_UNAVAILABLE");
    yield* rejects("save without account authority", missing.setAccountPolicy(create), "RESOURCE_UNAVAILABLE");
    const api = handler();
    const initial = yield* succeeds("initial read", api.readAccountPolicy({ projectId }));
    assert.deepEqual(initial, { projectId, environmentId, principalId, policy: null }, "empty scoped policy");
    yield* rejects("forged read scope", api.readAccountPolicy({ projectId, environmentId }), "VALIDATION_ERROR");
    for (const bad of [
      { environmentId: "forged" }, { revision: 900 }, { maxConcurrent: 0 },
      { orderedIds: ["codex-a", "codex-a"] }, { excludedIds: ["other"] },
      { allowedModels: ["obsolete"] }, { allowedModels: [" model-a"] },
      { allowedModels: [] }, { allowedModels: ["model-a", "model-a"] },
      { orderedIds: ["not a provider"] }, { orderedIds: [] },
    ]) {
      yield* rejects("invalid update " + JSON.stringify(bad),
        api.setAccountPolicy({ ...create, ...bad }), "VALIDATION_ERROR");
    }
    yield* rejects("unavailable provider", api.setAccountPolicy({ ...create, orderedIds: ["codex-missing"] }),
      "RESOURCE_UNAVAILABLE");
    yield* rejects("changed session principal", api.setAccountPolicy({ ...create, expectedPrincipalId: "other" }),
      "SCOPE_DENIED");
    assert.equal(writes, 0);
    const created = yield* succeeds("create policy", api.setAccountPolicy(create));
    assert.equal(created.policy.revision, 1);
    assert.deepEqual(yield* succeeds("read saved revision", api.readAccountPolicy({ projectId })), created);
    yield* rejects("duplicate create", api.setAccountPolicy(create), "VERSION_CONFLICT");
    const update = { ...create, expectedRevision: 1, excludedIds: ["codex-a"] };
    race = true;
    yield* rejects("lost compare-and-swap", api.setAccountPolicy(update), "VERSION_CONFLICT");
    assert.deepEqual(yield* succeeds("read saved revision", api.readAccountPolicy({ projectId })), created);
    race = false;
    const updated = yield* succeeds("update policy", api.setAccountPolicy(update));
    assert.equal(updated.policy.revision, 2);
    assert.deepEqual(updated.policy.excludedIds, ["codex-a"]);
    yield* rejects("stale update", api.setAccountPolicy(update), "VERSION_CONFLICT");
  }),
);
