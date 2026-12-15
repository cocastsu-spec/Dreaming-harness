# Direct desktop edits: v1 request preconditions

The direct composer submits the edit it showed, not whichever turn happens
to be current when the host receives the request. This applies to the
local Codex workspace-write path. No Mission, Supervisor or SLP exchange
is needed.

## Wire example

A desktop host with a current project edit grant adds `editScopeV1` to its
existing chat snapshot. The value is opaque, changes on restart and grant
or private-view rotation, and is absent without a valid edit grant.
It is not a bearer token. A status-only grant does not supply one.

For an existing completed conversation, POST `/api/v1/chat/send` with
the ordinary provider and profile pins, plus the scope and last visible
**host** turn ID. Neither value is a native provider identifier.

```json
{
  "projectId": "project-A",
  "threadId": "chat-A",
  "requestId": "unique-intent",
  "provider": "codex",
  "mode": "workspace-write",
  "prompt": "Recheck the invoice without editing.",
  "expectedEditV1": {
    "scope": "<copy editScopeV1 from the chat snapshot>",
    "previousTurnId": "last-visible-turn"
  }
}
```

For a new chat omit `threadId` and send `previousTurnId: null`. For a
continuation, a missing or wrong predecessor conflicts. The host compares
both values under the history lock before inserting a turn. A stale guard
returns 409; refresh, review the thread and grant, then explicitly decide
whether to send. Never replay automatically. A missing edit grant still
returns 422. A malformed envelope is not a fallback to an unguarded send.

The guard is a precondition, not part of the user's operation. A lost
acknowledgment can be reconciled with the same request ID and unchanged
intent after refreshing the scope or turn. An existing receipt returns
its selection and a current snapshot; it cannot launch a second process.
A changed prompt or target under the same ID still conflicts.

## Boundaries

- Ship the Rust host and Rust/WASM composer together. Older clients lacking
  the envelope retain legacy behavior, including no stale-view check.
  This is optimistic concurrency, not a security boundary or a file lock.
- The host still checks project identity, native grant, profile, provider,
  session state and writer exclusivity. Browser, Claude and routed Codex
  do not gain edit access. Neither this field nor a status scope authorizes
  a tool, and neither belongs in the provider request or transcript.
- The host turn and the provider's last native turn are different facts.
  This change does not pin external CLI changes, confer SLP permissions,
  or assert that the project files are unchanged.
- For consumers, correlate evidence by project, host thread, host turn,
  and turn-local command number. Reported commands, file changes and the
  final diff are provider observations. Check the working copy and test
  results independently; a successful reply does not prove the patch.

## Reproduce

On Linux with Git and Python at `/usr/bin/git` and `/usr/bin/python3`:

```sh
cargo test --locked -p dreaming-server --features desktop --test controlled_edit
cargo test --locked -p dreaming-web direct_edit_guard_tracks
```

The first test uses the real Embedded bridge, store, Git checkout, local
file edits and Python checks with a scripted stdio peer, not a live model.
It verifies a failing check, the three-file fix, the diff, a successful
check, restart with no grant, regrant, a same-thread follow-up and another
successful check. Reopening the store again confirms no duplicate turn.
The `--review-fixture` variant intentionally stops after the first restart
to preserve the one-turn transcript used by browser review.
