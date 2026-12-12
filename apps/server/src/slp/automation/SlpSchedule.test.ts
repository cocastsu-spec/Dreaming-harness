import assert from "node:assert/strict";

import { it } from "@effect/vitest";

import {
  enumerateSchedule,
  planScheduleEnumeration,
  previewSchedule,
  type SlpSchedule,
} from "./SlpSchedule.ts";

const at = Date.parse;
const wall = (timezone: string, timeOfDay: string): SlpSchedule => ({
  kind: "wall_clock",
  timezone,
  timeOfDay,
});

it("uses the explicit zone, skips the DST gap and picks only the first fold", () => {
  const spring = previewSchedule(wall("America/New_York", "02:30"), at("2026-03-08T05:00:00Z"));
  assert.equal(spring.length, 5);
  assert.equal(spring[0]?.localLabel, "2026-03-08T02:30");
  assert.equal(spring[0]?.scheduledAt, null);
  assert.equal(spring[0]?.disposition, "SKIP_GAP");
  assert.equal(spring[1]?.scheduledAt, at("2026-03-09T06:30:00Z"));

  const fall = previewSchedule(wall("America/New_York", "01:30"), at("2026-11-01T04:00:00Z"));
  assert.equal(fall[0]?.scheduledAt, at("2026-11-01T05:30:00Z"));
  assert.equal(fall[0]?.offset, "-04:00");
  assert.equal(fall[0]?.disposition, "FIRST_FOLD_ONLY");
  assert.equal(fall[1]?.scheduledAt, at("2026-11-02T06:30:00Z"));

  const vietnam = previewSchedule(wall("Asia/Ho_Chi_Minh", "09:00"), at("2026-01-01T00:00:00Z"));
  assert.equal(vietnam[0]?.scheduledAt, at("2026-01-01T02:00:00Z"));
  assert.equal(vietnam[0]?.offset, "+07:00");
});

it("keeps a DST gap as a separate skipped audit row even after the missed-tick window", () => {
  const schedule = wall("America/New_York", "02:41");
  const from = at("2027-03-13T05:00:00Z");
  const expected = {
    slot: {
      dueAt: at("2027-03-14T07:41:00Z"),
      scheduledAt: null,
      localLabel: "2027-03-14T02:41",
      offset: null,
      disposition: "SKIP_GAP",
    },
    state: "SKIPPED",
    firstAt: null,
    throughAt: null,
    coalescedCount: null,
  };
  const policy = {
    mode: "coalesce",
    maxEventAgeMs: 3_600_000,
    lateWindowMs: 0,
    catchUpLimit: 1,
  } as const;
  const onTime = enumerateSchedule(schedule, from, at("2027-03-14T08:00:00Z"), policy);
  const late = enumerateSchedule(schedule, from, at("2027-03-14T12:00:00Z"), policy);
  for (const rows of [onTime, late]) {
    assert.deepEqual(
      rows.find(({ slot }) => slot.localLabel === "2027-03-14T02:41"),
      expected,
    );
    assert.equal(rows.find(({ slot }) => slot.localLabel === "2027-03-13T02:41")?.state, "EXPIRED");
  }

  const afterOutage = at("2027-03-14T12:00:00Z");
  const first = planScheduleEnumeration(schedule, at("2025-01-01T00:00:00Z"), afterOutage, policy);
  assert.equal(first.through, at("2026-01-02T00:00:00Z"));
  const second = planScheduleEnumeration(schedule, first.through, afterOutage, policy);
  const final = planScheduleEnumeration(schedule, second.through, afterOutage, policy);
  assert.equal(final.through, afterOutage);
  assert.deepEqual(
    [...first.occurrences, ...second.occurrences, ...final.occurrences]
      .filter(({ state }) => state === "SKIPPED")
      .map(({ slot }) => slot.localLabel),
    ["2025-03-09T02:41", "2026-03-08T02:41", "2027-03-14T02:41"],
  );
});

it("keeps an interval anchored and bounds each missed-tick policy", () => {
  const spec: SlpSchedule = { kind: "interval", anchorAt: 60_000, intervalMs: 60_000 };
  const from = 60_001;
  const now = 370_000;
  const selected = (mode: "skip" | "coalesce" | "catch_up") =>
    enumerateSchedule(spec, from, now, {
      mode,
      maxEventAgeMs: 360_000,
      lateWindowMs: 15_000,
      catchUpLimit: 2,
    });
  assert.equal(previewSchedule(spec, from)[0]?.scheduledAt, 120_000);
  assert.deepEqual(
    selected("skip")
      .filter(({ state }) => state === "DUE")
      .map(({ slot }) => slot.scheduledAt),
    [360_000],
  );
  const coalesced = selected("coalesce");
  assert.equal(coalesced.length, 1);
  assert.equal(coalesced[0]?.slot.scheduledAt, 360_000);
  assert.equal(coalesced[0]?.coalescedCount, 5);
  assert.equal(coalesced[0]?.firstAt, 120_000);
  const bounded = selected("catch_up");
  assert.deepEqual(
    bounded.filter(({ state }) => state === "DUE").map(({ slot }) => slot.scheduledAt),
    [120_000, 180_000],
  );
  assert.equal(bounded.find(({ state }) => state === "SKIPPED")?.coalescedCount, 3);
});
