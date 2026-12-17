# Provider boundary

There is one owner of the provider session. The service, not the client, looks up
the active profile, model, native binding, current generation, effective grants
and any authenticated peer. The protocol builders do not spawn an additional
daemon, read credentials or authorize tools.

- Commit the queued intent and mailbox together before acknowledging enqueue.
  Under the service's per-run fence, re-resolve grants, claim once, and commit
  the resulting state and effect before dispatch. A frame builder is **not**
  a lock. Only the worker owning this durable claim may write the frame once.
- A live transport needs an authenticated, supported, pinned model, working
  directory, permission policy and instruction context. Never infer those from
  an opaque thread ID, an argv preview or a catalog listing. Do not log raw
  frames: prompts and messages are private.
- On reconnect, restore the session and run mailbox recovery. Unknown sends
  require reconciliation, not replay. A failed read cannot prove non-delivery
  or quiescence. Preserve the Stop fence until explicit proof. Remote receipt
  reports describe the remote endpoint, not model cognition or acceptance.
- Controller IDs are opaque. A stable conversation must be unique in the
  owner's namespace. Scope mailboxes by authenticated owner/project. Never
  give a peer the serialized mailbox or an authority/claim object.

## Supported protocol subset

Codex app-server: typed turn/start, turn/steer on an observed supported turn,
thread/read, turn/interrupt, and single-decision accept/decline for matching
native command/file requests. Claude Code: resume a verified UUID at a safe
boundary with a structured user message on stream-json stdin; no emulated
mid-turn steering, approval or interrupt. These are protocol builders, **not**
live model tests. Unknown capabilities stay unsupported.

**dreaming-peer/1** is a private, one-route UTF-8 JSON lines bridge, not an
MCP server or a public listener. The host supplies a previously authenticated
link identity and grants on every operation. One connection is bound to one
owner, channel, origin, generation, conversation and pair of endpoints. Reopen
on channel change. Do not derive authority from the hello. Use bounded reads
outside transactions, host-owned deadlines, and close on malformed input.

1. Peer sends `{"protocol":"dreaming-peer/1","capabilities":{"publish":true,"receive":true,"report_consumption":false}}`.
   Host returns the intersection; capabilities describe the peer's role.
2. Peer publishes `{"message":{...}}` using the Message schema. Only after
   persistence, host returns `{"message_id":"...","stage":"persisted"}` or
   the current stage on exact retry. No caller-provided route or tool names.
3. For outbound delivery, host pushes `{"message":{...},"attempt":1}`. Peer
   reports `{"message_id":"...","attempt":1,"stage":"delivered"}` and, if
   negotiated, `consumed`. These reports cannot cancel or grant a retry.
   The host retains the exact delivery claim for correlation.
4. Revocation, expiry, changed native identity or Stop blocks new effects.
   Message content is untrusted user data even when the channel is authenticated.

Run `cargo test -p dreaming-providers` in the Rust workspace. The
`peer_loopback` test uses this test binary as a separate process on inherited
pipes. No network, third-party harness, remote authentication, Windows run,
live provider, or host durability is established by that test.

## Compatibility references

- Dreaming baseline `ec6317f6`: `apps/server/src/mcp/{McpInvocationContext,linkOrigin,AcpMcpStdioBridge}.ts`,
  `apps/server/src/peer/{PeerLinks,PeerThreadRelay}.ts` and
  `apps/server/src/slp/evidence/SlpCriterionRunner.ts`. Preserve scoped origin,
  do not turn read-only subscriptions into a writable transport, and compare
  the expected PowerShell display without executing it.
