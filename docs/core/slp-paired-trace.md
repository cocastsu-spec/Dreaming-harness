# Direct vs Mission: paired trace v1

This offline Rust example reads **one redacted record** from stdin. It does
not run a model, grant access, verify signatures or declare a winner. There
is no service migration or new dependency. The CLI contract is local to the
evaluator, not a provider protocol. Size limit: 512 KiB. Do not put prompts,
paths, tokens, session IDs, customer data or holdouts in the trace.

```sh
cargo test --locked -p dreaming-slp --example slp_paired_trace
cargo run --quiet --locked -p dreaming-slp --example slp_paired_trace \
  < crates/slp/examples/slp_paired_trace/fixture.json
# Expected exit 3, status fixture_only. Example numbers are invented.
```

- **2 / invalid:** broken or incomplete ledger, stale oracle, malformed
  schema or inconsistent times. Preserve and investigate the failed pair.
- **3 / fixture_only or not_comparable:** inspect mismatches and both
  arms' issues. Do not compare an unavailable route, unequal budget, missing
  metering or run over a cap as if it were a qualified native run.
- **0 / review_required:** declared settings and accounting are consistent.
  This is **not a pass**. The independent reviewer must verify the original
  host receipts, grants, dispatch graph, role isolation, measurements and
  final checks. The checker cannot detect fabricated or omitted source
  records, authenticate a grant, prove causal use of a message or bound
  physical paint latency.

## Obtain a pair

1. Freeze the objective, amendment schedule, held-out checks and budget
   before running. Use the [coding tasks](../../tools/qualification/README.md)
   or a reviewed unfamiliar benign task. Record every trial; alternate arm
   order across replicates. Use fresh, separate projects and sessions. Avoid
   history, hints, warm starts or privileged tools available to just one
   arm. The direct arm gets the same information and time to incorporate an
   amendment, not a weaker specification. Withholding the amendment, grant
   revocation and changing the requirement version are separate controls.
2. On an authorized host, run ordinary SLP-off direct coding and a Mission
   with at least one actual child, both using scoped native coding turns.
   Check current project, grant epoch and tool availability at each
   dispatch, including retries and recovery. Charge every participant
   (Lead, Peer, help, review, retries, etc.) to the **one arm-wide cap**.
   Run the same independent grader after submission, outside both budgets.
3. Capture app build and project seed separately. Submit the actual final
   candidate for each arm. After any merge or amendment run the pinned
   holdouts again on the exact resulting artifact; neither an isolated
   branch pass nor a clean merge is sufficient. Report both fixes and
   maintenance of existing passing behavior. A timeout or no candidate is
   a measured unresolved outcome; keep costs and wall times, not a dropped
   row. Keep cancellation, transport and provider failures separately.
4. Retain the source receipts and private metering **outside** both app
   projects. Report every blocked/invalid pair beside comparable pairs,
   elapsed and charged differences by task, both/neither/direct-only/
   Mission-only resolutions and paired uncertainty across independent tasks.
   Do not use checker test counts or these fixtures as model evidence.

## Redacted capture fields

Use the [fixture](../../crates/slp/examples/slp_paired_trace/fixture.json)
for layout only. Digests are `sha256:` plus 64 lowercase hex digits over
pinned artifacts or canonical host manifests. Use the same serializer in
both arms. All-zero markers are invalid.

- `fixture` must be true for synthetic data. `route` is `direct_native` or
  `mission_native` only if the host observed the respective authorized
  native coding path. Otherwise use `controlled`, `json_scratch`,
  `missing_runtime`, `missing_tools` or `missing_grant`. If an execution
  could not start, set `run` to null. At base `a003fcdb` the Mission
  [transport](../../crates/server/src/orchestration/transport.rs) sets
  `no_tools: true` in scratch; it is not a matched native arm. Direct
  [usage](../../crates/providers/README.md) is not complete Mission billing.
- `plan`: digests of `task` (including amendment and trial), `seed`
  (starting tree), `build` (app binaries and revision), `model_policy`
  (provider/model/effort, decoding and tariff), `environment` (OS, tools,
  resource limits, clock and cache policy), `tools_scope` (effective
  capabilities, not ephemeral grant IDs), `oracle` (version and both
  nonempty check suites). Identical budget ceilings on elapsed time,
  total tokens, integer micro-USD, turn count and delegation depth.
- `run`: unique host trace and grant-history receipts. `observed_turn_count`
  comes from an independent dispatch ledger. One record per attempted turn
  in dispatch order, unique receipt, depth zero for roots. Each child names
  the immediate parent turn receipt. Nested turns cannot precede their
  parents. Use per-turn deltas, not cumulative thread counters. Use null
  for any unknown usage or timing instead of imputing zero.
- `wall_ms`: monotonic elapsed from task intake to quiescence, including
  queues. Turn start and end are offsets on that clock. Within a single
  turn, record only disjoint, independently measured model inference,
  transport and local processing intervals. Do not infer inference time
  from round-trip time. Sums across concurrent turns can exceed wall time.
  This is not the [P20](a5-p20.md) track.
- `terminal`: `submitted` requires the final artifact digest as `candidate`
  and the corresponding `check` with its own distinct receipt and pinned
  oracle. Other terminals (`no_candidate`, `timed_out`, `cancelled`,
  `provider_error`) have neither. A digest binds an identifier, not the
  truth of a reported result.

## Design references

Read at fixed revisions; no source copied or runtime dependency introduced:
[SWE-bench grading](https://github.com/SWE-bench/SWE-bench/blob/02e7a74ffd0b707aab73d203fe87bdc7c76afc8e/swebench/harness/grading.py)
(MIT: separate fixes from regressions) and Inspect AI
[run](https://github.com/UKGovernmentBEIS/inspect_ai/blob/5b0fd593b6977e9a2ef33915256254cabd96cf79/src/inspect_ai/_eval/task/run.py)
and [limits](https://github.com/UKGovernmentBEIS/inspect_ai/blob/5b0fd593b6977e9a2ef33915256254cabd96cf79/src/inspect_ai/util/_limit.py)
(MIT: monotonic timing, aggregate limits, missing usage, exit checks).
