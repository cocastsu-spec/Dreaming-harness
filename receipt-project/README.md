# Saved chat receipt after changing project (offline functional qualification)

Application code: 680fd31832077d87f1e84eac6b6a22beede74430, tree 1b208b5f34110e0e5c1453362a497bfaf187932d. Test-only parent: df0f28cc0f0d9e8558c10c789bca48b4e63bc46f. This standalone crate adds no application code or dispatch. All data is created under a temporary test directory. No external implementation was imported or adapted; the linked dependencies are the pinned Dreaming workspace crates and their existing Rust dependencies.

## Scope
- Real private bridge: `crates/server/src/embedded.rs::Embedded::handle` and `Service::open`. A, then B, then A each open the appropriate independently retained project store, with the same temporary app home. A is quiescent before the switch. The harness calls the bridge directly; it does not drive the OS folder chooser or run the platform host's selection code (`desktop/src/local.rs::open`).
- A: one genuine read-only admission in the real bridge creates one persisted receipt and request-to-thread selection. The only child is a disposable executable that counts its start and exits without reading stdin; the synthetic turn settles as failed, not as a successful provider response. Capture the settled byte blob and a working compact-read hint.
- B: a separate nonempty transcript was written through the scratch-only public Store API. It is a labelled setup fixture, not another successful admission. An A hint returns the full B transcript, identical to the unhinted B view excluding hint metadata. The selected A thread, turn, request, digest, original project, original prefix, and synthetic A prompt are absent from B's marked readback and both 409 replies (body and headers).
- Linked production UI model: `Session::receive` retains B and marks stale when given late A workspace data. `Chat::thread` resolves A's selection under A, cannot resolve it against B, and resolves B's own selected thread under B. The harness supplies the snapshots/selections to those public model methods; it does not demonstrate automatic DOM selection clearance or visual erasure.
- A prior send bearing the A project and, separately, a B-scoped continuation bearing the A thread each return 409 under B. Neither changes either persisted chat blob, B's public readback, or total child starts. This is not a global restriction on reusing a bare request ID in another project.
- Reopen A's store: exact A replay selects the original thread/turn and leaves A and B chat blobs byte-identical, with no new child. No workspace edits, new grants, endpoint or listener.

## Reproduce
Use a private test-only checkout of the specified parent; apply the supplied patch. Alternatively put the complete `receipt-project` folder next to `crates` on the exact application pin. Linux, verified Rust 1.100.1 / Cargo 1.100.1, existing offline crate cache, a private writable HOME/TMPDIR/CARGO_TARGET_DIR. No setup or install from the network.

    unshare -Urn -- cargo build --frozen --offline --manifest-path receipt-project/Cargo.toml --jobs 4
    unshare -Urn -- env -i PATH=/usr/bin:/bin TMPDIR="$TMPDIR" /usr/bin/python3 receipt-project/check.py "$CARGO_TARGET_DIR/debug/team08-project-receipt"

The scanner runs each check with fresh private markers, a cleared environment and a fresh temporary directory; whole output must equal the fixed status receipt and stderr must be empty. Raw transcripts, databases, session material, paths and compiler logs are never exported.

NOT_RUN: OS chooser, WASM/browser DOM, visual selection, video, Windows/WebView2, gateway/actual provider/tool and live E2E. Not a simultaneous-tab/host-sharing, crash or all-log privacy test. This checks only normal serial project host transitions and the specified local readback/receipt/selection.
