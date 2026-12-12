import {
  AuthEnvironmentMaintainScope,
  AuthOrchestrationOperateScope,
  AuthSettingsWriteScope,
  EnvironmentHttpApi,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";

import { annotateEnvironmentRequest, failEnvironmentInternal, requireEnvironmentScope } from "../../auth/http.ts";
import { SlpContributionGrants } from "./authority.ts";
import { SlpContributionRegistry } from "./ContributionRegistry.ts";

export const layer = HttpApiBuilder.group(
  EnvironmentHttpApi,
  "slpContributions",
  Effect.fnUntraced(function* (handlers) {
    const contributions = yield* SlpContributionRegistry;
    const grants = yield* SlpContributionGrants;
    return handlers
      .handle("snapshot", Effect.fn("environment.slpContributions.snapshot")(function* (args) {
        yield* annotateEnvironmentRequest(args.endpoint.name);
        yield* requireEnvironmentScope(AuthSettingsWriteScope);
        return yield* contributions.list().pipe(
          Effect.catch((error) => failEnvironmentInternal("internal_error", error)),
        );
      }))
      .handle("command", Effect.fn("environment.slpContributions.command")(function* (args) {
        yield* annotateEnvironmentRequest(args.endpoint.name);
        yield* requireEnvironmentScope(AuthSettingsWriteScope);
        const principal = yield* requireEnvironmentScope(AuthEnvironmentMaintainScope);
        return yield* contributions.command(principal.subject, args.payload).pipe(
          Effect.catch((error) => failEnvironmentInternal("internal_error", error)),
        );
      }))
      .handle("setToolGrant", Effect.fn("environment.slpContributions.setToolGrant")(function* (args) {
        yield* annotateEnvironmentRequest(args.endpoint.name);
        yield* requireEnvironmentScope(AuthSettingsWriteScope);
        yield* requireEnvironmentScope(AuthEnvironmentMaintainScope);
        yield* requireEnvironmentScope(AuthOrchestrationOperateScope);
        return yield* grants.setGrant(args.payload);
      }));
  }),
);
