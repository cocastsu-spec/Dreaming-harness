# Team 04 (25): private agent memory

## Delivered slice

This offline Rust module demonstrates session-private recall and explicitly
opted-in agent-private recall. It uses no dependencies, filesystem, network,
credentials, provider clients, or runtime routes. Scope, policy, and logical
clock inputs are fixtures. This is not authorization, containment, persistence,
or memory delivery in the app.

- Scope is an exact tuple of nonzero tenant, workspace, agent, and agent-lifetime
  IDs. Session-only is the default; another session does not inherit these rows.
  Agent-private rows require opt-in at both write and read. Project knowledge,
  other agents, and provider turns have no import/export path here.
- A policy epoch fences all use. Rotation accepts only a greater epoch for the
  same scope and clears the prior epoch's rows. The future host must mint the
  scope and rotate whenever consent or authorization changes. A recreated agent
  or owner/workspace with the same label is not the same identity.
- Row deadlines are absolute clock ticks, exclusive at expiry. Reads do not
  renew TTL. Expiry filters before ranking and again at release. Sweeping drops
  expired payloads and keeps only an opaque used-ID set to prevent logical
  replay for the current epoch. Capacity rejects rather than forgetting IDs.
  Deallocation is not secure erasure, deletion from backups, or proof of death
  of a copy previously delivered.
- Retrieval ranks only live, visible rows by distinct exact case-sensitive
  lexical terms, then stable ID. Basis is supplied by the fixture caller and
  is preserved; rank does not change it. An opaque, non-cloneable selection
  carries no text and is bound to the original store instance, policy, and
  revision. Release returns only opaque IDs and evidence basis (liveness
  markers), or a refusal. No retained text leaves this module. Any mutation
  conservatively invalidates pending selections in this store. No timing
  isolation or stale-workflow resolution is claimed.
- A real adapter must authenticate the caller and destination, pin the exact
  recipient/turn, check the actual memory/writer policy, and serialize final
  validation with dispatch. No provider prompt, transcript, model cache, or
  external memory was touched by this module. Returning a fixture liveness marker does not
  authorize delivery as part of per-turn context (06).

Engineer value: deterministic checks for recalled context without cross-session
defaults. Vibecoder value: retain a confirmed preference for the same agent
when explicitly desired, without making that preference project-shared.

## Standalone consumer checks

Run on the exact revision containing this file; no Cargo download required:

    rustc --edition=2021 --test -D warnings crates/server/src/context/agent_memory.rs -o /tmp/team04-25-tests
    /tmp/team04-25-tests
    /tmp/team04-25-tests --exact tests::only_explicit_agent_continuity_survives_session_change
    /tmp/team04-25-tests --exact tests::prepared_selection_is_bound_to_session_live_policy_and_store_revision

Expected positive flow: admit an agent-private row with continuity enabled,
then prepare and release from another session with the same tenant/workspace,
agent/lifetime, and epoch and explicit continuity enabled; receive the same
opaque ID and evidence basis only. Negative flows: try without opt-in (empty
result or refusal on write), change tenant/workspace/lifetime (scope refusal),
rotate the epoch or update store revision between prepare and release (stale
selection), or reach the deadline between prepare and release (stale
selection). Fixtures are synthetic; no runtime read, write, or provider run
is represented.

## Pinned implementation references and decisions

**Letta Code**, Apache-2.0 ([license at 13eea2d](
https://github.com/letta-ai/letta-code/blob/13eea2da134dc0ec546989c4b601031071ca5e17/LICENSE)).
The [agent-root resolver](
https://github.com/letta-ai/letta-code/blob/13eea2da134dc0ec546989c4b601031071ca5e17/src/agent/memory-filesystem.ts#L63-L116),
[isolation tests](
https://github.com/letta-ai/letta-code/blob/13eea2da134dc0ec546989c4b601031071ca5e17/src/permissions/memory-perimeter.test.ts#L90-L185),
and [shared attachment and detach implementation](
https://github.com/letta-ai/letta-code/blob/13eea2da134dc0ec546989c4b601031071ca5e17/src/cli/subcommands/shared-memory.ts#L352-L403)
show separate private and shared surfaces. Choose explicit separation. Decline
ambient environment fallbacks and treating detach as erasure: the command
explicitly leaves the mounted files. The code/tests describe Letta, not a
verified Dreaming capability.

**LangGraph PostgreSQL store**, MIT ([package metadata at c129de8](
https://github.com/langchain-ai/langgraph/blob/c129de8fb64a6020ee5b52fd30d308a433089e1e/libs/checkpoint-postgres/pyproject.toml#L6-L13)).
[Lookup and expiry filtering](
https://github.com/langchain-ai/langgraph/blob/c129de8fb64a6020ee5b52fd30d308a433089e1e/libs/checkpoint-postgres/langgraph/store/postgres/base.py#L263-L306)
and [expired-but-unswept integration tests](
https://github.com/langchain-ai/langgraph/blob/c129de8fb64a6020ee5b52fd30d308a433089e1e/libs/checkpoint-postgres/tests/test_store.py#L1052-L1115)
show why filtering and cleanup are distinct. Choose read-time filtering.
Decline [the defaults](
https://github.com/langchain-ai/langgraph/blob/c129de8fb64a6020ee5b52fd30d308a433089e1e/libs/checkpoint/langgraph/store/base/__init__.py#L545-L564)
that can keep expired entries visible before cleanup and refresh on read.

**Mem0**, Apache-2.0 ([license at 50d6f44](
https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/LICENSE)).
[Search](
https://github.com/mem0ai/mem0/blob/50d6f4435b39a94fcc410fc25b45e237849d3bc5/mem0/memory/main.py#L1457-L1475)
requires at least one of user, agent, or run filters. Choose typed dimensions;
decline treating any one filter as a grant. No upstream code copied and no
third-party runtime added.
