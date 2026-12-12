import type {
  ServerProviderUsageLimits,
  ServerProviderUsageWindow,
} from "./providerUsageLimits.ts";

// Two missed observations at the default five-minute provider refresh interval.
export const ACCOUNT_QUOTA_MAX_AGE_MS = 10 * 60_000;

export interface SlpQuotaWindow extends ServerProviderUsageWindow {
  readonly remainingPercent: number;
  readonly resetElapsed: boolean;
}

export interface SlpAccountQuota {
  readonly state: "fresh" | "stale" | "unknown";
  readonly issue: "unsupported" | "source-error" | "no-observation" | null;
  readonly observedAt: string | null;
  readonly ageMs: number | null;
  readonly zeroSpendCap: boolean;
  readonly windows: readonly SlpQuotaWindow[];
}

export function normalizeAccountQuota(
  reading:
    | Pick<ServerProviderUsageLimits, "checkedAt" | "windows" | "unavailable" | "zeroSpendCap">
    | undefined,
  now: number,
  sourceFailed = false,
): SlpAccountQuota {
  const checkedAt = reading?.checkedAt;
  const age = checkedAt === undefined ? Number.NaN : now - Date.parse(checkedAt);
  const unavailable = reading?.unavailable?.reason;
  const usable =
    reading !== undefined && unavailable !== "unsupported" && Number.isFinite(age) && age >= 0;
  const zeroSpendCap = usable && reading.zeroSpendCap === true;
  const windows = usable
    ? reading.windows
        .filter(
          (window) =>
            Number.isFinite(window.usedPercent) &&
            window.usedPercent >= 0 &&
            window.usedPercent <= 100,
        )
        .map((window): SlpQuotaWindow => ({
          ...window,
          remainingPercent: 100 - window.usedPercent,
          resetElapsed: window.resetsAt !== undefined && Date.parse(window.resetsAt) <= now,
        }))
    : [];
  const issue =
    sourceFailed ||
    unavailable === "probeFailed" ||
    (usable && windows.length < reading.windows.length)
      ? "source-error"
      : unavailable === "unsupported"
        ? "unsupported"
        : null;
  if ((!zeroSpendCap && windows.length === 0) || checkedAt === undefined) {
    return {
      state: "unknown",
      issue: issue ?? "no-observation",
      observedAt: null,
      ageMs: null,
      zeroSpendCap: false,
      windows: [],
    };
  }
  return {
    state: issue !== null || age >= ACCOUNT_QUOTA_MAX_AGE_MS ? "stale" : "fresh",
    issue,
    observedAt: checkedAt,
    ageMs: age,
    zeroSpendCap,
    windows,
  };
}
