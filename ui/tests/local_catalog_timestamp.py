"""Paired real Release profile catalog timestamp acceptance, controlled metadata only.

Run only with independently reviewed external browser-kit manifest/digests and
private Linux sandbox-capable Chromium. The stock catalog_loopback chooses its
case from fixed CODEX_HOME: success/pending/success and runtime/manual retirement
share one dialog; empty, signed-out and wrong-id use separate genuine fixtures.
No fabricated response, fixture edit, transport failure injection, profile save,
workspace preset, start, Send, provider turn, grant or live credential.
"""
import argparse
from collections import Counter
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlsplit


DRIVER = "ui/tests/local_catalog_timestamp.py"
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
VIEW = {"width": 1440, "height": 900}
OPTIONS = "/api/v1/profile-options"
PAIR = "/api/v1/pair"
LABEL = "Local catalog observed at:"
AVAILABLE = "Local Codex · 2 models. This list does not grant access or confirm quota."
UNLISTED = "This model was not listed by local Codex. Your selection was preserved."
PENDING = "Checking the local Codex CLI…"
UNKNOWN = "timestamp-fixture-manual-before-discovery"
MANUAL = "timestamp-fixture-manual-after-retirement"
CASE_IDS = (
    "local-catalog-timestamp-real-accepted",
    "local-catalog-timestamp-stable-across-choices",
    "local-catalog-timestamp-pending-and-new-response",
    "local-catalog-timestamp-runtime-manual-retirement",
    "local-catalog-timestamp-empty-no-stamp",
    "local-catalog-timestamp-signed-out-no-stamp",
    "local-catalog-timestamp-wrong-id-no-stamp",
)
SCENARIOS = (("ok", CASE_IDS[:4]), ("empty", CASE_IDS[4:5]),
             ("signed-out", CASE_IDS[5:6]), ("wrong-id", CASE_IDS[6:7]))
FAILURES = {
    "empty": ("empty", "Local Codex listed no available models."),
    "signed-out": ("signed_out", "Sign in with your local Codex CLI, then refresh."),
    "wrong-id": ("unavailable", "Local Codex models unavailable. Check your CLI and refresh."),
}
REFERENCE_PINS = {
    "tools/qualification/browser_kit_preflight.py": "d11dbd12f12f1615c4f7ff158299363c9f1f575412007f45f5027bfe149626d6",
    "ui/tests/browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "ui/tests/native_codex_effort.py": "29c9ff6a9a5e429aa60da400b4388f5b47bad92092a2000e0892882c844731e8",
    "ui/tests/paired_relay.py": "d44850fa9b7003797ae375ff86448a183611008bf300d79cdc8f06ff117cb7a6",
    "crates/providers/tests/catalog_loopback.rs": "33c2bf598277bcc5b17b5b601d8c65e1600421194d5e0e03d438c9db60ce5501",
    "crates/providers/tests/catalog_cases/empty_pages.rs": "29e4e3833e0064965f8726a2906997734881b61f701168db2f193aecba378b30",
}

PRODUCT_PINS = {
    "crates/dreaming-web/src/browser.rs": "1949daac71cc05ccf0b422cbd8ae4f82dd0d8c6bef47b08f51c28320087bd915",
    "crates/dreaming-web/src/browser/picker.rs": "9cc75f5fff257f84ce596850b8247e2564b076ca16ec4645a73620a3d621d3cc",
    "crates/dreaming-web/src/choices.rs": "ec2777762dea6c694ff8e81a9d18039cf60b399d582ef20eee1bf01e2efbe09a",
    "crates/dreaming-web/src/choices/local.rs": "9bb64ddacc6a522d9614f486d608b6531a2e5570fcbbdaeccbfb150eeaa36c9a",
    "crates/dreaming-web/src/editor_view.rs": "098f518d4de4b81a33222539c6c802bd4ffd1a8e3538c9d47626c261a5ea1039",
    "crates/providers/src/process/codex/catalog.rs": "c89b582e94a2832d5f13db0b0c323c74ff2d6e9b6bbb97471abe75ff078d00b3",
    "crates/providers/tests/catalog_cases/empty_pages.rs": "29e4e3833e0064965f8726a2906997734881b61f701168db2f193aecba378b30",
    "crates/providers/tests/catalog_loopback.rs": "33c2bf598277bcc5b17b5b601d8c65e1600421194d5e0e03d438c9db60ce5501",
    "crates/server/src/service/options.rs": "09ff9cdd1b5953ee55ff04a3a70d10bd9f6700a46529dcd02d11893b36870900",
}

