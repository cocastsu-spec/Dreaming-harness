# Replay of an acknowledged peer exchange
This is a Linux-only qualification fixture, not product code. The candidate
source baseline is `680fd31832077d87f1e84eac6b6a22beede74430`. The driver
takes a separately built Dreaming server binary. Its checksum identifies
bytes, not their source: record the clean checkout ref/tree and the build
command separately. No router/config edits or real provider are needed. This ports the independent Team03
fixture previously delivered at test-only commit `3b7c7db7e808bbba09285174d3dd9a163c1f195c`.

## Run
Use Python 3 and Linux user/network namespaces. If unshare or loopback setup
is denied, leave the case NOT_RUN. Do not run outside isolation. On an
approved pre-provisioned Rust runner with its reviewed dependency cache:

    cargo build --locked --offline -p dreaming-server --bin dreaming-server
    server=target/debug/dreaming-server
    digest=$(sha256sum "$server" | cut -d' ' -f1)
    driver=tools/qualification/team03_comms/loopback.py
    python3 -IB "$driver" --fixture-control
    python3 -IB "$driver" --server "$server" --binary-sha256 "$digest"
    python3 -IB "$driver" --server "$server" --binary-sha256 "$digest" --negative-control

## What must happen
* Start two *separately paired, single-owner project hosts*, each with one
  sender and one recipient. They are not two accounts on a shared host.
  All request IDs/inputs, projects, CLI homes and databases are disposable.
* Each owner issues the same request ID in their own scope. Distinguish
  admission (HTTP 200), durable delivery (the exact peer receipt and its
  non-null delivered timestamp) and provider acceptance (matching in-progress
  turn/start reply, logged by the synthetic child). None means consumption.
* The synthetic Codex stdio child reaches a loopback fake upstream
  `POST /v1/responses` that really returns HTTP 429. It translates this into
  controlled Codex frames. Before running the pair, `GET /v1/models` on the
  **fake upstream** must succeed. This is not a FreeLLMAPI gateway check.
* Replay exact `/api/v1/messages/send` during delivery, after A fails with
  rate/usage-limit diagnostic or B is interrupted, and after restarting both
  hosts. Stop B while A remains live. Read state for a further 1.25 seconds
  after restart. One original receipt remains delivered, never consumed; the
  IDs, timestamps, composition starts, delivery starts and upstream calls
  must not change. Exactly one terminal system note (rate-limit diagnostic
  for A, requested interrupt for B), exactly one peer input, and no generated
  answer must persist. Replaying here is an explicit action of the test
  client. The fixture uses no web renderer and does not attest browser
  automatic sends.
* Foreign cookie → 401. Foreign envelope, changed body with an existing ID,
  wrong turn for Stop, or repeated terminal Stop → 409. No additional sends.
* A separate successful control reuses A's fixture label in a fresh
  disposable DB. It exercises a fake HTTP 200 result, one linked reply
  receipt in addition to the question receipt, and exactly one returned
  result. The two real host turn IDs, receipt IDs/timestamps, messages and
  provider launch counts stay fixed after deliberate duplicate and restart.
  A deliberately duplicated result receipt must fail the same oracle.
* Negative mode deliberately injects an extra HTTP call for A and independently
  adds a duplicate provider-start observation for B. The normal verifier must
  reject each. These injections check the oracle, not a product bug.

No website or native UI; unused required asset files are placeholders. No
live provider, external access, real keys or prompts. A short bounded trace
does not prove unlimited-time behaviour, actual Codex retry policy, tenant
isolation in a shared gateway, or FreeLLMAPI failover. The actor deliberately
makes exactly one call per provider start; extra launches from the product
would produce additional observations. Scratch home tokens and cookies
remain local and are never printed. No third-party code was imported.
Historical-binary smoke output is fixture confirmation only; it does not
attest runtime at the stated source baseline.

## Held-out 429 with Retry-After
The following adds exactly one distinct scenario to the existing fixture.
A fresh paired host receives a synthetic HTTP 429 JSON
(`error.code=quota_exceeded`, `Content-Type: application/json`) with
`Retry-After: 1` at the fake upstream/client boundary. The stdio fixture
validates the wire response and notifies Dreaming with only a structured
terminal 429: the header and raw body never reach Dreaming.

    python3 -IB "$driver" --fixture-control --held-out
    python3 -IB "$driver" --server "$server" --binary-sha256 "$digest" --held-out

