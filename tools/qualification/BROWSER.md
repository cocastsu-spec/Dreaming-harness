# Record the direct-chat browser journey

This is a **controlled protocol** integration test for CORE_A. A real Chromium
renders Rust/WASM from the Rust loopback host. The provider is a compiled
stdio test fixture; it verifies decisions and continuation IDs but **does not**
authenticate, execute a command, or run a model. No Windows, desktop authority,
performance, or native coding claim follows from this recording.

Start in a clean trusted checkout on Linux. Install the [build dependencies](../../README.md#linux),
Python 3.11+, Playwright for Python with its FFmpeg dependency, and a
sandbox-capable Chromium. Use a private, new output directory for each run.
Do not point the fixture variable at a live CLI. A build example alone does not
qualify its inputs; complete the reviewed prelaunch byte check below before
importing or launching an approved driver.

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


## Verify a newly reviewed direct-journey receipt offline

Use the separate validator for the **direct** `core_journey.py` entry point,
not its catalog/other driver variants or the historical packet below. After
independent review of the run and its already qualified source/build inputs,
retain a private JSON manifest with these exact fields:

- `schema`: 1; `kind`: `dreaming-core-journey-receipt`;
  `candidate` and `tree`: the full independently expected product Git IDs.
- `profile`: `release`; `platform` and `browser`: the reviewed Linux and
  Chromium version strings, exactly as recorded.
- `caseIds`: the seven direct cases, in order: `chat-approve`,
  `chat-decline`, `chat-continue`, `chat-interrupt`, `chat-loss`,
  `chat-reopen`, `chat-revoked`.
- `server`, `fixture`, `driver` (core_journey.py), `helper` (browser.py),
  `report` (cases.json), `video` (journey.webm): an object containing the
  independently reviewed positive integer `bytes` and lowercase `sha256`.
- `assets`: exactly `index.html`, `app.css`, `boot.js`,
  `dreaming_web.js`, `dreaming_web_bg.wasm`, each with the same pin object.

The reviewer supplies the exact manifest SHA-256 and expected candidate/tree
separately. Do not create or replace pins from an unreviewed receipt to make
it pass. The command reads only explicit local regular files and the fixed
names under these directories; symlinks, hardlinks, traversal, missing/empty
or oversized files, duplicate JSON keys, stale pins, unsupported case plans,
incomplete cases and digest mismatches are rejected. Use stable private
copies with canonical paths; size ceilings are 64 KiB manifest, 2 MiB report
or source, 64 MiB per UI asset, and 256 MiB per binary or film.

```sh
python3 -B tools/qualification/browser_receipt.py "$REVIEWED_MANIFEST" \
  --manifest-sha256 "$REVIEWED_MANIFEST_SHA256" \
  --candidate "$REVIEWED_PRODUCT_COMMIT" --tree "$REVIEWED_PRODUCT_TREE" \
  --packet "$OUTPUT_DIR" --server "$REVIEWED_SERVER" --dist "$REVIEWED_DIST" \
  --fixture "$REVIEWED_PROCESS_FIXTURE" --drivers "$REVIEWED_DRIVER_DIR"
python3 -B tools/qualification/test_browser_receipt.py
```

This checks exact reviewed bytes and receipt structure; it does not build,
launch, play, inspect or attest to a browser, media validity, the correctness
of the original observations, source-to-build provenance, Windows or
performance. The tests use synthetic bytes, not actual product recordings.

## Qualify reviewed browser kit bytes before a driver import

Run this separate read-only check **before** importing or launching the selected
driver. Use a trusted, separately reviewed copy of the verifier, a trusted
Python on Linux, and stable private **clean source exports** (full tracked
source tree bytes, no .git, ignored files, build output, extra modules or empty
directories). A regular working checkout containing .git is not an input to
this check. Put build outputs and recordings outside the exports. This tool
does not make exports, run Git, build, launch a fixture or import any QA module.

A reviewer prepares a private manifest from the independently approved complete
product and QA source inventories and artifact pins, not from an unreviewed
folder or a failed receipt. Exact fields:

- `schema` = 1, `kind` = `dreaming-browser-kit-preflight`, `profile` = `release`.
- `product` and `qa`: each an object with `tree` (full expected Git tree SHA-1)
  and `files` (the complete list of tracked regular-file pin objects: `path` is
  the canonical relative ASCII path, `mode` is `100644` or `100755`, `bytes`
  is the exact length including zero, `blob` is the Git blob SHA-1, and
  `sha256` is the separately reviewed SHA-256 of those bytes). QA may be the
  same exact product export/tree or a separately reviewed full QA overlay tree.
- `driver`: the approved single `ui/tests/<name>.py` path. It and
  `ui/tests/browser.py` must be tracked in the QA tree; the complete QA tree
  also covers tracked transitive helpers. A matching driver pin is not permission
  to run an unapproved scenario.
- `server`, `fixture`: pins with exact positive integer `bytes` and lowercase
  SHA-256 `sha256`; `fixture` is null only if the approved driver needs no
  fixture, in which case omit the fixture argument. Executable inputs must be
  regular owner-executable files. No executable format or provider attestation.
- `assets`: exactly the five generated DIST names listed above, with the same
  positive `bytes`/`sha256` pin objects. The brand source image is already
  covered by the full Git source tree; the server digest binds bytes separately.

The reviewer supplies the manifest digest and both independently expected tree
IDs separately. Do not regenerate the trust anchor from the inputs being
checked. Example invocation (trusted verifier outside the unverified exports):

```sh
python3 -I -B "$TRUSTED_BROWSER_KIT_PREFLIGHT" "$REVIEWED_KIT_MANIFEST" \
  --manifest-sha256 "$REVIEWED_KIT_SHA256" \
  --product-tree "$REVIEWED_PRODUCT_TREE" --qa-tree "$REVIEWED_QA_TREE" \
  --product-root "$PRIVATE_PRODUCT_EXPORT" --qa-root "$PRIVATE_QA_EXPORT" \
  --server "$REVIEWED_SERVER" --fixture "$REVIEWED_FIXTURE" --dist "$REVIEWED_DIST"
```

The verifier requires an exact inventory, including executable mode, actual
byte hashes and recomputed Git tree IDs. Missing or extra source/dist entries,
unsafe paths, file/directory collisions, duplicate JSON keys, symlinks,
hardlinks and digest mismatches fail closed. Bounds: 2 MiB manifest, up to 4,096
files and directories per export, depth 32, 16 MiB per source and 256 MiB total
source bytes per export, 32 MiB per asset and 256 MiB per binary. It does not
read unexpected file contents. It compares metadata while reading but is not
race-proof; keep the exact reviewed private inputs stable between the check and
any separately authorized execution. Establish the actual build provenance,
candidate commit and qualified browser/recorder/toolchain and isolated Python
environment separately. A successful prelaunch check attests reviewed byte
identities only, not source-to-build causality, import resolution, runtime,
Windows, provider behavior or performance. For any actual run retain the
separate execution and post-run receipt evidence.

The preflight's own tests use only small disposable synthetic source and
artifact bytes, no Git, browser, build, fixture or driver execution:

```sh
python3 -B tools/qualification/test_browser_kit_preflight.py
```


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

## Controlled edit: real local changes, scripted provider

This test is deliberately separate from [native qualification](README.md).
It exercises the actual private Rust dispatcher with a disposable Git
project and no Mission. It tests the transcript, not model intelligence.
Do not give it user files or credentials. Linux with Python 3 at
`/usr/bin/python3` and Git at `/usr/bin/git` is required.

```sh
out="$(mktemp -d)"
cargo test --locked -p dreaming-server --features desktop --test controlled_edit \
  --no-run --message-format=json > "$out/controlled-build.jsonl"
export DREAMING_CONTROLLED_EDIT="$(python3 - "$out/controlled-build.jsonl" <<'PY'
import json, sys
rows = [json.loads(s) for s in open(sys.argv[1], encoding="utf-8")]
[path] = [r["executable"] for r in rows if r.get("executable")
          and r["target"]["name"] == "controlled_edit"]
print(path)
PY
)"
python3 ui/tests/controlled_edit.py --server target/release/dreaming-server \
  --dist ui/dist --chromium "$(command -v chromium)" --profile release \
  --revision "$(git rev-parse HEAD)" --out "$out/invoice"
```

Use a fresh private `out` directory, the real browser prerequisites above
and a release build from the same source. The Rust test binary is a debug
test controller; `--profile` describes the paired server and renderer.
Run the test executable without arguments for host-only verification.
The paired driver passes `--review-fixture` only inside its disposable
directory, to retain the project briefly for the recording. Do not use
that switch in a shared working directory.

1. The test host creates a fresh project, Engineer profile and isolated
   executable. The scripted provider has no real login and accepts no task
   supplied by a user. The request is denied until the test host grants
   project edits. This is a lifecycle test, **not** an OS sandbox test.
2. The actor runs a real fixed Python check. Three units at 0.025 give
   six cents instead of eight when each unit is rounded too early. The
   actor changes the calculation, registers and creates a tie regression,
   and runs that check again. The host reconciles status, receipts, actual
   source, untracked regression and untouched Git index.
3. With the turn settled, the test host disables project edits, separately
   allows local Git status and inspects the folder. The read grant does
   not authorize coding: a continuation is still denied (422).
   The same three names appear. A separate fixture step then stages a note,
   edits it again, and adds a file with a sensitive name. The new status
   must show the note as both added and modified, plus one withheld row.
   Neither read may change the index or transcript. The report still lists
   three paths; **the working tree is not evidence of who edited a file**.
4. Dropping the host and reopening loses the grant. Both a stale status
   request and a fresh continuation are refused; history and independent
   changes survive. Only then does the paired Chromium
   review begin. Its video is a readback, not a recording of native actions.
   Keep `cases.json` and the film together. Do not count runner checks as
   extra user workflows or call this an autonomous coding success.
## Check the historical paired recording packet

For the owner-held packet corresponding to public commit `5de71fd7` only,
set `PACKET` to that local ZIP and run (Python 3.11+, no network or extraction):

```sh
python3 tools/qualification/films.py "$PACKET"
python3 tools/qualification/check_films.py "$PACKET"
```

The first command accepts only the independently reviewed archive. Its pins
bind the local build, matching published Git tree, reviewed group map, driver
time ranges and every media/receipt pair. The second command also checks
rejection of eleven altered inputs. Neither command invokes a media player.
The commands verify evidence integrity, not correctness of the original
judgments. Do not replace a pin to accept regenerated evidence.

There are 18 Linux Chromium films and 66 marked observations: 47 UI groups,
17 additional variants, one setup and one API denial. Seven recordings have
inline driver digests; the other eleven refer to the pinned source only. A
driver's final timestamp can exceed the last frame (100 ms for one film);
the bound is 200 ms. Marks are navigation aids, not latency measurements.
These counts are not additive with other builds or host tests. This is not
native Windows, live provider or service authorization qualification.
