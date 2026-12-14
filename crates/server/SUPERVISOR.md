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