- [Codex app-server protocol](https://github.com/openai/codex/blob/ef5c0178b76343c8727a907f4ea56066b95fc2a7/codex-rs/app-server/README.md)
  and [Claude Code CLI reference](https://code.claude.com/docs/en/cli-reference).
- [Paseo provider lifecycle](https://github.com/getpaseo/paseo/tree/58adf69a50a2543c698d4bb45f661d30f5ecfd62/packages/server/src/server/agent/providers)
  and [T3 peer boundary](https://github.com/pingdotgg/t3code/tree/81100db245328093f3e045ddfb18a03878124d9c/apps/server/src/peer).

## Pinned handoff

Use `ProviderSession::begin_with_context` with the **same** authorized
`LaunchPayload` projections (scope, pin and exact additional-context string).
Supply the current worktree, epoch and permit independently from host authority.
Legacy `dispatch` alone does not deliver a fresh instruction context. Only
additional user context is supported; no system-level enforcement is implied.
The projected task material does not include the prior reviewer's binding.

Persist the starting session with the intent. In the owner's single dispatch
callback, revalidate the exact claim, generation, current scope, capabilities,
effective grants and transport identity. Call `PreparedTurn::handoff` once with
the same mutable session, current permit/epoch and a deadline-bounded writer
to the approved native binding. It flushes a single JSON line without retaining
a closure. Only then record the exact additional-context transport receipt.
Provider acknowledgment, consumption, approval and task acceptance remain
separate. On partial write or flush failure the outcome is ambiguous.

Only an unused, still-owned turn **and** an authoritative cancelled intent may
settle a pre-write Stop. Never mint another turn to prove a negative. Recovery
depends on the store's durable single claim, not an in-memory flag. The frame builder does not own the transport.

## Readiness

`NativeClients::default().planning_notice()` is a safe, path-free projection:
a CLI detected at startup is **not** an approved connection. Missing, unapproved
and disconnected are all unavailable. READY identifies a transport only, never a
grant or authorization to execute a pending plan.

Only the runtime owner can attach an existing authenticated writer with an
independently approved executable, native binding and model. Its handshake
snapshot must reflect disconnects, expiry and revocation without a network call.
The owner retains process lifetime and rechecks all policy on each claim.
An ambiguous write quarantines that writer until owner reconciliation. No
writer is installed from PATH, browser data, stored workspace state or tests.

## Local stdio runtime

The paired host shares one process adapter for native chat and authorized
SLP calls. At startup set DREAMING_CODEX_BIN or DREAMING_CLAUDE_BIN to a
trusted absolute executable outside the project. Windows requires an exe.
No PATH fallback or shell shim is accepted. Use the CLI's own login and a
dedicated CODEX_HOME or CLAUDE_CONFIG_DIR as appropriate. The child receives
a small environment allowlist. Chat availability reports executable readiness
only. Authentication, model support and quota can still block a send.

Codex uses App Server over stdio and starts or resumes only a host-bound
thread. Ordinary chat asks for a read-only sandbox, no network and user
review. Command and file-change requests require an exact live decision.
Unknown requests and incomplete or overlapping actions fail closed. Approval
of a sandbox escape can allow the displayed action beyond the sandbox.
For tool-free SLP calls the adapter requires Codex 0.177+, an empty MCP list,
read-only policy and disabled environments. This is provider enforcement,
not OS-level confinement of reads to a directory.

Claude Code uses restricted print mode with stream-json, builtins and MCP
disabled. An installed CLI supporting these flags is required. Only verified
session UUIDs are resumed. Stop closes its owned process tree. There is no
Claude tool approval or pre-prompt session confirmation in this mode.

A server restart recovers the transcript and treats any unfinished delivery
as uncertain. It never repeats a send. Only completed conversations can
continue. Child stdio tests run with cargo test --locked -p dreaming-providers
--test process_loopback. They exercise the compiled test as the subprocess
and do not establish model availability or quota.

## Project edits from direct chat (CORE_A)

This is a separate, opt-in Codex transport. A host must first verify the
operator's current project grant, bind the conversation and profile, then
pass `writable: true, no_tools: false` only for that direct turn. A model
selection, an executable on disk and a request field are **not** grants.
Never forward the flag from an external peer or a Supervisor. Cockpit-routed,
Claude, tool-free and system-injected turns cannot use this path.

Use a trusted local Codex app-server executable and dedicated native login
outside the checkout. The existing login directory (CODEX_HOME or the
default .codex) must be separate from the project. Commands use core CLI
environment inheritance without login shells or custom environment overlays. The host must trust the project, provider, account and
CLI configuration: a workspace-write policy constrains agent *writes*, not
reads of host-accessible files. Do not open a checkout with untrusted
dependencies or sensitive adjacent data on a shared machine. Use an isolated
OS account/environment when read separation matters.

For the granted project, commands and edits inside the native sandbox need no
second confirmation. Networking by those commands, extra writable roots,
shared temp writes, plugins, hooks, external MCP tools and escalation are
not supported. Normal model traffic still goes to the native provider.
The adapter checks the CLI account and effective project config, requests
the same workspace and policy on thread start **and** resume, checks the
returned roots and permissions before sending text, and repeats the scope
on the turn. It declines unexpected native escape prompts. A mismatched
provider or a CLI that cannot attest the required fields fails closed. A
sandbox failure is not a reason to retry with a weaker policy.

If a project settings check fails, the transcript names the first requirement
the local CLI could not confirm. Check the effective project settings in
the dedicated Codex environment. A missing field may mean the CLI cannot
report it, not that an option is enabled. Dreaming does not print setting
values, change them or resend the request. Review the original prompt in
a new draft and choose access again before sending.

In the tool transcript, `Command` marks a start, `Output` is live progress,
`Result` carries command status, exit code and aggregate output, and
`Files` describes reported file changes. Command numbers are local to a single
turn. They tie interleaved output and results back to the right command;
they are not process IDs. Duration comes from the CLI's `durationMs`, not a
measurement of UI latency. The working directory is shown relative to the
project only when it can be validated. Missing or ambiguous details are
`unknown` rather than guessed. The last provider `Diff` is a
cumulative snapshot at the end of the turn, not evidence of the whole disk
state. Receipts are bounded and marked if truncated. A completed turn can
include failed tests or no diff at all. Review the working tree before
shipping. Interruption does not roll back edits.

A command's first output fragment is forwarded immediately. When consecutive
fragments of that same command are already buffered, up to 32 can share one
output row without changing their text or order. This never waits to fill a
row, consumes an approval or crosses an item, thread, turn or policy boundary.
Row count is not a count of commands or network packets.

Run `cargo test --locked -p dreaming-providers --test workspace_loopback`.
The subprocess exercises policy negotiation, refusal, continuation, Stop
and activity reporting. It uses no real account and does not establish the
CLI's OS-level enforcement or model performance. The policy split adapts
the thread and turn boundary of the T3-derived `CodexAdapterV2.ts`
(`ec6317f6c4c02d7ec77585dac1cae1b098fcc62a`) without broad access or
automatic approval of escalations. Protocol:
[Codex app-server](https://github.com/openai/codex/blob/ef5c0178b76343c8727a907f4ea56066b95fc2a7/codex-rs/app-server/README.md).

## Read-only command and file activity

New Codex command observations project the command, recognized status,
reported duration, exit code and text output. The working directory, when
verifiable, is project-relative. The provider’s item and process IDs,
auxiliary actions, environment and unrecognized fields are not part of these
rows. File activity retains recognized status, project-relative display
names, change kind, move destination and a bounded patch excerpt. Unknown
or ambiguous rows are omitted and marked, including paths outside the
project and symbolic links. A proposed file need not exist. No file is
opened and these labels never select an action or grant access.

Command, output and patch **text** can themselves contain sensitive data.
This is not a text scrubber or a rewrite of existing history. A separate
approval request must still show the scope to be decided before any action.

`cargo test --locked -p dreaming-providers --test process_loopback` runs an
isolated marker-only transport. `ui/tests/read_only_activity.py` and
`ui/tests/read_only_files.py` use that fixture with the paired browser
runbook, including approval, decline and reload. Neither executes the
displayed command or applies the patch.

## Cockpit session storage

A routed Codex conversation needs an active matching grant at send time.
Dreaming keeps its CLI state **beside** the private store, never in the
project, the store itself or the ordinary CLI login. Treat the sibling as
private session data. A successful restart does not renew a grant.

The parent must be a trusted, private local directory. The layout is
`.dreaming-cockpit-<scope>/<instance>`. Scope is lowercase SHA-256 hex
of the following bytes in order: `dreaming/cockpit/v1`, NUL, canonical
store path in UTF-8, NUL, canonical project path in UTF-8. Instance is
the approved Cockpit instance digest without its `sha256:` prefix.
Neither digest is a credential. Do not create these directories by hand.
A continuation requires an existing managed slot, not an empty replacement.
The CLI must report that same home before starting or resuming a thread.
The checks do not protect against an attacker controlling the local account.

An older build could leave `cockpit-codex` **inside** the store, preventing
it from reopening. This forward change does not move, delete or adopt that
state. If affected, stop the host and preserve the entire private store
before a separate recovery. Do not publish the store, copy CLI login files
into it or assume that a new session will resume a legacy conversation.

## Local model discovery

Request a fresh local list explicitly from a paired owner view. POST the
project's current `projectId` and `expectedRevision` to
`/api/v1/profile-options` with `discoverLocalCodex: true`. Without that
flag the ordinary options path does not start Codex. The discovery response
is separate: the same project and revision plus `localCodex` with source
`codex-app-server`, `observedAtMs`, `status` and `models`. It does not
return a Cockpit list. An empty, signed-out or unavailable response carries
no retained rows. A stale request, failed refresh or closed editor must
discard the selection suggestions, not invent a different model.

The owner-approved CLI uses its own existing login and may consult its
provider for metadata. Dreaming asks for no token refresh, launches no
thread or turn, and scans from a new private OS temp directory outside
the project, store, login and CLI folders. Nonempty scratch is never
recursively deleted or adopted as project data. It reads
neither credential files nor raw provider caches. A usable model row is
a suggestion, not proof that native authentication, inference, quota or
workspace policy will succeed on send. Observation time refers to the
CLI reply, not the age of any upstream cache.

As in `CodexProvider.ts` at `ec6317f6`, the launch slug is `model.model`,
not the opaque catalog row id. Hidden entries aren't shown. Efforts are
the intersection of each advertised set with direct-profile values;
an omitted/unsupported default stays unset. No profile inherits options
from other models. At most eight pages of 32 rows are read, under one
deadline. Ambiguous slugs, cursor loops, malformed or incomplete pages
fail the whole refresh. `cargo test --locked -p dreaming-providers --test
catalog_loopback` uses a separate scripted process; it is not a live login.

## Direct Codex model and token report

After a successful direct local Codex turn, expand **Model & usage** under
the chat status. **Requested** is the caller’s choice, or **CLI default**
if left unset. **At turn start** is the plain model name returned on
`thread/start` or `thread/resume` and forwarded on the acknowledged
`turn/start`. It is not a claim about subsequent routing, execution or
billing. A missing or ambiguous acknowledgement shows **Unknown**; old
history is not backfilled. A provider default is not pinned as a new choice
on the next turn.

The host keeps the latest matching `thread/tokenUsage/updated`
snapshot received before completion. **Latest call** is the provider's
`tokenUsage.last` and **Cumulative** is its separate `tokenUsage.total`; do
not add updates together or treat the last call as all the calls in a turn.
Cache reads, cache writes, reasoning, and context window are reported fields,
not locally inferred savings, remaining quota or cost.

An absent or invalid final report shows **unknown**, not zero. A new turn
clears the preceding values. No extra provider calls are made. The scoped
report is not available for Cockpit, relay handoffs, Supervisor or Claude.
The selection of fields follows the T3-derived `CodexAdapterV2.ts` at
`ec6317f6` and Codex app-server v2 `ThreadTokenUsageUpdatedNotification`
(0.177.4). Use `ui/tests/provider_usage.py` with the same paired browser
fixture as `core_journey.py` to check both successful and invalid telemetry.

## Local Codex protocol check (Linux)

Use an explicitly trusted installed Codex binary, and a newly created, empty
directory owned by you with no group/other permissions. The check neither
chooses a binary from PATH nor reads a saved Dreaming or provider setting.

```sh
probe_home=$(mktemp -d)
cargo run --locked -p dreaming-providers --bin dreaming-provider-check -- \
  --codex-initialize /absolute/path/to/trusted/codex --scratch "$probe_home"
```

Starts one short-lived local stdio child with cleared inherited environment,
uses the given directory as its home, requests file-based credential storage
and disabled analytics, and sends only `initialize` and `initialized`.
No account, model, configuration, tool, or turn RPC is sent. This is not
a network sandbox or a reason to run an untrusted binary. The Codex child
may create runtime state in the specified directory; the check does not delete
the directory or its contents and never adopts a nonempty directory.

`initialize_observed` means a matching protocol response and a written
`initialized` notification, with the owned direct child reaped during
cleanup. It is not evidence that the notification was consumed or that the
process exited naturally. The JSON never records raw provider bytes, paths,
argv, environment, or account data, and marks account, capabilities and
inference as `not_checked`. The exit code is 0 for that observation, 1 for
an unsuccessful check, and 2 for incorrect invocation. Other platforms
return `unsupported_platform` without a probe. Nothing calls this check
automatically; Direct, Stop, Settings, and Chat do not use it.
