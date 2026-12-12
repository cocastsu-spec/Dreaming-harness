// @effect-diagnostics nodeBuiltinImport:off -- Windows desktop bridge to the installed Cockpit executables.
import * as ChildProcess from "node:child_process";
import { createHash } from "node:crypto";
import { lstat, realpath } from "node:fs/promises";
import { homedir } from "node:os";
import * as Path from "node:path";
import { performance } from "node:perf_hooks";
import * as Process from "node:process";
import { promisify } from "node:util";

type Window = { label: string; remaining: number; resetAt?: number };
type Account = { id: string; label: string; plan: string; current: boolean; windows: Window[] };
type Listing = { ok: boolean; version: string; accounts: Account[]; error?: string };

const execFile = promisify(ChildProcess.execFile);
const plans = new Set([
  "free",
  "go",
  "plus",
  "pro",
  "pro_lite",
  "team",
  "business",
  "enterprise",
  "edu",
]);
const validId = /^[A-Za-z0-9_][A-Za-z0-9._-]{0,255}$/;

function object(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

async function installed(name: "cockpit-cli-bundled.exe" | "cockpit-tools.exe") {
  if (Process.platform !== "win32") throw new Error("Unsupported platform");
  const home = Process.env.DREAMING_COCKPIT_USER_HOME ?? homedir();
  if (!/^[A-Za-z]:[\\/]/.test(home) || home.split(/[\\/]/).includes("..")) {
    throw new Error("Invalid profile");
  }
  const local = Path.join(home, "AppData", "Local");
  const cwd = Path.join(local, "Cockpit Tools");
  const file = Path.join(cwd, name);
  if (!(await lstat(file)).isFile() || Path.relative(file, await realpath(file)) !== "") {
    throw new Error("Invalid Cockpit installation");
  }
  const system = Process.env.SystemRoot ?? "C:\\Windows";
  const temp = Path.join(local, "Temp");
  // The portable app has an isolated profile. Restore only the original Windows folders
  // for Cockpit, without passing through app credentials, proxies or runtime flags.
  const env = {
    USERPROFILE: home,
    HOME: home,
    LOCALAPPDATA: local,
    APPDATA: Path.join(home, "AppData", "Roaming"),
    SystemRoot: system,
    WINDIR: system,
    TEMP: temp,
    TMP: temp,
    PATH: Path.join(system, "System32"),
  };
  return { file, cwd, env };
}

function cachedWindows(value: unknown, id: string): Window[] {
  if (!object(value) || value.platform !== "codex" || value.accountId !== id) return [];
  const quota = value.quota;
  if (!object(quota) || quota.status !== "available" || !object(quota.data)) return [];
  const windows: Window[] = [];
  for (const key of ["hourly", "weekly"] as const) {
    const item = quota.data[key];
    if (!object(item)) continue;
    const remaining = item.remainingPercent;
    if (
      typeof remaining !== "number" ||
      !Number.isFinite(remaining) ||
      remaining < 0 ||
      remaining > 100
    )
      continue;
    const minutes = item.windowMinutes;
    let label = key === "hourly" ? "Primary" : "Weekly";
    if (
      typeof minutes === "number" &&
      Number.isSafeInteger(minutes) &&
      minutes > 0 &&
      minutes <= 525600
    ) {
      label =
        minutes % 1440 === 0
          ? String(minutes / 1440) + "d"
          : minutes % 60 === 0
            ? String(minutes / 60) + "h"
            : String(minutes) + "m";
    }
    const window: Window = { label, remaining };
    if (item.resetAt != null) {
      if (
        typeof item.resetAt !== "number" ||
        !Number.isSafeInteger(item.resetAt) ||
        item.resetAt <= 0 ||
        item.resetAt > 253402300799
      )
        continue;
      window.resetAt = item.resetAt * 1000;
      if (window.resetAt <= performance.timeOrigin + performance.now()) continue;
    }
    windows.push(window);
  }
  return windows;
}

async function readAccounts(): Promise<Listing> {
  let version = "";
  try {
    const { file, cwd, env } = await installed("cockpit-cli-bundled.exe");
    const deadline = performance.now() + 12000;
    async function run(args: string[]) {
      const budget = deadline - performance.now();
      if (budget <= 0) throw new Error("Timed out");
      const result = await execFile(file, args, {
        cwd,
        env,
        windowsHide: true,
        shell: false,
        encoding: "utf8",
        timeout: Math.min(4000, Math.ceil(budget)),
        maxBuffer: 1024 * 1024,
      });
      return result.stdout.trim();
    }
    async function json(args: string[]): Promise<unknown> {
      return JSON.parse(await run([...args, "--json"]));
    }
    const match = /^[A-Za-z0-9_-]+ (\d+\.\d+\.\d+)$/.exec(await run(["--version"]));
    if (!match?.[1]) throw new Error("Invalid version");
    version = match[1];
    const rows = await json(["account", "list", "codex"]);
    if (!Array.isArray(rows)) throw new Error("Invalid account list");
    const status = await json(["account", "codex-status"]).catch(() => null);
    const bound = object(status) ? status.boundAccountId : null;
    const accounts: Account[] = [];
    const ids: string[] = [];
    const seen = new Set<string>();
    for (const row of rows as unknown[]) {
      if (!object(row) || typeof row.id !== "string" || !validId.test(row.id) || seen.has(row.id)) {
        throw new Error("Invalid account");
      }
      seen.add(row.id);
      ids.push(row.id);
      const id = createHash("sha256")
        .update("cockpit:codex:" + row.id)
        .digest("hex");
      const initial =
        typeof row.email === "string" && /^[A-Za-z0-9]/.test(row.email)
          ? row.email.split("@")[0]!.slice(0, 3).replace(/[^A-Za-z0-9]/g, "")
          : "";
      const plan = typeof row.plan === "string" ? row.plan.toLowerCase() : "";
      accounts.push({
        id,
        label: initial + "*** · " + id.slice(0, 6),
        plan: plans.has(plan) ? plan : "",
        current: bound === row.id,
        windows: [],
      });
    }
    let next = 0;
    async function enrich() {
      while (next < ids.length && performance.now() < deadline) {
        const index = next++;
        const id = ids[index]!;
        const quota = await json(["account", "quota", "codex", id]).catch(() => null);
        accounts[index]!.windows = cachedWindows(quota, id);
      }
    }
    await Promise.all([enrich(), enrich()]);
    return { ok: true, version, accounts };
  } catch {
    // execFile failures may contain the account ID, stdout and stderr. Never forward them.
    return {
      ok: false,
      version,
      accounts: [],
      error: "Cockpit Tools is unavailable. Open it and try again.",
    };
  }
}

// Concurrent renderer requests share only the in-flight read, never a saved account snapshot.
let pending: Promise<Listing> | undefined;
export async function listCockpit(): Promise<Listing> {
  pending ??= readAccounts().finally(() => {
    pending = undefined;
  });
  return pending;
}

export async function openCockpit(): Promise<boolean> {
  try {
    const { file, cwd, env } = await installed("cockpit-tools.exe");
    return await new Promise<boolean>((resolve) => {
      const child = ChildProcess.spawn(file, [], {
        cwd,
        env,
        shell: false,
        windowsHide: true,
        detached: true,
        stdio: "ignore",
      });
      child.once("error", () => resolve(false));
      child.once("spawn", () => {
        child.unref();
        resolve(true);
      });
    });
  } catch {
    return false;
  }
}
