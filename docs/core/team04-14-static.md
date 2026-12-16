# Team 04 (14): local program structure before semantic resolution

Base: `6ffc5040506ecbdb3df623564e119fc41e03adb2`. This slice supplies a standalone,
standard-library-only Rust lexical adapter. It is not connected to the existing
preview, server, native provider, or UI. No external code or dependencies were copied.

## What the slice can and cannot tell the user

The base ranker indexes supplied lines, guesses declarations/imports from the
leading text, and gathers exact-token or substring matches. It can rank a line
inside a multiline string or comment ahead of the real declaration. The
new `rust_hints(&str)` adapter skips line comments, nested block comments, and
ordinary and raw strings (including byte and C string forms) before recognizing
supported file-root item shapes. A returned `LexicalHint` has a kind, exact
borrowed spelling, and two half-open byte ranges into the original UTF-8 input.
It keeps CRLF, spacing, and raw spelling in the spans. It does not read files
or follow an import, and an import hint is not an edge.

Positive consumer: `rust_hints("pub(crate) fn\nstart() {}")` returns one
`Function` hint with spelling `start`, slicing the exact name and item bytes.
Negative consumer: `rust_hints("fn ok() {} use crate::{a, b};")` refuses the
unsupported import shape and returns no partial hints. An unfinished comment,
string, group, or required item suffix also returns no partial hints.

Supported shapes are intentionally small: file-root named functions, structs,
enums, traits, modules, and simple import paths with optional alias and no
groups/globs. Bodies and argument groups are opaque; balanced delimiters do
not mean valid Rust or successful compilation. Attributes are just balanced
syntax; this code does not evaluate `cfg`. Unsupported file-root shapes
(including macros, explicit generics, and `impl` blocks), non-ASCII code
identifiers, lifetimes/character literals, and unsupported punctuation fail
closed. Unicode inside supported trivia and strings is fine. Limits: 64 KiB
source, 8,192 tokens, 128 nested comments or groups. Hand the result to retrieval
as a lexical signal or fall back explicitly; do not substitute stale hints.

For an engineer, a useful result is an exact source span and why it was
retrieved, rather than a generic match detached from the file. For a
vibecoder, report “found a declaration in this file” or “text match only;
review before editing,” not “this is the source of the bug.”

| Capability | Evidence at this increment |
| --- | --- |
| Bounded lexical structure and refusals on supplied bytes | GREEN: standalone fixtures |
| Syntax tree, language/edition-aware declarations, error recovery | RED: not implemented |
| Resolved definitions, references, imports, dependency/implementation edges | RED: not implemented |
| Reading an actual dirty workspace; publication/revocation; integrated benefit | RED: not wired or measured |
| Runtime execution, model behavior, token/cache or cost benefit | RED: no model, no measurement |

## Primary implementations and fit

