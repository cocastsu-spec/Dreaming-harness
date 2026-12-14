# T3 reference and first missing coding behaviors

This is a source comparison, not a claim that all behaviors were exercised.
The delivery experiment is documented in [P20-C1](a5-p20.md).

## Four different reference points

1. Inherited [T3](https://github.com/pingdotgg/t3code/tree/bc0f04da94f64b5e487c598761a43b4cf06b2ac9)
   fingerprint: **bc0f04da94f64b5e487c598761a43b4cf06b2ac9**. The D1 root
   `64b9601e27567a0bca0ae1b02172d07d2f8e8264` is a parentless snapshot;
   its description names a private source SHA, not an upstream merge base.
2. Last pre-Rust compatibility checkpoint:
   `ec6317f6c4c02d7ec77585dac1cae1b098fcc62a`. Retain its recovery,
   authorization and Windows caveats in [migration history](../../MIGRATION.md).
   The final mixed checkpoint `1bd8ebf2` still contained the T3 tree; the
   standalone Rust split `0e96c93d` removed those components from the build.
3. Audited Rust main **e8c8b1d8a82e4b36efd9c76f57659ca14c2c7dc4**.
   This is the evaluated product baseline, not the rolling integration tip.
4. Newer [T3](https://github.com/pingdotgg/t3code/tree/3e9ede2948153bc29e8fb2f13db7323db2ae48a7)
   **3e9ede2948153bc29e8fb2f13db7323db2ae48a7** (14 Dec 2026, separate
   improvement donor). Both upstream refs and D1 share LICENSE blob
   `55ee675bb1de9e580b69f3dd68684df2a4dffba7`, MIT, © 2026 T3 Tools Inc.
   Keep license, attribution, trademark and third-party notices for any
   copied material. The changes here adapt behavior; they do not ship TS.

### Reproducing the fingerprint

In a full T3 history, `git log --first-parent --raw --no-abbrev -- apps/desktop/package.json`
bounds the D1 manifest blob `92a67f29471e23b1adeb764060f7874df2efd15f`
to 405 commits in `git rev-list --first-parent 9827aba4b^..2e830d773^`.
For each candidate compare `git ls-tree -rz REV` to D1 by exact path,
mode, type and object ID, excluding the unrelated reference trees under
`.repos/`. The unique best has 8,997 identical paths of 9,137; 140 modified,
zero removed and 147 added in D1. Next best: 8,995. The excluded
`.repos` subtree also matches (`836c03051c2d25e2cf7633d6362907c84557aacf`).
All four pull-request query/screen blobs from the winning commit are present;
both OpenCode provider blobs still predate its immediate successor
`d8a52dda`. This pins the strongest content match, not proof of ancestry.

## Behavior-level port decisions

| What the person needs | T3 and pre-Rust evidence | Rust baseline limitation → recovery path |
| --- | --- | --- |
| See a turn arrive while another thread is open | `apps/server/src/utils/subscribeBeforeSnapshot.ts` blob `7ca1e1c4` across all three source refs; `orchestration-v2/ThreadStream.ts` and `packages/client-runtime/src/state/threadStream.ts` unchanged through pre-Rust | Paired web regained native chat, but `browser/chatting.rs` polls active snapshots every 300 ms. Idle tabs miss an entire external turn. Reuse subscription-before-read semantics with authenticated, content-free hints, one in-flight refresh and a trailing read. Preserve Stop, approvals, error ownership and project scope. |
| Return to a long streaming thread without rereading everything | Inherited server bounds replay to 128 events and 1 MiB. Newer `ThreadStream.ts` adds compact bodies and guarded text deltas (`d7cdf038b`, `741524d96`), client reducer has sequence and partial-history state | `native.rs::snapshot` still serializes all threads. Invalidation removes polling delay but may amplify bytes. Next compare a bounded, sequence-checked text tail plus authoritative gap readback. Do not drop non-text events, send thread data over the revision feed or assume upstream speedups transfer. |
| Choose a workspace, model, permission and tools, then see what ran | `Sidebar.tsx`, `WorktreeRepositoriesControl.tsx`, `chat/ChatComposer.tsx`, `ComposerContextPermissions.tsx` and server `Adapters/{Codex,Claude}AdapterV2.ts`. Dreaming already modified Codex at D1; later fixes are not interchangeable with unmodified upstream | Profile setup and paired chat are separate. `native.rs::start` pins read-only; Claude tools disabled. Keep explicit grant checks and surface actual capabilities on every resumed turn. A menu alone is not tool execution. |
| See and verify file changes rather than trusting prose | `DiffPanel.tsx`, `GitActionsControl.tsx` and server `checkpointing/CheckpointDiffQuery.ts` | `chat.rs::history` renders generic tool text. Reuse per-turn, path-scoped before/after diffs and command status, tied to the exact checkout and tested bytes. Expanding fixture output is not a real diff viewer. |
| Reopen or interrupt without losing work | `DesktopBackendManager.ts`, `ContextHandoffService.ts`, `runInterruptResult.ts`; preserve Dreaming-specific recovery fences | Private Tauri startup restores a project, but the baseline embedded router excludes native chat; interrupted host turns fail closed. Retain private IPC and session fences. Authenticate on the app side, restore verified state, never auto-replay an uncertain write. |
| Keep browser work separate across threads | `preview/ServerBrowserContexts.ts` at both upstream refs and pre-Rust | An automated Chromium test is not an in-product browser. Add per-room grants and isolated contexts with explicit lifetime and cleanup; prove no shared cookies or injected session authority. |

The first implementation uses the current Rust chat owner and existing
authenticated browser stream, not a second daemon. A Linux paired-browser
run does not qualify Windows/WebView2, live-model use, broader T3 parity or
the SLP gate.

### Direct navigation recovered: Ctrl+K

[CommandPaletteThreadItems](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/CommandPaletteThreadItems.tsx)
and the pre-Rust tree expose visible thread shells as choices. At `9a4d35e1`
Ctrl+K in a project with chats but no missions returned zero rows. The
Rust palette now includes ordinary chats independently of Missions. Filter
on title or status (for example, `approval`), use ↑/↓ and Enter, or Esc
to return to a draft. A chat and a Mission with the same title have distinct
labels. A new chat in another tab updates choices without replacing the
query or reassigning a highlighted item by row number.

Scope: current paired project, no private Supervisor threads, transcript
index, provider search, cross-project navigation or automatic commands.
`ui/tests/chat_palette.py` uses the same isolated `DREAMING_PROCESS_FIXTURE`
as `native_chat.py`; rerun `navigation.py` for Mission-only keyboard behavior.
These are paired browser checks, not Windows or live-model qualification.

### Pending approvals with the sidebar closed

Choose the clock and count in the header, or press **Alt+A**, to see which
direct chats in this project are waiting. Open a chat with **Enter** to
inspect the request. Opening the list or choosing a chat never grants
permission. Approve once, decline or stop in the chat itself.

If another window resolves the highlighted request, choose a new one
with an arrow key, a filter or a click. Enter alone won't jump to its
replacement. A workspace revision hides these results until refresh.
The count excludes Missions, Supervisor conversations and Cockpit routes.
`ui/tests/chat_waiting.py` uses the same isolated two-tab setup as above.
