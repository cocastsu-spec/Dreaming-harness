// @effect-diagnostics nodeBuiltinImport:off - Keep publication atomic with same-volume rename and private path checks.
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";
import { mkdir, mkdtemp, rename, rm } from "node:fs/promises";
import * as Path from "node:path";

import {
  defaultSkillLimits,
  readSkillPackage,
  requireSkillDirectory,
  skillDigest,
  skillPathSegment,
  writeSkillPackage,
  type ReadSkillPackage,
  type SkillLimits,
} from "./SkillPackage.ts";

export interface SkillScope {
  readonly projectId: string;
  readonly environmentId: string;
  readonly principal: string;
}

export interface SkillSource {
  readonly ref: string;
  readonly commit: string;
  readonly license: string;
}

interface RegistryOptions {
  readonly importRoot: string;
  readonly storeRoot: string;
  readonly materializationRoot: string;
  readonly limits?: SkillLimits;
}

interface PackageRow {
  readonly manifestJson: string;
  readonly manifestDigest: string;
  readonly sourceRef: string;
  readonly sourceCommit: string;
  readonly licenseRef: string;
}

export class SkillRegistryError extends Schema.TaggedError<SkillRegistryError>()("SkillRegistryError", {
  message: Schema.String,
}) {}

const sha256Pattern = /^sha256:[0-9a-f]{64}$/u;
const isKey = (value: string) => value.length > 0 && value.length <= 256 && value.trim() === value;
const scopeKey = (scope: SkillScope) => {
  const parts = [scope.projectId, scope.environmentId, scope.principal];
  if (!parts.every(isKey)) throw new Error("Invalid skill scope.");
  return skillDigest(JSON.stringify(parts));
};
const optionalMissing = (error: unknown) => error instanceof Error && "code" in error && error.code === "ENOENT";
const describe = (error: unknown) => error instanceof Error ? error.message : String(error);
const checked = <A>(work: () => Promise<A>) => Effect.tryPromise({
  try: work,
  catch: (cause) => new SkillRegistryError({ message: describe(cause) }),
});

function inside(root: string, target: string) {
  const relative = Path.relative(root, target);
  return relative === "" || (!Path.isAbsolute(relative) && relative.split(Path.sep)[0] !== "..");
}

