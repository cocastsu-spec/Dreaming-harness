import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, it } from "@effect/vitest";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as ServerConfig from "../../../config.ts";
import * as GitVcsDriver from "../../../vcs/GitVcsDriver.ts";
import { SlpResourceReservations } from "../../persistence/SlpResourceReservations.ts";
import { SlpNativeSendGate } from "../SlpNativeSendGate.ts";
import * as SlpRunbox from "./SlpRunbox.ts";

it.effect("exposes the runbox layer at the canonical Effect service key", () =>
  Effect.gen(function* () {
    const context = yield* Layer.build(
      SlpRunbox.layer.pipe(
        Layer.provide(
          Layer.mergeAll(
            Layer.mock(SlpResourceReservations)({}),
            Layer.mock(SlpNativeSendGate)({}),
            Layer.mock(GitVcsDriver.GitVcsDriver)({}),
            ServerConfig.layerTest(process.cwd(), { prefix: "slp-runbox-layer-" }).pipe(
              Layer.provide(NodeServices.layer),
            ),
            NodeServices.layer,
          ),
        ),
      ),
    );
    const lookup = Context.Service<SlpRunbox.SlpRunbox, SlpRunbox.SlpRunbox["Service"]>(
      "t3/slp/integrations/runboxes/SlpRunbox",
    );
    assert.strictEqual(Context.get(context, lookup), Context.get(context, SlpRunbox.SlpRunbox));
  }),
);
