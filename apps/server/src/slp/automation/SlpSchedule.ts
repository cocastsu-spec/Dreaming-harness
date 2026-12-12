import { MIN_SCHEDULED_TASK_INTERVAL_MS } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";

import { parseTimeOfDay } from "../../scheduledTasks/Schedule.ts";

export type SlpSchedule =
  | { readonly kind: "once"; readonly at: number }
  | { readonly kind: "interval"; readonly anchorAt: number; readonly intervalMs: number }
  | {
      readonly kind: "wall_clock";
      readonly timezone: string;
      readonly timeOfDay: string;
      readonly weekdays?: ReadonlyArray<number>;
    };

export interface MisfirePolicy {
  readonly mode: "skip" | "coalesce" | "catch_up";
  readonly maxEventAgeMs: number;
  readonly lateWindowMs: number;
  readonly catchUpLimit: number;
}

export interface ScheduleSlot {
  readonly dueAt: number;
  readonly scheduledAt: number | null;
  readonly localLabel: string | null;
  readonly offset: string | null;
  readonly disposition: "NORMAL" | "SKIP_GAP" | "FIRST_FOLD_ONLY";
}

interface EnumeratedSlot {
  readonly slot: ScheduleSlot;
  readonly state: "DUE" | "SKIPPED" | "EXPIRED";
  readonly firstAt: number | null;
  readonly throughAt: number | null;
  readonly coalescedCount: number | null;
}

const minute = 60_000;
const maxAge = 7 * 24 * 60 * minute;
const wallClockRecoverySpan = 366 * 24 * 60 * minute;
const validEpoch = (value: number) => Number.isSafeInteger(value) && value >= 0 && value < 8.64e15;
export const defaultMisfirePolicy: MisfirePolicy = {
  mode: "coalesce",
  maxEventAgeMs: 24 * 60 * minute,
  lateWindowMs: minute,
  catchUpLimit: 4,
};

export const validMisfirePolicy = (policy: MisfirePolicy) =>
  ["skip", "coalesce", "catch_up"].includes(policy.mode) &&
  Number.isSafeInteger(policy.maxEventAgeMs) &&
  policy.maxEventAgeMs > 0 &&
  policy.maxEventAgeMs <= maxAge &&
  Number.isSafeInteger(policy.lateWindowMs) &&
  policy.lateWindowMs >= 0 &&
  policy.lateWindowMs <= 5 * minute &&
  Number.isSafeInteger(policy.catchUpLimit) &&
  policy.catchUpLimit > 0 &&
  policy.catchUpLimit <= 32;

export function normalizeSchedule(schedule: SlpSchedule): SlpSchedule | undefined {
  switch (schedule.kind) {
    case "once":
      return validEpoch(schedule.at) ? { kind: "once", at: schedule.at } : undefined;
    case "interval":
      return validEpoch(schedule.anchorAt) &&
        Number.isSafeInteger(schedule.intervalMs) &&
        schedule.intervalMs >= MIN_SCHEDULED_TASK_INTERVAL_MS
        ? { kind: "interval", anchorAt: schedule.anchorAt, intervalMs: schedule.intervalMs }
        : undefined;
    case "wall_clock": {
      const zone = DateTime.zoneMakeNamed(schedule.timezone);
      const time = parseTimeOfDay(schedule.timeOfDay);
      const weekdays = schedule.weekdays ?? [];
      if (
        Option.isNone(zone) ||
        time === null ||
        !Array.isArray(weekdays) ||
        weekdays.length > 7 ||
        weekdays.some((day) => !Number.isInteger(day) || day < 0 || day > 6)
      )
        return;
      return {
        kind: "wall_clock",
        timezone: DateTime.zoneToString(zone.value),
        timeOfDay: [time.hour, time.minute].map((part) => String(part).padStart(2, "0")).join(":"),
        weekdays: [...new Set(weekdays)].sort((a, b) => a - b),
      };
    }
  }
}

const instant = (at: number): ScheduleSlot => ({
  dueAt: at,
  scheduledAt: at,
  localLabel: null,
  offset: null,
  disposition: "NORMAL",
});

function nextSlot(schedule: SlpSchedule, after: number): ScheduleSlot | undefined {
  if (schedule.kind === "once") return schedule.at > after ? instant(schedule.at) : undefined;
  if (schedule.kind === "interval") {
    const step = Math.max(0, Math.floor((after - schedule.anchorAt) / schedule.intervalMs) + 1);
    const at = schedule.anchorAt + step * schedule.intervalMs;
    return validEpoch(at) ? instant(at) : undefined;
  }
  const { timezone, weekdays } = schedule;
  const time = parseTimeOfDay(schedule.timeOfDay);
  if (!time) return;
  const { year, month, day } = DateTime.toParts(
    DateTime.makeZonedUnsafe(after, { timeZone: timezone }),
  );
  const dayStart = DateTime.makeUnsafe({ year, month, day });
  for (let index = 0; index <= 7; index++) {
    const date = DateTime.add(dayStart, { days: index });
    const parts = DateTime.toPartsUtc(date);
    if (weekdays?.length && !weekdays.includes(parts.weekDay)) continue;
    const written = { year: parts.year, month: parts.month, day: parts.day, ...time };
    const early = DateTime.makeZonedUnsafe(written, {
      timeZone: timezone,
      adjustForTimeZone: true,
      disambiguation: "earlier",
    });
    const late = DateTime.makeZonedUnsafe(written, {
      timeZone: timezone,
      adjustForTimeZone: true,
      disambiguation: "later",
    });
    const actual = DateTime.toParts(early);
    const gap =
      actual.year !== parts.year ||
      actual.month !== parts.month ||
      actual.day !== parts.day ||
      actual.hour !== time.hour ||
      actual.minute !== time.minute;
    const earlierAt = DateTime.toEpochMillis(early);
    const laterAt = DateTime.toEpochMillis(late);
    const dueAt = gap ? laterAt : earlierAt;
    if (dueAt <= after) continue;
    return {
      dueAt,
      scheduledAt: gap ? null : earlierAt,
      localLabel: DateTime.formatIsoDateUtc(date) + "T" + schedule.timeOfDay,
      offset: gap ? null : DateTime.zonedOffsetIso(early),
      disposition: gap ? "SKIP_GAP" : earlierAt !== laterAt ? "FIRST_FOLD_ONLY" : "NORMAL",
    };
  }
}