/** The owner passes pre-created, independent roots and an authenticated scope. */
export function makeSlpSkillRegistry(sql: SqlClient, options: RegistryOptions) {
  const limits = options.limits ?? defaultSkillLimits;
  const roots = async () => {
    const resolved = await Promise.all([
      requireSkillDirectory(options.importRoot),
      requireSkillDirectory(options.storeRoot),
      requireSkillDirectory(options.materializationRoot),
    ]);
    if (resolved.some((root, index) => resolved.some((other, otherIndex) =>
      index !== otherIndex && inside(root, other)))) {
      throw new Error("Skill registry roots must be independent directories.");
    }
    if (limits.maxEntries > defaultSkillLimits.maxEntries || limits.maxBytes > defaultSkillLimits.maxBytes ||
        limits.maxDepth > defaultSkillLimits.maxDepth) throw new Error("Skill policy exceeds the server limit.");
    return { imports: resolved[0]!, store: resolved[1]!, materialized: resolved[2]! };
  };

  const find = Effect.fn("SlpSkillRegistry.find")(function* (key: string, digest: string) {
    const [row] = yield* sql<PackageRow>`SELECT
      manifest_json AS manifestJson, manifest_digest AS manifestDigest,
      source_ref AS sourceRef, source_commit AS sourceCommit, license_ref AS licenseRef
      FROM slp_skill_packages WHERE scope_key = ${key} AND package_digest = ${digest}`;
    return row;
  });

  const matches = (pkg: ReadSkillPackage, manifest: PackageRow, digest: string) =>
    pkg.json === manifest.manifestJson && pkg.manifestDigest === manifest.manifestDigest && pkg.packageDigest === digest;

  const publish = async (pkg: ReadSkillPackage, store: string, key: string) => {
    const parent = Path.join(store, key);
    // Both roots are controlled by the server. Concurrent imports may create the scope directory.
    await mkdir(parent, { mode: 0o700, recursive: true });
    await requireSkillDirectory(parent);
    const destination = Path.join(parent, pkg.packageDigest.slice("sha256:".length));
    const verifyPublished = async () => {
      const existing = await readSkillPackage(destination, limits);
      if (existing.json !== pkg.json) throw new Error("Stored skill package does not match its digest.");
    };
    try {
      await verifyPublished();
      return destination;
    } catch (cause) {
      if (!optionalMissing(cause)) throw cause;
    }

    const staging = await mkdtemp(Path.join(parent, ".import-"));
    try {
      await writeSkillPackage(staging, pkg, limits);
      try {
        await rename(staging, destination);
      } catch (cause) {
        // Another import can publish the same content first. Its package must verify independently.
        try {
          await verifyPublished();
        } catch {
          throw cause;
        }
      }
      await verifyPublished();
      return destination;
    } finally {
      await rm(staging, { recursive: true, force: true });
    }
  };

  const admit = Effect.fn("SlpSkillRegistry.admit")(function* (input: {
    readonly scope: SkillScope;
    readonly source: SkillSource;
    readonly directory: string;
  }) {
    const [key, pkg, store] = yield* checked(async () => {
      const key = scopeKey(input.scope);
      if (!isKey(input.source.ref) || !isKey(input.source.license) ||
          !/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/u.test(input.source.commit)) {
        throw new Error("A pinned skill source and license are required.");
      }
      const { imports, store } = await roots();
      const root = Path.join(imports, skillPathSegment(input.directory));
      return [key, await readSkillPackage(root, limits), store] as const;
    });
    const storageRoot = yield* checked(() => publish(pkg, store, key));
    const { projectId, environmentId, principal } = input.scope;
    const { ref, commit, license } = input.source;
    const createdAt = yield* Clock.currentTimeMillis;
    const row = yield* sql.withTransaction(Effect.gen(function* () {
      yield* sql`INSERT INTO slp_skill_packages (
        scope_key, project_id, environment_id, principal, package_digest, manifest_digest,
        manifest_json, source_ref, source_commit, license_ref, created_at
      ) VALUES (${key}, ${projectId}, ${environmentId}, ${principal}, ${pkg.packageDigest},
        ${pkg.manifestDigest}, ${pkg.json}, ${ref}, ${commit}, ${license}, ${createdAt})
      ON CONFLICT (scope_key, package_digest) DO NOTHING`;
      return yield* find(key, pkg.packageDigest);
    }));
    if (row === undefined || !matches(pkg, row, pkg.packageDigest) || row.sourceRef !== ref ||
        row.sourceCommit !== commit || row.licenseRef !== license) {
      return yield* new SkillRegistryError({ message: "A different package or source pin already owns this digest." });
    }
    return { manifest: pkg.manifest, manifestDigest: pkg.manifestDigest, packageDigest: pkg.packageDigest, storageRoot };
  });

  const materialize = Effect.fn("SlpSkillRegistry.materialize")(function* (input: {
    readonly scope: SkillScope;
    readonly packageDigest: string;
    readonly destination: string;
  }) {
    const key = yield* Effect.try({ try: () => scopeKey(input.scope),
      catch: (cause) => new SkillRegistryError({ message: describe(cause) }) });
    const row = yield* find(key, input.packageDigest);
    if (row === undefined || !sha256Pattern.test(input.packageDigest)) {
      return yield* new SkillRegistryError({ message: "The pinned skill package is unavailable in this scope." });
    }
    return yield* checked(async () => {
      const { store, materialized } = await roots();
      const source = Path.join(store, key, input.packageDigest.slice("sha256:".length));
      const pkg = await readSkillPackage(source, limits);
      if (!matches(pkg, row, input.packageDigest)) throw new Error("Stored skill package failed its digest readback.");
      const container = Path.join(materialized, skillPathSegment(input.destination));
      // mkdir is the exclusive claim. Never remove a directory this materialization did not create.
      await mkdir(container, { mode: 0o700 });
      try {
        const root = Path.join(container, pkg.manifest.name);
        await mkdir(root, { mode: 0o700 });
        await writeSkillPackage(root, pkg, limits);
        return { root, packageDigest: pkg.packageDigest, manifestDigest: pkg.manifestDigest };
      } catch (cause) {
        await rm(container, { recursive: true, force: true });
        throw cause;
      }
    });
  });

  return { admit, materialize };
}
