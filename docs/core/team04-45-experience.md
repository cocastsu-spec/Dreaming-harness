# Team 04 · (45) Learn from experience

Base: `6ffc5040506ecbdb3df623564e119fc41e03adb2`. The
[Team 01 comparison](https://github.com/cocastsu-spec/Dreaming-harness/blob/b4b4fab49b83053922219d0f0a86d7f690c5aabe/docs/core/direct-edit-v1.md)
is not imported. This increment runs a standalone, local, in-memory metadata
lifecycle, `crates/server/src/context/experience.rs`. It changes no runtime
entry point, consent UI, workspace permission, SLP, or Team 07 publication or
acceptance behavior. No source code or dependencies are copied from donors.

## Why this helps

An engineer can retain the provenance of a checked finding without promoting
a guess from the chat. A vibe coder can correct or forget a suggested lesson
without needing to edit a prompt or a database. A future authorized consumer
could show “Invoice rounding check: owner-reviewed observation” as a suggestion,
not automatically change code, run a tool, assert what the user requested, or
train a model. This increment stores no text for such a display; it only proves
the eligible metadata transitions. It is not an assistant that learns online.

## Must: local state machine

| Control | Contract |
|---|---|
| Opt in | Default off per opaque owner, workspace, actor and ledger instance. The host calls `set_enabled` with the viewed consent version. Changes advance the version; an old enable or disable cannot change a newer state. On disable, retire all active metadata, preserve tombstones, and do not restore entries when re-enabled. |
| Capture | Store one current head per stable opaque origin ID, with the opaque published snapshot ID, evidence class, head revision and exclusive expiry. Hypotheses remain inspectable in the scoped state, but not eligible advice. An owner report records that the owner said something, not independent proof. Verified observations require a trusted producer's proof handle. Replaying the first observation at its current head is idempotent. A new origin gets its own chain. |
| Amend | Same-origin CAS against the exact current head. A commit creates the next head and clears review. No old content exists here to resurrect; prior revisions are not kept as readable history. Retrying a committed version-changing operation returns stale without mutating again. |
| Review | A separate trusted owner-side call compares the current head and current opaque published ID. It refuses to approve a hypothesis; independently supplied evidence can be the subject of a new amendment and review. The advisory projection still requires the current published ID, current consent, unexpired data and that review. It carries no permission or executable action. |
| Expire or forget | Valid calls use nondecreasing host ticks and expire at, not after, the deadline. Reads never renew TTL. Forget with a viewed head uses CAS; forget with no head can fence an in-flight first observation. A payload-free tombstone (origin and optional last version) blocks same-origin resurrection through later publication, rereads or re-enabling. |
| Bound | At most 256 origins per ledger, including tombstones. Refuse new origins rather than evict a tombstone. Bounds are local implementation limits, not performance or quota promises. |

The adapter must issue stable, non-reusable origin and instance IDs and verify
owner authority, trusted time, evidence provenance and current publication at
the real use point. Nothing authenticates caller-constructed structs here.
Relabeling a forgotten origin under a newly minted origin is outside this
boundary; never allow an untrusted extractor to assign those IDs. The host
must not copy a prepared advisory outside its scope or treat a returned
`Head` as a capability; recheck its version before later use. Tombstones last
for this in-memory ledger only. Forget does not erase existing transcripts,
provider history, backups, or information already seen elsewhere.

## Full: later integration, not run

- Explicit first-party enable/disable and review/amend/forget controls; verified
  actor and workspace ownership and a consent receipt hidden from providers.
- Separate optional derivation into quarantined proposals from separately
  authorized runs; redact bodies before storing them. Resolve evidence only
  inside the authorized workspace; require independent passing evidence and
  explicit promotion. Never infer permissions or owner instructions from
  a tip, a command summary, repeated success, or an upstream memory API.
- If durable storage is authorized, separate metadata events from deletable
  payloads, use one transaction for head/tombstone/derivative invalidation,
  and check lease/revision at commit. Define what gets purged, when backup
  retention ends, what is not erasable, and how replay after restart is fenced.
  No writes into index/prompt/provider until independently qualified.
- Keep training, ranking quality and durable forget as distinct evaluation
  lanes. User opt-in to local recall is not opt-in to model training, exports
  or cross-project or cross-agent sharing.

## Pinned OSS references and decisions

| Source and license at revision | What I read and decided |
|---|---|
| OpenAI Codex, `74d685f14c11ba00b6e2b53e727348cf23be168d`, [Apache-2.0](https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/LICENSE) | [Delete source output and pending job in one transaction; enqueue rebuild if derived](https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/state/src/runtime/memories.rs#L303-L350), [retention control](https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/state/src/runtime/memories.rs#L4854), [expired lease takeover](https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/state/src/runtime/memories.rs#L5267). Adopt bounded retention and fencing ideas. Decline cross-thread global consolidation and SQLite integration for now. |
| Graphiti, `7a8efd5b27a24be9f9e9201568b7d3a09a67a6bf`, [Apache-2.0](https://github.com/getzep/graphiti/blob/7a8efd5b27a24be9f9e9201568b7d3a09a67a6bf/LICENSE) | [Scoped episode removal preserves edges with surviving support and rebuilds summaries](https://github.com/getzep/graphiti/blob/7a8efd5b27a24be9f9e9201568b7d3a09a67a6bf/graphiti_core/graphiti.py#L2337-L2436); [group scope fixture](https://github.com/getzep/graphiti/blob/7a8efd5b27a24be9f9e9201568b7d3a09a67a6bf/tests/test_episode_group_isolation.py#L346). Adopt source/derived invalidation as a future contract. Decline graph stores and model-driven rebuilds. Multiple asynchronous operations in that flow are not proof of atomic deletion. |
| Mem0, `50d6f4435b39a94fcc410fc25b45e237849d3bc5`, [Apache-2.0](https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/LICENSE) | [Scoped updates and paginated delete](https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/mem0/memory/main.py#L1829-L1949), [SQLite history stores old/new texts](https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/mem0/memory/storage.py#L150-L190), [expiry test](https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/tests/test_main.py#L139). Adopt explicit expiry, decline retaining old payload in audit, embeddings, and backend-dependent deletion. |
| etcd, `14eeb37c0bb9a9f3654cac850f600b0b4f185248`, [Apache-2.0](https://github.com/etcd-io/etcd/blob/14eeb37c0bb9a9f3654cac850f600b0b4f185248/LICENSE) | [Compare/transaction path](https://github.com/etcd-io/etcd/blob/14eeb37c0bb9a9f3654cac850f600b0b4f185248/server/etcdserver/txn/txn.go#L32-L77) and [refuse watch from compacted revision](https://github.com/etcd-io/etcd/blob/14eeb37c0bb9a9f3654cac850f600b0b4f185248/server/storage/mvcc/watchable_store_test.go#L452-L485). Adapt compare-before-mutate and stale refusal; no distributed store or Raft. |
| DSPy, `f1b0fb5ce239916654423297555ea364bb83818e`, [MIT](https://github.com/stanfordnlp/dspy/blob/f1b0fb5ce239916654423297555ea364bb83818e/LICENSE) | [Only scored successful traces enter demonstrations when a metric is configured](https://github.com/stanfordnlp/dspy/blob/f1b0fb5ce239916654423297555ea364bb83818e/dspy/teleprompt/bootstrap.py#L185-L229), [metric-threshold test](https://github.com/stanfordnlp/dspy/blob/f1b0fb5ce239916654423297555ea364bb83818e/tests/teleprompt/test_bootstrap.py#L248). Borrow the idea of an explicit independent quality check. Decline self-evaluated prompt mutation, trace transfer and fine-tuning. |

Sources and their tests were inspected, not executed. The new module is MIT
under the repository's existing license.

## Reproduce the local evidence

```sh
rustc --edition=2021 -Dwarnings --test crates/server/src/context/experience.rs -o /tmp/team04-experience
/tmp/team04-experience --nocapture
```

A permitted test observes scoped metadata, amends the current head with
verified evidence, explicitly approves it, and gets an advisory projection.
Separate tests refuse wrong-owner/workspace/actor/instance reads and forget,
hypothesis approval, outdated publication, stale amend/header consent,
replayed forgotten origins, expiration at its exact deadline, clock rewind,
and unsafe capacity eviction. Those tests assert positive cases as well as
refusals. There is no provider, UI/video, build of the shared runtime,
durable-memory trial, Windows execution, latency claim, model-quality result
or Team 07 acceptance in this lane.
