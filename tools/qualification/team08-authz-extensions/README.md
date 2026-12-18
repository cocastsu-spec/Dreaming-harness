# Team08 AUTHZ extension inventory qualifier

Status: **PASS_OFFLINE_ONLY**, a partial L3-076 slice. This crate is an isolated
qualification artifact, not connected to a Dreaming product entry point.
Baseline `00ad199233924fe147751d6c75cc66bce1311a8c`, tree
`6d363b9de7ea3cdd67f41ffd3116136955319caf`.

## What was added

An in-memory Rust projection for an authority-provided catalog snapshot.
It does not accept path strings or free-form labels. It exposes an opaque ID,
source class (built-in, user, project, explicit), and a display-only state.
Missing scope evidence is distinguished from a confirmed empty inventory.
Project, tab and generation must all match. A configured flag never overrides
Denied, Revoked or Unknown. Exact canonical duplicates collapse; conflicting
records fail closed. A hard entry limit applies before allocation of results.

A caller must establish snapshot authenticity, bind every item to that scope,
canonicalize underlying identities, invalidate the generation on authority
changes and use its own separate policy for dispatch. This crate does not
implement that producer; a matching context is not itself authentication.
No caller can use these results as a grant. There is no scan of directories,
symlink resolution, manifest parser, activation, installation or dispatch.
L3-077–099 are not implemented by this patch.

## Existing #54 venue versus this leaf

The baseline has a separate, bounded desktop Markdown-skill import
(`desktop/src/local/skill.rs`) and a scoped profile skill catalog
(`crates/dreaming-web/src/browser/skills.rs`). Neither is a generic Settings
Extensions catalog, executable package installer or general tool authority.
No product consumer, shared route, wire, Store or boot file was changed.
Settings Extensions controls, pointer/keyboard, product discovery including
manifest/symlink handling, actual activation, and native Linux/Windows are
**NOT_RUN** for this leaf. No UI is rendered; no preview or video is claimed.

## Test receipt

With the verified Rust/Cargo 1.100.1 binaries on Linux x86_64:

```sh
cd tools/qualification/team08-authz-extensions
RUSTFLAGS='-D warnings' cargo test --locked --offline
```

Actual: 7 passed, 0 failed (stdlib only). The tests exercised the following
expectations using only opaque numeric fixture IDs and no OS authority:

| Expected | Actual |
| --- | --- |
| No snapshot is unavailable, current empty snapshot lists no rows | Both distinguished |
| Wrong project, tab or generation exposes no rows | Three independent mismatches blocked |
| Denied, Revoked and Unknown cannot be shown as enabled | All three exact display states |
| New current revocation overrides unchanged configuration | Revoked |
| Canonical duplicates collapse without conflating source classes | One row per class/ID |
| Conflicting duplicate evidence blocks the report in either order | Blocked in both orders; config-only conflict also blocked |
| Oversized input rejected before deduplication | 256 duplicate rows allowed, 257 rejected |

## Provenance

Reference only: [Pi extensions documentation at
23b38e60d3506a7fefc2b31db65e680f4d7a8350, locations and trust
boundary](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/packages/coding-agent/docs/extensions.md#L1-L6)
and [discovery](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/packages/coding-agent/docs/extensions.md#L123-L155).
[Donor license](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/LICENSE):
MIT, Copyright (c) 2026 Earendil Inc. The location classifications informed
the test vocabulary; Pi executes discovered code, which this leaf refuses
to do. All Rust and tests are new; no donor implementation, notices requiring
redistribution, binary, asset, dependency or credential was imported.
