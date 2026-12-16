# Team 03: Mission integration and replay gate

Start on a clean, private worktree at
`a003fcdbf58c947d23d0a6be2eb57707e6ab3b0b`
(tree `fc18e4dae6629b40d48d3c1c24fd1ee7cf97ac38`).
Apply the **whole** Team 03 delta, not the independent research branches.
Review overlaps with other teams before landing. No public CI or credentials
are needed for the controlled checks below. No UI or dependency changes.

## Runtime vs host contracts

- **Paired owner:** [role questions](../../crates/server/SUPERVISOR.md)
  add aliases and an explicit one-exchange help or escalation route.
  A role label cannot confer authority. Delivery waits for an eligible turn;
  a consumed message does not establish impact.
- **Scheduling:** [per-Mission budget](slp-scheduler.md) enables two
  mutually opted-in FIFO Missions in a project, with a legacy exclusive
  barrier. Existing review counts and explicit patch approval remain separate.
  This limits scheduled work, not provider billing.
- **Recovery:** after explicit Stop, an abandoned step stays fenced. Trusted
  local monitors may call `Service::stop_target`, then independently establish
  that all descendant processes have terminated and all slots were released
  for that exact challenge. Only then call `Service::reconcile_stopped_step`
  with `service::StopEvidence` containing the scope and distinct retained
  SHA-256 receipts for both observations. The service verifies the live
  scheduler, outstanding step, scope, generation, and transaction fences.
  It does **not** verify external process state or authenticate evidence by
  looking at a digest. No proof, no reconciliation. No HTTP override,
  automatic retry, restart approval or stale result acceptance.
- **Native boundary:** [turn admission](slp-turn-grant.md) is a host API,
  not a service switch. Team 01 supplies a negotiated turn, Team 02 supplies
  enforced custody and grants, Team 04 supplies bound content. Their production
  adapters must be integrated and tested together. Until then keep Mission
  JSON/scratch/no-tools and direct native coding separate.
- **Outcome:** [coordination evidence](slp-coordination-evidence.md)
  requires a Team 07 oracle that checks the actual merged candidate.
  [Paired comparison](slp-paired-trace.md) additionally requires independent
  token, spend and interval observations. Do not substitute weighted scheduler
  units for USD or DAG path length for delegation depth.

## Integration gate

```sh
cargo fmt --all -- --check
cargo clippy --locked -p dreaming-slp -p dreaming-server --all-features --all-targets --no-deps -- -D warnings
cargo test --locked --workspace --all-features --all-targets --no-fail-fast
cargo test --locked --workspace --all-features --doc
# Deliberate negative control: status fixture_only, exit 3
cargo run --locked --quiet -p dreaming-slp --example slp_paired_trace \
  < crates/slp/examples/slp_paired_trace/fixture.json
```

Run again on every integrated candidate, including the Lead's final merge.
Use the source-locked reference and license notes in the linked documents.
This is new Rust code using existing APIs; no third-party source was copied.
Real local Git, database and controlled subprocess checks are not evidence
of a live provider, Windows/WebView2 behavior, UI acceptance, a latency target,
or a quality improvement over direct coding. Do not export private traces.
