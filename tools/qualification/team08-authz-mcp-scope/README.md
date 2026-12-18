# Team 08 AUTHZ #54: exact MCP exposure policy leaf

Baseline `00ad199233924fe147751d6c75cc66bce1311a8c`,
tree `6d363b9de7ea3cdd67f41ffd3116136955319caf`.

**Scope:** Standalone offline Rust qualification library. L3-050 and L3-054 have leaf
evidence only, not Dreaming product parity. The leaf models an effective visibility
rule, not wildcard precedence, provider declarations, a direct tool registry, or
the UI. It does not invoke tools, parse or connect to transports, accept real
credentials, or change permissions. No app or build asset changed.

| Effect / behavior | Expected in local test | Actual |
| --- | --- | --- |
| L3-050, reach visibility | Explicit permission required; a hidden tool remains blocked after grant; indirect-only does not imply direct | PASS |
| L3-054, revocation across reaches | Direct, indirect and nested observations are invalidated after revision changes. Even with the new revision, revoked/denied/unknown returns non-eligible | PASS |
| L3-050/L3-054, exact identity | Unlisted server/tool, prefix-only guess, wrong project/tab/generation, or malformed identity fail closed | PASS |
| Other L3-051–053, L3-055–060, L3-105–113 | Not in this code | NOT_RUN |

Re-run using Rust/Cargo 1.100.1 on Debian x86_64:

```sh
cargo test --manifest-path tools/qualification/team08-authz-mcp-scope/Cargo.toml --locked --offline
```

6 policy integration tests passed. They call the actual library with synthetic
identities and no network/process actions. Settings control, pointer/keyboard,
runtime dispatch / callback counts, protocol or external MCP transport, native
Windows and video: **NOT_RUN**. UI route/shared schemas are intentionally unchanged.

## Contract for future integration

Only a trusted host can construct a scope, reach and policy. Preserve the
catalog within the lifetime of one scoped generation; use a new generation
on replacement/reconnect and never reconstruct a same-generation catalog
from connector-controlled data. Validate exact scope and current catalog revision
again at the operational boundary, atomically with dispatch relative to policy
updates. A returned `Eligible` decision is an observation, not a portable grant
or token; this isolated leaf does not prove concurrency, audit logs or product
side effects. Host needs approved integration to connect this contract to UI,
dispatch and config policy; no fake UI is included.

## Source and notices

Reference only: [Pi MCP exposure documentation](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/packages/coding-agent/docs/mcp.md#L218-L259),
commit `23b38e60d3506a7fefc2b31db65e680f4d7a8350`,
`packages/coding-agent/docs/mcp.md:218–259`. Pi models how a tool is
discoverable/reachable; this new Rust leaf independently keeps that dimension
separate from grant, denial, revocation and exact scope. Pi license at the pinned
`LICENSE`: MIT, copyright 2026 Earendil Inc. No code, text, asset, dependency,
or credential copied into the leaf; no donor notice required for copied material.
