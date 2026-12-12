import * as Console from "effect/Console";
import * as Effect from "effect/Effect";
import { Command, Flag } from "effect/cli";
import * as CliError from "effect/cli/CliError";

import { deriveServerPaths } from "../config.ts";
import * as ProcessRunner from "../processRunner.ts";
import { acquireServerOwnership } from "../serverOwnership.ts";
import { absoluteRecoveryPath, backupOffline, RecoveryError, restoreSnapshot, validateBackupSource, verifySnapshot } from "../slp/recovery/BackupRestore.ts";
import { requireUnfencedState, restoreFence } from "../slp/recovery/RestoreFence.ts";

const recoveryError = (cause: unknown) => {
  const userMessage = cause instanceof RecoveryError
    ? cause.message
    : "SNAPSHOT_UNAVAILABLE: The recovery operation could not complete. Check the disk and retry in a private directory.";
  return new CliError.UserError({ cause: userMessage, userMessage });
};

const snapshot = Flag.String("snapshot").pipe(
  Flag.withDescription("Absolute path to the protected snapshot directory."),
);

const backup = Command.make("backup", {
  sourceHome: Flag.String("source-home").pipe(Flag.withDescription("Absolute path to the stopped Dreaming-SLP data home.")),
  snapshot,
}).pipe(
  Command.withDescription("Back up SQLite and local artifacts from a stopped Dreaming-SLP home."),
  Command.withHandler(({ sourceHome, snapshot }) => Effect.gen(function* () {
    const home = yield* Effect.try({ try: () => absoluteRecoveryPath(sourceHome), catch: recoveryError });
    const paths = yield* deriveServerPaths(home, undefined);
    yield* requireUnfencedState(paths.stateDir);
    yield* Effect.tryPromise({ try: () => validateBackupSource(paths.stateDir), catch: recoveryError });
    yield* acquireServerOwnership(paths.serverRuntimeStatePath).pipe(
      Effect.provide(ProcessRunner.layer),
    );
    yield* requireUnfencedState(paths.stateDir);
    const manifest = yield* Effect.tryPromise({
      try: () => backupOffline({ stateDir: paths.stateDir, snapshot }),
      catch: recoveryError,
    }).pipe(Effect.uninterruptible);
    yield* Console.log(JSON.stringify(manifest));
  }).pipe(Effect.scoped)),
);

const verify = Command.make("verify", { snapshot }).pipe(
  Command.withDescription("Verify the protected snapshot's file digests and migration ledger."),
  Command.withHandler(({ snapshot }) => Effect.tryPromise({
    try: () => verifySnapshot(snapshot), catch: recoveryError,
  }).pipe(Effect.flatMap((manifest) => Console.log(JSON.stringify(manifest))))),
);

const restore = Command.make("restore", {
  snapshot,
  targetHome: Flag.String("target-home").pipe(Flag.withDescription("New absolute path for the quarantined data home.")),
}).pipe(
  Command.withDescription("Restore a snapshot to a new, quarantined Dreaming-SLP data home."),
  Command.withHandler(({ snapshot, targetHome }) => Effect.tryPromise({
    try: () => restoreSnapshot({ snapshot, targetHome }), catch: recoveryError,
  }).pipe(
    Effect.uninterruptible,
    Effect.flatMap((manifest) => Console.log(JSON.stringify({ ...manifest, targetHome, ...restoreFence }))),
  )),
);

export const recoveryCommand = Command.make("recovery").pipe(
  Command.withDescription("Back up, verify, or restore a Dreaming-SLP data home."),
  Command.withSubcommands([backup, verify, restore]),
);
