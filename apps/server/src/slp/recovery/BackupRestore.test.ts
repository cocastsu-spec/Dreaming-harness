// @effect-diagnostics nodeBuiltinImport:off -- Uses the registered CLI commands and an independent SQLite reader.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import * as NetService from "@t3tools/shared/Net";
import * as Cause from "effect/Cause";
import * as ConfigProvider from "effect/ConfigProvider";
import * as Console from "effect/Console";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import { Command } from "effect/cli";

import { makeCli } from "../../binCli.ts";

const runCli = Command.runWith(makeCli(), { version: "fixture", renderErrors: false });

function setFixturePrivacy(path: string, allowOtherReaders = false): void {
  if (process.platform !== "win32") {
    chmodSync(path, allowOtherReaders ? 0o755 : 0o700);
    return;
  }
  const shell = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
  const result = spawnSync(shell, ["-NoProfile", "-NonInteractive", "-Command", String.raw`
    $ErrorActionPreference = 'Stop'
    $path = $env:SLP_FIXTURE_ACL_PATH
    $acl = Get-Acl -LiteralPath $path
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($rule in @($acl.Access)) { $acl.RemoveAccessRuleSpecific($rule) }
    $owner = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $users = @($owner, 'S-1-5-18', 'S-1-5-32-544')
    if ($env:SLP_FIXTURE_PUBLIC -eq 'yes') { $users += 'S-1-5-32-545' }
    foreach ($user in $users) {
      $sid = [Security.Principal.SecurityIdentifier]::new($user)
      $rights = if ($user -eq 'S-1-5-32-545') { 'ReadAndExecute' } else { 'FullControl' }
      $rule = [Security.AccessControl.FileSystemAccessRule]::new($sid, $rights, 'ContainerInherit,ObjectInherit', 'None', 'Allow')
      $acl.AddAccessRule($rule)
    }
    Set-Acl -LiteralPath $path -AclObject $acl
  `], {
    env: { ...process.env, SLP_FIXTURE_ACL_PATH: path, SLP_FIXTURE_PUBLIC: allowOtherReaders ? "yes" : "no" },
    windowsHide: true,
    encoding: "utf8",
    timeout: 6_000,
  });
  assert.equal(result.status, 0, result.stderr);
}

