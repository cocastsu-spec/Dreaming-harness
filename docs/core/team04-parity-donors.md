# Team 04: donor parity and limits for the read-only inventory

Dreaming base: `c93a58404565aa3c4544fb03b80e8cd168f1e12c`. This is a source
comparison and acceptance boundary, not a claim to have run either donor.

## Verified donor pins

| Donor | Commit and tree read | License |
| --- | --- | --- |
| [T3 Code](https://github.com/pingdotgg/t3code/commit/f01a5bb4de2d6d137026192d705de100ad1ecbe3) | `f01a5bb4de2d6d137026192d705de100ad1ecbe3`; tree `75af3f518b67b60122b47eb903693b756321b2d0` | [MIT](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/LICENSE); branding is separate |
| [Stably Orca](https://github.com/stablyai/orca/commit/6b23e1c82fbc9e962112f6c63138c9788fce6071) | `6b23e1c82fbc9e962112f6c63138c9788fce6071`; tree `e9e03ae8fc2fd7bf742fec6b3bfd1e4bc32e28ea` | [MIT](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/LICENSE); third-party dependencies have their own terms |

These pins describe the revisions inspected, not required dependencies. No
donor source, branding, install scripts, or dependencies are included by this
comparison.

## What the donors do

**T3 Code.** [WorkspaceSearchIndex](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/apps/server/src/workspace/WorkspaceSearchIndex.ts#L2364-L2439)
serves on-demand path/content lookups from a watched `fff` index, with Git
fallback while content indexing is not ready. Results report
[truncation and regex fallback](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/apps/server/src/workspace/WorkspaceSearchIndex.ts#L2558-L2575).
`t3.json` is [checked-in action/worktree configuration](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/docs/user/t3-json.md),
not project memory or an instruction that Dreaming should execute. Separate
[session scanner](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/apps/server/src/project/AgentSessionScanner.ts#L58-L96)
and [importer](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/apps/server/src/project/AgentSessionImporter.ts#L255-L271)
ingest provider transcripts into application threads and record a resume cursor
when applicable. That is distinct from [database migration](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/docs/user/thread-migration.md#L3-L8),
which does not carry live provider sessions forward.
[Portable handoffs](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/docs/user/portable-handoffs.md)
transfer budgeted history, with omissions recoverable separately. The
[delivery path](https://github.com/pingdotgg/t3code/blob/f01a5bb4de2d6d137026192d705de100ad1ecbe3/apps/server/src/orchestration-v2/ContextHandoffDelivery.ts#L143-L184)
persists a pending receipt, distinguishes injection from inline delivery, and
requires a fresh native thread after ambiguous delivery.

**Stably Orca.** [File-content search](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/main/ipc/filesystem/search/filesystem-content-search-handler.ts#L25-L89)
is a separate authorized-root ripgrep operation, with cancellation keyed to
the caller and search lane. [Agent Session History](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/docs/site/content/docs/agents/session-history.mdx#L14-L60)
browses provider state, with optional per-host transcript indexing. Its
[SQLite FTS5 schema](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/main/ai-vault-search/storage/session-search-schema.ts#L20-L74)
separates message roles and tracks source offsets and prefix hashes. That is
conversation search, not project semantics. [Resume preparation](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/main/ipc/ai-vault/ai-vault-resume.ts#L51-L99)
routes to the recorded host or refuses, and distinguishes provider-native
resume from [new-session continuation](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/shared/ai-vault/resume/ai-vault-session-continuation.ts#L34-L80).
That continuation can pass a transcript reference or preview, but rejects
passing the provider's account-wide database as a transcript. Orca separately
documents [bot memory files and permissions](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/docs/site/content/docs/bots/security.mdx#L13-L40);
those files do not supply a project-scoped fact ledger or imply an isolated
agent process. The [reported deleted-worktree resume failure](https://github.com/stablyai/orca/issues/17745)
is a reminder to verify the present target; it is not a reproduced defect at
our pin.

## Which surface this increment covers

| Tier | Donor comparison | Dreaming slice 1 |
| --- | --- | --- |
| 1. Inventory and list/search | T3 projects/threads and Orca worktrees/history offer broader product discovery | Read durable records from Dreaming's existing project Store; list Missions and Tasks with source attribution and literal search. This is actual persisted product state, not synthetic retrieval input. |
| 2. File or transcript ingestion | Both donors have file search and supported provider transcript access in separate paths | **Not implemented here.** No file-content traversal, external transcript discovery, indexing of provider homes, import, or semantic graph. |
| 3. Durable knowledge | Orca documents local bot memory files; donor handoff/history stores are distinct from a policy-gated fact store | **Not implemented here.** Listing existing durable records is not a new knowledge database. Project/agent memory and experience policy fixtures do not confer durable retention or automatic promotion. |
| 4. Continuation | T3 budgeted handoff with recorded delivery; Orca host-routed resume or transcript-based new session | **Not implemented here.** A searchable record, source ID, saved context, or local receipt cannot resume, inject, or send anything. |
| 5. Native product UX and evidence | Both donors have user-facing discovery and continuation surfaces | Read-only Project knowledge in the private Project actions dialog: explicit listing, exact-text search, source readback, empty and refused states. Linux Chromium with real Rust/WASM and a synthetic transport to the real Embedded dispatcher. Native Windows/WebView2, continuation, providers, latency and time/token/cache/cost parity are not qualified. |

An engineer can find a real previously recorded task and identify the source
record without guessing at a file. A prompt-led user gets “this is what the
project recorded,” not “the agent remembers this” or “it is safe to resume.”

## Guardrails for the next increments

- Read only the selected and authorized project. Keep stable record IDs, kind,
  origin, project, and relevant revisions together. Reject stale project or
  grant before release. A text match is not an instruction, fact, access
  grant, current requirement, or evidence that work ran.
- If authorizing a file corpus later, do not treat a watcher, Git status, path
  names or a numeric revision as a witness to complete dirty-tree bytes. Use
  a separately verified immutable corpus and defend against partial reads,
  deleted/renamed files, permission change and stale results. Distinguish
  lexical hits, parsed syntax and resolved symbols.
- Keep imported transcripts opt-in, minimized and provider/owner scoped;
  never scan ambient session homes, pass account-wide databases, execute
  checked-in commands, propagate default permission bypasses, or promote
  unverified instructions to memory. Eligibility, access and delivery must
  be independently qualified.
- Qualify continuation separately with exact recipient/host/project/revision,
  explicit user action, a closure/abort path, and persisted delivery receipts.
  Distinguish verified unsent from uncertain; do not silently replay. Keep
  local retrieval metrics separate from provider-reported tokens or cache
  counters. Compare equal bytes and limits before making quality claims.
