import { once } from "node:events";
import { createServer, type IncomingMessage } from "node:http";
import type { EffectReadback } from "../evidence/EvidenceOracle.ts";
import { isEvidenceId } from "../evidence/EvidenceScalars.ts";

const MAX_BODY_BYTES = 1_024;

export function makeEvidenceTargetFixture({
  duplicateBusinessKey,
}: { readonly duplicateBusinessKey?: string } = {}) {
  const requests = new Map<string, number>();
  const effects = new Map<string, number>();

  return {
    submit(businessKey: string): "COMMITTED" | "REPLAY" {
      if (!isEvidenceId(businessKey)) throw new Error("Invalid fixture business key");
      requests.set(businessKey, (requests.get(businessKey) ?? 0) + 1);
      const committed = effects.get(businessKey) ?? 0;
      if (committed > 0 && businessKey !== duplicateBusinessKey) return "REPLAY";
      effects.set(businessKey, committed + 1);
      return "COMMITTED";
    },
    readback(): readonly EffectReadback[] {
      return [...requests].map(([businessKey, rawRequests]) => ({
        businessKey,
        rawRequests,
        committed: effects.get(businessKey) ?? 0,
      }));
    },
  };
}

async function readBusinessKey(request: IncomingMessage): Promise<string> {
  request.setEncoding("utf8");
  let body = "";
  for await (const chunk of request as AsyncIterable<string>) {
    body += chunk;
    if (Buffer.byteLength(body) > MAX_BODY_BYTES) throw new Error("Fixture body too large");
  }
  const decoded: unknown = JSON.parse(body);
  if (
    typeof decoded === "object" &&
    decoded !== null &&
    "businessKey" in decoded &&
    isEvidenceId(decoded.businessKey)
  ) {
    return decoded.businessKey;
  }
  throw new Error("Invalid fixture request");
}

export async function startEvidenceTargetFixture(
  target: ReturnType<typeof makeEvidenceTargetFixture>,
  { loseFirstAck = false } = {},
) {
  const server = createServer((request, response) => {
    if (request.method !== "POST" || request.url !== "/effect") {
      response.writeHead(404).end();
      return;
    }
    void readBusinessKey(request)
      .then((businessKey) => {
        const status = target.submit(businessKey);
        if (loseFirstAck) {
          loseFirstAck = false;
          response.destroy();
          return;
        }
        response
          .writeHead(200, { "content-type": "application/json" })
          .end(JSON.stringify({ status }));
      })
      .catch(() => response.writeHead(400).end());
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (address === null || typeof address === "string")
    throw new Error("Expected a loopback TCP address");

  return {
    url: `http://127.0.0.1:${address.port}/effect`,
    close: () =>
      new Promise<void>((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
      }),
  };
}
