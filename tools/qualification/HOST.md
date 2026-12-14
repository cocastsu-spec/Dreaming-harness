# Linux host scenarios

This is a separate evidence layer from filmed browser actions. Read the rows in
[host_cases.tsv](host_cases.tsv) as **stable ID, requirement section, action,
expected observation, required Rust probes**. A row is one behavior; every
listed probe must pass. Probe count, assertions, variants, reruns and every
unmapped test are not additional behaviors. Do not add this subtotal to other
ledgers without reconciling IDs and overlapping behavior on the same candidate.

The default **core** collection covers checkout, missions, profiles, adapter
contracts, mailbox and router state. The independent **service** collection,
[service_cases.tsv](service_cases.tsv), covers API decisions in an in-process
router, restart, archive and record lineage. It compiles the desktop feature
for the preview denial probe: an absent compile-time feature would be a weaker
check. This is not WebView2 or live HTTP evidence. Unmapped tests, including
repeated profile and Stop checks, stay in the suite results without credit.

## Run

Use Linux, Python 3.11+, Git, the pinned Rust toolchain, an offline Cargo cache
and a reviewed, clean checkout. This launches repository code, including
build scripts. Use a disposable machine with no accounts or credentials.
Use a fresh target folder for each candidate. Do not use a checkout that is
changing or share its target with another running build. From the runner repo:

```sh
cd tools/qualification
python3 -m unittest test_host_matrix
private=$(mktemp -d)
export CARGO_TARGET_DIR="$private/target"
python3 host_matrix.py --checkout /absolute/path/to/trusted-checkout "$private/receipt"
```

To run only the service collection, use a fresh destination:

```sh
python3 host_matrix.py --collection service --checkout /absolute/path/to/trusted-checkout "$private/service"
```

The output line contains the **local** candidate commit, grouped verdicts
and the report's SHA-256. Keep that digest separately. Record the exact tree
and executable hashes. Test scripts and product source may have different
Git commits; the receipt pins both. Do not relabel a branch build as a
published build merely because the two tips look similar.

Each case inherits the candidate and environment from the report and the
setup, source, binary and private logs from its suite. The oracle lists
actual Rust test functions; inspect those functions at the candidate, not
the current branch. Actual results are libtest outcomes, not a transcript
of internal variable values. An absent or ignored required probe produces
NOT_RUN. A failed assertion produces FAIL. A broken build or incomplete
output aborts collection; keep the partial logs for diagnosis, not credit.
Any failed suite makes the runner exit nonzero, even for an unmapped failure.

## Replay an audit without running the product

```sh
python3 host_matrix.py --verify "$expected_report_sha256" "$private/receipt"
```

Verification uses the collection in the report. To require the service
collection explicitly, add `--collection service`. Use the runner revision
recorded under `harness.commit` for older reports as well.

Keep all raw files private; build diagnostics can contain paths. The same
runner and plan recompute every case and total from the retained logs.
The verifier does not launch a stored executable. Hashes check integrity
against your independent digest, not machine identity or test authenticity.
These host checks do not demonstrate WebView, UI, model execution, OS
sandbox enforcement, real Cockpit connectivity or latency.
