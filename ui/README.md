# Dreaming · browser and WebView frontend

## D19 · one application

Build from this checkout with Rust stable, the `wasm32-unknown-unknown`
target and `wasm-bindgen-cli 0.2.130` on PATH:

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked --version '=0.2.130' wasm-bindgen-cli
sh ui/build.sh
```

The [Windows app](../desktop/README.md) embeds this UI with its private service.
It opens directly without asking for a browser code.

For **browser mode**, serve `ui/dist/` **only via the matching Rust service**, not a static
development server. Navigate to the service's origin, then enter the single-use
code in Connect. Don't put the code in URLs or capture it in logs. A paired
session is an HttpOnly cookie; no provider credentials belong in the browser.
This build does not publish an internet endpoint.

The Rust view uses Maud 0.28.0 for typed, escaped markup and web-sys for
DOM, events and same-origin Fetch. This avoids a separate JS business layer
and a second desktop app. The generated JavaScript bindings and [boot.js](boot.js) load the
WASM module. The product build does not require a Node toolchain. The server authorizes every command. A successful readback, not
a button click, determines displayed state. The standalone crate tests cover
the public wire projection and UI behavior; they cannot prove an adapter,
native session, browser or WebView works.

The layout takes inspiration from the historical T3 Code source at `ec6317f6`, specifically
`apps/web/src/index.css`, Sidebar, ChatView and workspace panels. It carries
forward the 256px project rail, 52px toolbar, 736px conversation column,
compact rows, dark/light neutrals, a centered composer and keyboard search.
Use Ctrl/Cmd+K for search, Alt+N for a new mission, Ctrl/Cmd+Enter to start
and Escape to dismiss a flyout. In mission search, type part of the objective,
move with ↑ or ↓ and press Enter to open a result. Escape returns focus to the
previous control. Stop targets the selected mission's own
generation and revision. Profile selection applies to a new launch only.
This build serves only the local Dreaming interface.

In **Profiles**, choose a runtime, then select a model and reasoning level
from the current Cockpit catalog when available. The standalone host has
no configured router, so an empty list is expected. An unavailable saved
choice is not silently replaced. **New profile worktree** opens a
confirmation. **Create worktree** creates a real Git branch and linked checkout
from HEAD beside the host’s data directory before the profile is saved. In the
desktop app, this is private storage and **Ctrl+O** cannot open that checkout.
Canceling the editor does not remove either. A profile selection does not switch the project
in direct chat, confer permissions or make an isolated role checkout active.

For a saved Codex or Claude Lead, select its profile in **New mission**
and click **Check Lead setup**. This records a diagnostic for the exact
version, not permission to start. Expand the result for the workspace
revision, scope and transport reasons. Unknown grant and skill counts are
not zero. A missing operator binding blocks native work even when a CLI is
installed. Editing, archiving or duplicating a profile does not transfer
the check. **Profiles** shows the last matching check after restart.
A successful recheck still cannot start a model in this planning-only host.

The Supervisor panel starts on **Primary chat**. With a Mission selected,
choose **Current mission** to attach or toggle its separate local Supervisor.
Navigation resets the selector to Primary chat. Stopped Missions retain their
advisory metadata. When available, **Allow status updates** opts only the
selected Mission into recording its current local status and later changes.
Expand a status to see the source, revision and observation time. Turning off
pauses recording. Turning on takes one current snapshot if the revision
advanced, not a replay of missed steps. **Revoke status access** clears the
recorded samples even when paused. No files, transcripts, messages or live
agent monitoring are enabled. Editing or archiving a pinned profile can
disable its attachment and clear status access.

The paired browser listens for revision hints at the same origin. A newer
revision shows **Workspace changed**, pauses Start and hides earlier Mission
status samples until a fresh readback confirms access. Stop still targets
the selected Mission's own revision. Use **Refresh** to fetch the current
workspace. An event never runs a command or overwrites a draft. If the
stream is interrupted the browser retries, or asks you to refresh on a
terminal error. Standard server revision checks still apply when offline.

## D21 · performance measurements

The current limits are **100 ms for startup** and **10 ms per action**.
Use [latency_memory.py](tests/latency_memory.py) with Python Playwright
and psutil to measure these limits. The Playwright test driver is separate
from the application runtime.
The historical [performance.py](tests/performance.py) rollup still applies
10 ms for startup and 15 ms per action. Do not compare its verdicts directly;
recalculate against the current limits from comparable raw samples.
These are targets, not claims of measured performance.

Use an isolated lane, a release server and release UI from one recorded
checkout. Record OS/CPU/load, browser build, viewport, theme, fixture size,
cache semantics, frame interval and all failed iterations. Keep raw per-trial
times, a browser trace, sample count, nearest-rank p50/p95/p99, maximum,
and over-budget count per metric. Do not merge cold/warm groups.

- Target **100 ms**: navigation start through the first presented, interactive,
  authenticated workspace with actual readback and usable composer or mission
  controls. Separate browser-process launch, unauthenticated connect screen,
  cold assets/WASM, warm reopen, and first usable view. A spinner,
  module start or pairing form is not that endpoint.
- Target **10 ms maximum**: input timestamp to presented state for each
  transition (new, search, navigation, panel tabs, dismissal, refresh,
  start, stop). Report handler and DOM times separately; for mutations,
  distinguish pending feedback from final authenticated readback and any
  later provider/domain completion. Record provider latency separately.
- Browser frame callbacks are proxies, not proof of physical presentation.
  State the measurement boundaries and browser's refresh/scheduling limits.
  Report **TARGET_NOT_MET** if any measured max misses its budget; absence
  of instrumentation is not a pass. Never infer desktop performance from
  a headless browser or provider completion from a local HTTP response.

## D02 / D19 / D22 · local planning regression

From the repository root build the UI above and the service from the same
revision. In a Python environment with Playwright (tested with 1.62.0),
point the test at a trusted sandbox-capable Chromium executable. The test
starts the service on an ephemeral loopback port with a fresh temporary
home, git project, data directory and browser profile, then stops only its
own processes. Use an output directory that does not exist yet.

```sh
cargo build --locked --release --manifest-path Cargo.toml -p dreaming-server
python3 ui/tests/browser.py \
  --server target/release/dreaming-server --dist ui/dist \
  --chromium "$CHROMIUM" --revision "$(git rev-parse HEAD)" \
  --profile release --out ui/artifacts/local-planning \
  --advisor --incremental --profiles --keyboard --eligibility --mission-advisor --events --preflight --observe-mission
```

The eligibility and profile tests require a server with the same projection. Missing or unknown eligibility blocks Start. Existing missions keep their saved Lead revision; editing or archiving a profile never supplies a replacement pin. The passing cases cover pairing, panel and keyboard navigation, start,
planning, stop, responsive layout and persisted readback after restarting.
They do not prove a native provider ran, a desktop build launched, or the
performance targets were met. Keep diagnostic paths and screenshots private
until checked for sensitive project names or paths.
