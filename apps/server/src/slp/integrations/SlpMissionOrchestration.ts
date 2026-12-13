import * as Effect from "effect/Effect";
import type { SqlClient } from "effect/sql/SqlClient";

import type { SlpIntentStore } from "../persistence/SlpIntentStore.ts";
import { makeSlpMissionCommunication, type SlpIntegrationProducer } from "../persistence/SlpMissionCommunication.ts";
import type { SlpResourceReservations } from "../persistence/SlpResourceReservations.ts";
import type { SlpRuntimeBindings } from "../persistence/SlpRuntimeBindings.ts";
import type { SlpRolePreparation } from "./SlpDispatchWorkSource.ts";
import type { SlpNativeSendGate } from "./SlpNativeSendGate.ts";
import { makeSlpRoleDispatch } from "./SlpRoleDispatch.ts";

export function makeSlpMissionOrchestration(
  sql: SqlClient,
  store: SlpIntentStore,
  bindings: SlpRuntimeBindings,
  gate: SlpNativeSendGate["Service"],
  reservations: SlpResourceReservations["Service"],
  roles: SlpRolePreparation["Service"],
  environmentId: string,
  notify: Effect.Effect<void>,
  stage: SlpIntegrationProducer,
) {
  const communication = makeSlpMissionCommunication(sql, stage);
  const scheduler = makeSlpRoleDispatch(
    sql, store, communication,
    {
      environmentId,
      selectProfile: roles.selectProfile,
      prepare: roles,
      retire: roles.retire,
      bindPermit: bindings.plan,
      bindLease: reservations.bindRoleInTransaction,
      withMission: gate.withMission,
      reconcile: gate.slots.reconcile,
      slots: gate.slots.holders,
      ...(stage.afterTerminal ? { afterTerminal: stage.afterTerminal } : {}),
    },
    notify,
  );
  return {
    schedule: scheduler.schedule,
    onSlotsReleased: scheduler.onSlotsReleased,
    scanPending: Effect.gen(function* () {
      if (!stage.scanPending) return;
      yield* stage.scanPending();
      const [ready] = yield* sql`SELECT 1 FROM slp_pending_handbacks h
        JOIN slp_role_work w ON w.operation_id=h.operation_id AND w.project_id=h.project_id
          AND w.mission_id=h.mission_id AND w.generation=h.generation
        JOIN slp_missions m ON m.project_id=w.project_id AND m.mission_id=w.mission_id AND m.generation=w.generation
        WHERE h.state='PROMOTED' AND w.kind='handback' AND w.intent_id IS NULL AND w.cancelled=0
          AND w.waiting IS NULL AND m.status='RUNNING' LIMIT 1`;
      if (ready) yield* notify;
    }).pipe(Effect.catch(error => Effect.logWarning("SLP pending handback scan deferred", error))),
    extensions: {
      read: communication.read,
      execute: communication.execute,
      afterOperation: communication.afterOperation,
      planResponse: gate.responses.plan,
      completionResult: stage.completionResult,
      admitIdleStageEngineer: (
        scope: { projectId:string; missionId:string; generation:number },
        engineerId:string,
        threadId:string,
      ) => roles.retire(scope, engineerId, threadId, scope.generation),
    },
  };
}

