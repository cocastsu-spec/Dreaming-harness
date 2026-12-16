# Team 04 / 13: exact-corpus retrieval

## Required scope and current boundary

Target: given a host-admitted, immutable view, find relevant source text without
silently confusing today's dirty tree with yesterday's checkout. A developer
can check the exact line bytes before editing; a prompt-led user can ask for
an import or a literal from an error instead of relying on a similar symbol.

The offline 6ffc504 preview has case-sensitive OR term postings, lexical
symbol/import hints, last-resort literal matching, capped results and
caller-supplied numeric revisions. It never reads Git or the filesystem. On the
existing manifest-matched preview binary, template probes showed: an import
query favored its declaration; a substring was suppressed by an unrelated
matching token; a large first candidate left an empty pack despite a smaller
match; two actual body values were accepted under the same fixture revision.
The eight-prompt retrieval oracle is synthetic, not held-out edit evidence.

This increment adds a separate, standalone `retrieval_v2.rs` (not wired to
server routes or providers). For the complete current admitted corpus it:

- Compares workspace, grant epoch, logical grant set, revision and **exact
  bytes of every present source**, including an unrelated dirty file. It
  rejects missing, changed, invalid or too-large input instead of supplying a
  partial answer. Caller must surface failed reads and supply the complete
  present set; absence is not a permission to inspect a path.
- Publishes an immutable per-file index. A new revision replaces the visible
  path set atomically; it shares a shard only for the same scope, path and
  identical bytes. Against its supplied prior in the same workspace it rejects
  older grant epochs, any grant-set change without a new epoch, and revision
  rollback within an unchanged epoch. The host owns the authoritative prior
  and admission of a new epoch. Duplicates with equal bytes cannot infer
  identity or carry grants through a rename. Explicit literal and import-hint lanes do
  not compete with generic term matches. Name search uses exact lexical
  tokens, with reader-local literal fallback only when no exact token exists.
- Returns the originating workspace/epoch/revision together with checked path,
  1-based line, byte offsets and original UTF-8 (including any CRLF). Rank ties
  are path then line. A candidate skipped for budget does not spend a result
  slot. Caps: 24 paths, 64 KiB/file, 128 KiB raw source total, 32 returned
  spans, 32 KiB path+span budget; not a serialized or provider token budget.

Not a replacement for 6ffc: these modes are explicit rather than a natural
language relevance ranker. Import shape and name tokens are lexical, not
compiler symbols/references; comments and strings can still look like
code. No fuzzy, Unicode normalization, code graph, cross-repo retrieval,
workspace read, authority check, asynchronous worker, on-disk retention,
semantic embeddings or provider change is added. An index handle or pack can
outlive revocation; the eventual host must bind admission and final handoff
to the live lease, recipient and exact corpus. Object equality is a local
witness, not a wire digest or a claim of an atomic live filesystem snapshot.

## Primary source designs and tradeoffs

- **rust-analyzer**, MIT OR Apache-2.0: [per-file FST symbol search](https://github.com/rust-lang/rust-analyzer/blob/1954aeb28d461e53475d553cc1a6dd46847be8f8/crates/ide-db/src/symbol_index.rs#L1-L21)
  and [IDE architecture/API boundary](https://github.com/rust-lang/rust-analyzer/blob/1954aeb28d461e53475d553cc1a6dd46847be8f8/docs/book/src/contributing/architecture.md#L330-L338).
  Per-file rebuilding and stable symbol retrieval are useful patterns; its
  unstable internal IDE APIs and Rust semantic stack are not small imports.
  A [public issue on non-ASCII symbol search](https://github.com/rust-lang/rust-analyzer/issues/23387)
  makes Unicode a fixture requirement, not a promise of parity.
- **Zoekt**, Apache-2.0: [trigram pruning for literal candidates](https://github.com/sourcegraph/zoekt/blob/273b279f1963225e474de2225f1867f2d3d45393/index/matchtree.go#L96-L113),
  [delta invalidation](https://github.com/sourcegraph/zoekt/blob/273b279f1963225e474de2225f1867f2d3d45393/index/builder.go#L711-L759)
  and [shard/size tradeoffs](https://github.com/sourcegraph/zoekt/blob/273b279f1963225e474de2225f1867f2d3d45393/doc/design.md#L132-L156).
  Separate candidate selection and byte verification; do not add trigram
  postings to a 128 KiB corpus before a measured capacity need. A [public
  concurrent tombstone report](https://github.com/sourcegraph/zoekt/issues/1278)
  illustrates why publishing multiple independent mutations is risky.
- **ripgrep**, MIT OR Unlicense: [in-memory slice search](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/searcher/src/searcher/mod.rs#L815-L859)
  and [published benchmarks and caveats](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/README.md#L59-L114).
  Borrow bounded scanning of admitted buffers, not an ambient subprocess
  or ignore rules as authorization. [The ngram proposal](https://github.com/BurntSushi/ripgrep/issues/1497)
  is not evidence of indexing or freshness shipped here.
- **Tantivy**, MIT: [explicit reader reload after index commit](https://github.com/quickwit-oss/tantivy/blob/ce201d5ed094d9fc220d872f3ee48f28a77839e3/examples/reload_after_commit.rs#L1-L14),
  [incremental immutable-document model and generic text benchmark](https://github.com/quickwit-oss/tantivy/blob/ce201d5ed094d9fc220d872f3ee48f28a77839e3/README.md#L129-L142).
  Reader visibility is a separate step; the index generation alone is not
  a user grant. The upstream benchmark is not evidence for this workload.

Design references only; no source copied or new runtime dependency.

## Reproduction and full acceptance

From this branch in a disposable output directory (tested on Linux with Rust
1.100.1):

```sh
rustc --edition=2021 --test -Dwarnings crates/server/src/context/retrieval_v2.rs -o /tmp/dreaming-retrieval-v2-tests
/tmp/dreaming-retrieval-v2-tests
```

The fixtures call the consumer API `Index::build(corpus, prior)`, then
`Index::query(live, query)`: exact-mode import selection, Unicode/CRLF
byte equality, equal-length dirty edits at the same revision, missing input,
revocation, rejected rename beyond grants, duplicate-body rename with
incremental/fresh parity, and a fitting result after an oversized one.
Replay regression tests first failed on accepting both a changed grant set
at the same epoch and an older epoch. The corrected generation check rejects
both and does not share shards when an epoch or workspace changes.

Full acceptance additionally requires an independently authored corpus
and task labels, with definition/caller/import tasks, confusing duplicate
names, UTF-8 marks/raw identifiers, branch/dirty/rename/revoke races and a
degraded/unavailable source. Compare against preview 6ffc and a literal
baseline at the same **transmitted** cap and K; report exact-span and
required-path Recall@K, top-1 wrong-file, abstention, cold/warm p50/p95,
build/delta time and peak memory. Hard gates: zero unauthorized or stale
spans, no oversize outputs, deterministic incremental/fresh parity. A model
editing the proper file still needs an independent changed-path oracle and
a real host handoff observer; this increment does not claim either.
