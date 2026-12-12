import type { ServerProvider, ServerProviderUsageLimits } from "@t3tools/contracts";
import { normalizeAccountQuota } from "@t3tools/contracts/slpAccounts";

type ProviderObservation = Pick<
  ServerProvider,
  | "availability"
  | "checkedAt"
  | "displayName"
  | "enabled"
  | "installed"
  | "modelsIncomplete"
  | "modelsRetained"
  | "status"
> & {
  readonly instanceId: string;
  readonly driver: string;
  readonly auth: { readonly status: ServerProvider["auth"]["status"]; readonly email?: string | undefined };
  readonly models: readonly { readonly slug: string }[];
  readonly usageLimits?: ServerProviderUsageLimits | undefined;
};

export function projectNativeAccount(
  environmentId: string,
  provider: ProviderObservation,
  now: number,
) {
  return {
    environmentId,
    providerInstanceId: provider.instanceId,
    driver: provider.driver,
    alias: provider.displayName ?? provider.instanceId,
    authStatus: provider.auth.status,
    authCheckedAt: provider.checkedAt,
    available:
      provider.enabled &&
      provider.installed &&
      provider.status !== "disabled" &&
      provider.status !== "error" &&
      provider.availability !== "unavailable",
    models:
      provider.modelsRetained || provider.modelsIncomplete
        ? []
        : provider.models.map(({ slug }) => slug),
    quota: normalizeAccountQuota(provider.usageLimits, now),
  };
}

export type NativeAccountObservation = ReturnType<typeof projectNativeAccount>;
