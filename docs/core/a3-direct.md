# Direct coding without a Mission

Open a trusted project, then choose **New chat** (Alt+C). Type a request and
use **Send message** (Ctrl+Enter or ⌘+Enter). This is a direct conversation.
It does not require a Mission, SLP, or a Supervisor.

## Choose the recipient before sending

- **Codex:** choose **Local models** to run an explicit metadata lookup with
  the configured local Codex CLI. Pick a model, then a supported reasoning
  effort. Changing models clears the old effort. A model with no listed
  efforts offers the default only. The CLI default is not a guarantee that
  the account can run a particular model.
- **Enter ID** returns to manual entry. Use it deliberately if the list is
  empty or a previously entered model isn't listed. Check the typed ID and
  effort before sending. A lookup never sends the draft or switches it to
  another provider.
- **Codex via Cockpit** uses a different source: the current router instance
  and its eligible models. In a paired browser, if a refresh withdraws the
  selected reasoning effort on an unsent draft, choose **Default effort**
  or one of the remaining levels. The old choice is marked **Unavailable**
  while it is missing. The refresh does not submit the draft, switch routes
  or repin an existing chat. Cockpit times are shown in UTC.
- **Claude** uses its own CLI, not either model list.

On Windows, choose a trusted executable under **Providers** for this
project. Sign in separately. Alternatively, set `DREAMING_CODEX_BIN` or
`DREAMING_CLAUDE_BIN` to an absolute executable path outside the project
before launching Dreaming. Follow the [provider policy](../../crates/providers/README.md).
An executable, a listed model, a working subscription and a successful turn
are different observations.

## Read, edit and decide

Direct chat starts read-only. On [Windows desktop](../../desktop/README.md),
select a project with Ctrl+O, then **Project → Allow project edits…**.
Confirm the folder in the native window. Choose **Edit project** on a new
direct Codex chat. **Check access** only reads the current grant. A saved
workspace Engineer profile replaces separate model and effort overrides.
A browser session cannot grant project edits.

The editing grant allows commands and file changes without per-command
confirmation inside that policy. It does **not** confine reads to the
project. The provider can receive file contents accessible to your account.
Check the working tree and tests yourself: a displayed tool result or
reported diff is not independent verification. Reopening the service or
switching projects clears the grant. Reconfirm access before continuing
a saved editing thread.

While a direct Codex turn is running, open **Codex plan** if it appears.
It shows the latest steps the CLI reported, not verified results or an
approval request. The checklist is hidden during decisions and is not
saved to the transcript. A turn can run without a checklist.

When the provider asks for approval, read the command, working folder and
request details. **Approve once** and **Decline** record a decision for
that request, not whether the command actually ran. If Codex changes or
withdraws a pending file proposal, do not rely on the old approval prompt.
Dreaming declines stale proposals. Ask for a fresh one to review.

In direct Codex chat, **Stop turn** requests an interruption. The message
**Interrupt requested.** is not confirmation. Check the final status before resending:

- **interrupted** after delivery means Codex reported an interruption.
  Dreaming can also stop a request locally before sending it.
- **completed** can arrive after Stop. Codex reported completion, not
  cancellation.
- **failed** after a disconnect does not confirm cancellation. Read the
  failure message and inspect the working tree before trying again.

Stopping does not undo commands or file changes.

The note “Codex reported that it compacted the conversation context.”
does not say which details the model retained. Without this specific
note, compaction status is unknown.

## Review results before you commit

**Turn completed** means the provider finished replying. In a direct
Codex editing chat, check the reported command counts separately. An early
failure can remain in the record even after a successful rerun.
**Show last failure** jumps to the reported exit code and output.
For several failures in that turn, use **Previous** or **Next** beside
the result, in the order the results arrived. Press **Tab** to reach
these controls. **Esc** returns to where you started reading.
When one short, single-line command in this turn matches the failed
command number, Dreaming shows its text beside the result. Reading it
does not run it again.
**Latest diff** opens a reported patch. Missing counts are not proof of
success.

- For eight or more recognized files, choose **Find a file in this diff**.
  Type part of a path, not a line of code. **Enter** opens the first match,
  **Shift+Enter** the last. Use **↑** and **↓** to move between matching
  filenames. With a filter active, **Esc** returns from a file to the
  search box; press it again to clear the filter.
- In a completed editing chat with a patch, **Focus review** folds the
  message box without sending the draft. Permissions remain visible.
  **Show draft** brings back the text and selection.
- With no filter active, **Esc** inside a jump target takes you back to
  the prior reading position and restores the message box.

To check the working copy independently on Windows, no provider is needed:

1. Open a trusted Git checkout with **Ctrl+O**.
   Choose **Project → Allow local status…** and confirm the folder.
   This grants no editing access.
   **Allow project edits…** does not grant this separate permission.
