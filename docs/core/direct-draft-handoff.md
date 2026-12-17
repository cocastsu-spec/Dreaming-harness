# Draft from this message

This is an explicit **text handoff**, not a Pi native session fork. From a
settled read-only Direct chat on the private Desktop view, use **Draft from
this message**, pick a recent user message, and review the selected text and
eligible earlier dialogue. If you want that earlier dialogue included, check
the option to add it as visible quoted text. **Open unsent draft** does not
send anything.

The source chat, draft, and selection remain recoverable. New chat must have
an empty draft slot. A nonempty slot is not overwritten. The new draft needs
an explicit provider choice. It uses the normal new-thread Send affordance
only when the owner later requests it. A source session, model, reasoning
choice, destination, access grant, profile, approvals, tool/peer/system
entries, and all later messages do not transfer. No database record is
created, and no fallback to the old chat or retry happens.

The private host must verify ordinary direct-owner history **before it
returns any choices**. The stored native request/selection receipts must fully
account for the append-only user messages. Known historic Relay
senders/recipients/attachments, including completed or disabled records,
any peer or unknown-role entries, and unproven legacy or over-limit histories
are not offered. The host never derives authorship from message wording.

The picker considers at most 24 eligible user messages among the last 128
rows; the host applies the exact same bound to review and confirmation.
A selected message must be nonblank and fit in 16 KiB as UTF-8. At most
8 eligible earlier user/assistant messages among the preceding 64 raw rows
are shown, with a combined 8 KiB text cap; items that cannot be copied
safely are reported by the omission count. Selected text is not truncated.
The editor shows exactly the resulting plain text. Quoted context does not
become a separate system prompt or authorization.

The same-owner, same-project Embedded route accepts only readbacks for
verified choices, preview, or confirmation. It verifies the registered project, desktop workspace epoch, exact
settled turn, archive revision, selected index/bytes and confirmation digest.
The renderer rechecks the view and empty draft slot when it uses the reply.
Restart, cancellation, permission/desktop view change or intervening mutation
cannot reuse the pending reply. This route is not present on the paired
HTTP application, even for a valid browser session. Workspace and provider
contracts, the durable source conversation, and normal Send are unchanged.

Design reference only: Pi v1.10.0 at
[23b38e60](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/packages/coding-agent/docs/sessions.md#choose-how-to-branch).
Pi keeps a real session tree and native branch identity; Dreaming does not
claim those effects here.
