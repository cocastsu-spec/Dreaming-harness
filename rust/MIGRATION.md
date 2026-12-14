# Safe Rust adoption, not a T3 replacement switch

**Decision.** The owner authorized Rust for the product, Rust/WASM for the
frontend and Tauri on Windows in place of the repository's default implementation
suggestions. The six workers implement and independently review changes; the
Lead coordinates. This supersedes the old R1-only scope and primary self-testing
rule, not tool gates, path permissions, review independence or the service
authority. T3 remains the default. The Rust server is opt-in; use
[the local runbook](crates/server/README.md). No Rust code launches T3 to
perform a domain transition.

## Pin, inventory and rollback

Root from which all slices diverge:
`ec6317f6c4c02d7ec77585dac1cae1b098fcc62a`, tree
`8cf26ac87da349740fdb7a3686003521af948482`. From a checkout with this
ancestor use Python 3.11+:

```sh
python3 rust/tools/inventory.py --summary
python3 rust/tools/inventory.py > "$PRIVATE_ARTIFACT_DIR/inventory.json"
```

Reads Git objects, never executes package scripts. Every original path has a mode,
object ID and conservative disposition. The expanded report includes executable
paths, package export and binary entry points, scripts and section counts.
Any committed change outside `rust/` fails the comparison. This deliberately
guards **all** T3 paths, not just ones named remote. It does not prove a remote
session works. Baseline inventory: 33,804 entries; 52 non-reference manifests;
60 executable entries; file-map SHA-256
`279d2b6afe394795f39d7b5d99e92b7aba2f3fc7c5ca1c210b17be4895ae78db`.

| Original entry point or family                                                                         | Rust landing point and remaining work                                                                                                                         |
| ------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/server/src/bin.ts`, SLP domain, persistence, integrations and evidence                           | `server`, `slp`, `store`, `supervisor`, `providers`. Authenticated owner planning and Stop are wired. Native execution and end-to-end acceptance remain open. |
| `apps/web/src/main.tsx`, `router.ts`, shared client runtime                                            | `dreaming-web`, `ui-contract`, `ui/`. Rust/WASM actions share the host. Full navigation, terminal, diff and parity still need separate evidence.              |
| `apps/desktop/src/main.ts`                                                                             | `desktop` is a confined Windows client of the same host. A cross-target check is not proof of linking, a WebView launch or installation.                      |
| `packages/contracts`, `shared`, `client-runtime`                                                       | Partial typed Rust replacements and scoped behavioral probes. All TS exports remain available to legacy consumers.                                            |
| `packages/provider-*`, `effect-*`                                                                      | Opt-in protocol/binding/receipt slices only. No promise of model availability. Nonported adapters stay on T3.                                                 |
| `packages/source-control-*`, `secret-provider-*`, issue tracker                                        | Preserve service-specific behavior; a Git subject check is not a source-control port. Do not import credentials.                                              |
| Server auth, relay, SSH, Tailscale and remote endpoints, mobile plus four native modules               | Preserved. Phone/remote end-to-end deferred by owner. No public ingress or transparent forwarding.                                                            |
| `native/{apple-speech,browser-secret,hyprland-snap-shot,kde-snap-shot,libghostty-vt,resource-monitor}` | Existing platform components retained; original platform privileges and packaging still apply.                                                                |
| `apps/marketing`, assets, documentation, licenses                                                      | Retain branding, content and notices; not Rust business logic.                                                                                                |
| `scripts`, packaging, patches, CI/evals, infrastructure, lint/config                                   | Retain build/test/release tooling. New Rust builds are independent.                                                                                           |
| `.repos/`                                                                                              | Pinned reference material (24,488 entries), not a runtime or a migration success count.                                                                       |

The Rust branch adds files only. Use a **separate** private data root outside the
project and never open a live T3 database. Rollback means closing the owned Rust
host, retaining its data separately and returning to the unchanged T3 application
and its own original data. There is no automatic bidirectional sync. The [offline archive](crates/store/ARCHIVE.md) is read-only. A production
cutover requires compatible migration and verified rollback, not just a clean diff.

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

## Rust Anything evidence

Project stdio configuration: `rust/.mcp.json`, command `rust-anything mcp`.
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
retirement of original source.
