# Team 04: project knowledge acceptance

The starting commit is `c93a58404565aa3c4544fb03b80e8cd168f1e12c`
(tree `8bb7f2afc599aec51c665ece56fee1961ca5c71a`). The narrow goal is
to find what the selected project already recorded about a Mission or Task.
It does not make that record a current requirement or give an agent permission
to act. See [the pinned donor comparison](team04-parity-donors.md) for the
distinct T3 Code and Stably Orca mechanisms and license notes.

## What is and is not at parity

| Surface | This increment | Evidence boundary |
|---|---|---|
| Project inventory | Real private `POST /api/v1/project-knowledge` reads the existing selected project's persisted Mission and Task objectives. Opening Project actions does not start a read; choose List records or submit literal search. | Baseline private dispatcher: absent (403). Independent Linux replay: exact persisted UTF-8 Mission excerpt, stable source and revision, empty on absent literal, stale 409, matching output after reopening storage. Separate integration tests exercise both persisted record types and scope. |
| Readback and isolation | Native window/origin/method gate; expected selected project, revision and directory identity; bounded objective corpus, pages and text. Paired browser does not gain the route. | 403 wrong-window; 409 stale; unmodified workspace/chat readbacks and disposable file. These are protocol checks, not OS isolation or a guarantee to classify all secrets. |
| File content / semantic indexes | Not part of this feature. Exact-corpus retrieval and Rust lexical hints remain opt-in offline examples; no recursive reads, watched index, Git or provider transcript search. | Offline fixture tests do not establish behavior on changed live files or parity with an IDE/indexer. |
| Compaction and continuation | Not wired here. No prompt, native resume, history import, handoff or provider send. | Deterministic capsule fixture separately; native/account/model-based quality NOT_RUN. |
| Project/agent memory and experience | No new persistence or memory promotion. Scope, retention and amend/forget still have their own offline fixtures. Listing stored objectives is not learning, inferred memory, archival import, or durable erasure. | No cross-project/session transfer, authority, or lifecycle claim from the list. |
| Desktop dialog | Private-shape Linux Chromium can render the actual Rust/WASM assets and read the real native dispatcher through a test-only synthetic transport. | Read-only list, search with exact source, empty/refused UI; stale response is tested separately at the API. **Windows native Tauri/WebView2: NOT_RUN.** Chromium is not a Windows build or platform proof. |

The standalone probe used the same Rust consumer source for the baseline and
inventory candidate. It starts a controlled Local planning Mission through
`Embedded::handle`, then requests the inventory from that private dispatcher.
It ran with no provider environment, a fresh disposable project and a decoy
file never read by the inventory. No account data, provider login, server
listener, or synthetic API response was used. Baseline also passed its existing
118 server-lib tests, scripted local-edit and Embedded chat fixtures, and
independent edit-diff replay. One cumulative candidate run reported a failure
at `orchestration::tests::isolated_replies_drive_git_revision_acceptance_and_integration`
on a Git cleanliness check while unrelated parallel qualification was underway.
The same named test passed on an exact isolated rerun. A later complete
serial candidate run passed 128/128, and the scripted Embedded regressions
passed separately. Keep the original red log too; these results do not
establish a cause. The extra browser stale-after-reopen attempt remained
incomplete, not a qualified UI transition. The real API 409 is independently
verified.

## Reproduce at a single candidate pin

Use the same clean pinned checkout for both artifacts. Offline builds assume
the locked crates are cached. For UI, install the pinned wasm-bindgen CLI
0.2.130, Rust's wasm32 target, Python Playwright, Chromium and a local FFmpeg
with VP9. All fixtures use synthetic test data; do not replace them with a
user project or a live provider.

```sh
git show -s --format='%H %T'
cargo test --offline --locked -p dreaming-server --features desktop --test knowledge_inventory
cargo test --offline --locked -p dreaming-server --features desktop --lib -- --test-threads=1
cargo test --offline --locked -p dreaming-server --features desktop \
  --test embedded_chat --test controlled_edit --test controlled_edit_replay
cargo build --offline --locked -p dreaming-server --features desktop \
  --example project_knowledge_preview
sh ui/build.sh
python3 -B ui/tests/project_knowledge.py \
  --bridge target/debug/examples/project_knowledge_preview --dist ui/dist \
  --chromium "$CHROMIUM" --ffmpeg "$(command -v ffmpeg)" \
  --revision "$(git rev-parse HEAD)" --out "$NEW_PRIVATE_EVIDENCE_DIRECTORY"
```

The driver only serves matching static assets and bridges selected synthetic
browser requests to a local subprocess over stdin/stdout; it opens no HTTP
listener. The read refusals come from the real guard: the fixture deliberately
uses a wrong window label for one read. The separate protocol probe sends
an actually stale revision. Both are confined to the fixture. The runtime response was not stubbed. The evidence receipt
includes the candidate SHA, actual build digests, approximate action time
ranges and a completed flag. Only a complete recording after visible checks
qualifies the film. Compositor-frame timestamps and deliberate pauses are
navigation aids, not latency evidence. No Windows/WebView2, live provider,
token/cache/cost, held-out model editing, or resource target is qualified.
