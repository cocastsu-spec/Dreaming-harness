import { McpClient, McpClientError, McpProtocol, type McpSchema } from "effect/ai";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import { ChildProcess, ChildProcessSpawner } from "effect/process";

const WireEnvelope = Schema.Struct({
  id: Schema.optional(Schema.Number),
  method: Schema.optional(Schema.String),
  params: Schema.optional(Schema.Struct({ requestId: Schema.optional(Schema.Number) })),
});
const decodeWire = Schema.decodeUnknownOption(Schema.fromJsonString(WireEnvelope));

type Accept = (wireId: number, enqueue: Effect.Effect<boolean>) => Effect.Effect<boolean>;
const CurrentSend = Context.Reference<Accept | undefined>("slp/M07/CurrentSend", {
  defaultValue: () => undefined,
});
const denied = () =>
  new McpClientError.McpClientError({
    reason: new McpClientError.ProtocolError({
      code: -32000,
      description: "Tool dispatch refused before writing",
    }),
  });

export const makeScopedToolClient = Effect.fn("SlpToolTransport.make")(function* (
  command: ChildProcess.Command,
) {
  const underlying = yield* ChildProcessSpawner.ChildProcessSpawner;
  const pending = new Map<
    number,
    { accept: Accept; refused: Deferred.Deferred<never, McpClientError.McpClientError> }
  >();
  const forwarded = new Set<number>();
  const utf8 = new TextDecoder("utf-8");
  const gated = ChildProcessSpawner.make(
    Effect.fn("SlpToolTransport.spawn")(function* (request) {
      const child = yield* underlying.spawn(request);
      const accepted = yield* Queue.unbounded<Uint8Array, import("effect/Cause").Done>();
      yield* Stream.fromQueue(accepted).pipe(
        Stream.run(child.stdin),
        Effect.ignore,
        Effect.ensuring(Queue.shutdown(accepted)),
        Effect.forkScoped,
      );

      const stdin = Sink.forEach((bytes: Uint8Array) =>
        Effect.gen(function* () {
          // Effect 4.1.5 stdio writes one UTF-8 NDJSON element per envelope.
          const decoded = decodeWire(utf8.decode(bytes));
          if (Option.isNone(decoded)) return;
          const { id, method, params } = decoded.value;
          const enqueue = Queue.offer(accepted, bytes);
          if (method === "tools/call") {
            if (id === undefined) return;
            const entry = pending.get(id);
            if (entry === undefined) return;
            if (yield* entry.accept(id, enqueue)) {
              // Bound the cancellation history even if a peer disconnects without an ACK.
              if (forwarded.size >= 1024) forwarded.delete(forwarded.values().next().value!);
              forwarded.add(id);
            } else {
              yield* Deferred.fail(entry.refused, denied());
            }
            return;
          }
          if (method === "notifications/cancelled") {
            const canceled = params?.requestId;
            if (canceled === undefined || !forwarded.delete(canceled)) return;
          }
          yield* enqueue;
        }),
      ).pipe(Sink.ensuring(Queue.end(accepted)));
      return ChildProcessSpawner.makeHandle({ ...child, stdin });
    }),
  );
  const transport = yield* McpClient.stdio({
    command,
    protocol: McpProtocol.v2025_11_25,
    maxMessageBytes: 65_536,
  }).pipe(Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, gated));

  const client = yield* McpClient.make({
    name: "t3-slp",
    version: "1",
    timeout: "5 seconds",
    discoveryLimits: { maxPages: 4, maxItems: 100 },
  }).pipe(
    Effect.provideService(McpClient.Transport, {
      ...transport,
      request: Effect.fn("SlpToolTransport.request")(function* (message, tool) {
        if (message.method !== "tools/call") return yield* transport.request(message, tool);
        const accept = yield* CurrentSend;
        if (accept === undefined || typeof message.id !== "number") return yield* denied();
        const id = message.id;
        const refused = yield* Deferred.make<never, McpClientError.McpClientError>();
        pending.set(id, { accept, refused });
        return yield* transport.request(message, tool).pipe(
          Effect.raceFirst(Deferred.await(refused)),
          Effect.tap(() => Effect.sync(() => forwarded.delete(id))),
          Effect.ensuring(Effect.sync(() => pending.delete(id))),
        );
      }),
    }),
  );
  return {
    list: client.listTools,
    call: (tool: McpSchema.Tool, args: Readonly<Record<string, Schema.Json>>, accept: Accept) =>
      client
        .callTool({ tool, arguments: args }, { timeout: "8 seconds" })
        .pipe(Effect.provideService(CurrentSend, accept)),
  };
});
