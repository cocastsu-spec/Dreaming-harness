# Find in chat

When a direct chat has finished, choose **Find** next to the model.
If the conversation region has focus, Ctrl+F (Cmd+F) also works.
Use **Enter** and **Shift+Enter** to visit the next or previous occurrence.
The arrows wrap. Escape in the search bar returns to your original reading
position, without sending or replacing a draft. Closing the bar does the
same thing. Search your own messages and the displayed answers here; use
Ctrl+K for titles, or **Find a file in this diff** for a patch.

## Jump to an earlier request, answer or tool

Choose a destination next to **Find**, then press **Jump**. The default
is **Latest message**, including when no new activity has arrived. Requests,
answers and tool rows are listed in transcript order and numbered separately.
You can navigate a long thread without searching for the right words.
Browsing the options alone does not scroll, send a message or open a tool.
Close Find before jumping, so its reading-position bookmark stays intact.

This recovers the intent of [T3’s timeline minimap](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/chat/TimelineMinimap.tsx)
with a native picker and explicit action. Dreaming does not copy message text
into options, add a persistent index or send a transcript to another process.
The picker is scoped like Find, not a list of other chats. Tool rows are
reported activity, not confirmation that a command succeeded.

Run `ui/tests/chat_actions.py` with the same arguments as `chat_find.py`.
It covers pointer navigation and draft preservation, the visible quote preview,
loss of pairing and both decision directions while an approval response is pending.
During a pending decision, Approve, Decline and Stop all visibly lock to match
the existing single-command guard. The test uses a controlled stdio provider.

## Scope

- Local, non-overlapping literal matches, with Unicode scalar lowercasing.
  This isn't regex, fuzzy matching or canonical normalization. A decomposed
  accent and a single composed codepoint may yield different searches.
- The source is just the plain text already rendered for the current
  project's direct thread. No server call or persistent index. One highlight
  at a time. No lookup in pending approvals, tool content, provider labels,
  draft text, private supervisor messages, peer receipts or other chats.
- No search entry for active, routed, unpaired or inaccessible conversations.
  Leaving the thread or changing its contents discards the search.
  The editor and disclosures keep their normal keyboard handling.

## Reference and verification

The [T3 find bar](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/chat/ThreadFindBar.tsx)
and [step logic](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/chat/threadFind.ts)
also existed in the pre-port Dreaming tree ec6317f6, with matching Git blobs
00928b80 and 98bff31c. This Rust implementation borrows the reversible,
keyboard-first interaction, not T3's cross-process search contract.

Run ui/tests/chat_find.py using the same Chromium, release server, dist,
revision, output and process_loopback fixture arguments as core_journey.py.
The controlled case uses a 49,606-byte user message, a synthetic CLI reply,
both viewport widths, a backward text selection, thread exit, and actual
loss of browser pairing. It does not certify a native window or live model.

## Return after resizing

When you close Find after resizing, the same pixel may no longer show
the sentence you were reading. Dreaming remembers one visible text
position near the top of a user message or answer and tries to return
there. If the reader was over a tool or gap or the browser cannot
locate the text, Find keeps its original pixel fallback. The reference
point is relative to the visible top of the conversation, not any
part clipped above the window. The ends of the scroll area still limit placement.

The reference is [T3 reading position](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/lib/preserveReadingPosition.ts)
and the same pre-port blob 1f8b2fdd in ec6317f6. Unlike a general resize
observer, this point exists only while searching. It contains numbers
on the original paragraph, not a copy of your text. Resizing does not
trigger a jump. Closing Find consumes the point. A replacement transcript
or a switch discards it without moving focus back. No new shortcut.

Run ui/tests/find_return.py with the chat_find.py arguments. A real
paired renderer searches another line in the same long message, narrows
and widens the viewport, then checks the original passage after Esc and
the Close button. One control applies 150% CSS scaling in Chromium;
another disables browser caret hit-testing. Neither simulates a native
Windows window, WebView2 zoom command or physical DPI setting.

## Quote an answer without leaving the reader

1. In a completed direct chat, find a phrase in an answer. Choose the
   reply arrow **Quote matching line** in the search bar.
2. Check the exact line in the preview. **Cancel** or **Esc** returns to that
   match. **Insert in draft** adds the line at the caret, or just after
   your selection without replacing it. The original position in the
   conversation is restored.
3. The text is editable and not sent. **Undo** or Ctrl+Z reverses this
   insertion before the next draft change. Only a regular, explicit Send
   hands the visible draft to the provider.

This is a plain-text reference with an assistant label and an untrusted
text boundary, not an authority grant. It does not attach a hidden
transcript, file, internal identifier or clipboard payload. It quotes the
source line, not just its wrapped portion. Only nonblank lines up to
2,048 UTF-8 bytes without hidden directional controls are eligible.
The combined draft and quote must fit in 64 KiB. No silent truncation.
The source must still be the displayed assistant message. A revised
draft, changed selection, replacement editor, withdrawn access or a
different conversation cannot receive a stale insertion.

T3's [reply control](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/chat/TimelineAssistantRows.tsx)
was also present in pre-port Dreaming ec6317f6 (blob cf3796d7). Instead
of a structured citation about the whole response, this Rust path
deliberately previews and inserts just the line the reader found. It
does not implement thread forks, side chats or sending by citation.

Run ui/tests/chat_quote.py with the same arguments as chat_find.py.
The paired browser checks both roles, explicit activation, cancel and
native close, narrow-screen keyboard insertion after a Unicode selection,
undo, changed editor value and loss of browser authorization. The process
is scripted and no native Windows or live model result is implied.
