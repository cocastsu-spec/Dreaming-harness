# Team 04 (16): bounded per-turn context compaction

Base: `6ffc5040506ecbdb3df623564e119fc41e03adb2` (tree
`84317477ff03b0aa84f2729e2b71eaaedb58a05f`). This adds a private, standard-library-only
candidate, not native compaction or a transport. Existing routes, CLI, grants,
and memory are unchanged.

## Why and what changed

The offline preview at the base retrieves excerpts and checks a frozen index's
revision against two fixture-supplied scopes. Excerpt path/body bytes are its
budget, not serialized bytes. Its separate requirement projection is copyable;
the host must check the current spec before release. Neither produces a
role/turn-bound composition. A developer needs the correct spec version and exact
source span for review; a person iterating in natural language needs to carry a
revised goal into a new turn without accidentally reviving discarded instructions.

`crates/server/src/context/compaction.rs` adds a deterministic projection with
an exact expected/live stamp. The mandatory floor includes the Team 02 snapshot
revision and digest, current grant epoch and digest, the opaque Team 07 spec
reference/revision/digest, and Team 03 role/recipient/channel/turn/generation.
The schema version is separate from every domain revision. A mismatch refuses
before looking at any optional bodies; a later read of an already built
projection must pass the same equality test. There is no path, provider, or
memory lookup. The projection cannot establish the authenticity of any label,
digest or source.

Optional groups are already admitted source spans or whole turn groups in caller
priority order. Excerpts match the snapshot digest and their 1-based inclusive
line span; turn groups match the channel and cite a source turn. Group IDs must
be unique. Treat every body as untrusted text, including claims that it is a
policy, spec update or summary. The caller supplies whole turn groups, e.g. an
invocation and its result together. The module intentionally does not invent
groups, infer consent, summarize text with a model, or import Team 20 memory.

Fit groups in order, skipping any complete group that will not fit. The actual
JSON object's length includes the version, binding, separators, provenance,
quotes, escapes and omission count, and is bounded by the smaller of the
requested limit and 32 KiB. This is not a provider token estimate or a cap on a
later enclosing frame. Keep the whole floor or refuse; do not replace it with
an older capsule. Large integer binding coordinates are JSON decimal strings
so a consumer does not round them through binary64. Error variants carry no
body, path, source, or binding text.

## Composition contract

- Team 02 must first verify the workspace filesystem/source identities and
  allowed paths, bind the grant digest to the complete current scope, and
  provide a source manifest whose digest uniquely commits to the exact frozen
  bytes. This module compares those pins; it does not resolve paths or hash
  supplied bytes. Matching channel alone is not permission to read old turns.
- Team 07 owns specification/revision/acceptance. This code carries a pin and
  rejects a different one; it cannot install, accept, retire, or dereference it.
- Team 03 must make the role/recipient/current turn binding real and select
  groups already admitted to this recipient under the current grant.
- A future Team 01 adapter may use the output only through the authorized (06)
  handoff, validate the exact fresh stamp and role/grant with the immediate
  write, preserve the untrusted-data boundary, and leave an appropriate
  release receipt. An offline equality check is not atomic authorization and
  does not prove actual transport, provider receipt, retention, or use.
- V1 supplies no integration into the app, persistent replay, content
  deserialization, public endpoint, provider dispatcher, or private-memory
  export. Full qualification additionally requires held-out changed-path and
  verification outcomes at matched transmitted budgets, and a real
  role-bound continuation with changed grant and changed spec failures.

## Design references

- [Codex source retention](
  https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/core/src/compact.rs#L771-L889)
  and [bounded replay scan](
  https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/codex-rs/rollout/src/model_context.rs#L26-L66)
  ([Apache-2.0](https://github.com/openai/codex/blob/74d685f14c11ba00b6e2b53e727348cf23be168d/LICENSE)):
  preserve pinned material independently and require a complete checkpoint.
  Do not port provider sampling, rollout storage, or summary generation.
- [Pi context projection](
  https://github.com/earendil-works/pi/blob/d8a06eec42d7c315a550d0ef6e2848792a42ccba/packages/coding-agent/src/core/session-manager.ts#L476-L567)
  ([MIT](https://github.com/earendil-works/pi/blob/d8a06eec42d7c315a550d0ef6e2848792a42ccba/LICENSE)):
  use stable kept IDs and provenance when assembling a view. Do not port
  its JSONL tree, generic edits, or session replay.
- [OpenHands complete manipulation boundaries](
  https://github.com/OpenHands/software-agent-sdk/blob/13a711f64bf3bc3093b1265ed038338d7253fcd7/openhands-sdk/openhands/sdk/context/condenser/llm_summarizing_condenser.py#L286-L372)
  ([MIT](https://github.com/OpenHands/software-agent-sdk/blob/13a711f64bf3bc3093b1265ed038338d7253fcd7/LICENSE)):
  choose whole groups; decline model summarization and position-based pinning,
  which can retain an obsolete first goal.
- [LangGraph checkpoint envelope](
  https://github.com/langchain-ai/langgraph/blob/c129de8fb64a6020ee5b52fd30d308a433089e1e/libs/checkpoint/langgraph/checkpoint/base/__init__.py#L101-L155)
  ([MIT](https://github.com/langchain-ai/langgraph/blob/c129de8fb64a6020ee5b52fd30d308a433089e1e/LICENSE)):
  separate checkpoint format from per-channel state and parentage;
  decline generic state decoding or replay.

Mechanism references only. No source copied and no dependencies added; the
base repository's MIT license applies.

## Reproduce

```sh
rustc --edition 2021 -Dwarnings --test crates/server/src/context/compaction.rs -o /tmp/team04-16-tests
/tmp/team04-16-tests
```

The six standalone fixtures vary every stamp dimension, check same-revision
changed digest and source mismatch, ensure old capsules refuse a new spec,
exercise exact UTF-8/escape budget and omission-count growth, and reject
malformed or oversized input. These establish pure offline behavior only.
