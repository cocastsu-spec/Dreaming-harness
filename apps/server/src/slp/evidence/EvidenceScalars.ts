import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";

// Patterns from the SLP common.schema.json scalar definitions.
const id = /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,255}$/u;
const digest = /^sha256:[0-9a-f]{64}$/u;
const gitSha = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/u;

export function isEvidenceId(value: unknown): value is string {
  return typeof value === "string" && id.test(value);
}

export function isEvidenceDigest(value: unknown): value is string {
  return typeof value === "string" && digest.test(value);
}

export function isEvidenceCommit(value: unknown): value is string {
  return typeof value === "string" && gitSha.test(value);
}

const rfc3339 =
  /^(\d{4}-\d{2}-\d{2})t((?:[01]\d|2[0-3]):[0-5]\d):([0-5]\d|60)(?:\.(\d+))?(z|[+-](?:[01]\d|2[0-3]):[0-5]\d)$/iu;

// UTC midnights after positive leap seconds: https://hpiers.obspm.fr/iers/bul/bulc/Leap_Second.dat
const leapSecondEnds = new Set(
  [
    "1972-07-01",
    "1973-01-01",
    "1974-01-01",
    "1975-01-01",
    "1976-01-01",
    "1977-01-01",
    "1978-01-01",
    "1979-01-01",
    "1980-01-01",
    "1981-07-01",
    "1982-07-01",
    "1983-07-01",
    "1985-07-01",
    "1988-01-01",
    "1990-01-01",
    "1991-01-01",
    "1992-07-01",
    "1993-07-01",
    "1994-07-01",
    "1996-01-01",
    "1997-07-01",
    "1999-01-01",
    "2006-01-01",
    "2009-01-01",
    "2012-07-01",
    "2015-07-01",
    "2017-01-01",
  ].map((date) => Date.parse(`${date}T00:00:00Z`)),
);

export function parseEvidenceInstant(value: unknown) {
  if (typeof value !== "string") return undefined;
  const [, date, time, second, fraction = "", offset] = rfc3339.exec(value) ?? [];
  if (!date || !time || !second || !offset) return undefined;

  const utcDay = DateTime.make(`${date}T00:00:00Z`);
  if (Option.isNone(utcDay) || DateTime.formatIsoDateUtc(utcDay.value) !== date) return undefined;

  const leapSecond = second === "60";
  const epochMillis = Date.parse(
    `${date}T${time}:${leapSecond ? "59" : second}${offset.toUpperCase()}`,
  );
  if (!Number.isFinite(epochMillis) || (leapSecond && !leapSecondEnds.has(epochMillis + 1_000)))
    return undefined;

  return { epochMillis, leapSecond, fraction };
}

type EvidenceInstant = NonNullable<ReturnType<typeof parseEvidenceInstant>>;

export function evidenceInstantAfter(left: EvidenceInstant, right: EvidenceInstant): boolean {
  if (left.epochMillis !== right.epochMillis) return left.epochMillis > right.epochMillis;
  if (left.leapSecond !== right.leapSecond) return left.leapSecond;
  const digits = Math.max(left.fraction.length, right.fraction.length);
  return left.fraction.padEnd(digits, "0") > right.fraction.padEnd(digits, "0");
}
