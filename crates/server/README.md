# Local Dreaming host

Starting the [standalone host](../../README.md) does not by itself start a
model. Local planning and [direct chat](../../docs/core/a3-direct.md) are
separate. An authorized local browser can request a direct turn using a
configured native provider. The host reads absolute executable paths from
`DREAMING_CODEX_BIN` and `DREAMING_CLAUDE_BIN` at service creation. Use
only trusted CLIs outside the project. A configured executable does not
prove a valid sign-in, available quota or a successful turn.

Pairing authorizes access to this service, not a provider login. A direct
send can contact the configured provider and may include project context.
Browser pairing cannot grant workspace-edit mode or use the private desktop
Git status route. See the [provider policy](../providers/README.md).

The [Windows desktop app](../../desktop/README.md) embeds this service behind a
private protocol. The following standalone commands are for **browser mode only**.

1. In the Rust workspace use stable Rust with wasm32-unknown-unknown, and
   wasm-bindgen-cli 0.2.130 on PATH. Run `sh ui/build.sh` then
   `cargo build --locked -p dreaming-server`.
2. Choose a private data directory outside the project, preferably a new child
   of a private, empty application folder. Never use T3 userdata. Use the local
   project as the second argument and the trusted output of the build above
   as the third. All paths should be absolute.
3. Run `target/debug/dreaming-server DATA PROJECT DIST` in a private terminal
   or trusted parent pipe. The first line contains the loopback URL and a
   one-use pairing code. Never log, share or put this code in a URL. Open the
   URL and paste the code into the pairing field within ten minutes. The
   session lasts up to eight hours, ends at server restart, and does not
   sign in to a provider or pair a remote device. Use a trusted host
   and browser profile; do not run untrusted localhost servers alongside it.
4. Select New mission, choose Local planning, enter the objective and start. Wait for the server
   to show Planning, then Stop. Stop cancels unclaimed planning intents
   atomically. Exit the owning process with Ctrl+C and relaunch with the same
   paths to confirm history and generations survive a fresh pairing.

The owner command path checks the exact project and request identity before a
single SQLite mutation. Stop compares mission revision and generation, not the
workspace revision. A duplicate command reads back the latest projection.
No raw agent actions, completion receipts or grants can be submitted through
this API. Profile editing uses the SLP owner-payload contract. Only an eligible
planning profile may start here; native admission is separate.

Revision hints: GET /api/v1/events is a same-origin, owner-authenticated
EventSource for this local workspace. The first data event always contains
the latest committed revision as decimal text; its id is the same number.
A successful new command publishes only after commit. There are no events
for retries or failed commands on that revision channel. The same stream
can send a separate `chat` hint without an event ID. It carries no message
body and does not advance the workspace revision. Read the authenticated
chat snapshot for the current state. Slow tabs coalesce; reconnect reads
current state, not a replay log. Never infer status, grants, model activity or success from
a hint. Refresh the authorized workspace to learn what changed.

There are four stream slots per host, independent of command admission. Extra
subscribers get HTTP 429. Streams end at the original session deadline; they
do not extend the eight-hour session. Keep the project and pairing isolated
as described above. The stream is not intended for cross-origin access.

Native diagnostics: profile.preflight accepts only profileId and profileVersion
inside a normal owner command with workspace expectedRevision. It records
one historical check per current native Lead profile. A rejected diagnostic is
not a failed HTTP transaction: a valid request stores a blocked result under
CAS. A stale, forged or wrong-project command changes nothing. Duplicate request
IDs do not re-check. Use a fresh request to check again. Editing or archiving a
profile invalidates the old result.

The checked revision, role/configuration scope and transport status describe
the time of the check. Counts describe host-validated inputs, not delivery.
No decision grants Start, creates a Mission, sends bytes, changes a planning
profile or schedules a native effect. Even ready_for_recheck requires separate
admission and revalidation at actual handoff. The local launcher installs no
native witness. It must return blocked. An embedded host, not HTTP, may provide
a non-persistent DiagnosticBinding and an existing authenticated writer under
an independently held exclusive lease. Clear the binding before releasing that
lease. Restart preserves check history but not the live host binding.

Only a trusted embedded host may register an approved, clean, linked Git
worktree with the checkout broker. An assertion of exclusive access in the
profile or lease metadata is not sufficient. The host wraps one acquired
Custody in DiagnosticCheckout and keeps a shared Arc for explicit teardown.
The binding must match the canonical project path, owner, project, task,
generation and worktree ID. The broker's OS lease stays held through the
transaction. For a fresh matching request, inspect Git before opening the
write transaction; recheck the held marker, scope and deadline under CAS.
Replays and stale revisions do not inspect Git. A failed fresh observation
invalidates this lease, even if the worktree becomes clean again.

After detaching the transport and independently establishing quiescence,
the last Arc owner calls release with the exact scope. An unexpected drop
leaves an uncertainty marker requiring explicit broker reconciliation.
This cooperative lease is neither a sandbox nor a ref lock, and cannot
prevent an unrelated program from editing the checkout. The disposable
Git fixtures exercise diagnostics only, not a live provider or launch.

An attached Mission Supervisor sees no activity by default. The paired owner
can use `supervisor.observeMission` with the exact `missionId`, current workspace
`expectedRevision`, Supervisor generation and payload `{threadId, observe}`. The
server samples only that Mission's local SLP status on opt-in, re-enable and
committed lifecycle changes. The cursor identifies the Mission revision, not
an agent event stream. Disable pauses collection; revoking consent hides the
recorded status. This grants neither a message route nor a native launch.

The standalone host has no Cockpit grant. An embedding host can bind a
read-only `RouterFeed` to the owner and exact project. Keep the writer on a
separate blocking worker, call `install_router` with the reader, and drop
the writer on revocation. A workspace read never refreshes upstream. Use
Refresh to observe updates or revocation: this ephemeral view can change
without a new Mission or workspace revision. Restart requires a new grant.

The paired profile editor reads transport hints and the current authorized
catalog with `POST /api/v1/profile-options`. The editor can request a local
checkout with `POST /api/v1/worktrees` on a trusted primary Git project.
Use a trusted Git on PATH and a private writable parent of the data directory.
The server generates a new `dreaming/profile-…` branch at committed HEAD and a
`dreaming-…` sibling of the data directory. Uncommitted edits are not copied.
The client supplies only the project ID, revision and a fresh request UUID,
never a branch or filesystem path. An existing matching checkout is returned
on retry. If the result is uncertain, reload the list before creating another.
Only unlocked linked worktrees are offered. Git checkout filters, a non-Git
project or missing HEAD disable creation. Use Git to manage created checkouts;
closing the editor does not remove files. The profile stores an opaque proposed
ID, not a launch grant or a custody lease.
