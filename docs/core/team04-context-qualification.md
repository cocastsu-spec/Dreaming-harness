# Team 04 qualification checkpoint

Scope: explicit-input offline developer preview. Runtime acceptance remains
open. This is not a provider, filesystem authority, upload, or editor feature.

## Before / after checklist

| Behavior | Before: a825a537 | After: this candidate | Evidence boundary |
|---|---|---|---|
| Start the offline context workflow from a process | No `context_preview` example | Bounded JSON in, actual packer runs, JSON out | Local developer entry point, not the owner-facing app |
| Data admitted by exact path scope | Covered by Rust module tests | Exercise permit, no path/body on rejection and no file I/O through the process | Caller-provided grants; not real host identity, symlink or provider confinement |
| Reject stale revision / changed permission set | Module returned no pack on mismatch | Same-epoch narrowed grant, regrant and stale revision reject end-to-end | No queued provider payload tested |
| Same snapshot revision serves consistent content | Mutable published snapshot could be replaced under the same revision | Builder consumes into read-only snapshot | Caller still must bind identity to verified bytes and not issue conflicting revisions |
| Strict JSON object input | Initial preview accepted a positional array through Serde struct decoding | Object shape is enforced at the request, grant and source boundaries before the strict typed decode | Positional-array regression; duplicate/unknown fields still refused |
| UTF-8 budget and aggregate omissions | In-memory fixture | Execute with a tight byte cap, verify no partial excerpt | Charges path/body bytes only, not JSON/provider tokens; ranked hit cap still applies first |
| Index rename, expiry, revoke, latest spec | Unit tests on index, grant, memory and handoff | Keep existing tests | CLI previews retrieval only; no current persistence, provider handoff or native compaction wiring |
| Local time vs provider metrics | Separate Rust evidence types | Preview publishes pack-only local duration and unknown provider usage | No throughput, P20, transport or inference claim |
| Preserved existing application behavior | Desktop scripted edit smoke | Run the unchanged check separately | Existing scripted regression, not evidence that Team 04 is integrated |

Known open quality items: lexical declaration/import hints can confuse
multiline comments and raw identifier syntax. A top-ranked over-budget result
can hide a smaller lower-ranked result once the hit cap is reached. The held-out
evaluation, released recipient/turn witness, and atomic authority validation at
actual provider send are still required. Retained memory tombstones do not survive a newly created
ledger, and an older copied handoff can still render an outdated spec unless the
host validates the live requirement head. No product schema, Tauri or browser
route was changed. UI/video: not applicable to this example; no user-visible
application UI added. Windows, real provider, native use of Team 04 and P20:
**NOT_RUN**.

## Source and license

Design ideas only, no code copied and no dependency added. The base repository's
MIT license applies to the patch. Full links for rust-analyzer and Codex are in
[Context v1](team04-context-v1.md). Also reviewed [rustix scoped descriptor design](
https://github.com/bytecodealliance/rustix/blob/2d70724a038a44ecce58610e2b0fab47faa438d0/src/fs/openat2.rs#L6-L24)
and [license](
https://github.com/bytecodealliance/rustix/blob/2d70724a038a44ecce58610e2b0fab47faa438d0/Cargo.toml#L10)
(Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) as a host-integration
reference, not an implemented dependency. The pinned base's existing SLP
tracked-file reader is a reference only; the preview never invokes it.

## Reproduce

Use Linux x86_64 and Rust 1.100.1, on the exact SHA recorded in the handoff
manifest. No provider credentials, network requests from the preview, or
public listener are needed. Dependencies must already be in the local Cargo cache
to run with `--offline`.

```sh
cargo build --offline --locked -p dreaming-server --example context_preview
python3 crates/server/tests/context_preview_contract.py target/debug/examples/context_preview
cargo test --offline --locked -p dreaming-server --features desktop --lib
cargo test --offline --locked -p dreaming-server --features desktop --test controlled_edit
```

For the actual process input and output, see `preview-input.json` and
`preview-output.json` in the handoff package. The independent process test also
runs from a disposable working directory with a same-name decoy file. Local timings cover pack generation only (not indexing, serialization or process
startup), and are illustrative observations, not a latency target result.
