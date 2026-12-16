# Owner-private synthetic preview build cache v1

This standalone library caches only the existing, independently pinned,
dependency-free demonstration page's three immutable assets: `/`,
`/app.js`, and `/app.css`. It is not connected to a production host,
renderer, model, network, shell, or package service. The cache accepts no
child-provided file names or paths and never runs a command. It does not
cache executables, worktrees, test results, provider replies, terminal
output, diagnostics, user data, or arbitrary HTML/JavaScript sources. The
three assets are the known benign synthetic fixture.

## Contract and scope

1. The host owns the grant and creates `OwnerCache` in a canonical,
   local, owner-only directory (Linux, no symbolic links, no shared writer).
   It calls `revoke` on loss of the grant and rechecks live authority before
   releasing any already-returned bytes. The current grant is not inferred
   from a key, path, CLI, child data, or a manifest. A cache instance is
   ephemeral; it cannot be reopened/re-authorized, and a plan from another
   cache instance has no authority.
2. Preparing the closed, non-wire `FixtureRecipe` requires host-verified
   immutable input snapshots; SHA-256 stamps for exact source bytes and
   named paths, recipe/arguments, approved producer bytes, toolchain
   dependency closure, platform/target, sanitized environment, and three
   independent expected output digests. The fixed routes and field tags are
   length-framed and domain-separated. A change in any one of them forks the
   key. An untrusted or unknown build, or missing non-hermetic compiler,
   linker, sysroot, environment, or other recipe inputs, must bypass both
   lookup and write. `--offline` alone is not isolation. No compiler or its
   generated executable is stored here.
3. Publish only a complete three-asset group whose bytes match those pins.
   Store stages it under the new private cache directory on the same
   filesystem. Create-exclusive files are synced and made read-only; the
   directory is synced and committed with `renameat2(RENAME_NOREPLACE)`,
   then the parent is synced. A same-key collision, partial stage, corrupt
   record, or expired entry is never overwritten. If the filesystem cannot
   perform the atomic operation, this lane is unavailable; there is no
   unsafe fallback. The cache records a key in its in-memory registry only
   after publication.
4. Verify live scope and the memory registry before opening any cache
   file. Check the manifest against independently pinned identity and sizes;
   read only fixed relative names using descriptor-relative no-follow
   opens. Recheck ownership, mode, type, length and SHA-256 on the same
   handles, and return the verified byte vectors, not paths. Corruption
   and timeout never become a hit. The implementation does not defend
   against an actor with equivalent host OS write authority; the trusted
   host must keep untrusted processes out of this private directory.
5. Hard bounds: 3 named assets, 2 MiB each, 4 MiB total payload per entry,
   4 KiB manifest, 16 entries/64 MiB total at most per cache instance, and
   monotonic TTL at most ten minutes. A cooperative two-second per-operation
   budget is checked at disk/body boundaries; it cannot preempt a kernel
   stall. The owner may set lower bounds. Expired entries deny reuse and
   continue counting against capacity; no automatic eviction of user files.
   A full cache safely skips publication. A process crash may leave private
   staging/files; the next instance starts with a fresh root and never
   trusts or reopens those files.

The independent RED→GREEN oracle should use a new build/output location for
each phase. It can test this cache separately with the exact approved
synthetic launch and label cold/verified-warm, recording the real output
hashes. Reaching a verified warm lookup never means browser, tests, native
PTY, production host, Windows, provider, or latency proved current. Run all
such gates fresh and keep their receipts independent.

## Reproduce

From an approved checkout with Rust/Cargo 1.100.1 and the locked crates
already available, no download or install is needed:

```sh
cargo fmt --check --manifest-path crates/preview-cache/Cargo.toml
cargo test --locked --offline --manifest-path crates/preview-cache/Cargo.toml
```

The Linux tests cover cold/warm results, every recipe key axis, paired
independent pins, same-size altered data, self-consistent tampering,
symlink/hardlink/missing/invalid entries, TTL/revoke/foreign handles, bytes
and entry budgets, no hit for a partial stage, concurrent first-writer
preservation, and refusal of unsafe parents. No remote contact or build of
untrusted code is needed.

## Provenance

Implementation is original MIT source. These mechanisms were studied, not
copied or linked:

- [Cargo 0.101.0 fingerprint implementation, 3acc79c0](https://github.com/rust-lang/cargo/blob/3acc79c0c841844675bc53a605922dbfc441e750/src/compiler/fingerprint/mod.rs)
  (MIT OR Apache-2.0) tracks compiler, profile, flags, target, dependency
  fingerprints and usually dep-info/output mtimes. The optional checksum
  mode is experimental. Compiler freshness is not proof of a hermetic
  worktree, permission or test result.
- [sccache v0.10.0 Rust keys, e3d1ed56](https://github.com/mozilla/sccache/blob/e3d1ed560a28d114bd26299b0f717b372e7fc3d2/src/compiler/rust.rs#L1370)
  and [disk publication](https://github.com/mozilla/sccache/blob/e3d1ed560a28d114bd26299b0f717b372e7fc3d2/src/cache/disk.rs#L115)
  (Apache-2.0) use compiler/argument/dep-info/library/environment hashing
  and staged disk commits. Its [Rust caveats](https://github.com/mozilla/sccache/blob/e3d1ed560a28d114bd26299b0f717b372e7fc3d2/docs/Rust.md)
  include proc-macro filesystem inputs. This lane does not wrap Cargo,
  vendor sccache, or use any remote cache.

Exact direct dependencies, already used by the R2 browser-worker family:
`sha2 0.10.9`, `serde 1.0.230` (derive), `serde_json 1.0.157`,
`tempfile 3.27.0`, `libc 0.2.191` (Linux only), all MIT OR Apache-2.0.
The standalone lockfile pins their transitive inputs.