2. In a direct chat or **New chat**, wait until the project is idle and
   select **Check Git changes**. Read the **Staged** and **Unstaged**
   columns. A file can appear in both. This check neither stages files
   nor sends results to an agent.
3. Compare the snapshot with the reported diff. For example, three matching
   names among four displayed files do not prove who edited any of them,
   or that their content matches. The list covers the project, not just
   this chat. At most 64 paths are shown. An omitted count means some
   changes are not listed. If status is unavailable, inspect the checkout
   with a trusted Git client.
4. Check again after making changes. Revoke inspection with
   **Project → Disable local status**. Browser preview cannot perform this check.

## Recover without replay

| What you see | What to do |
|---|---|
| Sending, or waiting for confirmation | You can edit the draft. It is not a queued second message. |
| No confirmation | **Refresh chats** before sending again. The missing reply does not establish failure. |
| Completed | Continue the same thread. Start a new chat to change its settings. |
| Failed or interrupted, with text typed in flight | **Copy to new chat** preserves the unsent text. It won't overwrite an occupied New chat draft. |
| Failed or interrupted, with no unsent edit | **Draft with …** copies just the last user message into a fresh draft for that recipient. No session history, stale model, profile or edit mode is copied. A Cockpit draft needs a current model. Inspect any partial changes before sending. |

Drafts and text selections live in the current page, not persisted history.
Copying a request does not send it. A project switch, reload or access loss
can discard unsent text.

## Data flow and verification

The authenticated workspace identifies the project and revision. The direct
composer uses `GET /api/v1/chat` for threads and provider state. Local lookup
posts to `/api/v1/profile-options` with that project, expected revision and
`discoverLocalCodex: true`. A stale response cannot replace a newer choice.
The chat command endpoints are `/api/v1/chat/{send,approval,interrupt}`.
The Rust host checks the recipient, session, grant and any profile pin.
Update notifications prompt reads; they are not command acknowledgements.

Use the [paired browser runbook](../../tools/qualification/BROWSER.md) and
the same locked release for each check. With its isolated process fixture,
run `ui/tests/native_chat.py` and `ui/tests/chat_controls.py` using the
runbook's browser flags and separate output folders. For
`ui/tests/chat_models.py`, build the separate `catalog_loopback` test
executable and export it as `DREAMING_CATALOG_FIXTURE`. Verify the model
list, provider changes, retained drafts, approval decisions and absence
of an automatic send. These tests exercise the browser and controlled
subprocesses, not a live provider, native WebView2 or a latency guarantee.

### When a Cockpit check expires

A routed draft stays on its selected route. An old catalog or quota
observation is not permission to send. If the choices disappear, use
**Refresh workspace** to read the host's current observation. In paired
browser mode you can also choose **Refresh Cockpit**. Recheck the choice
before sending. A check neither switches to a local CLI nor starts a turn.
Historical model pins describe earlier turns, not current permission.

The optional host display budget (`displayForMs`) can only shorten the
lifetime of an admitted snapshot. It is bounded by the read grant, refresh
window and usable quota age. The renderer subtracts time spent waiting for
the reply. It does not guess validity from workstation time, poll for a
grant or treat a local timer as evidence that the upstream revoked anything.
A missing/expired budget on a catalog, or a denial, removes live options.
A revocation at the upstream becomes visible on the next host observation;
the host remains responsible for authorization on every send.

If Cockpit expires while you choose a direct provider or effort, the
direct choice is not changed. Choosing an expiring route never falls back
to a local provider. If the displayed destination and the pending request
disagree, Dreaming keeps the draft and asks you to choose the provider
again before you can send. A check that returns after leaving the panel
may invalidate the older observation; check again to see current options.

Exercise `ui/tests/cockpit_revocation.py` with the same isolated fixtures as
`cockpit_effort.py`. Set `DREAMING_EXPIRY_CASE` to `expiry`, `profile`,
`denial`, `detached`, `actor`, `effort`, `routed` or `mismatch`. The denial
case holds an earlier authorized read and releases it unchanged only after
a real loopback denial. The recipient cases delay the event or deliberately
drop it and intercept proposed sends before any command leaves the browser.

### If a conversation's pinned model or effort disappears

A completed Codex chat keeps its original settings. When that combination
is no longer offered but the **same** Cockpit instance still offers a valid
route in paired mode, type the follow-up and choose **Copy to new Cockpit
chat**. Only the unsent text is copied. Your original conversation and
draft stay intact. Choose a current model and review the reasoning setting
before sending. This does not continue the old session or give the new one
a profile, tools permission or edit access.

An occupied New chat draft is not replaced. If a provider choice is
unresolved, choose a provider in **New chat** before returning to copy.
If the connection has expired
or a different instance is active, check Cockpit rather than sending to a
substitute. The paired fixture in `ui/tests/cockpit_followup.py` uses
`DREAMING_FOLLOWUP_CASE=model|effort|occupied|revoked|ambiguous`. Its second proposed
send is intercepted before delivery, not counted as a provider run.