- [Tree-sitter 0.25.10](https://github.com/tree-sitter/tree-sitter/blob/da6fe9beb4f7f67beb75914ca8e0d48ae48d6406/docs/src/using-parsers/3-advanced-parsing.md#L3-L34)
  (MIT) plus the [Rust grammar 0.24.2](https://github.com/tree-sitter/tree-sitter-rust/blob/77a3747266f4d621d0757825e6b11edcbf991ca5/queries/tags.scm)
  (MIT) supports syntax captures beyond this adapter and is suitable when a
  second language warrants a common interface. This is still syntax, not name
  resolution. Its [Rust bindings](https://github.com/tree-sitter/tree-sitter/blob/da6fe9beb4f7f67beb75914ca8e0d48ae48d6406/lib/binding_rust/lib.rs#L1499-L1510)
  report structural change ranges, not replacements for content checks. A
  same-shape identifier change must reindex postings. Both pins use native C;
  the grammar generates ABI 15, which the runtime accepts (13–15). Audit
  build dependencies and host targets before adoption.
- [rust-analyzer syntax](https://github.com/rust-lang/rust-analyzer/blob/1954aeb28d461e53475d553cc1a6dd46847be8f8/crates/syntax/src/lib.rs#L153-L190)
  (MIT OR Apache-2.0) is my preference for a Rust-only parsed lane after a
  dependency/toolchain audit. It separates single-file syntax from HIR and
  supports incrementally reparsing an edit, falling back to a full parse.
  [Its architecture](https://github.com/rust-lang/rust-analyzer/blob/1954aeb28d461e53475d553cc1a6dd46847be8f8/docs/book/src/contributing/architecture.md#L135-L187)
  adds a crate graph, cfg, and Salsa-driven semantic queries later. The
  [SCIP generator](https://github.com/rust-lang/rust-analyzer/blob/1954aeb28d461e53475d553cc1a6dd46847be8f8/crates/rust-analyzer/src/cli/scip.rs#L51-L75)
  requests cargo-check output directories and a proc-macro server, so don't
  treat running that CLI as equivalent to offline syntax analysis. Reported
  [generated include omissions](https://github.com/rust-lang/rust-analyzer/issues/23612)
  and [SCIP/LSP macro differences](https://github.com/rust-lang/rust-analyzer/issues/23565)
  are examples of coverage limits, not verified bugs in Dreaming.
- [Syn 2.0.117](https://github.com/dtolnay/syn/blob/7bcb37cdb3399977658c8b52d2441d37e42e48f2/src/lib.rs#L15-L35)
  (MIT OR Apache-2.0) is a simpler Rust AST option for valid inputs. A failed
  full-file parse offers no recovered file tree to index, so it is not my
  default for unfinished changes.
- [SCIP 0.6.1](https://github.com/scip-code/scip/blob/9d5796159c97c3b107355c424f6c06fb1a0ea01c/scip.proto#L5-L33)
  (Apache-2.0) is an exchange schema with attributed occurrences, symbol roles,
  range encodings, and typed relationships; it explicitly allows heuristic
  producers. It does not resolve code or make an index current.
  [Sourcegraph's C++ measurements](https://sourcegraph.com/blog/announcing-scip-clang)
  distinguish smaller serialized indexes from more time spent indexing in
  those workloads. They do not predict Rust retrieval or provider performance.

## Next qualified increments

1. **Parsed source.** Add a separately enabled parser with exact spans, typed
   source/rule provenance, and explicit cancellation and completeness. Compile
   and compare against an independent syntax corpus before enabling it in the
   offline preview. Never promote a balanced lexical hint to a parsed fact.
2. **Dirty/incremental.** Publish an immutable generation of observed current
   bytes. Reuse only content-addressed, parser/edition-versioned syntax work;
   rebuild affected postings for any content change, not just changed syntax
   ranges. Treat a working-tree rename as old label removal plus destination
   insertion from fresh bytes. Git status (which omits unchanged entries) is
   not a content snapshot and may describe a rename as delete/add. When the
   new generation cannot be assembled, refuse it instead of publishing partial
   or re-labeled old postings. Test dirty edits, add/delete/rename+edit, same-width
   names, invalid replacement, Unicode and CRLF spans against independent
   content assertions.
3. **Resolution.** Qualify an opt-in, versioned Rust semantic adapter with
   exact crate roots, edition, feature/cfg, and dependency witnesses tied to
   the observed input. Test same-name symbols, shadowing, aliases and re-exports,
   trait dispatch, disabled features and missing generated code. Missing or
   old inputs mean unknown/fallback, not resolved or no references. Export
   proven direct and reverse edges separately from lexical/parsed candidates;
   absence of an edge is meaningful only where completeness is established.

For evaluation, pair the base lexical ranker and candidate on the same pinned
corpus snapshots (including dirty sequences), query order, hit count, and
actual emitted UTF-8 byte cap. Label target paths and exact spans independently,
including caller-side tasks and comment/string and duplicate-name decoys.
Report per-case wrong first path, recall at each byte budget, abstentions,
structural false positives, and stale rows. Separate full build, changed-file
update, and query timing; report sample count, p50/p95 and peak RSS with distinct
cold/warm runs. A wrong-first-path proxy is not a count of actual model edits.

## Reproduce the current standalone gate

```sh
rustc --edition 2021 -D warnings --test \
  crates/server/src/context/program_syntax.rs -o /tmp/team04-static-test
/tmp/team04-static-test
```

No repo contents, credentials, provider, server, or network are needed by the
binary. The fixtures test positive and negative consumer calls, exact spans,
trivia decoys, limit/refusal behavior, and recomputing a same-width rename.
