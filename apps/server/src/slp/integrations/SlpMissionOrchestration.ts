import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { SqlClient } from "effect/sql/SqlClient";

import type { SlpIntentStore } from "../persistence/SlpIntentStore.ts";
import { makeSlpMissionCommunication, type SlpIntegrationProducer } from "../persistence/SlpMissionCommunication.ts";
import type { SlpResourceReservations } from "../persistence/SlpResourceReservations.ts";
import type { SlpRuntimeBindings } from "../persistence/SlpRuntimeBindings.ts";
import type { SlpRolePreparation } from "./SlpDispatchWorkSource.ts";
import type { SlpNativeSendGate } from "./SlpNativeSendGate.ts";
import { makeSlpRoleDispatch } from "./SlpRoleDispatch.ts";

export class SlpStageProducer extends Context.Service<SlpStageProducer, SlpIntegrationProducer>()(
  "t3/slp/integrations/SlpStageProducer",
) {}

export const makeSlpMissionOrchestration = Effect.fn("SlpMissionOrchestration.make")(function* (
  sql: SqlClient,
  store: SlpIntentStore,
  bindings: SlpRuntimeBindings,
  gate: SlpNativeSendGate["Service"],
  reservations: SlpResourceReservations["Service"],
  roles: SlpRolePreparation["Service"],
  environmentId: string,
  notify: Effect.Effect<void>,
) {
  const stage = Option.getOrUndefined(yield* Effect.serviceOption(SlpStageProducer));
  const communication = makeSlpMissionCommunication(sql, stage);
  const scheduler = makeSlpRoleDispatch(sql, store, communication, {
    environmentId,
    selectProfile: roles.selectProfile,
    prepare: roles,
    retire: roles.retire,
    bindPermit: bindings.plan,
    bindLease: reservations.bindRoleInTransaction,
    withMission: gate.withMission,
    reconcile: gate.slots.reconcile,
    slots: gate.slots.holders,
    ...(stage?.afterTerminal ? {afterTerminal: stage.afterTerminal} : {}),
  }, notify);
  return {
    schedule: scheduler.schedule,
    onSlotsReleased: scheduler.onSlotsReleased,
    scanPending: stage?.scanPending
      ? stage.scanPending().pipe(Effect.catch(error => Effect.logWarning("SLP pending handback scan deferred",error.code)))
      : Effect.void,
    extensions: {
      read: communication.read,
      execute: communication.execute,
      afterOperation: communication.afterOperation,
      planResponse: gate.responses.plan,
      ...(stage ? { completionResult: stage.completionResult } : {}),
    },
  };
});

