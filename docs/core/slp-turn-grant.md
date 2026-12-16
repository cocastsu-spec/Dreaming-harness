# Engineering Mission turn admission v1

This is a host-side boundary, not a production provider or a new setting.
The current scratch/JSON broker stays isolated in
`crates/server/src/orchestration/transport.rs` and never constructs this grant.
No changes to its policy, review counters, persisted data, dependencies, or UI.

## Adoption contract

1. Use only a separately authorized native Engineer mode. Keep the existing
   broker and direct coding path separate. Do not pass the broker's
   profile-derived launch context as attestation of native confinement.
2. Team 1 negotiates the provider session before exposing data and supplies a
   stable local turn ID and `LaunchScope`. Team 2 supplies an independently
   attested `LaunchContext`, live enforced capabilities and a nonzero grant
   epoch. `Registration.task` for the actual linked worktree is the current
   pending intent ID, not a human-readable task name. Team 4 returns authorized
   UTF-8 work content with SHA-256, launch scope ID, pending intent, local turn
   ID, grant epoch and custody receipt. No field or native grant can come from
   model output or an untrusted client. Reject omitted/revoked authority.
3. On a blocking worker, call `Mission::reserve_engineer_turn_v1` against that
   live snapshot, verifying the registered worktree and exact pinned grants.
   Record the opaque binding with the durable claim, deduplicating by intent,
   not by a newly calculated digest. Only the claim owner may send. No second
   ticket for an uncertain write. Ticket consumption alone is not durable
   deduplication across retries or restarts.
4. Arm cancellation, reload live state under the owner/Stop fence and call
   `TicketV1::dispatch` on a blocking worker. It verifies the registered Git
   worktree again, rejecting unstaged changes even on unchanged HEAD. This
   does not replace the host fence or certify any external quote sources.
   The callback is a synchronous handoff, not a provider
   run under a database lock. The host must prevent ref/worktree mutation
   between verification and dispatch: cooperative custody is not a sandbox or
   an exclusive Git ref lock. Recheck every effect under current grants,
   including authorization and any separate human confirmation. Interrupt and
   reconcile when authority or custody is lost. Never auto-fallback to broker.
5. The adapter must verify actual writes before recording delivery, and use
   `Mission::apply_as` with fresh runtime evidence for any later action. Keep
   content private and separate from skills, instructions, and command lines.
   Delivery alone is not a decision, change, or passing verification.

## Verification

On a clean checkout, run:
```
cargo test --locked -p dreaming-slp --test checkout turn_grant::
cargo test --locked -p dreaming-slp
cargo clippy --locked -p dreaming-slp --all-targets -- -D warnings
cargo fmt --all -- --check
```
Local real Git worktrees, OS lease and baseline reducer/profile resolution;
synthetic provider, grants and context in the tests. No Windows, UI, provider
execution, permission enforcement at tool runtime, or performance claim.

## Source inspection

Original Rust; no external source copied or vendored. Used Dreaming’s existing
MIT-licensed Mission, ProfileService and Custody. Inspected the implementations
and repository licenses at these pins:

- [T3 Code, MIT](https://github.com/pingdotgg/t3code/blob/81100db245328093f3e045ddfb18a03878124d9c/apps/server/src/orchestration-v2/EffectWorker.ts#L948-L1008):
  register cancellation and revalidate the durable claim before execution.
- [Codex, Apache-2.0](https://github.com/openai/codex/blob/ef5c0178b76343c8727a907f4ea56066b95fc2a7/codex-rs/core/src/tools/approvals.rs#L565-L644):
  recheck requirements after a decision; a grant is not per-action consent.
- [Paseo, Apache-2.0 for first-party code](https://github.com/getpaseo/paseo/blob/58adf69a50a2543c698d4bb45f661d30f5ecfd62/packages/server/src/server/agent/permission-response.ts):
  distinguish a target actor from the correlated request.
