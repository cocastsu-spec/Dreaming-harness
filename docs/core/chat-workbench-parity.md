# Chat workbench parity ledger

Baseline: Dreaming Rust `c93a58404565aa3c4544fb03b80e8cd168f1e12c`.
References are source-behavior comparisons, not vendored code or dependencies:
[T3 Code bc0f04da](https://github.com/pingdotgg/t3code/tree/bc0f04da94f64b5e487c598761a43b4cf06b2ac9)
and [Orca 6b23e1c8](https://github.com/stablyai/orca/tree/6b23e1c82fbc9e962112f6c63138c9788fce6071).

| Domain | T3 reference | Orca reference | Rust behavior and remaining gap |
| --- | --- | --- | --- |
| Session names | `apps/web/src/components/sidebar/SidebarThreadRow.tsx`, `ThreadRenameInput` | `src/renderer/src/runtime/native-chat/naming/structured-chat-rename.ts` | **Rename chat** is visible on a finished direct conversation. A single host-shaped title revision plus turn ID guards the write. No tab-local fallback, agent process launch or title mutation by provider. |
| Session organization | `SidebarThreadRow.tsx`, `Sidebar.logic.ts`, `CommandPalette.tsx` (pin, archive, wake) | `src/renderer/src/components/tab-bar/terminal-tabs/SortableTabContextMenu.tsx` (tab lifecycle), `src/renderer/src/runtime/native-chat/session-ownership/` | Current title/status search, latest direct reopen and per-chat draft custody. Persistent local Pin/Unpin is available; persistent Archive/Restore now keeps the original pin and session; cross-host tabs and post-close draft recovery aren't equivalent yet. |
| Timeline and search | `chat/ThreadFindBar.tsx`, `chat/TimelineMinimap.tsx` | `src/renderer/src/components/native-chat/viewport/find/NativeChatFindBar.tsx`, `viewport/navigation/` | Settled direct transcript local Find and explicit Jump already exist. Do not imply active and cross-session index or donor virtualization. |
| Composer context and quote | `chat/ChatComposer.tsx`, `ComposerContextPermissions.tsx`, `chat/TimelineAssistantRows.tsx` | `src/renderer/src/components/native-chat/composer/reply/`, `attachments/intake/` | Explicitly scoped provider/model/access; plain-text file and line quote inserted into unsent draft. No structured citation, file upload, recipient grant, or unlimited attachments. |
| Diffs | `apps/web/src/components/DiffPanel.tsx` | `src/renderer/src/components/native-chat/tools/diffs/NativeChatTurnDiffRollup.tsx` | Provider-reported diff and file index, separate exact-turn failure evidence, desktop local Git **status**. No claimed workspace bytes or apply/commit authority. |
| Live decisions and queues | `chat/ChatComposer.tsx` | `src/renderer/src/components/native-chat/prompts/NativeChatApprovalCard.tsx`, `queue/NativeChatQueuedMessageList.tsx` | Exact one-shot approval and visibly locked controls pending readback. A draft during a running turn is **not** queued and must never dispatch automatically. |

## Rename verification

On a settled direct chat click **Rename**, enter a name and choose **Save
name**. A name changes only the workspace label. It preserves the original
user turns, provider session, model, grants, and unsent draft. Another tab
or in-flight change that wins first cannot be overwritten by an old modal.
The same label appears in the sidebar, header and Quick switch after a
scoped readback and survives a Rust host restart. No provider response can
name or rename a conversation through the metadata endpoint.

`ui/tests/chat_title.py` uses the same pinned Rust release server, WASM,
sandboxed Chromium and controlled `DREAMING_PROCESS_FIXTURE` arguments as
`ui/tests/core_journey.py`. It checks typed title, cancel, draft and caret
retention, stale rename, refusal of unauthorized scope and persistence. The
`embedded_chat` test covers the private desktop bridge without running a
native WebView2 window. Neither is evidence for live providers or native
Windows tests.


## Pinning a saved direct chat

Open the conversation and choose **Pin** next to **Rename**. **Pinned
chats** appears above the regular chat list. Pins retain the order they
were added, even as chat turns are resumed. **Unpin** returns a conversation
to the ordinary recent order; pinning it again puts it after the other
pinned items. This changes only this project's rail, not provider ordering,
recent-turn resume, content, sharing or permissions.

Names and pins are separately versioned. A pin uses the selected saved
chat's exact last turn and pin revision, so a stale window cannot undo a
newer pin. Preview/browser uses the same owner-authenticated boundary;
desktop keeps its private bridge. Active turns, private Supervisor threads
and Cockpit-routed threads cannot be pinned here. A pinned chat stays
pinned when it runs again. No tab is switched or closed.

`ui/tests/chat_pin.py` exercises the visible controls with real Rust, WASM
and sandboxed Chromium: pinned rail order independent of the store,
current draft and Find preserved, held write against a peer, exact
authorized scope, rename and continue, then restart and unpin at a
narrow viewport. The provider is an isolated stdio fixture. The
native "embedded_chat" bridge is separate from a native Windows run.

## Archive and Restore

Choose **Archive** on a settled Direct chat. It moves out of Chats and
Pinned chats into the explicit **Archived chats** sidebar disclosure.
The current history remains readable, and the window-local unsent draft
and its selection stay with that conversation. **Restore** puts it back in
its original group, including its old pin order, but does not send or
resume. Drafts remain window-local, not persisted as a consequence of
archiving. There is no Delete action.

The existing authenticated project owner and desktop bridge can change
the metadata only against the exact turn and title, pin, and archive
revisions. No provider session, transcript, profile, permissions or pin
value changes. Pending provider work and enabled Supervisor connections
or unfinished exchanges block archiving without interrupting them. A
stale Direct send or ordinary peer exchange cannot run through an Archive
→ Restore transition. An ordinary exchange checks both restored chat
epochs (only the sender for an external peer); a legacy request can still
start on never-archived chats but cannot silently dispatch to or from a
restored one. Existing operation receipts remain readback-only; Mission
and Supervisor generation and authorization checks are unchanged.
Current Quick switch and Reopen last chat do not treat archived items as
active. The named sidebar group and an “Archived chat” spoken prefix
distinguish an archived thread even if a regular chat has the same name.
Restoring it returns both ordinary entries to the normal title
disambiguation controls.

Storage is additive: absent archive fields default to not archived,
revision zero. Back up the project state before rolling back to a binary
that predates Archive; an old writer cannot preserve new fields. A
legacy renderer can read an old chat; continuation of a restored chat
requires the matching archive-aware renderer. The existing exact
request receipt may still be read but cannot start a second turn.

`ui/tests/chat_archive.py` uses paired sandboxed Linux Chromium, the
Rust host/WASM and a controlled stdio fixture. It checks history and
draft custody, click and keyboard behavior, two-tab races, origin and
scope refusals, existing provider Stop, private bridge and host restart.
These are not native Windows/WebView2 or live-provider tests.
