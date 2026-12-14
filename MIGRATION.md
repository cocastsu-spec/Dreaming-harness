# Dreaming source history and migration boundaries

Dreaming now builds from the [root Rust workspace](Cargo.toml). The
[Windows desktop client](desktop/Cargo.toml) has its own lockfile and uses the
same server and Rust/WASM UI. The former application, its package workspace
and its release tooling are not part of this build. See [first run](README.md).

## Source checkpoints

The Rust implementation grew alongside the earlier code. The final mixed
source checkpoint before the split was
[`1bd8ebf2`](https://github.com/cocastsu-spec/Dreaming-harness/tree/1bd8ebf28cd1524b561ce0d18eef97c9ead8f93a).
That historical checkout contains the older application and its migration
tools. Do not run its old inventory comparison against this reorganized tree:
it required every path outside the former Rust subtree to be unchanged.

The compatibility baseline was `ec6317f6c4c02d7ec77585dac1cae1b098fcc62a`,
tree `8cf26ac87da349740fdb7a3686003521af948482`. Its historical inventory
counted 33,804 entries, 52 non-reference manifests and 60 executable entries.
The file-map SHA-256 was
`279d2b6afe394795f39d7b5d99e92b7aba2f3fc7c5ca1c210b17be4895ae78db`.
These counts describe the old tree, not migrated features or current files.

## What changed

- The [local host](crates/server/README.md) authorizes planning and Stop.
  [SLP](crates/slp/README.md), persistence, Supervisor and provider contracts
  do not by themselves admit native execution.
- The [browser UI](ui/README.md) and optional [desktop client](desktop/README.md)
  share the same server. No separate application or package manager is needed
  to implement a domain transition.
- Older remote and mobile clients, platform-specific modules, terminal and
  source-control integrations are not supplied by this checkout. No remote
  ingress, port forwarding, provider parity or Windows runtime acceptance is
  implied by the split.

## Data and rollback

Use a **dedicated private data directory** outside the project. Never point
the service at a live T3 database. The [offline archive](crates/store/ARCHIVE.md)
reads separately exported snapshots; it is not an automatic import, a sync
service or a live database. To return to a prior installation, stop your
Dreaming host, keep its data separate and use that installation with its own
original data. Verify backups and restore procedures before any cutover.

## Windows continuity obligations

The six baseline repairs after `5999a4d724a0a23c09d45e5602bddd017937347e`
are compatibility requirements, not passes for the new application:

- `8704ffaa`: preserve native run/thread IDs including literal `%3A` through
  launch, transport and memory provenance. Do not normalize them as SLP IDs.
- `acdd62e3`: keep the owning SLP thread, scope draft Supervisor operations and
  retain approval receipts. Ordinary chat is not a grant to another thread.
- `8a8c115b`: a transient read must not drop the scoped Stop target. Late
  approvals cannot revive terminal work; Lead openings need usable summaries.
- `13a06c1e`: link criteria to repository commands before graph lock.
- `f6849f13`: let only authorized native callers use criterion and staging tools.
- `ec6317f6`: preserve exact argv rendering on Windows for pinned review and
  staging, including spaces, Unicode and quoting. Linux fixtures cannot close it.

Historical R1 task review counts remain 2, 6, 4, 1, 0, 2, 4, 0. Historical
integration repairs stand at 0/2. The inherited owner Windows report was two
passed, two failed, nine blocked and two not run. New isolated Rust reviews
cannot replace those historical receipts.

## Historical Rust Anything evidence

The [optional configuration example](tools/rust-anything.mcp.example.json)
is not loaded automatically. The following results were recorded before the
split; this tool is not required to build or run Dreaming.
Verified upstream `erkamyaman/rust-anything` v5.3.1 tag
`78a9f97d326b5f6b2ce44575b8d1cf51b8acb5db`, GNU x86-64 archive SHA-256
`65ac50b4a4b54017cf87c229e91946745cf5f8a5fedd94775e8b6b249ac3b8cc`.
Do not silently replace the executable with an unverified build.

- Stdio initialize, tools/list and `analyze` with root `.`, lang `ts`,
  `whole_app: true`, include `["**"]`, detail `complete` on the pinned baseline:
  47 packages, 4,029 source, 1,259 UI and 2,468 test files; 727 units (389
  ready, 309 caution, 7 blocked and 22 keep). Marketing
  `apps/marketing/src/layouts/Layout.astro` failed parsing. This is not all Git
  content and does not mean that 389 units have been migrated.
- Detached lab only: `rules`, then `bridge` N-API scaffold for
  `packages/shared/src/proposedPlanText.ts`, `record` (300 generated per
  function plus explicit boundary inputs and tool traps), `build`, `diff`,
  `bench`, `gate`. The build needs an absolute crate path on this version.
  Both original exports covered, zero kept. The 688 unchanged recordings
  matched exactly, no drops, 50/50 original lines reached. Gate also matched
  29 fresh and 100 perturbed inputs, seed 259270137. No overrides or transition
  to production. Original, tool output and generated bindings are isolated.
- Timed bridge-to-baseline speedup was **0.751×** for this unit. The call
  boundary costs more than the work. Do not ship the N-API bridge; keep the
  checked algorithm on the Rust side of an already native caller. This is not
  frontend, model or whole-app performance evidence.

- The actual optimized Linux host at `afefb1d7` was also exercised with
  `app_record` and `app_replay`: five explicit public-resource or anonymous
  denial cases plus 21 generated cases, 26/26 matched against the same build.
  No normalization or noise was reported. This checks repeatability of the
  Rust HTTP host, **not** parity against the legacy T3 server or a model.

Keep the detailed machine-readable invocation, review and acceptance receipts
in the versioned checkpoint. A green unit gate cannot authorize release or
a claim of complete functional parity.
