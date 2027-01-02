# Offline key / scope decision receipt (qualification example only)

Run in this standalone crate at the exact handoff revision:

    RUSTFLAGS='-D warnings' cargo test --frozen --offline --release --example key_scope_receipt
    RUSTFLAGS='-D warnings' cargo run --quiet --frozen --offline --release --example key_scope_receipt

This new crate example reuses the existing Gate and its synchronous one-shot
callback. The callback only increments an in-memory provider or tool witness.
Both witness controls must increment independently on the expected allowed row.
No product files, production dispatch, HTTP handlers or package dependencies
changed. No network access, credential store, model, or filesystem action is
part of the matrix. Example output uses an internal sequential numeric ID
and a fixed status, never request IDs, user-supplied strings, or raw errors.

The matrix covers two witness destinations, four local fixture key states
(absent, empty, wrong, matching), five scope states (absent, different project,
different tab, stale generation, matching), and four prior grant states
(enabled once, pending, denied, revoked). On denial the grant remains
unchanged and neither counter increments. Matching inputs and an enabled
grant consume it and increment only that destination's own counter.
Exactly two positive control rows, all other rows denied. The two named tests
check counts, unchanged state, every serialized row, and absence of fixture
key/prompt/request-ID strings in emitted rows. The per-run output can be
checked independently as JSON; no raw inputs need to be captured.

Key identity is an intentionally artificial in-process fixture, not a
production credential verifier. This is evidence for the joined offline
qualification boundary and its own receipt stream only. No Dreaming session
cookie or FreeLLMAPI unified-key result is proved by this example. No
provider or actual tool was called, even for the positive controls. App-wide
logging, live key validation, gateway HTTP, Direct E2E, UI and Windows:
NOT_RUN by this example. Source of the change: original Rust; refers to
the existing first-party Dreaming gate in src/lib.rs. No donor code or
assets reused and no dependency imported.
