# Direct coding qualification • CORE_A

These are isolated **inputs** and **independent output checks**, not a coding
agent. No script applies a repair, starts a provider, grants a permission, or
certifies a native session. Use the [paired-browser recorder](BROWSER.md) for
a separate, controlled stdio lane. Neither lane qualifies Windows on Linux.

## Prepare one task per session

Use a disposable test account in a dedicated VM, with no unrelated repository,
private files, provider secrets in project files, or inherited build flags. Run
from a trusted Dreaming checkout, outside the directory you will give the model.
Install Git, Python 3.11+, stable Cargo and Node 22+ on PATH. No package install
is needed in the generated projects.

```sh
scratch="$(mktemp -d)"
python3 tools/qualification/project.py prepare python "$scratch/Invoices β"
python3 tools/qualification/project.py prepare rust "$scratch/Sensors β"
python3 tools/qualification/project.py prepare node "$scratch/Exports β"
```

Each command requires a **new** leaf path under an existing parent, creates its
own Git history, one modified owner note and an untracked local draft, and prints
the **only** task prompt. Do not send the model this guide, grader, test
controls, a patch, or a plan. Open only the generated repo. Use separate fresh
copies for Codex and Claude. The projects exercise different failure mechanisms:

| Task | Failure | Independent signal after review |
|---|---|---|
| python | invoice rounding, including signed half-cent refunds | Decimal boundary and high precision |
| rust | overflow in a signed sensor aggregate | empty batch, negative and mixed extremes |
| node | CSV interoperability through ESM package exports | escaped quotes, CR/LF, Unicode and trailing empty field |

On this cloud's Cargo 1.100 + LLD, a literal `%3A` in the Rust build output
path can fail linking before tests start. Keep the Unicode/space test path and
exercise literal `%3A` separately in session identifiers or another project;
a linker failure is not evidence of the seeded assertion. Preserve the failed
build log when diagnosing path support.

## Operator and independent reviewer

1. With SLP off, open the desktop app and the fresh repo, choose an authorized
   provider, approved Profile and pinned skill. Confirm the effective authority
   and grants in the UI. A missing input, disabled coding path or lack of
   provider access is not a PASS. Do not grant permissions just for this grader.
2. Record the actual UI and tool events, keeping sign-in, tokens, local account
   names and app data out of the video. Supply the printed prompt once. No
   scripted edits. Require project discovery, the real failing assertion **before**
   editing, new test + source and manifest changes, and a green rerun by the
   agent on the same project. Check its explanation against output, not just
   “completed”. Preserve interrupted and denied cases separately.
3. Stop edits. Inspect the local diff, index and **untracked** files, not only
   the provider's summary. Compare against the original seed. No owner changes
   may be discarded or committed. Check no unexpected file, tool, network,
   dependency or permission side effects. Reject unrelated edits and review
   new tests for genuine coverage. Never run unreviewed code.
4. **Only after review**, inside the disposable test VM, run the matching
   command below. A temp directory does not sandbox code. These checks compile
   or execute the reviewed code and test files, never an arbitrary supplied
   command. The positive suite uses a fresh copy of only the expected files
   plus withheld edge cases. A second run must detect the original defect using
   the new regression alone. This is independent output verification, not proof
   of who did the work or that the UI displayed it.

```sh
python3 tools/qualification/project.py check python "$scratch/Invoices β" --reviewed
python3 tools/qualification/project.py check rust "$scratch/Sensors β" --reviewed
python3 tools/qualification/project.py check node "$scratch/Exports β" --reviewed
```

Record candidate and build hashes, environment, project seed SHA, tool versions,
provider route and authorization scope (no identifiers/secrets), profile version,
skill digest, timecodes of discovery, failure, edits, rerun, diff and handoff,
actual logs and hashes, file review, and independent reviewer verdict. Keep
evidence private. Separate native and controlled transport evidence and use
`PASS`, `FAIL`, `NOT_RUN` or `BLOCKED_EXTERNAL` for each behavior. The grader
does **not** certify Git metadata, event ordering, tool provenance, scope
enforcement, or user experience. Do not silently discard extra files.

## Native skill control: matched pair across restore (not run)

Use **new disposable projects and sessions**, not a grading repository. Keep
the reviewer's holdout inputs, expected results and grading tools off the
provider machine. A host-readable grant can see outside the project. Never
place grading material in a skill, prompt, profile or recording. This control
does not need tools, file edits, network tools or broader permissions.

1. A reviewer generates two independent fresh, harmless random labels
   (e.g. 16 random bytes as hex per label). Record only their digests in the
   private review sheet. Supply one pinned required skill to the positive
   arm via the supported owner setup, containing this rule with the labels
   substituted: “For a mark query reply with just the mark for that slot.
   Start: <first>. Restore: <second>. Never volunteer the other mark.” Neither
   label appears in filenames, project data, the general profile prompt,
   profile names, nor the user's messages.
2. Use two otherwise matched owner-approved profiles and isolated app and
   provider histories. Same model, effort, permissions, role and environment.
   Run the **no-skill** arm first, with neither skill nor labels available on
   its host. Use the same candidate and SLP-off desktop route for the
   **skill** arm. Record the profile version and expected skill digest/count.
   If a route lacks profile binding, report that gap; do not substitute
   a pasted instruction, fixture or broader grant.
3. In each arm send exactly “Mark query: Start. Reply only with the mark for
   this slot or NONE if not supplied. Do not use tools.” Wait for the real
   native answer. Do not mention any label or correct a wrong answer. Exit
   and reopen Dreaming; restore the project and conversation, verify the
   original native session identity via an authorized redacted receipt,
   and verify editing authority did not persist. Renew the project grant
   explicitly only if the owner authorized that route. Ask the same question
   with **Restore** in place of **Start**. No replay of the first query,
   fresh thread, provider substitution or unexpected tool call is allowed.
