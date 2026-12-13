// @effect-diagnostics-next-line nodeBuiltinImport:off -- keep provider identity metadata opaque in the persisted grant.
import * as Crypto from "node:crypto";
import { ProviderInstanceId, type ServerProviderModel } from "@t3tools/contracts";
import { ACCOUNT_QUOTA_MAX_AGE_MS } from "@t3tools/contracts/slpAccounts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import type * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";
import type * as Path from "effect/Path";
import * as Schema from "effect/Schema";

import type { ProviderInstanceRegistry } from "../../../provider/ProviderInstanceRegistry.ts";
import { projectNativeAccount } from "../../domain/accounts/AccountQuota.ts";
import type { AccountModelSelection } from "../../persistence/SlpAccountGrants.ts";

const encodeIdentity = Schema.encodeEffect(Schema.fromJsonString(Schema.Tuple([
  Schema.String, Schema.NullOr(Schema.String), Schema.NullOr(Schema.String),
])));
const isProviderInstanceId = Schema.is(ProviderInstanceId);

export function optionsAreKnown(model: ServerProviderModel, selection: AccountModelSelection) {
  const descriptors = model.capabilities?.optionDescriptors ?? [];
  const requested = selection.options ?? [];
  return new Set(requested.map(({ id }) => id)).size === requested.length && requested.every(({ id, value }) => {
    const descriptor = descriptors.find((entry) => entry.id === id);
    return descriptor?.type === "boolean"
      ? typeof value === "boolean"
      : descriptor?.type === "select" && descriptor.options.some((choice) => choice.id === value);
  });
}

export function makeSlpNativeAccounts(
  registry: ProviderInstanceRegistry["Service"],
  environmentId: string,
  fs: FileSystem.FileSystem,
  path: Path.Path,
) {
  // Codex auth overlays share their continuation root, including sessions and SQLite.
  const homeRef = Effect.fn("SlpNativeAccounts.homeRef")(function* (key: string | undefined) {
    if (!key?.startsWith("codex:home:")) return undefined;
    const home = key.slice("codex:home:".length);
    if (!path.isAbsolute(home)) return undefined;
    const resolved = yield* fs.realPath(home);
    if ((yield* fs.stat(resolved)).type !== "Directory") return undefined;
    return "sha256:" + Crypto.createHash("sha256").update(resolved.toLowerCase()).digest("hex");
  }, Effect.orElseSucceed(() => undefined));

  return Effect.fn("SlpNativeAccounts.observe")(function* (accountId: string, refresh = false) {
    if (!isProviderInstanceId(accountId)) return { state: "UNKNOWN" as const };
    const id = accountId;
    const instance = yield* registry.getInstance(id);
    if (instance === undefined) return { state: "UNKNOWN" as const };
    const driver = instance.driverKind;
    if (driver !== "codex" && driver !== "pi") return { state: "UNSUPPORTED" as const };
    if (!instance.enabled || instance.orchestrationAdapter.instanceId !== id || instance.orchestrationAdapter.driver !== driver)
      return { state: "UNKNOWN" as const };

    const current = yield* (refresh ? instance.snapshot.refresh : instance.snapshot.getSnapshot).pipe(Effect.timeoutOption(refresh ? "12 seconds" : "1 second"));
    if (Option.isNone(current)) return { state: "UNKNOWN" as const };
    const snapshot = current.value;
    const now = yield* Clock.currentTimeMillis;
    const observation = projectNativeAccount(environmentId, snapshot, now);
    const authAge = now - Date.parse(snapshot.checkedAt);
    if (snapshot.instanceId !== id || snapshot.driver !== driver || !observation.available ||
        !snapshot.version || !Number.isFinite(authAge) || authAge < 0 || authAge >= ACCOUNT_QUOTA_MAX_AGE_MS)
      return { state: "UNKNOWN" as const, observation };

    const capabilities = yield* instance.orchestrationAdapter.getCapabilities().pipe(
      Effect.timeoutOption("1 second"),
      Effect.orElseSucceed(() => Option.none()),
    );
    if (Option.isNone(capabilities)) return { state: "UNKNOWN" as const, observation };
    const reported = capabilities.value;
    const capabilitiesObserved = {
      start: reported.turns.emitsTurnStarted ? "SUPPORTED" as const : "UNKNOWN" as const,
      resume: reported.turns.supportsNativeResume === undefined ? "UNKNOWN" as const :
        reported.turns.supportsNativeResume ? "SUPPORTED" as const : "UNSUPPORTED" as const,
      children: reported.subagents.supportsSubagents ? "SUPPORTED" as const : "UNKNOWN" as const,
      usage: observation.quota.state === "fresh" ? "SUPPORTED" as const : "UNKNOWN" as const,
    };
    const { workspaceId, email } = snapshot.auth;
    if (driver !== "codex" || snapshot.auth.status !== "authenticated" || (!workspaceId && !email)) {
      return { state: "UNKNOWN" as const, observation, capabilities: capabilitiesObserved };
    }
    const identity = yield* encodeIdentity([driver, workspaceId ?? null, email?.trim().toLowerCase() ?? null]);
    const identityRef = `sha256:${Crypto.createHash("sha256").update(identity).digest("hex")}`;
    return {
      state: "VERIFIED" as const,
      observation,
      driver,
      identityRef,
      homeRef: instance.continuationIdentity?.driverKind === driver
        ? yield* homeRef(instance.continuationIdentity.continuationKey)
        : undefined,
      sharedSession: reported.sessions.supportsMultipleProviderThreadsPerSession,
      observedAt: snapshot.checkedAt,
      version: snapshot.version,
      models: snapshot.modelsRetained || snapshot.modelsIncomplete ? [] : snapshot.models,
      capabilities: capabilitiesObserved,
    };
  });
}
