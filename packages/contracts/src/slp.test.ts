import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";

import { SlpMemorySourceRef } from "./slpMemory.ts";
import {
  decodeSlpCommand,
  SlpCommand,
  SlpId,
  SlpLaunchManifest,
  SlpMissionReadback,
} from "./slp.ts";

describe("SLP launch manifest", () => {
  it("preserves native T3 run identity without widening SLP identifiers", () => {
    const launch = {
      role: "Lead",
      actorId: "lead:1",
      version: 1,
      digest: `sha256:${"a".repeat(64)}`,
      threadId: "workflow:b9cf084c7bae2fe5456366e91ba2b71211bc25262e013cfcf893fc17c68cfab7",
      runId:
        "run:thread:workflow%3Ab9cf084c7bae2fe5456366e91ba2b71211bc25262e013cfcf893fc17c68cfab7:ordinal:1",
      generation: 1,
      injectionMode: "codex.turn/start.additionalContext.application",
    };
    const decoded = Schema.decodeUnknownSync(SlpLaunchManifest)(launch);
    expect(Schema.encodeSync(SlpLaunchManifest)(decoded)).toEqual(launch);
    expect(Schema.is(SlpMemorySourceRef.fields.producerRunId)(launch.runId)).toBe(true);
    expect(Schema.is(SlpId)(launch.runId)).toBe(false);
  });
});

describe("Mission completion drain", () => {
  const drain = SlpMissionReadback.fields.completionDrain;
  const decode = Schema.decodeUnknownSync(drain);
  const runId =
    "run:thread:workflow%3A21398e542942f9b64263b5a6eb8524b2b91fed77c0bb74d256792eda6fdc1e01:ordinal:1";
  const intent = {
    intentId: "intent:stop",
    state: "FORWARDED",
    targetRunId: runId,
    nativeReceiptRef: "receipt:stop",
    nativeRunId: runId,
  };

  it("round-trips the exact native run IDs and pending references", () => {
    const rows = [
      intent,
      { ...intent, nativeReceiptRef: `native-terminal:${runId}` },
      { ...intent, targetRunId: null, nativeRunId: null, nativeReceiptRef: null },
    ];
    expect(Schema.encodeSync(drain)(decode(rows))).toEqual(rows);
  });

  it("retains SLP identity checks and rejects empty native IDs", () => {
    for (const invalid of [
      { intentId: runId },
      { nativeReceiptRef: runId },
      { nativeReceiptRef: `other:${runId}` },
      { targetRunId: "" },
      { nativeRunId: "" },
    ]) {
      expect(() => decode([{ ...intent, ...invalid }])).toThrow();
    }
  });
});

const command = {
  schemaVersion: 1,
  commandId: "cmd:stop",
  operationKey: "operation:stop",
  correlationId: "correlation:stop",
  expectedVersion: 3,
  action: "slp.mission.stop",
  target: {
    projectId: "project:1",
    missionId: "mission:1",
    taskId: null,
    attemptId: null,
    generation: 2,
  },
  payload: { reason: "Stop the fixture" },
} as const;

const encodeSlpCommand = Schema.encodeSync(SlpCommand);

describe("SLP command contract", () => {
  it("encodes and decodes a versioned command", () => {
    expect(encodeSlpCommand(decodeSlpCommand(command))).toEqual(command);
  });

  it("rejects unknown versions, caller authority, and malformed targets", () => {
    for (const invalid of [
      { ...command, schemaVersion: 2 },
      { ...command, role: "Lead" },
      { ...command, payload: { ...command.payload, role: "Lead" } },
      { ...command, target: { ...command.target, generation: -1 } },
    ]) {
      expect(() => decodeSlpCommand(invalid)).toThrow();
    }
  });

  it("requires exact review identity and digest before a Lead can request acceptance", () => {
    const input = {
      ...command,
      action: "slp.task.accept",
      target: { ...command.target, taskId: "task:a", attemptId: "attempt:1" },
      payload: { reviewId: "review:a", artifactDigest: `sha256:${"a".repeat(64)}` },
    };
    expect(decodeSlpCommand(input)).toEqual(input);
    expect(() =>
      decodeSlpCommand({ ...input, payload: { ...input.payload, role: "Lead" } }),
    ).toThrow();
    expect(() =>
      decodeSlpCommand({ ...input, payload: { ...input.payload, artifactDigest: "sha256:no" } }),
    ).toThrow();
  });
});
