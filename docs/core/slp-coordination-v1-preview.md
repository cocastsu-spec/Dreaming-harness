# SLP coordination v1 controlled preview

Base: Dreaming commit `b4b4fab49b83053922219d0f0a86d7f690c5aabe`,
tree `830791733cf3cf1f033ab17a3ef36984785f39dd` (#29). This increment
only adds a Rust example and tests. It does not change the server, provider,
relay, data format, web UI, runtime permissions or dependencies. It does not
merge the earlier Team 03 increment.

```sh
cargo test --locked --offline -p dreaming-slp --example slp_coordination_v1
cargo run --locked --offline --quiet -p dreaming-slp --example slp_coordination_v1 -- --controlled-experiment
```

Exit 0 means the local controls passed; the JSON must say
`qualification: controlled_fixture_only` and `native_qualified: false`.
Exit 2 means a control failed or the argument is unsupported. No provider
credentials, network ingress or stdin data are needed. Keep reports separate
from production receipts. The report combines separate controls plus the
experiment; it is not an end-to-end application or UI trace.

## What the report distinguishes

- **Mail (#40):** the local delivery seam is separate from a decision and from
  a candidate change. The experiment compares different applicable messages
  and withheld/stale controls, with candidate-specific checks. No provider
  chose these actions; scripted choices cannot establish live causal gain.
- **Workflow (#19):** bind a step checkpoint to the workflow revision and
  exact input pins, retaining unknown effects. This is process-local logic,
  not durable continuation, replay-safe external effects, or evidence that
  production criteria or oracle adapters exist. Team 07 owns criteria and oracle.
- **Admission (#42) and scheduling (#30):** a wait/unknown handoff is not
  quiescence. A different eligible work package may progress only within
  compatible slots and caps. Logical reservations are not an OS process check.
  Use ordered event assertions, not test duration, as the control evidence.
- **Topology (#41):** direct is the default. An explicit request for one Peer
  is selected only for an independent read or isolated change, with current
  scope, a named join, no existing matching claim, and space for the complete
  plan plus finish. Fixture counters are unitless, not metering. Overlapping
  writes or refusal do not trigger another route. Fanout is unqualified. In
  production the authenticated owner would validate these inputs and use a
  durable work-package claim, not the fixture's snapshot flags.

## What would qualify a native result

A native trial uses a separately authorized negotiated session and pinned
scope, safe handoff and proved terminal observation. Preserve #29's viewed
scope and previous-turn fence. #27 is confirmed continuation of the original
provider session in that live scope, not a new JSON call, even if text or IDs
look similar. Keep the older scratch/JSON/no-tools route separate.

Compare the same source, task, information, scope and whole-arm ceilings for
direct and real Mission paths. Charge all work including Lead, Peer, retries
and review. Compare exact merged artifacts with independently pinned hidden
checks and regression checks. Hold the oracle and raw private logs outside
both arm worktrees. Preserve blockers and RED rows rather than hiding failures.
Report wall time/queueing/transport/inference separately, excluding fixture
times and planner weights from performance claims. No live provider,
Windows/WebView2, UI or P20 was exercised by this example.

## Design comparison

Original Rust controls using existing Dreaming APIs (MIT); zero copied
third-party source or new runtime dependency. Sources inspected:

- [LangGraph Supervisor handoff](https://github.com/langchain-ai/langgraph-supervisor-py/blob/88859b34017ac3569bbd4a3092c7e77593a0a960/langgraph_supervisor/handoff.py)
  (MIT): sparse handoff with explicit destination, not proof of scope.
- [AutoGen Magentic-One orchestrator](https://github.com/microsoft/autogen/blob/83afbf5857aac683340d4c692194e548b1e8edda/python/packages/autogen-agentchat/src/autogen_agentchat/teams/_group_chat/_magentic_one/_magentic_one_orchestrator.py)
  (MIT code): bounded stall controls; a model's progress assertion is not an
  acceptance result.
- [Aider Architect](https://github.com/Aider-AI/aider/blob/a4be6ccd87ebaa59b361f3f028d116ce1761b626/aider/coders/architect_coder.py)
  (Apache-2.0): optional serial handoff with aggregate cost, not multiple
  writers or equal-budget performance evidence.
- [DVC Stage](https://github.com/treeverse/dvc/blob/75c5d17d1ed71ea3543bad7843632f4ee2e57618/dvc/stage/__init__.py)
  (Apache-2.0): distinguish declared changes and input/output dependencies;
  cache reuse cannot replace adjudication on the merged candidate.
