# Supervisor and peer delivery

The paired owner can attach a private Supervisor to one local conversation or Mission. Its model runs without tools in a fresh working directory. Each turn receives the private history since the latest configuration change, the current question and the allowed source window. The private conversation remains visible after disabling or changing the grant. A new grant does not carry old private model context forward.

The host uses the same origin and owner cookie as native chat. All commands are POSTs under `/api/v1` with a project ID and unique request ID. Retry the same body and ID after losing a response. Read `/api/v1/chat` for current threads, Supervisors, source observations and inbox receipts. Native sessions stay private.

- `/supervisor/configure` sets the source thread, optional Mission ID, provider, optional model, system prompt, enabled state and independent transcript, tool, file and send grants. Use generation 0 to attach, then the returned generation for changes. A Mission also requires the exact selected actor IDs. Configuration changes interrupt only the Supervisor. A revoked grant blocks subsequent delivery. A provider may already have received an in-flight frame.
- `/supervisor/send` accepts a question for one enabled attachment and generation.
- `/messages/send` is an explicit one-exchange grant. The selected sender composes one question for a specific recipient. The host waits for an active recipient to finish before sending. The answer returns to the originating session for one final summary. No content can authorize another exchange. Cockpit-pinned chats are excluded. A Mission role instead receives the question at its next authorized turn and can return one optional answer alongside its ordinary result. This never starts a Mission role or changes review authority.

Native delivery marks a successful pipe write as delivered and a correlated completed turn as consumed. A remote receipt is the peer's report. Restart cancels pending exchanges and keeps ambiguous sends for inspection. It never resends them automatically.

## Local external connection

The bridge is off unless the host operator configures all four environment variables. Use only a trusted executable dedicated to one fixed session. The host checks for a local, absolute native executable outside the project and data root, pins its file identity and runs it with a private inherited pipe. This is process authentication, not a sandbox for untrusted programs.

| Variable | Meaning |
| --- | --- |
| `DREAMING_PEER_BIN` | Absolute executable path |
| `DREAMING_PEER_ID` | Stable, non-secret link ID |
| `DREAMING_PEER_SESSION` | Non-secret logical ID for the preconfigured peer session |
| `DREAMING_PEER_PROVIDER` | `codex` or `claude` |

When the host reports `externalAvailable`, select recipient `external`. The external harness must accept `--dreaming-peer-stdio` and implement the private `dreaming-peer/1` protocol in [bridge.rs](../providers/src/mailbox/bridge.rs). It advertises publish, receive and consumption receipts. The host replies with negotiated capabilities and one scoped offer. The peer reports delivered and consumed for that exact ID and attempt, then returns one correlated reply. It cannot choose another target. The host persists the reply before acknowledging it. The exchange has a 90-second deadline.

The [controlled integration test](tests/supervisor_loopback.rs) runs both provider protocol fixtures, the external process and the paired router. Run `cargo test --locked -p dreaming-server --test supervisor_loopback`. It verifies transport behavior only. A live model, proprietary peer product or general MCP compatibility requires separate qualification.

## Direct role questions (v1, paired owner API)

Use `POST /api/v1/messages/role` when a question must reach a particular role
without the sender model rewriting it. This is **not** a command, grant,
reassignment, extra Mission run, review or proof of impact. `help` can target
any supported role. `escalate` can target the Lead or private Supervisor, never
a Peer. There is no content-triggered forwarding or automatic retry.

Optional `roleAliasesV1` in `/supervisor/configure` names existing roles on that
attachment. Example for a Mission whose Lead and task owner are both selected:

```json
[
  {"name":"tech_lead","target":{"role":"lead"}},
  {"name":"ios-team","target":{"role":"peer","taskId":"task/β"}},
  {"name":"coach","target":{"role":"supervisor"}}
]
```

Use up to 64 unique keys matching `[a-z][a-z0-9_-]{0,47}`. Alias chains and
reserved names (lead, peer, supervisor, reviewer, external) are rejected.
Aliases do not change prompts, profile pins or grants. Reconfiguration replaces
the list; disabling clears it. Ordinary attachments can name only the Supervisor.

Example request (replace all example values with current owner-visible IDs):

```json
{
  "projectId":"p","requestId":"r-42","threadId":"mission:<digest>",
  "generation":7,"missionGeneration":3,"senderTurnId":"turn-1",
  "recipientThreadId":"eng-2","target":{"role":"alias","name":"ios-team"},
  "purpose":"help","prompt":"Which case changed?"
}
```

- Supply the attachment's source `threadId` and generation, plus the Mission
  generation for a Mission. A built-in target from the examples can be used
  directly instead of an alias. The recipient ID must independently match the
  resolved actor. Use a new request ID for new work; identical retries are
  idempotent. No session ID comes from the client.
- For private Supervisor advice, use the attachment's `supervisorThreadId` as
  recipient and omit `senderTurnId`. This starts one normal advisory turn.
- For Lead or assigned Engineer (Peer), enable `allowSend`, select the actor
  and complete an advisory turn first to establish the source binding. Supply
  its current `turnId` as `senderTurnId`. The host queues exactly one question,
  prefixed with `[operator help]` or `[operator escalation]`. Send only short,
  non-sensitive plain text (4096 bytes including prefix). The prefix is a label,
  never proof of authority. No private history or skill bytes are copied.
- The recipient may answer on its **next authorized turn**. The owner can read
  the receipt in the inbox and any answer in the private Supervisor thread.
  No new turn is guaranteed. While pending the sender is reserved to prevent
  session drift. If no further turn is expected, reconfigure the Supervisor to
  cancel; a restart also fences pending exchanges. Already-sent frames cannot
  be retracted. Delivery and consumption alone do not prove a changed outcome.
- This is a server API, not a new browser button. Run
  `cargo test --locked -p dreaming-server --lib --test supervisor_loopback`.
  Role-state tests use constructed rows; paired HTTP tests exercise a controlled
  stdio provider, not a production model, Windows or real user files.

### Design references

Reviewed [LangGraph Supervisor handoff isolation](https://github.com/langchain-ai/langgraph-supervisor-py/blob/88859b34017ac3569bbd4a3092c7e77593a0a960/langgraph_supervisor/handoff.py)
(MIT) and [OpenAI Agents handoff filters](https://github.com/openai/openai-agents-python/blob/fc262f6f8ea2ad39d6f356f6a8149f5eb5da6ad3/src/agents/extensions/handoff_filters.py)
(MIT). Both informed the distinction between routing and shared history. Here
the host resolves a single allow-listed destination and sends only one question
through the existing Rust mailbox. No upstream code or dependencies were added.
