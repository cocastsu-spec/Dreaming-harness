# Coordination effect audit v1

This optional Rust library API is for a trusted host, not for the JSON/scratch
broker. It neither starts a provider nor grants permission to call one.
A successful mailbox delivery or completed provider turn is not a test result.

## Integration sequence

1. Under repository and owner custody, capture a clean **before** readback from
   the assigned checkout just before injecting the message. After delivery,
   call `dreaming_slp::coordination_evidence::Trace::delivered` with the
   authenticated relay snapshot and that readback. Pin the complete hidden
   requirement, oracle version and policy in `requirement_digest`. Do not send
   the hidden test or its contents to the model.
2. For each step, re-resolve that immutable delivery against current grant
   epoch, task, attempt, intent, message and requirement. Pass `None` for
   withheld or revoked access. Discard the trace if custody is lost or the
   host restarts. A receipt digest is an identifier, not authentication.
3. Call `decide` from an authenticated decision event referring to that message,
   not from text in a peer reply or the transport receipt. Decline/defer never
   become an adopted change. Supply adjacent owner snapshots immediately before
   and after the admitted Submit to `record_change`, with a second
   `Checkout::capture` from the same base. A changed commit without a changed
   tree does not count. Resume requires a new delivery.
4. During an open independent integration review, get the merged observation
   via `Checkout::staging` with **all** accepted inputs and the same base. Run
   `verify` with a Team 07 `IndependentOracle` implemented by the authenticated
   review adapter. It must execute each challenge on its immutable subject,
   verify the result against the host store, and bind the identity, ticket,
   requirement, outcome, and artifact to a distinct receipt. Infrastructure
   failures are errors, never negative assertion results. Maintain the lease
   through verification and recheck current authority/revision before storing
   or acting on the audit. Do not reuse reports after a change or reopen.
   Delivery, preimage, decision, handback and merge readback must all carry
   distinct receipts in addition to the three fresh oracle receipts.

Only a failing preimage, passing handback and passing **merged** candidate
produce `Verified`. A failure at merge despite a local pass yields
`LostAtMerge`. A previously satisfied requirement or a handback that never
satisfied it yields no credit. The evidence establishes an observed sequence,
not a counterfactual proof of causation, automatic acceptance, or a substitute
for `Mission::apply_as` and the normal review gates.

## Reproduce

`cargo test --locked -p dreaming-slp --test checkout coordination_evidence`

The test uses real Git worktrees, captures, clean merges and Mission state
transitions. Its synthetic roles and test-only oracle evaluate the held-out
rule `min(requested, cap) >= threshold` from tracked Git blobs. One branch
raises the request while another lowers the cap: both are accepted by their
synthetic local reviews, yet the combination can fail. No native provider,
Team 07 production service, Windows session, UI or timing benchmark is
exercised. An independent host adapter is still required for production.

Design reference: [in-toto attestation](https://github.com/in-toto/attestation/tree/e3812a5945cb419e3829a416ea7fbed3e725bae2/go/v1)
(`statement.go`, `resource_descriptor.go`, Apache-2.0): separate a predicate
from its digest-bound subject. No code copied and no dependency added. Uses
the existing Dreaming MIT-licensed Git readbacks, SHA-256 and Mission reducer.
