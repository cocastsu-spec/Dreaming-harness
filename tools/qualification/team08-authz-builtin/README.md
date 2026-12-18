# Team 08 AUTHZ #54 · bounded text read leaf

Base: `00ad199233924fe147751d6c75cc66bce1311a8c`
(tree `6d363b9de7ea3cdd67f41ffd3116136955319caf`). Isolated branch:
`team08/authz54-builtin`. Scope: **L3-001 `tools.read.text`, offline behavior only**.
No product file, route, wire, Store, boot, runner or workspace manifest changed.

## Expected / observed

| Case | Expected | Observed on Linux x86_64 |
|---|---|---|
| Disposable regular UTF-8 file, line 3 and count 2 | Two exact lines incl. CRLF/LF and multibyte text; input unchanged | PASS (real regular file; 2-byte input buffer) |
| Missing file in fixture directory | File acquisition returns NotFound | PASS (fixture caller; not a product error route) |
| End at terminal LF, past EOF, unterminated final line | No phantom trailing line, explicit start-past-end, exact bytes through EOF | PASS |
| Invalid range / UTF-8 or result size >64 KiB | Explicit error, no partial text | PASS |
| Skipping a huge first line | Stop after 1 MiB consumed, no partial result | PASS |
| I/O denial after one of two requested lines | Only error kind; no partial output or raw OS/user data | PASS (controlled I/O failure) |

Run from the directory containing this README:
`RUSTFLAGS=-Dwarnings cargo test --frozen --release` with Cargo/rustc 1.100.1,
stdlib only. No downloads, provider, real user paths, shell tool, or grants.

## Boundary and remaining work

The caller must open and admit its own stream under the first-party scoped
authorization boundary and recheck status before content disclosure. This crate
accepts a BufRead, not a path, handle selector, grant or user-supplied runner.
It is a reader primitive, not an authorization gate. It makes no claim about
link races, filesystem authority, stable snapshots, timing/cancellation, or
replay. The byte limit covers consumption by the leaf, not a caller's read-ahead
or the duration/type of its underlying I/O. Errors return no partial text. The
feedback differentiates caller open failure from selected-data failures.

Observed on #54: provider-owned chat receipts/approval controls and broker
approval handling, not an owned first-party built-in reader integrated in
Settings. Product dispatch, project/tab/generation gate, paired
pointer/keyboard UI and Windows/native are **NOT_RUN**. No UI changed and no
mock screenshot/video. No WASM asset was built or changed. L3-002 pagination
and all other inventory rows are not delivered in this slice.

## Attribution

Reference only: [Pi @ 23b38e60d3506a7fefc2b31db65e680f4d7a8350, read.ts lines
12–16 and 124–210](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/packages/coding-agent/src/core/tools/read.ts#L124-L210),
[MIT license](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/LICENSE).
The comparison is bounded selection of line-offset/count from a stream; this
new Rust code rejects invalid UTF-8 and stops scanning instead of trying to
match Pi's total-file line metadata. No donor code, assets, dependencies,
scripts, credentials or copied notices.
