# Dreaming · browser and WebView frontend

## D19 · one application

Build from this checkout with Rust stable, the `wasm32-unknown-unknown`
target and `wasm-bindgen-cli 0.2.130` on PATH:

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked --version 0.2.130 wasm-bindgen-cli
sh rust/ui/build.sh
```

Serve `rust/ui/dist/` **only via the matching Rust service**, not a static
development server. Navigate to the service's origin, then enter the single-use
code in Connect. Don't put the code in URLs or capture it in logs. A paired
session is an HttpOnly cookie; no provider credentials belong in the browser.
This build does not publish an internet endpoint.

The Rust view uses Maud 0.28.0 for typed, escaped markup and web-sys for
DOM, events and same-origin Fetch. This avoids a separate JS business layer
and a second desktop app. Generated JS plus a loader glue the browser to the
WASM module. The server authorizes every command. A successful readback, not
a button click, determines displayed state. The standalone crate tests cover
the public wire projection and UI behavior; they cannot prove an adapter,
native session, browser or WebView works.

The layout references T3 at `ec6317f6`, specifically
`apps/web/src/index.css`, Sidebar, ChatView and workspace panels. It carries
forward the 256px project rail, 52px toolbar, 736px conversation column,
compact rows, dark/light neutrals, bottom composer and keyboard search.
Use Ctrl/Cmd+K for search, Alt+N for a new mission, Ctrl/Cmd+Enter to start
and Escape to dismiss a flyout. Stop targets the selected mission's own
generation and revision. Profile selection applies to a new launch only.
The Rust UI is additive: legacy and remote routes stay in place.

## D21 · measurement contract before tuning

Use an isolated lane, a release server and release UI from one recorded
checkout. Record OS/CPU/load, browser build, viewport, theme, fixture size,
cache semantics, frame interval and all failed iterations. Keep raw per-trial
times, a browser trace, sample count, nearest-rank p50/p95/p99, maximum,
and over-budget count per metric. Do not merge cold/warm groups.

* Target **10 ms**: navigation start through the first presented, interactive,
  authenticated workspace with actual readback and usable composer or mission
  controls. Separate browser-process launch, unauthenticated connect screen,
  cold assets/WASM, warm reopen, and first usable view. A spinner,
  module start or pairing form is not that endpoint.
* Target **15 ms maximum**: input timestamp to presented state for each
  transition (new, search, navigation, panel tabs, dismissal, refresh,
  start, stop). Report handler and DOM times separately; for mutations,
  distinguish pending feedback from final authenticated readback and any
  later provider/domain completion. Record provider latency separately.
* Browser frame callbacks are proxies, not proof of physical presentation.
  State the measurement boundaries and browser's refresh/scheduling limits.
  Report **TARGET_NOT_MET** if any measured max misses its budget; absence
  of instrumentation is not a pass. Never infer desktop performance from
  a headless browser or provider completion from a local HTTP response.
