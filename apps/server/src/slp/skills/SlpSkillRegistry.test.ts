// @effect-diagnostics nodeBuiltinImport:off - The fixture creates real links and deliberately mutates a protected copy.
import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import { SqlClient } from "effect/sql/SqlClient";
import * as NodeFs from "node:fs/promises";

import migration from "../../persistence/Migrations/131_SlpSkillRegistry.ts";
import { canonicalSkillManifest } from "./SkillPackage.ts";
import { makeSlpSkillRegistry } from "./SlpSkillRegistry.ts";

const scope = { projectId: "project:a", environmentId: "environment:local", principal: "author:a" };
const source = {
  ref: "fixture:version-one",
  commit: "17750e6c8ea7f6f1101e3f974d5fe36a58252a9c",
  license: "MIT",
};
const bundleName = "read-resource";
const instructions = `---\nname: ${bundleName}\ndescription: Read the pinned fixture resource.\n---\nRead [the resource](resources/message.txt).\n`;
const resource = "Byte readback independent of the instructions.\n";

const dependencies = NodeSqliteClient.layer({ filename: ":memory:" }).pipe(
  Layer.provideMerge(NodeServices.layer),
);

const fixture = (limits?: Parameters<typeof makeSlpSkillRegistry>[1]["limits"]) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const sql = yield* SqlClient;
    yield* migration;
    const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped({ prefix: "t3-skill-registry-" }));
    const importRoot = path.join(root, "imports");
    const storeRoot = path.join(root, "packages");
    const materializationRoot = path.join(root, "materialized");
    yield* fs.makeDirectory(importRoot);
    yield* fs.makeDirectory(storeRoot);
    yield* fs.makeDirectory(materializationRoot);
    const registry = makeSlpSkillRegistry(sql, {
      importRoot, storeRoot, materializationRoot, ...(limits === undefined ? {} : { limits }),
    });
    const makeBundle = (name: string, body = resource, reverse = false) =>
      Effect.gen(function* () {
        const directory = path.join(importRoot, name);
        yield* fs.makeDirectory(path.join(directory, "resources"), { recursive: true });
        const skill = fs.writeFileString(path.join(directory, "SKILL.md"), instructions);
        const relativeResource = fs.writeFileString(path.join(directory, "resources", "message.txt"), body);
        yield* Effect.all(reverse ? [relativeResource, skill] : [skill, relativeResource], { discard: true });
        return directory;
      });
    const admit = (directory: string) => registry.admit({ scope, source, directory });
    const count = () => sql<{ count: number }>`SELECT COUNT(*) AS count FROM slp_skill_packages`.pipe(
      Effect.map((rows) => rows[0]!.count),
    );
    return { fs, path, root, importRoot, storeRoot, materializationRoot, registry, makeBundle, admit, count };
  });

it.effect("pins all file bytes and materializes the exact private version", () =>
  Effect.gen(function* () {
    const f = yield* fixture();
    yield* f.makeBundle("first");
    yield* f.makeBundle("same", resource, true);
    yield* f.makeBundle("second", "Different resource with the same SKILL.md.\n");
    const first = yield* f.admit("first");
    const duplicate = yield* f.admit("same");
    const second = yield* f.admit("second");
    assert.equal(first.manifest.name, bundleName);
    assert.equal(duplicate.packageDigest, first.packageDigest);
    assert.equal(duplicate.storageRoot, first.storageRoot);
    assert.notEqual(second.packageDigest, first.packageDigest);
    assert.equal(yield* f.count(), 2);

    const pinned = yield* f.registry.materialize({ scope, packageDigest: first.packageDigest, destination: "session-one" });
    assert.equal(pinned.manifestDigest, first.manifestDigest);
    assert.equal(yield* f.fs.readFileString(f.path.join(pinned.root, "SKILL.md")), instructions);
    assert.equal(yield* f.fs.readFileString(f.path.join(pinned.root, "resources", "message.txt")), resource);
    yield* f.registry.materialize({ scope, packageDigest: second.packageDigest, destination: "session-one" }).pipe(Effect.flip);
    assert.equal(yield* f.fs.readFileString(f.path.join(pinned.root, "resources", "message.txt")), resource);
  }).pipe(Effect.provide(dependencies)),
);

