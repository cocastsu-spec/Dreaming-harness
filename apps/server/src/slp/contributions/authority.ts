import type { EnvironmentId, ThreadId } from "@t3tools/contracts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { SqlClient } from "effect/sql/SqlClient";

import { ServerEnvironment } from "../../environment/ServerEnvironment.ts";
import { McpSessionRegistry } from "../../mcp/McpSessionRegistry.ts";
import { isLiveCallerShell } from "../../mcp/threadAccess.ts";
import { ProjectionStoreV2 } from "../../orchestration-v2/ProjectionStore.ts";
import { SlpToolAuthority, SlpToolRegistry, type ToolPrincipal } from "../domain/tools/ToolRegistry.ts";
import { SlpAccountAuthority } from "../integrations/accounts/SlpAccountAuthority.ts";
import { SlpNativeSendGate } from "../integrations/SlpNativeSendGate.ts";
import { makeSlpAccountGrants } from "../persistence/SlpAccountGrants.ts";
import { SlpResourceReservations } from "../persistence/SlpResourceReservations.ts";

interface BoundPrincipal extends ToolPrincipal {
  readonly engineerId: string;
  readonly environmentId: string;
  readonly grantRevision: number;
  readonly accountUseGrantRef: string;
  readonly resourceLeaseRef: string;
}

export const makeContributionAuthority = (
  sql: SqlClient,
  environmentId: EnvironmentId,
  reservations: SlpResourceReservations["Service"],
  threads: Pick<ProjectionStoreV2["Service"], "getThreadShell">,
) => {
  const grants = makeSlpAccountGrants(sql);
  return Effect.fn("SlpContributionAuthority.boundPrincipal")(function* (threadId: ThreadId) {
    const shell = yield* threads.getThreadShell(threadId);
    if (shell === null || shell.deletedAt !== null || shell.activeRunId === null) return undefined;
    const [binding] = yield* sql<BoundPrincipal>`
      SELECT binding.project_id AS projectId, binding.mission_id AS missionId,
        binding.assignment_id AS ownerId, assignment.engineer_id AS engineerId, binding.binding_id AS bindingId,
        binding.environment_id AS environmentId, binding.generation, binding.grant_revision AS grantRevision,
        binding.account_use_grant_ref AS accountUseGrantRef, binding.resource_lease_ref AS resourceLeaseRef
      FROM slp_runtime_bindings AS binding
      JOIN slp_missions AS mission ON mission.project_id=binding.project_id AND mission.mission_id=binding.mission_id
        AND mission.generation=binding.generation AND mission.status='RUNNING'
      JOIN slp_assignments AS assignment ON assignment.assignment_id=binding.assignment_id AND assignment.active=1
        AND assignment.project_id=binding.project_id AND assignment.mission_id=binding.mission_id
        AND assignment.generation=binding.generation
      JOIN slp_tasks AS task ON task.project_id=assignment.project_id AND task.mission_id=assignment.mission_id
        AND task.task_id=assignment.task_id AND task.current_attempt_id=assignment.attempt_id
      WHERE binding.thread_id=${threadId} AND binding.environment_id=${environmentId}
        AND binding.project_id=${shell.projectId} AND binding.native_run_id=${shell.activeRunId}
        AND binding.revoked=0 AND EXISTS (
          SELECT 1 FROM slp_dispatch_intents AS intent
          WHERE intent.binding_id=binding.binding_id AND intent.project_id=binding.project_id
            AND intent.mission_id=binding.mission_id AND intent.generation=binding.generation
            AND intent.thread_id=binding.thread_id AND intent.native_run_id=binding.native_run_id
            AND intent.state='ACCEPTED' AND intent.action IN ('start', 'continue')
        )`;
    if (binding === undefined || !(yield* reservations.canDispatch(binding))) return undefined;
    const grant = yield* grants.bindingGrant(binding);
    if (
      grant === undefined ||
      grant.principal !== binding.engineerId ||
      shell.archivedAt !== null ||
      shell.providerInstanceId !== grant.effective.instanceId
    ) return undefined;
    return { binding, shell, providerInstance: grant.effective.instanceId, expiresAt: grant.expiresAt };
  }, Effect.orElseSucceed(() => undefined));
};

const makeGrantManager = (
  tools: SlpToolRegistry["Service"],
  gate: SlpNativeSendGate["Service"],
  accounts: SlpAccountAuthority["Service"],
  boundPrincipal: ReturnType<typeof makeContributionAuthority>,
) => ({
  setGrant: Effect.fn("SlpContributionAuthority.setGrant")(function* (input: {
    threadId: ThreadId; toolId: string; enabled: boolean;
  }) {
    const selected = yield* boundPrincipal(input.threadId);
    if (selected === undefined) return { status: "DENIED" } as const;
    const { projectId, missionId } = selected.binding;
    return yield* gate.withMission(
      projectId,
      missionId,
      accounts.withPolicy(selected.binding, Effect.gen(function* () {
        const current = yield* boundPrincipal(input.threadId);
        if (current?.binding.bindingId !== selected.binding.bindingId)
          return { status: "DENIED" } as const;
        const now = yield* Clock.currentTimeMillis;
        const expiresAt = Math.min(current.expiresAt, now + 60 * 60 * 1000);
        if (expiresAt <= now) return { status: "DENIED" } as const;
        const outcome = yield* tools
          .setGrant(current.binding, input.toolId, input.enabled, expiresAt)
          .pipe(Effect.result);
        return { status: outcome._tag === "Success" ? "APPLIED" : "DENIED" } as const;
      })),
    );
  }),
});

export class SlpContributionGrants extends Context.Service<
  SlpContributionGrants,
  ReturnType<typeof makeGrantManager>
>()("t3/slp/SlpContributionGrants") {}

export const layerToolAuthority = Layer.effect(
  SlpToolAuthority,
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    const environment = yield* ServerEnvironment;
    const environmentId = yield* environment.getEnvironmentId;
    const reservations = yield* SlpResourceReservations;
    const threads = yield* ProjectionStoreV2;
    const sessions = yield* McpSessionRegistry;
    const accounts = yield* SlpAccountAuthority;
    const boundPrincipal = makeContributionAuthority(sql, environmentId, reservations, threads);
    return {
      resolve: Effect.fn("SlpContributionAuthority.resolve")(function* (scope) {
        const { thread } = scope;
        if (thread === undefined || scope.client !== undefined || thread.subagent === true ||
          scope.environmentId !== environmentId ||
          !(yield* sessions.isLiveThreadCaller(thread))) return undefined;
        const resolved = yield* boundPrincipal(thread.threadId);
        if (resolved?.providerInstance !== thread.providerInstanceId ||
          !isLiveCallerShell(resolved.shell, thread.providerInstanceId)) return undefined;
        return (yield* sessions.isLiveThreadCaller(thread)) ? resolved.binding : undefined;
      }),
      withDispatchPolicy: (scope, owner, action) =>
        accounts.withPolicy({ projectId: owner.projectId, environmentId: scope.environmentId }, action),
    };
  }),
);

export const layerGrantManager = Layer.effect(
  SlpContributionGrants,
  Effect.gen(function* () {
    const sql = yield* SqlClient;
    const environment = yield* ServerEnvironment;
    const environmentId = yield* environment.getEnvironmentId;
    const reservations = yield* SlpResourceReservations;
    const threads = yield* ProjectionStoreV2;
    return makeGrantManager(yield* SlpToolRegistry, yield* SlpNativeSendGate, yield* SlpAccountAuthority,
      makeContributionAuthority(sql, environmentId, reservations, threads));
  }),
);
