# Direct chat: evidence ledger

[9c817ea2](9c817ea2.json) is a historical **test run**, not acceptance of
the current branch. It records eleven Chromium behaviors, one separate
paired API authorization denial, and eight Linux controller behaviors.
Approval and refusal are distinct decisions; checking multiple DOM elements,
repeating the same flow, alternative datasets, timing samples and testing the
grader add **zero** cases. Count each behavior ID once across runs. Neither this
index nor the larger test suite establishes 200 independent behaviors by itself.

A case inherits the root candidate, tree, requirement version and OS, plus
its enclosing dependency mode, setup, driver and evidence. Browser rows
use the paired report and raw recording in the named ZIP directory, with
approximate seconds to seek; use the observations, not the video, for
`preview-write-denied`. The last step clears the pairing cookie in the
chat journey; this does **not** establish server-side session revocation.
The private evidence packet includes a Vietnamese viewing index. Retain the
original ZIP and the short playback copies outside the source repository.

## Audit without running or contacting a provider

From the repository root, with Python 3.11 or newer:

```sh
python3 tools/qualification/test_ledger.py
python3 tools/qualification/ledger.py docs/core/9c817ea2.json
python3 tools/qualification/ledger.py docs/core/9c817ea2.json --packet Dreaming-9c817ea2-browser.zip
```

The first command tests the verifier. The second checks manifest consistency
**only**. The third checks the original ZIP digest, each raw report, each
video digest, all recorded fields, and the separation of UI from API. For
a full receipt audit, use `--evidence DIR` instead of `--packet`; put the
named ZIP, both MP4s, `a1-notify-review.log` and `p20.json` there. Add
`--git` with recent Git and the original local candidate and harness
objects to compare the product tree and driver bytes. A shallow/squashed
checkout may not contain these objects. Digests bind files to the reviewed
manifest, not to a signed publisher. The tool cannot tell whether two
differently worded checks describe the same behavior; that requires review.

## Reproduction and limitations

Build clean, isolated product sources from `candidate`; take browser drivers
from `pairedBrowser.harness` and check the recorded script hashes. Follow
[the browser runbook](../../tools/qualification/BROWSER.md) for both drivers,
passing the **product** revision, not the harness SHA. The original controller
run used baseline embedded static assets as noted in the JSON. It tested
host behavior without a renderer. Rebuild the static assets, run the listed
Cargo command on Linux and retain a **new** report if testing a different
build. [P20-C1](a5-p20.md) must run separately without capture.

The timing proxy exceeded the 20 ms maximum. Native providers, real
multi-project edits, Windows startup/restart and WebView2 remain open.
See [native qualification](../../tools/qualification/README.md). Never
transfer a verdict to a later integration because the build looks similar.
