# Team 04 / lane 17: offline project memory

Base: `6ffc5040506ecbdb3df623564e119fc41e03adb2`. The standalone
`crates/server/src/context/project_memory.rs` module is std-only. It is not
registered in the server and changes no provider, filesystem, UI, persistence,
or exports. Host membership, source consent, approvals and time are fixture
inputs, not real authentication or a sandbox.

## Scope and lifecycle

- The namespace is an exact tenant plus stable project ID. A role in another
  tenant or project cannot read, propose, approve, or withdraw. The same project
  name in another tenant does not confer membership. No ambient personal, agent,
  session, or common-knowledge fallback exists.
- A steward must explicitly create the ledger. A current contributor or steward
  may propose an eligible, bounded record. A proposal is ephemeral and invisible
  to the projection. A steward must separately approve the exact content, source
  atom and revision, audience and exclusive expiry. The in-memory ledger marks
  that decision active once. It will not widen a source audience.
- Read, propose, approve and withdraw are separate operations. The only admitted
  provenance classes are project owner statements and verified project
  observations. An owner statement says who stated a claim, not that the claim
  is true. Private history, common knowledge, and inferred claims are refused,
  including when submitted by a project steward. The fixture assumes source
  authorities and minimized/redacted bodies were established by the caller; it
  does not detect secrets or validate membership, source contents, or provenance.
- Only currently active records in the caller's authorized audience are
  projected. A projection exposes attribution and expires at the recorded
  deadline. The UTF-8 budget charges ID, body and opaque source-atom text, not
  framing, numeric metadata or provider tokens; no partial record is returned.
  Reads never extend expiry.
- Record/source withdrawal drops the in-memory body and leaves an opaque
  metadata tombstone. Scope rotation retires pending proposals and refuses old
  membership epochs; active records still require fresh membership and the
  original audience. Source withdrawal affects all its revisions. Capacity
  fails closed without eviction; a known record or source can always be
  withdrawn by a current steward. Expired/withdrawn data and forged replacement
  IDs cannot republish a withdrawn source. Project lifecycle is in-memory only:
  no durable deletion, remote/provider erasure, content sanitization, concurrency
  across processes, or protection against a caller fabricating fixture inputs.
- Project memory cannot supersede Team 07's opaque released spec or issue grants.
  Runtime delivery would need Team 06's independently verified recipient and
  atomic send check. Team 20 would own external retention/shared-knowledge
  governance. Private-to-project publication, managed memberships, durable
  tombstones/purge receipts, conflict UI, and any export remain out of scope.

## Primary references (design comparison, no code copied)

- [Letta Code `13eea2d`: shared memory](https://github.com/letta-ai/letta-code/blob/13eea2da134dc0ec546989c4b601031071ca5e17/src/skills/builtin/letta/managing-shared-memory/SKILL.md)
  and [permission-specific sync](https://github.com/letta-ai/letta-code/blob/13eea2da134dc0ec546989c4b601031071ca5e17/src/agent/memory-sync.ts#L823-L849)
  ([Apache-2.0](https://github.com/letta-ai/letta-code/blob/13eea2da134dc0ec546989c4b601031071ca5e17/LICENSE)).
  Adopt separation from private memory and provenance. Do not adopt automatic
  push. Detach leaves a checkout, not proof of erasure.
- [Mem0 `50d6f44`: explicit ID filters](https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/mem0/memory/main.py#L314-L404)
  ([Apache-2.0](https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/LICENSE)).
  Borrow typed scope resisting arbitrary metadata, not caller-selected tenancy.
- [Graphiti `7a8efd5`: request-local group](https://github.com/getzep/graphiti/blob/7a8efd5b27a24be9f9e9201568b7d3a09a67a6bf/graphiti_core/graphiti.py#L1372-L1406)
  and [source removal](https://github.com/getzep/graphiti/blob/7a8efd5b27a24be9f9e9201568b7d3a09a67a6bf/graphiti_core/graphiti.py#L2337-L2392)
  ([Apache-2.0](https://github.com/getzep/graphiti/blob/7a8efd5b27a24be9f9e9201568b7d3a09a67a6bf/LICENSE)).
  Borrow request scopes and explicit source withdrawal, not automatic graph
  inference or cross-project knowledge. This slice models one source per record.
- [Codex `74d685f`: stale-job fence](https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/state/src/runtime/memories.rs#L861-L944)
  ([Apache-2.0](https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/LICENSE)).
  Borrow ownership/source checks before admission, not global consolidation.

Engineer benefit: an attributable prior decision can survive a new task without
reloading conversations. Vibecoder benefit: corrections and withdrawals have
predictable scope. No performance or task success improvement has been measured.

## Verification

```sh
rustc --edition 2021 --test -D warnings crates/server/src/context/project_memory.rs -o /tmp/team04-17-tests
/tmp/team04-17-tests
```

Positive: `ProjectMemory::new(&steward)`, `propose(&contributor,&draft,1)`,
`approve(&steward,&draft,1)`, then `project(&reader,1,1024)` yields the
approved project decision. Negative: the same ID in a different tenant cannot
project; a contributor cannot approve; a changed proposal conflicts; pending
entries are not visible; epoch rotation and withdrawal block delayed approvals;
expired entries cannot reappear. These are local deterministic fixtures only.
