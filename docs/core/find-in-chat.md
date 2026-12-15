# Find in chat

When a direct chat has finished, choose the magnifier next to the model.
If the conversation region has focus, Ctrl+F (Cmd+F) also works.
Use **Enter** and **Shift+Enter** to visit the next or previous occurrence.
The arrows wrap. Escape in the search bar returns to your original reading
position, without sending or replacing a draft. Closing the bar does the
same thing. Search your own messages and the displayed answers here; use
Ctrl+K for titles, or **Find a file in this diff** for a patch.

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
