# Streaming without repeatedly transferring settled transcripts

Authenticated browser and private desktop reads of `GET /api/v1/chat` can opt in with
`x-dreaming-chat-prefix: v1`. The first response is complete. It includes
`messagePrefix` with an opaque `id`, a message count per returned thread
and `reused: false`. Only this in-memory representation is reused; it isn't
a persisted cursor, session credential, cache validator for other routes,
or a way to discover other projects.

On subsequent reads, the browser sends the ID in the same header. While
holding the existing history lock, the host compares it with a digest of:

- a fresh per-host random scope and the current project;
- workspace revision and current edit availability, plus a generation
  advanced on private session rotation or any native grant change;
- the ordered thread, turn, provider and supervisor identifiers;
- every message except the replaceable assistant tail of a running turn.

The browser host admits at most one pairing. A new browser host starts
with an unrelated scope. Private renewal or a revoke/regrant cycle forces
the next read to be complete even when the transcript did not change. No
secret enters a prefix or hint. Access checks still precede every read.

The host fingerprints settled bodies of 4096 bytes or more once. A private,
read-only string wrapper invalidates its lazy fingerprint on append. Changing
a body, a role or a timestamp changes the comparison; a literal is tagged
differently from a fingerprint. Neither the stored history nor messages sent
to a client contain a per-message digest. Cloning a message copies its cache
independently. Small bodies are compared as raw text.

Only on equality does the host set `reused: true` and omit exactly the
specified messages. A growing tail is sent whole, not as an offset from
an earlier event. Tool, turn or project changes, restart and terminal
transitions can cause a full read. The host always sends current controls,
approval, grants, provider state and inbox. Existing session, origin, host
and no-store checks are unchanged. No data is added to event hints.

An updated client that already displays a running direct assistant tail
may opt in with `v2:<slot>:<id>`. Only the first eligible tail in the
current ordered snapshot is nominated; the slot is a canonical decimal
u16, not a provider identifier or an omit count. The host checks the
ordinary digest first. If the named turn has completed, it can also
compare the same history excluding exactly its last assistant message.
The second comparison still includes every other settled byte, the turn,
ordered threads, authorization scope and revision. There is no lookup
cache, no loop over possible predecessors, and no incremental text splice.
A match sends the whole final answer and current metadata, plus `advance`
with the previous digest and slot. The new digest and counts include
the completed answer. Older readers receive the original full transition.

The renderer verifies that single-slot transition against its own prior
view. Other slots keep their admitted counts. Stopped, interrupted,
approval, Supervisor and Cockpit tails cannot advance this way.
Coalesced changes that alter the stable base fall back to a full read;
a lost response never advances the renderer’s cursor.

The client reuses the original immutable text allocation while comparing
a settled prefix to a new view; only the active tail is replaced. Releasing
the view releases those references. This is not an out-of-session cache.

The client checks the host key, scope, ordered thread identities and
counts before applying a compact response. A missing or inconsistent
base never replaces the existing transcript; Refresh requests a full
read. Requests without an opt-in, unrecognized values, repeated headers
and command receipts keep the original full format. The private desktop
adapter reconstructs only a recognized value for a previously admitted
chat read. It never forwards arbitrary renderer credentials or headers.

## Reproduce with an isolated process fixture

Use the locked server and release WASM build from [P20](a5-p20.md).
Run the following with a local sandbox-capable Chromium executable. The
browser tests use a synthetic provider, not a live account or a WebView.

```sh
cargo test --locked -p dreaming-server --lib native::prefix
cargo test --locked -p dreaming-server --features desktop --lib private_prefix
cargo test --locked -p dreaming-server --test loopback chat_prefix
cargo test --locked -p dreaming-web --lib chat::prefix
for test in chat_prefix chat_invalidation; do
  python3 "ui/tests/$test.py" --server target/release/dreaming-server \
    --dist ui/dist --chromium "$CHROMIUM" --out "/tmp/$test-$(git rev-parse --short HEAD)" \
    --profile release --revision "$(git rev-parse HEAD)"
done
```

The wire test observes actual requests from the WASM client, verifies
that live response bodies fit below the seed transcript size and checks
ordered text, stale-turn fallback and rejection after cookie removal. It
also aborts one compact response, verifies every displayed marker against
the full host transcript, and releases a stale GET after a new send. The
two-tab test additionally delays a real read across completion. These are
functional checks; run the separate uninstrumented P20 workload for timing.