After the terminal failure, the driver sends only authenticated GET reads for
at least 2 seconds (past the advertised delay). The same receipt and transcript,
one rate-limit notice, and no generated result must survive. The provider
launch and upstream HTTP counts must stay at exactly one original delivery
start and one original POST. A deliberately repeated same-intent POST follows
the read-only window; it must add nothing. Reopened host state must match.
The independent fake-HTTP control injects an extra POST to prove the counts
can detect a duplicate. This does not validate real Codex, FreeLLMAPI,
browser-side resending, or any gateway's handling of `Retry-After`.

## Stop once while a Direct provider reply is late

This is a new paired HTTP qualification case, not a replacement for
`crates/providers/src/process/codex/stop05_tests.rs` (including the existing
`direct_late_completion_is_not_interruption`). It exercises the direct-chat
admission receipt and Stop command, not peer-mailbox consumption.

    python3 -B tools/qualification/team03_comms/late_stop.py --fixture-control

The standalone control launches only the synthetic child over real pipes.
It deterministically holds the delayed interrupt ACK, late text and an
unrelated terminal until the first barrier, then holds the matching completed
terminal until the second. A separate negative injects a duplicate native
interrupt after the first barrier, which exits with 73 before allowing the
matching terminal. No Dreaming server or external service is opened.

For the exact verified baseline (historical comparison: `680fd31`)
`8ccafec90133470a55f604aa9a3330e95c9aa419`, bring up loopback only in an
isolated Linux network namespace (no other network device or routes), then run:

    python3 -B tools/qualification/team03_comms/late_stop.py \
      --server "$server" --binary-sha256 "$digest" \
      --product-source-ref 8ccafec90133470a55f604aa9a3330e95c9aa419

Do not substitute a historical binary. Record the verified build provenance
separately; the runner checks a supplied digest and declared ref, not the
binary's source attestation. No provider/router configuration is changed.

Expected at the paired host: one authenticated Stop accepted and one duplicate
POST rejected with 409; one native interrupt and one provider turn/start.
The late ACK, delta, and unrelated terminal must not settle the original
turn or change the transcript. Both controlled delays are kept under the
native five-second Stop budget. The exact matching `completed` notification
must remain `completed` with one cancellation-not-confirmed note, not
`interrupted`. Same-intent replay returns the original selection without
opening a new provider turn. Authenticated readback after a host restart
returns the same terminal state and transcript. No UI, real provider or
gateway is involved. The standalone control does **not** prove this host
behavior until the integrated run is executed on the exact build.

## Restart before the terminal for a recorded Direct Stop

This is one additional case on product
`a863a7d3ca96cb0c771b27178994915bedabce27` (historical fixture base: `e1b297c`). It uses the existing
`late_stop.py` actor and both latches without changing that case. It does not
test restarting after a completed turn or reconstruct a provider ACK.

Use an independently verified server built from that exact clean source and a
disposable, isolated Linux network namespace with only loopback. Linux
`pidfd_open` support is required to witness the original fixture actor exit.
Never use a previously built historical binary:

    python3 -B tools/qualification/team03_comms/stop_restart.py \
      --server "$server" --binary-sha256 "$digest" \
      --product-source-ref a863a7d3ca96cb0c771b27178994915bedabce27

The paired Direct host must accept the original Stop with HTTP 200 and show
one request note on the exact live turn. Record a single native interrupt and
release only the late ACK/text/unrelated terminal latch. With the matching
terminal still held, end the owned test host and verify its original fixture
actor exits. Reopen the same scratch store and re-pair; do not release the
matching-terminal latch, read a real provider, or resend a command.

In the same project/chat/turn the readback must be `failed`, not
`interrupted`, with `stopping=false`, the original requested-Stop note and
one host-restart/not-replayed note. This is not provider cancellation evidence.
No second app-server invocation, `turn/start`, or `turn/interrupt` is allowed.
The test compares the original transcript prefix, not the generated
restart note's time across two different host lifetimes.