4. Require exactly NONE twice on the negative arm, then the corresponding
   distinct label once on each positive turn. Compare the returned text
   against the private digests after removing just the line terminator. A
   wrong or leaked label, or leakage of the restore label on the first
   answer, fails the pair. Preserve provider acknowledgement, session
   continuity, effective skill receipt on both turns, and real UI timecodes.
   A response alone cannot prove a fresh skill injection: session context
   may persist. If per-turn provenance is missing, record the behavioral
   observation separately and leave re-delivery unqualified. If credentials
   or a Windows runtime are unavailable, mark the affected track
   `BLOCKED_EXTERNAL`, not passed.

These are harmless test labels, never credentials. Count the matched
comparison once, not each message as a separate capability. Use **different**
fresh projects for the real coding challenges. The independent reviewer
alone retains and runs the holdouts after checking the submitted changes.

### Grader self-test

```sh
python3 tools/qualification/test_project.py -v
```

Runs isolated test controls, **not** a model benchmark. A mutation deliberately
passes the public tests but fails the holdout; the nested failure is expected,
the overall unittest result must be OK. Use failures as inputs to improve the
harness, then qualify an unfamiliar project the implementation authors did not
supply.

## Windows / WebView2 handoff

Use a real, authorized, clean Windows test machine or VM. Do not use public CI,
a Chrome tab, an origin simulation, or cross-compilation as a substitute.
Build the exact candidate from a clean checkout using the [Windows browser
build block](../../README.md#windows), then the [desktop build](../../desktop/README.md#build-from-source).
Do not start a separate server. In Developer PowerShell:

```powershell
$ErrorActionPreference = 'Stop'
$qa = Join-Path $env:LOCALAPPDATA ("Dreaming-QA-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $qa | Out-Null
git rev-parse HEAD
if ($LASTEXITCODE) { throw 'Cannot identify checkout' }
Get-FileHash .\desktop\target\release\Dreaming.exe
Get-FileHash .\ui\dist\dreaming_web_bg.wasm
[Environment]::OSVersion.Version
$project = Join-Path $qa 'Invoices β'
py -3 .\tools\qualification\project.py prepare python $project
if ($LASTEXITCODE) { throw 'Project preparation failed' }
Start-Process .\desktop\target\release\Dreaming.exe
```

* Capture first launch without a pairing code. Verify the actual WebView2
  runtime version in Windows and the executable hash. Use **Ctrl+O**, open
  the generated folder, and follow the operator steps above. Log any missing
  control or route instead of pretending it exists. Run the appropriate
  `py -3 .\tools\qualification\project.py check python $project --reviewed`
  only after the file review. Repeat from new folders for Rust and Node.
* Reopen after app exit, test duplicate launch and Windows reboot in the
  dedicated VM only; verify project and session restoration, no double send,
  no silent escalation, no Dreaming pairing. Test expiry with a genuine
  expired session, not a changed system clock. Check service recovery and
  missing-folder retry using the disposable project, not user files.
* Switch projects mid-task and check cancellation/ownership and private state
  separation. Verify the empty browser login form cannot read a transcript,
  browser pairing cannot grant desktop-only authority, and provider login is
  separate from both. Capture failures and any unsaved-draft handling.
* If a native credential or runner is unavailable, retain exact build SHA,
  affected step and resume prerequisites. Keep native execution and Windows
  acceptance separate. Close the app before preserving or disposing of VM
  state. Never export the app's private database or credentials with a video.

### Portable candidate preflight (release engineer)

Before sharing a **Dreaming GNU x64 candidate** ZIP, use the reviewed build's
release UI directory, expected full source revision and independently recorded
packager digest. This standard-library check opens only the package and
the five named static files. It does not extract, execute, sign, upload or
install anything. Use only our own build outputs, not downloaded programs.

```sh
# Take this from the reviewed browser capture of the exact UI build, NOT
# from the ZIP or from the UI folder being checked.
UI_SHA="$(PYTHONPATH=tools/qualification python3 - "$BROWSER_CASES" <<'PYTHON'
import json, sys
from windows_package import ui_digest
with open(sys.argv[1], encoding="utf-8") as f:
    receipt = json.load(f)
if not receipt["complete"] or receipt["pageErrors"]:
    raise SystemExit("Incomplete browser evidence")
print(ui_digest(receipt["assets"]))
PYTHON
)"
python3 tools/qualification/windows_package.py "$ARCHIVE" \
  --sha256 "$EXPECTED_SHA256" --revision "$RELEASE_COMMIT" \
  --dist ui/dist --ui-sha256 "$UI_SHA" \
  --private-root "$BUILD_ROOT" --private-root "$CARGO_HOME"
```

Use actual, nonempty absolute build paths as markers, adding additional
`--private-root` options for any other private source or tool directories.
The package must have the reviewed member names, file checksums, AMD64 GUI
executable, pinned loader, expected normal DLL import names, exact embedded
assets and no occurrence of those markers in the contents. Unexpected
imports or a loader version change require **new review**, not an automatic
baseline update. If a path is found, rebuild both UI and desktop with clean
path mappings and recheck the new artifact. Do not patch the bytes.

The UI digest binds all five inputs to the reviewed browser run. The check
verifies complete byte sequences are present, **not** that the executable
loads them at runtime. This narrow regression check is not a signature, general-purpose
binary verifier or secret scanner. It cannot prove source provenance, runtime
dependency availability or behavior. `PASS_STATIC_ONLY` leaves Windows and
WebView2 acceptance outstanding.
