# Runtime diagnostics: structured observations

This standalone Rust slice projects observations from a dedicated stdout pipe
of one host-managed Cargo command. It does not start a process, grant a tool,
open a compiler-reported path, search a workspace, parse a terminal screen,
attach a debugger, or edit source.

* The host pins its workspace lease, session, turn, grant epoch, command,
  fresh run and build inputs; none can be supplied by Cargo. Trusted,
  nonzero opaque IDs survive in the export; owner paths and raw log text do
  not. Compare a receipt to the current expected binding before resolving a
  source ID.
* Pin the exact canonical Cargo manifest and approved relative source
  inventory in memory. Only one unambiguous primary span of an exact
  registered file is projected; paths are never normalized from stdout or
  opened here. A separate host resolver must recheck containment, custody and
  revision before UI navigation. Absence of a location is not permission to
  guess one. Coordinates are Rustc scalar-column positions, not byte or UTF-16
  offsets.
* Compiler framing is bounded: 64 KiB line, 4 MiB, 4,096 rows, 128 findings.
  Unknown messages and ordinary stdout are harmless. Ambiguous build markers,
  corrupted pre-build JSON/truncation or missing exit evidence cannot certify
  successful observation. Input bounds and projection counts are distinct
  from the observed child's wait status.
* Cargo's build-finished.success describes compilation; it is not proof a
  test ran. A nonzero Cargo exit after that marker is a post-build failure.
  An independently observed, matching artifact digest and direct native
  child wait status are required for an explicit runtime exit result.
* Raw PTY streams are separate. Do not add ANSI stripping, regex-generated
  source pointers, rendered errors, source snippets, child diagnostics, raw
  command arguments, owner environment, program output, or paths to these
  receipts. Keep raw terminal evidence private, if retained by the host.
* Receipts are observational, not a signature, an authorization, proof of
  root cause, or a repair result. They intentionally do not deserialize as
  authority. The host still needs an independent test oracle and must verify
  executable/worktree identity itself.

## Native control

Run cargo test --locked --manifest-path crates/runtime-diagnostics/Cargo.toml
with stable Cargo and rustc available on PATH. The tests use dependency-free
disposable local crates and offline/frozen Cargo. They intentionally observe
a real E0308, repair it and rebuild; separately run a real libtest failure
after a successful compile, and launch a pinned benign compiled program before
and after fixing its behavior. These are Linux-compatible tests, not a real
Windows, remote, provider, DAP, GUI, or production latency qualification.

## Provenance

This is original implementation. References are architecture/protocol only;
no donor source copied and none of these projects added as dependencies:

- [Cargo 0.94.0 at 083ac513](https://github.com/rust-lang/cargo/blob/083ac5135f967fd9dc906ab057a2315861c7a80d/src/cargo/util/machine_message.rs):
  MIT OR Apache-2.0; wire reason, compiler-message envelope and build-finished
  types. [Cargo compiler](https://github.com/rust-lang/cargo/blob/083ac5135f967fd9dc906ab057a2315861c7a80d/src/cargo/core/compiler/mod.rs)
  separates native compiler JSON and plain stderr. [Rustc JSON format](https://doc.rust-lang.org/rustc/json.html)
  informs the typed projection.
- [VS Code 1.106.0 at ac4cbdf4](https://github.com/microsoft/vscode/blob/ac4cbdf48759c7d8c3eb91ffe6bb04316e263c57/src/vs/workbench/contrib/tasks/common/problemMatcher.ts),
  MIT; fixed captures become editor markers. Its
  [collector](https://github.com/microsoft/vscode/blob/ac4cbdf48759c7d8c3eb91ffe6bb04316e263c57/src/vs/workbench/contrib/tasks/common/problemCollectors.ts)
  bounds rolling line count. This slice deliberately does not inherit its
  regex input, search, absolute fallback or raw marker texts.
- [VS Code debugger model at ac4cbdf4](https://github.com/microsoft/vscode/blob/ac4cbdf48759c7d8c3eb91ffe6bb04316e263c57/src/vs/workbench/contrib/debug/common/debugModel.ts),
  MIT; and [LLDB 21.1.0 at 3623fe66](https://github.com/llvm/llvm-project/blob/3623fe661ae35c6c80ac221f14d85be76aa870f1/lldb/tools/lldb-dap/Handler/StackTraceRequestHandler.cpp),
  Apache-2.0 WITH LLVM-exception. These inform possible future stop-scoped
  evidence; this slice does not implement or claim DAP.