export function previewSchedule(schedule: SlpSchedule, from: number): ReadonlyArray<ScheduleSlot> {
  const spec = normalizeSchedule(schedule);
  if (!spec || !validEpoch(from)) return [];
  const slots: Array<ScheduleSlot> = [];
  let cursor = from;
  for (let index = 0; index < 5; index++) {
    const slot = nextSlot(spec, cursor);
    if (!slot) break;
    slots.push(slot);
    cursor = slot.dueAt;
  }
  return slots;
}

const disposition = (slot: ScheduleSlot, state: EnumeratedSlot["state"]): EnumeratedSlot => ({
  slot,
  state,
  firstAt: null,
  throughAt: null,
  coalescedCount: null,
});

function appendRange(
  output: Array<EnumeratedSlot>,
  slots: ReadonlyArray<ScheduleSlot>,
  state: EnumeratedSlot["state"],
) {
  const first = slots[0];
  const last = slots.at(-1);
  if (!first || !last) return;
  output.push(
    slots.length === 1 && state === "DUE"
      ? disposition(last, state)
      : {
          slot: last,
          state,
          firstAt: first.dueAt,
          throughAt: last.dueAt,
          coalescedCount: slots.length,
        },
  );
}

export function planScheduleEnumeration(
  schedule: SlpSchedule,
  from: number,
  now: number,
  policy: MisfirePolicy,
): { readonly through: number; readonly occurrences: ReadonlyArray<EnumeratedSlot> } {
  const spec = normalizeSchedule(schedule);
  if (!spec || !validEpoch(from) || !validEpoch(now) || now <= from || !validMisfirePolicy(policy))
    return { through: from, occurrences: [] };
  const output: Array<EnumeratedSlot> = [];
  const fresh: Array<ScheduleSlot> = [];
  const expiredThrough = now - policy.maxEventAgeMs;
  if (spec.kind === "wall_clock") {
    // Compact expired real slots around each gap. Large outages advance in durable slices.
    const scanThrough = Math.min(expiredThrough, from + wallClockRecoverySpan);
    const expired: Array<ScheduleSlot> = [];
    let cursor = from;
    for (;;) {
      const slot = nextSlot(spec, cursor);
      if (!slot || slot.dueAt > scanThrough) break;
      cursor = slot.dueAt;
      if (slot.disposition === "SKIP_GAP") {
        appendRange(output, expired, "EXPIRED");
        expired.length = 0;
        output.push(disposition(slot, "SKIPPED"));
      } else expired.push(slot);
    }
    appendRange(output, expired, "EXPIRED");
    if (scanThrough < expiredThrough) return { through: scanThrough, occurrences: output };
  } else {
    const first = nextSlot(spec, from);
    if (first && first.dueAt <= expiredThrough) {
      output.push({
        ...disposition(first, "EXPIRED"),
        firstAt: first.dueAt,
        throughAt: expiredThrough,
      });
    }
  }
  let after = Math.max(from, expiredThrough);
  for (;;) {
    const slot = nextSlot(spec, after);
    if (!slot || slot.dueAt > now) break;
    after = slot.dueAt;
    if (slot.disposition === "SKIP_GAP") output.push(disposition(slot, "SKIPPED"));
    else fresh.push(slot);
  }

  if (policy.mode === "coalesce") appendRange(output, fresh, "DUE");
  else if (policy.mode === "catch_up") {
    output.push(...fresh.slice(0, policy.catchUpLimit).map((item) => disposition(item, "DUE")));
    appendRange(output, fresh.slice(policy.catchUpLimit), "SKIPPED");
  } else {
    const late = fresh.filter((item) => now - item.dueAt > policy.lateWindowMs);
    appendRange(output, late, "SKIPPED");
    output.push(...fresh.slice(late.length).map((item) => disposition(item, "DUE")));
  }
  return {
    through: now,
    occurrences: output.sort((left, right) => left.slot.dueAt - right.slot.dueAt),
  };
}

export function enumerateSchedule(
  schedule: SlpSchedule,
  from: number,
  now: number,
  policy: MisfirePolicy,
): ReadonlyArray<EnumeratedSlot> {
  return planScheduleEnumeration(schedule, from, now, policy).occurrences;
}
