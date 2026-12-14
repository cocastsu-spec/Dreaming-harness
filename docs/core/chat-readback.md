# Streaming without repeatedly transferring settled transcripts

Authenticated browser reads of `GET /api/v1/chat` can opt in with
`x-dreaming-chat-prefix: v1`. The first response is complete. It includes
`messagePrefix` with an opaque `id`, a message count per returned thread
and `reused: false`. Only this in-memory representation is reused; it isn't
a persisted cursor, session credential, cache validator for other routes,
or a way to discover other projects.

On subsequent reads, the browser sends the ID in the same header. While
holding the existing history lock, the host compares it with a digest of:

- a fresh per-host random scope and the current project;
- the ordered thread, turn, provider and supervisor identifiers;
- every message except the replaceable assistant tail of a running turn.

Only on equality does the host set `reused: true` and omit exactly the
specified messages. A growing tail is sent whole, not as an offset from
an earlier event. Tool, turn or project changes, restart and terminal
transitions can cause a full read. The host always sends current controls,
approval, grants, provider state and inbox. Existing session, origin, host
and no-store checks are unchanged. No data is added to event hints.

The client checks the host key, scope, ordered thread identities and
counts before applying a compact response. A missing or inconsistent
base never replaces the existing transcript; Refresh requests a full
read. Requests without an opt-in, unrecognized values, repeated headers
and command receipts keep the original full format. The desktop renderer
does not opt in in this increment.

## Reproduce with an isolated process fixture

Use the locked server and release WASM build from [P20](a5-p20.md).
Run the following with a local sandbox-capable Chromium executable. The
browser tests use a synthetic provider, not a live account or a WebView.

```sh
cargo test --locked -p dreaming-server --lib native::prefix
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
ordered text, stale-turn fallback and rejection after cookie removal. The
two-tab test additionally delays a real read across completion. These are
functional checks; run the separate uninstrumented P20 workload for timing.
