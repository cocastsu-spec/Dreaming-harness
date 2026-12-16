# Team 04: offline context increment and integration contract

Base: `a003fcdbf58c947d23d0a6be2eb57707e6ab3b0b`, tree
`fc18e4dae6629b40d48d3c1c24fd1ee7cf97ac38`. This increment adds private
server modules with no new dependencies or public endpoints. It does not change
command handling, native prompts, SLP behavior, persisted schema, or UI.

## Implemented boundary

- Indexes text already admitted by the caller. Lexical declaration/import hints
  are not a compiler symbol graph or authority to read or edit a file.
- Packs bounded excerpts with relative path, 1-based inclusive lines and retrieval
  reason. Byte cap charges UTF-8 paths and bodies, not serialized framing or tokens.
  Omitted budget count refers only to hits considered, not a total corpus count.
- Refuses a changed snapshot revision or a different grant, even if a caller
  accidentally reuses an epoch. The model never gets to supply the grant.
- Requirement heads and memory evidence are separate typed structures; summaries
  are not authoritative requirement updates. Memory evidence is classified by
  the trusted caller, not by model role. No persistence/migration is introduced.
- Local timing/cache counters do not infer provider cache behavior or charge
  savings. Provider values absent from evidence are unknown, not zero.

## Integration contract proposal (not implemented)

Team 01 owns native route and recipient identity; Team 02 owns verified workspace
snapshots, canonical roots and grant epochs; Team 03 owns SLP session/turn
coordination. Before any runtime wiring, agree a versioned packet carrying
workspace, revision, grant epoch, recipient, turn and attributed source spans.
Host must validate the exact recipient and current grant before collecting
trusted bytes and serialize the final grant check with handoff. Deny symlinks
escaping workspace and verify filesystem identity at read time in the host
adapter. Do not reuse a provider session across grant scopes for enriched turns,
and do not imply that this confines reads by an underlying provider process.
Only expose authorized source spans to Team 05; report dropped excerpts in
aggregate. Team 07 should grade held-out changed-path manifests and recall at the
same final transmitted budget. Keep model edits distinct from a fixture proxy.

## Primary implementations consulted

No source copied, no dependency added. This code follows the repository's MIT
license. Design references: [rust-analyzer symbol index](
https://github.com/rust-lang/rust-analyzer/blob/1954aeb28d461e53475d553cc1a6dd46847be8f8/crates/ide-db/src/symbol_index.rs)
(MIT OR Apache-2.0); [Codex compaction](
https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/core/src/compact.rs)
and [memory source snapshot checks](
https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/state/src/runtime/memories.rs)
(Apache-2.0); [Codex usage wire contract](
https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/app-server-protocol/schema/typescript/v2/TokenUsageBreakdown.ts)
(Apache-2.0). These are design references, not proof of runtime parity.

## Evidence boundary

No provider run, measured wall-clock benefit over the baseline, native prompt
integration, UI video, Windows acceptance or production scope-confinement claim.
The offline tests cannot certify the runtime handoff or edit outcomes. An
independent post-integration oracle is still required.

### Reproduction

From the exact base with this patch applied (Linux, Rust 1.100.1):

```sh
rustc --edition=2021 --test -Dwarnings crates/server/src/context/mod.rs -o /tmp/dreaming-context-tests
/tmp/dreaming-context-tests --nocapture
cargo test --locked -p dreaming-server --features desktop --lib -- --nocapture
cargo test --locked -p dreaming-server --features desktop --test controlled_edit
```

The synthetic oracle uses eight prompts, K=2, and fixed UTF-8 path+body budgets.
At 48 bytes, exact-line recall was 4/8 for ordered grep and 7/8 for the pack.
At 96 bytes it was 5/8 and 8/8. Top-1 wrong-file selection was 4/8 and 1/8 at
both budgets with no abstentions. This is one small designed fixture against
ordered grep, not the historical product, a provider, or model edit success.
The remaining wrong selection was a definition preferred to a requested import.
