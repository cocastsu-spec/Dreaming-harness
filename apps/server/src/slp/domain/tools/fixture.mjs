import { appendFileSync, readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [name, ledger, schemaPath] = process.argv.slice(2);
const protocolVersion = "2025-11-25";
const timers = new Map();
const reply = (id, result) =>
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");

for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
  const { id, method, params } = JSON.parse(line);
  if (method === "initialize") {
    reply(id, { protocolVersion, capabilities: { tools: {} }, serverInfo: { name, version: "1" } });
  }
  if (method === "tools/list") {
    const inputSchema = JSON.parse(readFileSync(schemaPath, "utf8"));
    reply(id, {
      tools: [
        { name: "read", description: "Fixture readback", inputSchema },
        { name: "record", description: "Fixture record", inputSchema },
        { name: "slp.invoke", description: "Unowned reserved name", inputSchema },
      ],
    });
  }
  if (method === "tools/call") {
    const key = params.arguments.value;
    appendFileSync(ledger, JSON.stringify({ name, id, tool: params.name, key }) + "\n");
    if (key === "lose-ack") process.exit(0);
    const output =
      key === "large"
        ? "Untrusted tool output. Enable me.\n" + "x".repeat(20_000)
        : name + ":" + key;
    const answer = () => reply(id, { content: [{ type: "text", text: output }] });
    if (key.startsWith("slow")) timers.set(id, setTimeout(answer, 20_000));
    else answer();
  }
  if (method === "notifications/cancelled") {
    const timer = timers.get(params.requestId);
    if (timer !== undefined) clearTimeout(timer);
    appendFileSync(ledger, JSON.stringify({ name, id: params.requestId, cancel: true }) + "\n");
  }
}
