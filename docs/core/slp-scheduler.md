# Team 03: per-project scheduling and Mission budget v1

Base: a003fcdbf58c947d23d0a6be2eb57707e6ab3b0b (tree fc18e4dae6629b40d48d3c1c24fd1ee7cf97ac38).
Scheduler-only commit: 77331bd2f2dc89aa8d234220a3dd4f2af4cd0429. No provider, authentication, SQL schema, external dependency or UI changes.

## Integration

For the native Mission **start** command the paired owner may add this object inside **payload**, alongside objective, profileId and profileVersion:

    "budget": {
      "version": 1,
      "maxElapsedMs": 600000,
      "maxTurns": 12,
      "maxDepth": 3,
      "parallelMissions": true,
      "cost": { "maxUnits": 38, "lead": 2, "engineer": 5, "reviewer": 4 }
    }

- No budget = legacy exclusive scheduling. A local planning-only profile cannot accept a non-null budget. No provider-supplied action can change the limits. Snapshot serialization omits a missing budget, so an old snapshot still opens; a budget-bearing snapshot requires this reader. Back up before downgrading. The owner-facing client has no new control in this increment.
- Parallelism defaults off. Two distinct FIFO streams can overlap only with mutual opt-in. One active step per Mission is retained; a step can still contain up to two independent role turns. Maximum requested concurrent role turns per project is therefore four. Fairness is per runnable Mission step (not per token, millisecond or role). A legacy FIFO head is an exclusive barrier. Claim and settlement are serialized under the project owner; expensive provider/Git operations do not hold that lock. A single Stop targets one stream. Profile revocation interrupts all affected streams only after commit. Unknown shutdown remains a recovery case.
- Positive integer limits. Depth is longest dependency path in task nodes (1 to 32), not a review-round count. Time starts at owner acceptance, includes queue/owner wait and reopen, and uses a monotonic deadline per active step. Expiry signals the existing cancellation mechanism and awaits actual termination. It is cooperative, not a hard kill or rollback of Git work. It assumes a trustworthy system clock between steps and fails closed when the clock precedes the recorded start.
- maxTurns counts individual provider turns, including Lead decisions. Optional cost weights are positive integer scheduler units chosen by the owner, **not** actual billing, USD, tokens or provider-enforced limits. The host checks all settled receipts plus the complete next batch before any new turn. A pending owner-approved patch occupies the original job until its receipt replaces it; it is never billed as another turn. The original review limits and grant checks remain in force.
- Preserve the Plan.reserved_roles helper if another patch also changes orchestration.rs. Recovery can add its module hooks without replacing worker.rs; its active-stream test uses Active { cancel, parallel }. No second scheduler or worker process is required.

## Research and verification

Reviewed the target repository's MIT-licensed scheduler, SELECT ordered by rowid with outstanding-claim exclusions, SQLite transaction fences, native reply/approval workflow and existing two-job join. Reused the locked Tokio 1.54.2 implementation (MIT, Tokio contributors; source SHA 6eb667dfcfb290b906e40949bb2eccf27a6212fc), not vendored code:
- https://github.com/tokio-rs/tokio/blob/6eb667dfcfb290b906e40949bb2eccf27a6212fc/tokio/src/task/join_set.rs — cancellation-safe join_next with wake channel; a stalled first job no longer has to finish before a second admissible Mission starts.
- https://github.com/tokio-rs/tokio/blob/6eb667dfcfb290b906e40949bb2eccf27a6212fc/tokio/src/time/timeout.rs — Timeout polls its child first. Retain and await the handle, check elapsed time even for a ready child, preserve unknown termination.

Linux x86_64, Rust 1.100.1. Scheduler-only results (run again on the actual integrated head):

    cargo test --offline --locked -p dreaming-server --lib
    cargo clippy --offline --locked -p dreaming-server --lib --tests --no-deps -- -D warnings
    cargo fmt -p dreaming-server --check

49 passed, 0 failed including all 5 previous worker tests and 10 new tests. Additional exact-allowance approval branch in the existing Git restart test. Clippy and formatting passed. Tests use real owner, SQLite, async scheduler and Git. Test-only gates hold two claims open; fixture provider responses exercise Git approvals and restart without launching a CLI. These are not measurements of native provider overlap, direct-vs-SLP quality, real spend, UI, Windows or end-to-end latency. No UI change or video.

The unchanged in-process HTTP loopback suite also passed 32/32: cargo test --offline --locked -p dreaming-server --test loopback. It exercises existing pairing, planning, Stop, reload, grant and profile behavior; it is not a live-provider test.
