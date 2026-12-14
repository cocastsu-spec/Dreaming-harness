# Cockpit Tools integration (D15 / D16)

The browser and Tauri desktop share the Rust workspace projection.
Interactive refresh and routed native chat are available in the paired
browser. The embedded desktop retains its private endpoint allowlist.
The default is `unconfigured`. There is no discovery, account import or
reading of Cockpit data files. The browser cannot install a grant.

## Operator setup

1. Ask the operator of an approved Cockpit Native Rust API service for its
   bare origin, expected `serviceId`, expiry and a scoped API key with the
   four reads below. Only approve Responses inference if routed chat is
   required. Avoid master and admin keys.
2. Get the project's exact `projectId` from the paired workspace. Set
   `DREAMING_COCKPIT_GRANT` in the host process to JSON in the following
   format. Replace the placeholders and the deliberately invalid zero expiry
   with an exclusive Unix timestamp in seconds. Use a TTL of 5–3600 seconds.
   A trusted local service may use `http://127.0.0.1:PORT` with a nonzero
   port. Use verified HTTPS on shared machines. Omit paths and trailing slashes.
3. Have the operator's secret manager inject the key into the referenced
   process-only environment slot. Slot names must start with
   `DREAMING_COCKPIT_KEY_` followed by 1–64 uppercase ASCII letters, digits
   or underscores. Keep the key out of files, URLs, command lines, profiles
   and browser storage. For native chat set `codex` to true and
   `DREAMING_CODEX_BIN` to the approved absolute executable path.
4. Restart the host with this environment and pair normally. Invalid,
   wrong-project, missing-key and expired grants show `authorization_required`.
   Revoke at Cockpit for immediate upstream denial. Stop any in-flight turn
   and restart with a new slot on rotation or service replacement. Protect
   the host, its process environment and private data directory.

```json
{
  "projectId": "<workspace projectId>",
  "origin": "https://router.example.org:8443",
  "serviceId": "<approved serviceId>",
  "credentialRef": "DREAMING_COCKPIT_KEY_TEAM",
  "expiresAt": 0,
  "ttlSeconds": 60,
  "codex": false
}
```

The host worker refreshes at startup and once per TTL. Failed reads retry
within 15 seconds. The paired `POST /api/v1/cockpit/refresh` accepts only
`{"projectId":"…"}` and returns the same router projection as the workspace.
Manual retries coalesce for five seconds. Each resource reports its own
`observedAt` in Unix seconds, staleness and error. The observation never
changes a mission revision.

## Execution capability

| Request | Admission |
| --- | --- |
| Catalog read | Scoped grant, expected service, compatible protocol |
| Routed native Codex chat | Explicit approval, trusted executable, advertised Responses, fresh usable pool, exact allowed completion/tools model and compatible reasoning |
| Routed Claude, Supervisor, Mission or peer exchange | Unsupported. Direct native paths retain their own authorization. |
| Direct API turns by Dreaming | Unsupported. The execution adapter is native Codex. |

Send the current `routerInstanceId` and exact `model` with optional `effort`
to `POST /api/v1/chat/send`. Only direct CLI chats omit the route on creation.
Routed continuations inherit the stored pin. A stale, removed or changed route
blocks a new turn. Each chat exposes `cockpitPin` with its requested/effective
ID, execution, reasoning and observation time. A refresh never changes an
in-flight turn. Effective means the exact model required from the CLI before
dispatch. Upstream provider-internal aliases are outside this check.

The child uses a project/route-specific `CODEX_HOME` and the
[Codex Responses provider settings](https://developers.openai.com/codex/config-reference/).
Only routed Codex receives the key in a dedicated environment slot. Shell
inheritance is disabled and that slot is excluded. Dreaming validates the
effective provider, endpoint, auth mode, shell policy, thread model and
sandbox before sending input. It rechecks authorization and quota at send
time. No alternative provider is tried.

## Embedding a separate read-only host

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

Reviewed [Cockpit Tools 1.6.0](https://github.com/jlcodes99/cockpit-tools/releases/tag/v1.6.0)
at `95370197197957e9166086689255cfdb30b052f7`. See
[server](https://github.com/jlcodes99/cockpit-tools/blob/95370197197957e9166086689255cfdb30b052f7/src-tauri/src/modules/codex_native_api/server.rs),
[authorization](https://github.com/jlcodes99/cockpit-tools/blob/95370197197957e9166086689255cfdb30b052f7/src-tauri/src/modules/codex_native_api/diagnostics.rs),
[connection and key usage](https://github.com/jlcodes99/cockpit-tools/blob/95370197197957e9166086689255cfdb30b052f7/src-tauri/src/modules/codex_local_access_remote_protocol.rs),
[model metadata](https://github.com/jlcodes99/cockpit-tools/blob/95370197197957e9166086689255cfdb30b052f7/src-tauri/src/modules/codex_local_access_native_catalog.rs)
and [pool quota](https://github.com/jlcodes99/cockpit-tools/blob/95370197197957e9166086689255cfdb30b052f7/src-tauri/src/modules/codex_local_access_native_diagnostics.rs).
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
cargo test --locked --offline -p dreaming-server --test cockpit_loopback -j1
```

Fixtures use synthetic responses. The paired integration test uses a real
loopback listener, controlled stdio child, dynamic model replacement and
continuation denial. The service test uses a fresh temporary
store and the real workspace projection. It checks no mission, grant or
revision change; a second router cannot replace the first; clearing the
publisher redacts data; restarting starts unconfigured. A real deployed
router, Windows runner and provider execution require separate evidence.
