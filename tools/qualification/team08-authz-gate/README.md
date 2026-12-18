# AUTHZ #54 · independent first leaf

Baseline `00ad199233924fe147751d6c75cc66bce1311a8c`, tree
`6d363b9de7ea3cdd67f41ffd3116136955319caf`. This patch starts L3-034
(`tools.review.permission_hook`) and L3-114 (`acp.authorize.client_tool_call`) in a
standalone qualification crate. It **does not** advertise either complete product effect.
No runtime permission, extension/MCP activation, wire protocol, or user control changes.

## Behavior verified locally

| Behavior | Expected and observed |
|---|---|
| Unknown, pending, denied | No tool callback; unknown is not a grant. |
| Scope changes | Wrong project, tab, earlier or later generation blocked before callback. |
| Approval target changed | Changed tool or request bytes blocked, even with the same request ID. |
| Exact Allow once | The correct request invokes the synchronous callback once, and consumes the grant first. |
| Scoped revoke | Blocks before callback; the revoked ID does not resurrect, and another identical-looking request does not inherit it. |
| Local read canary | Only the independently approved request reads synthetic bytes from a create-new temporary file. |
| Error and capacity | Callback failure cannot retry using the grant. Full table fails closed without eviction; no reuse of old IDs. |

Run using the existing pinned Rust/Cargo 1.100.1 and no credentials:

```sh
RUSTFLAGS="-D warnings" cargo test --frozen --release \
  --manifest-path tools/qualification/team08-authz-gate/Cargo.toml
```

The call to `dispatch` assumes the owning broker supplies the authoritative active scope
and canonical operation **at call time**, serializes transitions, and owns the exact
synchronous tool invocation. The leaf neither trusts model-supplied hints nor checks
OS permissions or resource identities on behalf of a host. Do not put raw credentials
in operation inputs. Do not replace this gate mid-session without invalidating old IDs.
A patch to the existing shared routes, approvals or transport would require separate
review; this patch does not repurpose Mission or provider-command approvals as tool policy.

**NOT_RUN:** app Settings presentation and pointer/keyboard, provider/MCP/ACP broker
integration, authenticated real tool, Windows/WebView2, asynchronous cancellation/late
results and restart durability. No app/asset change or video. No native claim. The verified
acceptance is this local leaf (including an actual local canary), not a mocked product.

## Source and attribution

- Pi `earendil-works/pi@23b38e60d3506a7fefc2b31db65e680f4d7a8350`,
  `packages/coding-agent/docs/security.md:1–21` and `docs/extensions.md:971–1014`
  under that package: reference for distinguishing pre-call policy from the actual
  execution sandbox. Does not imply mandatory Pi approval.
- Agent Client Protocol `agentclientprotocol/agent-client-protocol@0514d64fa228df0b9def0446829d49046fc2e0f4`,
  `schema/v1/schema.json:163–170,340–377,1165–1187` and
  `docs/protocol/v1/session-setup.mdx:442–460`: reference for binding a review to
  one decision and actual scope and failing closed on cancellation/unavailable authority.
  No claim this Rust API implements ACP.
- New Rust only. No copied or adapted donor code, notices, asset, package or dependency.
  The project license governs the new files; upstream notices remain with those sources.
