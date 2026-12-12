// @effect-diagnostics-next-line nodeBuiltinImport:off -- Pin the bundled worker and manifest bytes.
import { createHash } from "node:crypto";
import * as Schema from "effect/Schema";
import { selfInvocationArgs, type SelfInvocation } from "@t3tools/shared/nodeRuntime";
import { ChildProcess } from "effect/process";

import type { SlpToolRegistry, ToolPrincipal } from "../domain/tools/ToolRegistry.ts";
import { runPackagedWorker } from "./packagedWorker.ts";

const recordKey = /^[A-Za-z0-9._-]{1,80}$/;
const key = Schema.String.check(Schema.isPattern(recordKey));
const text = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(6_000));
const keyProperty = { type: "string", pattern: recordKey.source };
const readSchema = {
  type: "object",
  properties: { key: keyProperty },
  required: ["key"],
  additionalProperties: false,
};
const writeSchema = {
  type: "object",
  properties: { key: keyProperty, text: { type: "string", minLength: 1, maxLength: 6_000 } },
  required: ["key", "text"],
  additionalProperties: false,
};
const statusSchema = { type: "object", properties: {}, additionalProperties: false };

const bindRecordKey = (owner: ToolPrincipal, input: Readonly<Record<string, Schema.Json>>) => ({
  ...input,
  key: createHash("sha256")
    .update(JSON.stringify([owner.projectId, owner.missionId, owner.ownerId, input.key]))
    .digest("hex"),
});

const readStatus = {
  effect: "READ_ONLY",
  inputSchema: statusSchema,
  decoder: Schema.Record(Schema.String, Schema.Never),
} as const;

const policies = {
  storage: {
    read: readStatus,
    storage_status: { effect: "READ_ONLY", inputSchema: statusSchema, decoder: Schema.Struct({}) },
  },
  records: {
    read: readStatus,
    read_record: {
      effect: "READ_ONLY",
      inputSchema: readSchema,
      decoder: Schema.Struct({ key }),
      bindInput: bindRecordKey,
    },
    write_record: {
      effect: "IDEMPOTENT",
      inputSchema: writeSchema,
      decoder: Schema.Struct({ key, text }),
      bindInput: bindRecordKey,
    },
  },
} as const;

interface PackagedContribution {
  readonly id: string;
  readonly label: string;
  readonly owner: string;
  readonly hostApiRange: "1";
  readonly ownedNamespaces: readonly string[];
  readonly dependencies: readonly string[];
  readonly versions: readonly [number, ...number[]];
  readonly configSchema: { readonly kind: keyof typeof policies };
  readonly requiredCapabilities: readonly ["scoped-mcp"];
  readonly healthProbe: "mcp-initialize-and-list";
  readonly migrationPlan: "none" | "copy-records-v1-to-v2";
  readonly rollbackCompatibility: "none" | "refuse-after-write";
  readonly licenseRef: "LICENSE";
}

const common = {
  owner: "Dreaming SLP",
  hostApiRange: "1",
  requiredCapabilities: ["scoped-mcp"],
  healthProbe: "mcp-initialize-and-list",
  licenseRef: "LICENSE",
} as const;
export const packagedRelease: readonly PackagedContribution[] = [
  {
    ...common,
    id: "record-storage",
    label: "Record storage",
    ownedNamespaces: ["record-storage"],
    dependencies: [],
    versions: [1],
    configSchema: { kind: "storage" },
    migrationPlan: "none",
    rollbackCompatibility: "none",
  },
  {
    ...common,
    id: "records",
    label: "Records",
    ownedNamespaces: ["records"],
    dependencies: ["record-storage"],
    versions: [1, 2],
    configSchema: { kind: "records" },
    migrationPlan: "copy-records-v1-to-v2",
    rollbackCompatibility: "refuse-after-write",
  },
];

const reserved = /^(?:kernel|slp|t3)(?:[_.\/-]|$)/i;

export function validatePackagedRelease(manifests: readonly PackagedContribution[]) {
  const byId = new Map(manifests.map((entry) => [entry.id, entry]));
  if (byId.size !== manifests.length) return false;
  const namespaces = new Set<string>();
  for (const entry of manifests) {
    if (entry.hostApiRange !== "1" || !entry.ownedNamespaces.includes(entry.id)) return false;
    for (const name of entry.ownedNamespaces) {
      if (reserved.test(name) || namespaces.has(name) || !/^[a-z][a-z0-9-]{0,63}$/.test(name))
        return false;
      namespaces.add(name);
    }
    if (Object.keys(policies[entry.configSchema.kind]).some((name) => reserved.test(name)))
      return false;
  }
  const complete = new Set<string>();
  const visiting = new Set<string>();
  const visit = (id: string): boolean => {
    if (complete.has(id)) return true;
    const entry = byId.get(id);
    if (entry === undefined || visiting.has(id)) return false;
    visiting.add(id);
    if (!entry.dependencies.every(visit)) return false;
    visiting.delete(id);
    complete.add(id);
    return true;
  };
  return manifests.every((entry) => visit(entry.id));
}

const advertisedSchemas = (entry: PackagedContribution) =>
  Object.fromEntries(
    Object.entries(policies[entry.configSchema.kind]).map(([name, policy]) => [
      name,
      policy.inputSchema,
    ]),
  );

export const sourceDigest = (entry: PackagedContribution) =>
  "sha256:" + createHash("sha256")
    .update(JSON.stringify([entry, advertisedSchemas(entry), runPackagedWorker.toString()]))
    .digest("hex");

export const toolServer = (
  entry: PackagedContribution,
  version: number,
  invocation: SelfInvocation,
  dataPath: string,
): Parameters<SlpToolRegistry["Service"]["register"]>[0] => ({
  id: entry.id,
  version: String(version),
  sourceRef: "dreaming-release/" + entry.id,
  command: ChildProcess.make(
    invocation.command,
    selfInvocationArgs(invocation, ["__slp-contribution-worker", entry.id, String(version), dataPath]),
    { env: { ELECTRON_RUN_AS_NODE: "1", NODE_NO_WARNINGS: "1" }, extendEnv: false },
  ),
  policies: policies[entry.configSchema.kind],
});

export function runContributionWorkerCli(args: readonly string[]) {
  const [id, versionText, file] = args;
  const entry = packagedRelease.find((item) => item.id === id);
  const version = Number(versionText);
  if (entry === undefined || !entry.versions.includes(version) || file === undefined) {
    throw new Error("Unknown packaged contribution or version");
  }
  runPackagedWorker({ kind: entry.configSchema.kind, version, file, schemas: advertisedSchemas(entry) });
}