it.effect("denies other scopes, reuses one concurrent publish, and rejects tampered storage", () =>
  Effect.gen(function* () {
    const f = yield* fixture();
    yield* f.makeBundle("one");
    yield* f.makeBundle("two");
    const [first, second] = yield* Effect.all([f.admit("one"), f.admit("two")], { concurrency: 2 });
    assert.equal(first.packageDigest, second.packageDigest);
    assert.equal(yield* f.count(), 1);
    const requested = { scope, packageDigest: first.packageDigest, destination: "protected" };
    for (const foreign of [{ ...scope, projectId: "project:b" }, { ...scope, principal: "author:b" },
      { ...scope, environmentId: "environment:other" }]) {
      yield* f.registry.materialize({ ...requested, scope: foreign }).pipe(Effect.flip);
    }
    const stored = f.path.join(first.storageRoot, "resources", "message.txt");
    yield* Effect.promise(() => NodeFs.chmod(stored, 0o600));
    yield* f.fs.writeFileString(stored, "Tampered with the instruction file unchanged.\n");
    yield* f.registry.materialize(requested).pipe(Effect.flip);
    assert.equal(yield* f.fs.exists(f.path.join(f.materializationRoot, requested.destination)), false);
  }).pipe(Effect.provide(dependencies)),
);

it.effect("blocks escaped imports, links, malformed packages and exhausted inputs before publish", () =>
  Effect.gen(function* () {
    const f = yield* fixture({ maxEntries: 4, maxBytes: 512, maxDepth: 3 });
    const outside = f.path.join(f.root, "outside");
    yield* f.fs.makeDirectory(outside);
    const sentinel = f.path.join(outside, "sentinel.txt");
    yield* f.fs.writeFileString(sentinel, "unchanged");
    yield* f.admit("../outside").pipe(Effect.flip);
    const linked = yield* f.makeBundle("linked");
    yield* Effect.promise(() => NodeFs.symlink(outside, f.path.join(linked, "escaped"), "junction"));
    yield* f.admit("linked").pipe(Effect.flip);
    const hardLinked = yield* f.makeBundle("hard-linked");
    yield* Effect.promise(() => NodeFs.link(sentinel, f.path.join(hardLinked, "external.txt")));
    yield* f.admit("hard-linked").pipe(Effect.flip);
    const malformed = yield* f.makeBundle("malformed");
    yield* f.fs.writeFileString(f.path.join(malformed, "SKILL.md"), "Missing native skill metadata.\n");
    yield* f.admit("malformed").pipe(Effect.flip);
    const missingResource = yield* f.makeBundle("missing-resource");
    yield* f.fs.remove(f.path.join(missingResource, "resources", "message.txt"));
    yield* f.admit("missing-resource").pipe(Effect.flip);
    yield* f.makeBundle("large", "x".repeat(513));
    yield* f.admit("large").pipe(Effect.flip);
    assert.equal(yield* f.count(), 0);
    assert.equal(yield* f.fs.readFileString(sentinel), "unchanged");
    assert.deepEqual(yield* f.fs.readDirectory(f.materializationRoot), []);
  }).pipe(Effect.provide(dependencies)),
);

it("rejects Windows aliases and commits native execution mode to bundle identity", () => {
  const entry = { path: "script.sh", kind: "file" as const, mode: 0o644, bytes: 1, sha256: "a".repeat(64) };
  assert.throws(() => canonicalSkillManifest(bundleName, [entry, { ...entry, path: "SCRIPT.sh" }]));
  assert.throws(() => canonicalSkillManifest(bundleName, [{ ...entry, path: "aux.txt" }]));
  assert.throws(() => canonicalSkillManifest(bundleName, [{ ...entry, path: "script.sh:foreign" }]));
  assert.throws(() => canonicalSkillManifest(bundleName, [{ ...entry, path: "../script.sh" }]));
  assert.notEqual(canonicalSkillManifest(bundleName, [entry]).packageDigest,
    canonicalSkillManifest(bundleName, [{ ...entry, mode: 0o755 }]).packageDigest);
});