class Check(Exception):
    """Fixed, non-payload-bearing failure label."""


class Missing(Check):
    """An independently required runner or observation was absent."""


def check(value, label):
    if not value:
        raise Check(label)


def require(value, label):
    if not value:
        raise Missing(label)


def sha(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def exact_executable(path, reviewed_sha):
    # Explicit externally reviewed executable, not a shell wrapper. Resolve
    # nothing after this gate except the explicit absolute file itself.
    require(path.is_absolute() and not path.is_symlink(), "qualified-executable-path")
    with path.open("rb") as stream:
        before = os.fstat(stream.fileno())
        require(stat.S_ISREG(before.st_mode) and before.st_mode & stat.S_IXUSR
                and stream.read(4) == b"\x7fELF", "qualified-linux-elf-required")
        stream.seek(0)
        result = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
        after = os.fstat(stream.fileno())
    current = path.stat(follow_symlinks=False)
    def sig(s):
        return (s.st_dev, s.st_ino, s.st_size, s.st_mode, s.st_mtime_ns, s.st_ctime_ns)
    require(sig(before) == sig(after) == sig(current), "executable-changed-during-read")
    require(result.hexdigest() == reviewed_sha, "reviewed-executable-digest-mismatch")
    return result.hexdigest()


def args_for_run():
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("server", "dist", "chromium", "out", "fixture", "ffprobe", "kit-manifest",
                  "product-root", "qa-root"):
        parser.add_argument("--" + field, required=True, type=Path)
    for field in ("revision", "qa-tree", "kit-sha256", "chromium-sha256", "ffprobe-sha256"):
        parser.add_argument("--" + field, required=True)
    parser.add_argument("--profile", choices=["release"], required=True)
    args = parser.parse_args()
    require(sys.platform.startswith("linux"), "linux-browser-venue-required")
    for value in (args.revision, args.qa_tree):
        require(re.fullmatch("[0-9a-f]{40}", value), "exact-reviewed-source-tree-required")
    for value in (args.kit_sha256, args.chromium_sha256, args.ffprobe_sha256):
        require(re.fullmatch("[0-9a-f]{64}", value), "external-reviewed-digest-required")
    for field in ("server", "dist", "chromium", "out", "fixture", "ffprobe", "kit_manifest",
                  "product_root", "qa_root"):
        require(getattr(args, field).is_absolute(), "absolute-private-input-path-required")
    require(not args.out.exists(), "fresh-private-output-required")
    output = args.out.resolve()
    require(all(not output.is_relative_to(p.resolve()) for p in
                (args.product_root, args.qa_root, args.dist)), "output-must-not-mutate-kit")
    require(Path(__file__).resolve() == (args.qa_root / DRIVER).resolve(),
            "running-driver-must-be-in-reviewed-qa-root")
    return args


def preflight(args):
    # No browser launch, provider or fixture invocation before external kit
    # byte checks. The standard-library verifier does not attest a rebuild.
    require(all(sha(args.qa_root / path) == expected
                for path, expected in REFERENCE_PINS.items()), "reference-driver-or-fixture-pin")
    require(all(sha(args.product_root / path) == expected
                for path, expected in PRODUCT_PINS.items()), "product-behavior-source-pin")
    require(args.fixture.name.replace("-", "_").startswith("catalog_loopback_"),
            "reviewed-catalog-loopback-executable-required")
    verifier = args.qa_root / "tools/qualification/browser_kit_preflight.py"
    cmd = [sys.executable, "-I", str(verifier), str(args.kit_manifest),
           "--manifest-sha256", args.kit_sha256, "--product-tree", args.revision,
           "--qa-tree", args.qa_tree, "--product-root", str(args.product_root),
           "--qa-root", str(args.qa_root), "--server", str(args.server),
           "--fixture", str(args.fixture), "--dist", str(args.dist)]
    with TemporaryDirectory(prefix="dreaming-timestamp-preflight-") as home:
        controlled = {k: os.environ[k] for k in ("PATH",) if k in os.environ}
        controlled.update(HOME=home, TMPDIR=home, XDG_CONFIG_HOME=home, LANG="C.UTF-8")
        reply = subprocess.run(cmd, cwd=home, env=controlled, capture_output=True,
                               timeout=120, check=False)
    require(reply.returncode == 0 and not reply.stderr, "reviewed-browser-kit-preflight")
    lines = reply.stdout.decode("utf-8").splitlines()
    require(len(lines) == 2, "unexpected-kit-preflight-receipt")
    receipt = json.loads(lines[0])
    require(receipt["productTree"] == args.revision and receipt["qaTree"] == args.qa_tree
            and receipt["driver"] == DRIVER and receipt["fixturePinned"] is True
            and receipt["assets"] == len(ASSETS), "kit-receipt-mismatch")
    chromium = exact_executable(args.chromium, args.chromium_sha256)
    ffprobe = exact_executable(args.ffprobe, args.ffprobe_sha256)
    return {"productTree": args.revision, "qaTree": args.qa_tree, "kitSha256": args.kit_sha256,
            "byteOnlyPreflight": receipt, "chromiumSha256": chromium, "ffprobeSha256": ffprobe,
            "driverSha256": sha(args.qa_root / DRIVER), "serverSha256": sha(args.server),
            "fixtureSha256": sha(args.fixture),
            "assetSha256": {name: sha(args.dist / name) for name in ASSETS}}


def expected_stamp(ms):
    # Independent Python standard library calendar, no product formatter,
    # JavaScript Date, clock substitution or floating-point epoch conversion.
    require(type(ms) is int and 1 <= ms <= 253_402_300_799_999,
            "real-observation-milliseconds-outside-supported-range")
    moment = datetime(1970, 1, 1, tzinfo=timezone.utc) + timedelta(milliseconds=ms)
    return LABEL + " " + moment.isoformat(sep=" ", timespec="milliseconds").removesuffix("+00:00") + " UTC."


def local_only(context, origin, blocked):
    base = urlsplit(origin)
    def guard(route):
        url = urlsplit(route.request.url)
        if (url.scheme, url.netloc) != (base.scheme, base.netloc):
            blocked.append("nonlocal-request")
            route.abort()
        else:
            route.continue_()
    # Route only nonlocal requests. Exact local discovery is left untouched
    # at request stage for the separate response-stage CDP hold.
    context.route(lambda url: (urlsplit(url).scheme, urlsplit(url).netloc) !=
                  (base.scheme, base.netloc), guard)


def note_is(expect, modal, expected):
    note = modal.locator("#model-note")
    expect(note).to_have_text(expected)
    note.scroll_into_view_if_needed()
    expect(note).to_be_in_viewport()


def no_stamp(expect, modal, *, visible=None):
    note = modal.locator("#model-note")
    check(note.count() == 1, "missing-model-note")
    if visible is not None:
        note_is(expect, modal, visible)
    check(LABEL not in note.text_content(), "unconfirmed-catalog-retained-timestamp")


def choice(expect, modal, model, level, *, disabled=False):
    field = modal.locator("#model")
    effort = modal.locator("#reasoning")
    expect(field).to_have_value(model)
    expect(effort).to_have_value(level)
    if disabled:
        expect(field).to_be_disabled()
        expect(effort).to_be_disabled()


def select_catalog(page, native, expect, modal, model, effort=None):
    details = modal.locator("#profile-catalog")
    check(details.count() == 1, "missing-local-catalog")
    if not details.evaluate("e => e.open"):
        modal.locator("#profile-catalog-toggle").click()
    # IDs are fixed synthetic fixture values, never user strings.
    target = modal.locator(f'.profile-model-choice[data-id="{model}"]')
    check(target.count() == 1, "exact-local-model-row")
    expect(target).to_be_visible()
    target.click()
    expect(modal.locator("select#model")).to_have_value(model)
    if model == "alpha":
        native.exact_levels(modal, ["medium", "high"])
        if effort is not None:
            native.choose_last_level(page, modal, effort)
            native.exact_levels(modal, ["medium", "high"], selected=effort)
    else:
        native.exact_levels(modal, [])
        expect(modal.locator("#reasoning")).to_be_disabled()


def observed_response(native, response, snapshot, status):
    check(response.status == 200, "real-discovery-http-status")
    scope = {"projectId": snapshot["projectId"], "expectedRevision": snapshot["revision"],
             "discoverLocalCodex": True}
    check(native.body(response.request) == scope, "real-discovery-request-scope")
    reply = response.json()
    check(reply["projectId"] == snapshot["projectId"] and reply["revision"] == snapshot["revision"]
          and "router" not in reply, "real-discovery-reply-scope")
    local = reply["localCodex"]
    check(local["source"] == "codex-app-server" and local["status"] == status,
          "real-local-catalog-status")
    stamp = expected_stamp(local["observedAtMs"])
    if status == "available":
        check([(m["id"], m["reasoning"], m.get("defaultReasoning")) for m in local["models"]]
              == [("alpha", ["medium", "high"], "medium"), ("beta", [], None)],
              "real-local-catalog-models")
    else:
        check(local["models"] == [], "failure-catalog-not-empty")
    return local["observedAtMs"], stamp


def discovery(page, origin, native, expect, requests, modal, snapshot, draft, *,
              status="available", prior=None, pending_choice=None):
    scope = {"projectId": snapshot["projectId"], "expectedRevision": snapshot["revision"],
             "discoverLocalCodex": True}

    def action():
        button = modal.locator("#discover-local")
        expect(button).to_be_enabled()
        held = []
        released = set()
        cdp = None
        enabled = False

        def release(request_id):
            cdp.send("Fetch.continueResponse", {"requestId": request_id})
            released.add(request_id)

        try:
            if prior is not None:
                # Actual HTTP response-stage hold, not a mock or modified
                # failure. Only this exact local discovery POST is expected.
                cdp = page.context.new_cdp_session(page)
                cdp.on("Fetch.requestPaused", lambda event: held.append(event))
                cdp.send("Fetch.enable", {"patterns": [{
                    "urlPattern": origin.rstrip("/") + OPTIONS, "requestStage": "Response"
                }]})
                enabled = True
            with requests.arm_discovery(scope), page.expect_response(
                    lambda r: native.exact(origin, r, OPTIONS, "POST"),
                    timeout=native.REFRESH_TIMEOUT) as response:
                button.click()
                if prior is not None:
                    deadline = time.monotonic() + 6
                    while not held and time.monotonic() < deadline:
                        page.wait_for_timeout(20)
                    require(len(held) == 1 and held[0].get("responseStatusCode") == 200
                            and held[0]["request"]["url"] == origin + OPTIONS
                            and held[0]["request"]["method"] == "POST",
                            "real-single-held-discovery-response-required")
                    held_id = held[0]["requestId"]
                    expect(modal.locator("#discover-local")).to_be_disabled()
                    expect(modal.locator("#discover-local")).to_have_text("Checking Codex…")
                    expect(modal.locator("input#model")).to_have_count(1)
                    choice(expect, modal, *pending_choice, disabled=True)
                    expect(modal.locator("button[type=submit]")).to_be_disabled()
                    no_stamp(expect, modal, visible=PENDING)
                    draft.same()
                    # Actual paint opportunities while the real 200 remains
                    # held. Do not infer a displayed pending state from a sleep.
                    page.evaluate("() => new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))")
                    no_stamp(expect, modal, visible=PENDING)
                    choice(expect, modal, *pending_choice, disabled=True)
                    check(len(held) == 1 and not released, "held-response-no-longer-single")
                    release(held_id)
            ms, stamp = observed_response(native, response.value, snapshot, status)
            if prior is not None:
                require(ms != prior, "distinct-new-real-observation-required")
                check(len(held) == 1 and len(released) == 1, "unexpected-held-response-count")
                cdp.send("Fetch.disable")
                enabled = False
            expect(modal.locator("#discover-local")).to_be_enabled()
            if status == "available":
                expected = UNLISTED if prior is None else AVAILABLE
                note_is(expect, modal, expected + " " + stamp)
            else:
                wanted = next(text for state, text in FAILURES.values() if state == status)
                no_stamp(expect, modal, visible=wanted)
            draft.same()
            return ms, stamp
        finally:
            if cdp is not None:
                try:
                    if enabled:
                        for event in held:
                            rid = event["requestId"]
                            if rid not in released:
                                try:
                                    release(rid)
                                except Exception:
                                    pass
                        cdp.send("Fetch.disable")
                finally:
                    cdp.detach()

    return requests.window(action, [("POST", OPTIONS)])


def whole_requests(native, requests, discoveries):
    actual = Counter(requests.events)
    posts = Counter()
    for (method, path, resource), count in actual.items():
        check(method in ("GET", "POST") and
              path in ("asset", native.WORKSPACE, native.CHAT, native.EVENTS, OPTIONS),
              "unexpected-global-request")
        if method == "POST":
            posts[path] += count
    check(posts == Counter({OPTIONS: 1 + discoveries}), "global-post-ledger")
    check(Counter(requests.intents) == Counter({"ordinary-options": 1,
                                               "explicit-discovery": discoveries}),
          "global-discovery-intent-ledger")
    return {"routeTuples": requests.evidence(actual), "metadataIntents": dict(Counter(requests.intents))}


def run_journey(page, origin, native, expect, scenario, record):
    requests = native.Requests(page, origin)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    snapshot, _ = native.workspace_readback(page, origin, requests)
    require(not snapshot["missions"], "disposable-project-no-missions")
    modal, ordinary, _ = native.open_editor(page, origin, requests, snapshot)
    check("localCodex" not in ordinary, "ordinary-open-auto-discovered")
    native.prepare_metadata(page, modal, requests)
    with native.DraftWitness(modal) as draft:
        def before():
            draft.establish_native_selection(page)
            native.manual_model(page, modal, UNKNOWN)
            native.exact_levels(modal, native.MANUAL)
            native.choose_last_level(page, modal, "high")
            choice(expect, modal, UNKNOWN, "high")
            no_stamp(expect, modal)
            draft.same()
        requests.local(before)
        if scenario == "ok":
            started = time.monotonic()
            (first_ms, first_stamp), first_network = discovery(
                page, origin, native, expect, requests, modal, snapshot, draft)
            expect(modal.locator("select#model")).to_have_value(UNKNOWN)
            check(modal.locator("#model option:checked").evaluate("e=>e.disabled"),
                  "unlisted-model-not-retained-disabled")
            native.saved_disabled(modal, "high", [])
            record(CASE_IDS[0], started, {"actualObservedAtMs": first_ms,
                   "visibleExpectedStamp": first_stamp, "exactWarningPreserved": True,
                   "unlistedModelAndReasoningRetained": True, "network": first_network})

            started = time.monotonic()
            def choices():
                select_catalog(page, native, expect, modal, "alpha", "high")
                note_is(expect, modal, AVAILABLE + " " + first_stamp)
                choice(expect, modal, "alpha", "high")
                draft.same()
                select_catalog(page, native, expect, modal, "beta")
                choice(expect, modal, "beta", "")
                note_is(expect, modal, AVAILABLE + " " + first_stamp)
                draft.same()
                select_catalog(page, native, expect, modal, "alpha", "high")
                choice(expect, modal, "alpha", "high")
                note_is(expect, modal, AVAILABLE + " " + first_stamp)
                draft.same()
            _, choices_network = requests.local(choices)
            record(CASE_IDS[1], started, {"sameHistoricalStamp": True,
                   "explicitChoiceTransitions": ["alpha/high", "beta/default", "alpha/high"],
                   "draftNodeAndSelectionPreserved": True, "network": choices_network})

            started = time.monotonic()
            (second_ms, second_stamp), second_network = discovery(
                page, origin, native, expect, requests, modal, snapshot, draft,
                prior=first_ms, pending_choice=("alpha", "high"))
            choice(expect, modal, "alpha", "high")
            native.exact_levels(modal, ["medium", "high"], selected="high")
            note_is(expect, modal, AVAILABLE + " " + second_stamp)
            check(first_stamp != second_stamp and first_stamp not in modal.locator("#model-note").text_content(),
                  "old-stamp-retained-after-new-response")
            record(CASE_IDS[2], started, {"actualHeldHttp200": True, "pendingHadNoStamp": True,
                   "oldObservedAtMs": first_ms, "newObservedAtMs": second_ms,
                   "visibleNewExactStamp": second_stamp, "modelEffortDraftPreserved": True,
                   "network": second_network})

            started = time.monotonic()
            def retire():
                planning = modal.locator('input[name="runtime"][value="planning"]')
                expect(planning).to_be_enabled()
                planning.click()
                expect(planning).to_be_checked()
                expect(modal.locator("#discover-local")).to_have_count(0)
                no_stamp(expect, modal)
                draft.same()
                modal.locator(native.RUNTIME).click()
                expect(modal.locator(native.RUNTIME)).to_be_checked()
                expect(modal.locator("input#model")).to_have_count(1)
                choice(expect, modal, "alpha", "high")
                no_stamp(expect, modal)
                expect(modal.locator("#discover-local")).to_have_text("Read local Codex models")
                native.manual_model(page, modal, MANUAL)
                native.exact_levels(modal, native.MANUAL)
                native.choose_last_level(page, modal, "high")
                choice(expect, modal, MANUAL, "high")
                no_stamp(expect, modal)
                draft.same()
                # Runtime switching has existing UI worktree defaults. Return
                # to none explicitly, without Save, provisioning or any grant.
                modal.locator("#worktree").focus()
                page.keyboard.press("Home")
                expect(modal.locator("#worktree")).to_have_value("none")
                native.check_native_metadata(modal)
            _, retire_network = requests.local(retire)
            record(CASE_IDS[3], started, {"planningAndReturnedNativeHadNoStamp": True,
                   "manualModelNoInferredStamp": True, "noAutoDiscovery": True,
                   "draftNodeAndSelectionPreserved": True, "network": retire_network})
            count = 2
        else:
            started = time.monotonic()
            status, text = FAILURES[scenario]
            (observed_ms, _), network = discovery(page, origin, native, expect, requests, modal,
                                                 snapshot, draft, status=status)
            no_stamp(expect, modal, visible=text)
            expect(modal.locator("input#model")).to_have_value(UNKNOWN)
            native.saved_disabled(modal, "high", [])
            expect(modal.locator("#profile-catalog-toggle")).to_have_count(0)
            draft.same()
            label = next(ids[0] for name, ids in SCENARIOS if name == scenario)
            record(label, started, {"realCatalogStatus": status, "actualObservedAtMs": observed_ms,
                   "visibleFailureNoteWithoutStamp": text, "manualModelAndReasoningRetained": True,
                   "separateFixedFixtureNotPriorSuccessFailureTransition": True, "network": network})
            count = 1
        check("PRIVATE-FIXTURE" not in modal.inner_text(), "private-fixture-metadata-visible")
        draft.same()
    native.cancel_editor(page, modal, requests)
    page.wait_for_timeout(native.SETTLE_MS)
    expect(page.locator("#profile-editor")).to_have_count(0)
    return whole_requests(native, requests, count)


def verified_video(args, isolated, path, root):
    # Counting actual decoded frames is required; stream-header geometry
    # and a nonempty file alone could falsely qualify an empty recording.
    result = subprocess.run([str(args.ffprobe), "-v", "error", "-count_frames",
                             "-show_entries", "stream=width,height,nb_read_frames",
                             "-of", "json", str(path)],
                            cwd=root, env=isolated(root), capture_output=True, timeout=30, check=True)
    streams = json.loads(result.stdout).get("streams")
    check(not result.stderr and isinstance(streams, list) and len(streams) == 1
          and isinstance(streams[0], dict)
          and set(streams[0]) == {"width", "height", "nb_read_frames"}
          and type(streams[0]["width"]) is int and type(streams[0]["height"]) is int
          and {k: streams[0][k] for k in ("width", "height")} == VIEW
          and path.stat().st_size > 0, "decoded-video-single-stream-dimensions")
    frames = streams[0]["nb_read_frames"]
    # ffprobe emits the counted frames as a decimal string on normal Linux
    # builds; accept a positive exact integer too, never N/A, null or bool.
    valid = ((type(frames) is int and frames > 0)
             or (isinstance(frames, str) and re.fullmatch(r"[1-9][0-9]*", frames) is not None))
    check(valid, "decoded-video-frame-count-not-positive")
    return {"file": path.name, "bytes": path.stat().st_size, "sha256": sha(path),
            "actualPixelDimensions": {k: streams[0][k] for k in ("width", "height")},
            "actualDecodedFrames": int(frames), "requestedViewport": VIEW,
            "timebase": "Approximate monotonic case offsets; not input/application latency."}


def one_scenario(args, browser, native, helper, expect, root, scenario, case_ids):
    root.mkdir()
    blocked = []
    errors = []
    rows = []
    with helper.service(args, root, process_fixture=args.fixture, catalog_case=scenario) as (origin, code):
        origin = origin.rstrip("/")
        # Separate off-record pairing context; do not retain headers or body.
        auth_context = browser.new_context()
        try:
            local_only(auth_context, origin, blocked)
            auth_page = auth_context.new_page()
            auth_page.set_default_timeout(native.TIMEOUT)
            auth_requests = native.Requests(auth_page, origin)
            auth_err = []
            auth_page.on("pageerror", lambda _: auth_err.append("pair-renderer-error"))
            helper.connect(auth_page, origin, code)
            expect(auth_page.locator("#updates")).to_have_attribute("data-channel", "connected")
            auth_requests.post_contract({PAIR: 1}, complete=True)
            check(not auth_err and not blocked, "off-record-pairing-traffic-or-error")
            cookies = auth_context.cookies(origin + OPTIONS)
            require(bool(cookies), "scoped-pairing-cookie-required")
        finally:
            auth_context.close()
        context = browser.new_context(viewport=VIEW, record_video_dir=root,
                                      record_video_size=VIEW, color_scheme="light",
                                      reduced_motion="reduce")
        page = None
        try:
            context.add_cookies(cookies)
            del cookies
            local_only(context, origin, blocked)
            page = context.new_page()
            page.set_default_timeout(native.TIMEOUT)
            page.on("pageerror", lambda _: errors.append("renderer-error"))
            zero = time.monotonic()

            def record(case_id, started, evidence):
                check(case_id == case_ids[len(rows)], "duplicate-or-unexpected-case")
                check(not errors and not blocked and page.viewport_size == VIEW
                      and page.evaluate("() => ({width:innerWidth,height:innerHeight})") == VIEW,
                      "renderer-network-or-viewport")
                # Provisional until whole scenario quiet ledger and actual
                # video dimensions are verified. Do not publish a partial PASS.
                rows.append({"id": case_id, "startSeconds": round(started-zero, 3),
                             "endSeconds": round(time.monotonic()-zero, 3), "evidence": evidence})
            network = run_journey(page, origin, native, expect, scenario, record)
            check(not errors and not blocked and tuple(x["id"] for x in rows) == case_ids,
                  "incomplete-scenario")
        finally:
            context.close()
        check(page is not None and not errors and not blocked, "incomplete-recording-context")
        video = args.out / (scenario + ".webm")
        page.video.save_as(video)
        receipt = verified_video(args, helper.isolated, video, root)
        # A complete local scenario is still provisional until the external
        # kit/executable identities requalify after all scenario execution.
        return {"fixture": scenario, "scenarioChecksComplete": True, "complete": False,
                "cases": rows, "network": network, "video": receipt}


def main():
    # Entire external gate before importing any Playwright or QA helper.
    try:
        args = args_for_run()
        pins = preflight(args)
    except Exception:
        raise SystemExit("Timestamp acceptance NOT_RUN: reviewed release kit or executable prerequisite unavailable") from None
    # Keep the exact QA export immutable for the final full-tree check.
    sys.dont_write_bytecode = True
    try:
        import browser as helper
        import native_codex_effort as native
        from playwright.sync_api import expect, sync_playwright
    except ImportError:
        raise SystemExit("Timestamp acceptance NOT_RUN: qualified browser package unavailable") from None

    args.out.mkdir(parents=True, exist_ok=False)
    report = {"kit": pins, "profile": args.profile, "scope": "Paired Linux release Rust/WASM/Chromium, fixed controlled local Codex metadata only",
              "cases": [], "scenarios": [], "complete": False,
              "separateNotRun": ["Actual provider/login/model/turn; Windows/WebView2; performance",
                                 "Same-session available→provider failure: stock fixture case fixed by CODEX_HOME",
                                 "No transport failure injection, no live availability/TTL/quota claim"]}
    provisional = []
    try:
        try:
            with TemporaryDirectory(prefix="dreaming-local-catalog-timestamp-") as tmp, sync_playwright() as pw:
                root = Path(tmp)
                browser = pw.chromium.launch(executable_path=str(args.chromium), headless=True,
                                             chromium_sandbox=True, env=helper.isolated(root),
                                             args=["--disable-background-networking"])
                report["browserVersion"] = browser.version
                try:
                    for scenario, ids in SCENARIOS:
                        try:
                            result = one_scenario(args, browser, native, helper, expect,
                                                  root / scenario, scenario, ids)
                            evidence = result.pop("cases")
                            result["caseIds"] = [row["id"] for row in evidence]
                            report["scenarios"].append(result)
                            provisional.append((result, evidence))
                        except (Missing, native.Missing):
                            report["scenarios"].append({"fixture": scenario, "complete": False,
                                "verdict": "NOT_RUN_OR_INCOMPLETE", "reason": "runner-or-fixture-observation-missing",
                                "passingCaseRowsPublished": 0})
                        except Exception as err:
                            report["scenarios"].append({"fixture": scenario, "complete": False,
                                "verdict": "FAILED_OR_INCOMPLETE",
                                "reason": str(err) if type(err) is Check else "browser-fixture-or-video-oracle",
                                "passingCaseRowsPublished": 0})
                finally:
                    browser.close()
        except Exception:
            report["runnerFailure"] = "browser-or-harness-incomplete"

        # Full external manifest, exact source trees, server, fixture, assets
        # and actual Chromium/ffprobe SHA requalification is mandatory before
        # publishing ANY case PASS. A recheck error or mismatch disqualifies
        # all provisional rows, even if their local oracles and video passed.
        qualified = False
        try:
            after = preflight(args)
            check(after == pins, "postflight-input-identities-changed")
            report["postflight"] = {"qualified": True, "sameReviewedKit": True}
            qualified = True
        except Exception:
            report["postflight"] = {"qualified": False, "sameReviewedKit": False,
                                     "reason": "reviewed-kit-identity-recheck-failed"}
        for result, evidence in provisional:
            result["complete"] = qualified
            result["verdict"] = "PASS" if qualified else "UNQUALIFIED_INPUT_IDENTITY"
            result["passingCaseRowsPublished"] = len(evidence) if qualified else 0
            for row in evidence:
                row["verdict"] = "PASS" if qualified else "UNQUALIFIED_INPUT_IDENTITY"
            report["cases"].extend(evidence)
        report["complete"] = bool(qualified and "runnerFailure" not in report
              and tuple(row["id"] for row in report["cases"]) == CASE_IDS
              and len(report["scenarios"]) == len(SCENARIOS)
              and all(result["complete"] for result in report["scenarios"]))
        check(report["complete"], "all-scenarios-not-qualified")
    except Exception:
        raise SystemExit("Timestamp acceptance incomplete; see private redacted cases.json") from None
    finally:
        (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n",
                                            encoding="utf-8")

if __name__ == "__main__":
    main()
