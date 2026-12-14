# Record the direct-chat browser journey

This is a **controlled protocol** integration test for CORE_A. A real Chromium
renders Rust/WASM from the Rust loopback host. The provider is a compiled
stdio test fixture; it verifies decisions and continuation IDs but **does not**
authenticate, execute a command, or run a model. No Windows, desktop authority,
performance, or native coding claim follows from this recording.

Start in a clean trusted checkout on Linux. Install the [build dependencies](../../README.md#linux),
Python 3.11+, Playwright for Python with its FFmpeg dependency, and a
sandbox-capable Chromium. Use a private, new output directory for each run.
Do not point the fixture variable at a live CLI.

```sh
set -eu
git diff --quiet HEAD --
cargo build -p dreaming-server --release --locked
sh ui/build.sh
# Cargo may locate test executables outside target/release/deps.
manifest="$(mktemp)"
cargo test -p dreaming-providers --test process_loopback --locked --release \
  --no-run --message-format=json > "$manifest"
DREAMING_PROCESS_FIXTURE="$(python3 - "$manifest" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    [exe] = [r["executable"] for r in map(json.loads, f)
             if r.get("executable") and r["target"]["name"] == "process_loopback"]
print(exe)
PY
)"
export DREAMING_PROCESS_FIXTURE
python3 ui/tests/core_journey.py --server target/release/dreaming-server \
  --dist ui/dist --chromium "$(command -v chromium)" --revision "$(git rev-parse HEAD)" \
  --profile release --out "$(mktemp -d)/evidence"
```

Use the printed output directory. Pairing occurs on a separate unrecorded page;
only the synthetic input, app, and final empty pairing form should be visible.
Keep `journey.webm` and `cases.json` together. The latter contains build hashes,
dependency mode, expected behavior, observations, and approximate time ranges
relative to the beginning of the capture. Pauses intentionally improve legibility.
If a run stops, `complete: false` does not qualify; save the traceback privately and
review the first failing transition before repeating. Never infer latency from video.
Check the capture for private details before sharing and keep large files out of Git.

Optional short playback copy, without overlays or retiming:

```sh
ffmpeg -i journey.webm -an -c:v libx264 -pix_fmt yuv420p -crf 18 -movflags +faststart journey.mp4
```

To test **profile creation and desktop authority separation**, run
`ui/tests/preview_permissions.py` with the same fixture and arguments but a
different fresh `--out` folder. This records profile authoring, not provider use.
The last case is an API assertion, indexed in JSON rather than a visual
transition: the paired browser requests a desktop editing turn, which must
be denied by the host before any thread exists. Never use a live CLI here.

## Record local model discovery

Build the controlled `catalog_loopback` test executable instead of
`process_loopback`: in the Cargo test block above substitute
`catalog_loopback` for both uses of `process_loopback` and export the path as
`DREAMING_CATALOG_FIXTURE`. This binary returns synthetic model metadata,
not a live account, and does not perform inference. Run two separate
recordings, each in a new browser and project:

```sh
for scenario in ok empty; do
  DREAMING_CATALOG_CASE="$scenario" python3 ui/tests/catalog_journey.py \
    --server target/release/dreaming-server --dist ui/dist \
    --chromium "$(command -v chromium)" --revision "$(git rev-parse HEAD)" \
    --profile release --out "$(mktemp -d)/$scenario"
done
```

The first journey compares direct chat and the saved Engineer profile,
including a model with no effort levels. The second requires a visible
explanation and explicit manual fallback when the list is empty. Neither
should send the draft, infer provider access, or grant desktop authority.
