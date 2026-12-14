# Cockpit read model (D15 / D16)

The stock launcher has **no router configured**. A trusted embedding host can
install the read half of a feed before calling `dreaming_server::application`.
Neither the browser nor a profile can create a feed, select a network origin,
supply an API key, authorize a native client or start a worker.

## Host contract

1. Resolve the authenticated owner, canonical project ID, approved instance,
   exclusive Unix expiry (seconds) and opaque server-side credential slot.
   Verify the deployed product, protocol and permissions before activation.
   Never pass secrets through the UI, profile, query string or command line.
2. With the `https` feature, build `https::Https::new(approved_origin, slot, store)`.
   The bare HTTPS origin must be operator-approved, not a URL from a message.
   The store authorizes the exact origin and slot on every call. The client
   performs only the four GETs below; no redirects, proxy, special trust roots,
   usage writes or admin operations. Grant only the required reads.
3. Call `RouterFeed::bind(&grant, ttl_seconds, transport)` and install the
   returned reader with `Service::install_router(reader)`. The reader must
   match the current owner and project. Installation is not persistence.
4. Keep the writer on a host-owned blocking worker, **outside** the service
   lock and database transaction. `writer.refresh(None)` publishes a completed
   projection and returns the next eligible Unix second; failures shorten the
   retry interval to at most 15 seconds. The host schedules these calls. A
   workspace read re-evaluates freshness without a network request. Refresh
   the workspace explicitly to see changes; they never bump mission revisions.
5. For a real authorized run only, call `writer.pin` with the separately
   validated runtime capability, then supply that immutable pin in a matching
   `ActiveModel` to subsequent refreshes. No active run means `None`.
   A listing, pin, or healthy transport is **not** a launch grant.
6. Expiry, an observed clock rollback, or dropping either half prevents
   further reads and publication. Explicitly reread the workspace to see a
   revoked view; the feed does not emit a workspace event.
   Drop the writer on revocation, owner change or key rotation. A call already
   in flight may finish, but no subsequent call or late result is admitted.
   Clear the old reader before installing a newly bound pair. Already rendered
   views are observations, not permissions or a real-time revocation channel.

## Source and limits

Cockpit Tools 1.5.10, [server](https://github.com/jlcodes99/cockpit-tools/blob/f600947846f070a0688a635ca5442b7a105b6daf/src-tauri/src/modules/codex_native_api/server.rs)
and [diagnostics](https://github.com/jlcodes99/cockpit-tools/blob/f600947846f070a0688a635ca5442b7a105b6daf/src-tauri/src/modules/codex_native_api/diagnostics.rs).
A compatible deployment is an external prerequisite, not implied by these sources.

| GET                            | Upstream check                    | Projection                                                            |
| ------------------------------ | --------------------------------- | --------------------------------------------------------------------- |
| `/v1/cockpit/connection`       | self-management                   | protocol v1, identity, status and allowed models                      |
| `/v1/models`                   | normal                            | exact permitted IDs, optional display, owner and capability metadata  |
| `/v1/cockpit/quota`            | normal                            | API key account pool; independent weekly / five-hour windows, seconds |
| `/v1/cockpit/usage?range=week` | self-management, usage advertised | API key totals, tokens and estimated cost, milliseconds               |

A missing route is not unlimited quota. A pool can have more than 100
percentage points remaining; normalize against its own capacity only.
There is no aggregate reset timestamp in this schema. Do not infer one.
Catalog support does not establish Codex CLI, Claude CLI or API execution.

## Local QA

From the repository root, after fetching locked dependencies:

```sh
cargo test --locked --offline -p dreaming-cockpit -j1
cargo test --locked --offline -p dreaming-server -j1 --lib service::router
cargo test --locked --offline -p dreaming-cockpit --features https -j1
```

Fixtures use synthetic responses. The optional HTTPS suite includes isolated
loopback tests, not a live TLS grant. The service test uses a fresh temporary
store and the real workspace projection. It checks no mission, grant or
revision change; a second router cannot replace the first; clearing the
publisher redacts data; restarting starts unconfigured. A real deployed
router, Windows runner and provider execution require separate evidence.