async function fixture(run: (root: string, source: string, db: DatabaseSync) => Promise<void>): Promise<void> {
  const root = mkdtempSync(join(tmpdir(), "slp-backup-"));
  try {
    setFixturePrivacy(root);
    const source = join(root, "source");
    mkdirSync(join(source, "userdata", "attachments"), { recursive: true });
    mkdirSync(join(source, "userdata", "secrets"));
    writeFileSync(join(source, "userdata", "attachments", "synthetic.bin"), "artifact fixture");
    writeFileSync(join(source, "userdata", "secrets", "sentinel"), "outside snapshot");
    const db = new DatabaseSync(join(source, "userdata", "statev2.sqlite"));
    try {
      db.exec(`
        PRAGMA journal_mode = WAL;
        PRAGMA wal_autocheckpoint = 0;
        CREATE TABLE effect_sql_migrations (migration_id INTEGER PRIMARY KEY, name TEXT NOT NULL);
        INSERT INTO effect_sql_migrations VALUES (1, 'OrchestrationEvents');
        CREATE TABLE fixture_state (value TEXT NOT NULL);
        INSERT INTO fixture_state VALUES ('committed in WAL');
      `);
      await run(root, source, db);
    } finally {
      db.close();
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

async function cli(root: string, args: ReadonlyArray<string>) {
  const output: string[] = [];
  const exit = await Effect.runPromiseExit(runCli(args).pipe(
    Effect.provide(Layer.mergeAll(
      NodeServices.layer, NodeCrypto.layer, NetService.layer,
      ConfigProvider.layer(ConfigProvider.fromEnv({ env: { T3CODE_HOME: root } })),
    )),
    Effect.provideService(Console.Console, {
      ...globalThis.console,
      log: (...args) => output.push(args.join(" ")),
      error: (...args) => output.push(args.join(" ")),
    }),
  ));
  return Exit.isSuccess(exit)
    ? { status: 0, stdout: output.join("\n"), stderr: "" }
    : { status: 1, stdout: output.join("\n"), stderr: Cause.pretty(exit.cause) };
}

const backup = (root: string, source: string) =>
  cli(root, ["recovery", "backup", "--source-home", source, "--snapshot", join(root, "snapshot")]);

const restore = (root: string, target: string) =>
  cli(root, ["recovery", "restore", "--snapshot", join(root, "snapshot"), "--target-home", target]);

it("restores a real WAL commit and artifact behind the product's revocation fence", async () => {
  await fixture(async (root, source, db) => {
    assert.ok(existsSync(join(source, "userdata", "statev2.sqlite-wal")));
    const captured = await backup(root, source);
    assert.equal(captured.status, 0, captured.stderr + captured.stdout);
    const snapshot = join(root, "snapshot");
    const verified = await cli(root, ["recovery", "verify", "--snapshot", snapshot]);
    assert.equal(verified.status, 0, verified.stderr + verified.stdout);
    db.exec("INSERT INTO fixture_state VALUES ('record after backup')");

    const target = join(root, "restored");
    const restored = await restore(root, target);
    assert.equal(restored.status, 0, restored.stderr + restored.stdout);
    assert.match(restored.stdout, /REVOCATION_HISTORY_UNKNOWN/);
    const persisted = new DatabaseSync(join(target, "userdata", "statev2.sqlite"), { readOnly: true });
    try {
      assert.deepEqual(
        persisted.prepare("SELECT value FROM fixture_state ORDER BY rowid").all().map((row) => row.value),
        ["committed in WAL"],
      );
    } finally {
      persisted.close();
    }
    assert.equal(readFileSync(join(target, "userdata", "attachments", "synthetic.bin"), "utf8"), "artifact fixture");
    assert.ok(!existsSync(join(target, "userdata", "secrets")));
    assert.deepEqual(JSON.parse(readFileSync(join(target, "userdata", "slp-restore-fence.json"), "utf8")), {
      version: 1,
      dispatchDisabled: true,
      sensitiveAccessDisabled: true,
      reason: "REVOCATION_HISTORY_UNKNOWN",
    });

    const served = await cli(root, ["serve", "--base-dir", target, "--host", "127.0.0.1"]);
    assert.notEqual(served.status, 0);
    assert.match(served.stdout + served.stderr, /REVOCATION_HISTORY_UNKNOWN/);
    assert.ok(!existsSync(join(target, "userdata", "server-runtime.json")));
    const rolledBack = await restore(root, source);
    assert.notEqual(rolledBack.status, 0);
    assert.match(rolledBack.stdout + rolledBack.stderr, /TARGET_EXISTS/);
    assert.equal(db.prepare("SELECT value FROM fixture_state ORDER BY rowid DESC LIMIT 1").get()?.value, "record after backup");
  });
}, 90_000);

it("identifies a missing artifact and leaves the restore target unpublished", async () => {
  await fixture(async (root, source) => {
    const captured = await backup(root, source);
    assert.equal(captured.status, 0, captured.stderr + captured.stdout);
    rmSync(join(root, "snapshot", "attachments", "synthetic.bin"));
    const target = join(root, "restored");
    const result = await restore(root, target);
    assert.notEqual(result.status, 0);
    assert.match(result.stdout + result.stderr, /MISSING_FILE.*attachments\/synthetic\.bin/s);
    assert.ok(!existsSync(target));
    assert.equal(readFileSync(join(source, "userdata", "attachments", "synthetic.bin"), "utf8"), "artifact fixture");
  });
}, 45_000);

it("refuses a readable-by-others destination before exporting SQLite or artifacts", async () => {
  await fixture(async (root, source) => {
    const shared = join(root, "shared");
    mkdirSync(shared);
    setFixturePrivacy(shared, true);
    const destination = join(shared, "snapshot");
    const result = await cli(root, ["recovery", "backup", "--source-home", source, "--snapshot", destination]);
    assert.notEqual(result.status, 0);
    assert.match(result.stdout + result.stderr, /UNPROTECTED_DIRECTORY/);
    assert.ok(!existsSync(destination));
  });
}, 45_000);

it("refuses a newer migration without publishing a usable snapshot", async () => {
  await fixture(async (root, source, db) => {
    db.exec("INSERT INTO effect_sql_migrations VALUES (99999, 'FutureSchema')");
    const result = await backup(root, source);
    assert.notEqual(result.status, 0);
    assert.match(result.stdout + result.stderr, /INCOMPATIBLE_SCHEMA/);
    assert.ok(!existsSync(join(root, "snapshot")));
    assert.equal(db.prepare("SELECT name FROM effect_sql_migrations WHERE migration_id = 99999").get()?.name, "FutureSchema");
  });
}, 45_000);
