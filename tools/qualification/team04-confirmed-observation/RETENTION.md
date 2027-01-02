# Clock and revocation contract (scratch qualification only)

This is an **add-on to the local prototype** `4de8592a3eb0b4f4826fdc7dca4972549077381f`
(parent: `8ccafec90133470a55f604aa9a3330e95c9aa419`). It is not a product
implementation, schema or migration. The earlier prototype's synthetic read
compared only the supplied tick to the deadline. Its negative lookup at expiry
was not a permanent withdrawal: it kept neither a high-water mark nor an expiry
tombstone. The original restart test is preserved unchanged. This fixture
qualifies a different behavior in a separate, freshly created SQLite Store.

## Contract

- The unit of retention is one owner-confirmed observation in an exact physical
  project. In the fixture, each observation has a distinct fixed source ID and
  source revision 7. These five built-in records, bodies, owner choices and
  source witnesses are synthetic. There is no external input to import or
  automatic admission. This is not a saved owner rule; nothing enters a prompt.
- Time is an injected optional **trusted** integer tick in a single ordered
  clock domain. It is not a reading from an OS clock. A successful admission
  or eligible lookup at a new tick commits the project's high-water mark and
  converts every due live item to a body-free expiry tombstone, before
  returning any body. Expiry is exclusive: visible only while tick < deadline.
  Missing or regressed time returns an error with no content and no clock
  write; equality with the floor works for still-live records. A clock error
  may obscure a denial's reason; it never releases a retired record. A failed
  commit cannot justify returning content.
- A trusted large forward jump has **no grace period or magnitude threshold**:
  it expires every reached deadline, even items not looked up. Subsequent
  backwards correction does not revive them, including after restart. This
  sacrifices availability if an upstream authority misclassifies a jump.
  An uncertain clock must be passed as unavailable. The fixture does not decide
  whether a real sample is trustworthy, measure sleep time, or run expiry in
  the background while demand is idle.
- Lookups require a current, matching, available source witness. Unavailability
  alone denies that lookup; it is **not** an authenticated permanent revocation.
  Separate explicit owner-withdrawal or an exact-source-revision revocation
  commits a permanent body-free denial without requiring time. It requires a
  current expected Store version and a test witness for the opened host. A
  wrong host or source version cannot retire the record. No broad project or
  cross-source revocation is implied.
- A historical request receipt contains a revision, not an authorization or
  cached body. Replaying a prior confirmation does not restore the record.
  Neither fresh confirmation of a terminal ID nor a newly available source
  revives it. Other valid, unexpired observations remain visible. Stale version
  conflicts are failures, not automatic retries.
- Guarantees concern future successful inspections against this same intact
  Store, after the denial/expiry commit. They do not revoke already returned
  copies, undo provider-side effects, or establish physical erasure. No
  restored or tampered backup, power-loss/clock failure source, concurrent
  producer, Windows identity, provider, UI or live agent memory was tested.
  The explicit lookup may write **retention bookkeeping** in the scratch
  store. It is not a read-only product API. A new runtime/schema would require
  separate review, scoped authority, trusted time/source and migration design.

## Reproduce

Apply the previous prototype patch to its named upstream parent, then this
follow-up patch to the resulting prototype tree. Run on Linux with filesystem
birth-time support and the workspace's locked dependencies already available:

```sh
cargo test --offline --locked -p dreaming-store --test team04_confirmed_observation_restart -- --nocapture
```

`retention::retention_clock_and_withdrawal` creates a mode-0700 tempdir,
opens the physical synthetic project using the prototype's held-root checks,
and launches seven independent subprocesses with an empty environment except
the fixture selectors and temporary directory. Each process reopens a separate
observation-only SQLite store:

| Step | Required result |
| --- | --- |
| seed | Empty lookup; five explicit confirmations at tick 10. |
| predeadline | Target visible at 19; unavailable or 18 denied without writes. |
| restart-rollback | At 10 still denied after reopen; 19 works; mismatched or unavailable source yields nothing. |
| boundary | At deadline 20 target absent with terminal expiry; control still present. |
| deny-after-restart | Rolling back to 19 still denied. Wrong revision or wrong host cannot revoke; explicit owner withdrawal without clock and exact source revocation on regressed clock succeed. |
| jump-and-replay | Old confirmation receipts cannot restore content, even a new confirmation on the current Store revision fails. A lookup for the control jumps to 100 (over another record's deadline of 40). |
| audit-reopen | At 39 the persistent floor denies release. At 100, two expired, one withdrawn, one source-revoked, one control visible. |

The parent independently reads SQLite in read-only mode after all children exit.
The final document contains no terminal body, the control survives, and the
chat/rule/effect/stream/linked-checkout tables and project directory are empty.
Worker functions appear as ignored in the outer Rust harness because they
are invoked explicitly in real child processes and their exit/markers are checked.

New Rust fixture and contract only. Reuses this repository's prior physical
root fixture and existing Store APIs; no third-party code, assets, dependencies
or new notices. No network, real clock changes, real credentials or provider.
