"""L1-081 reference-only clarification, using paired Rust/WASM Chromium.

Set DREAMING_SHORTCUT_REFERENCE_BASELINE=1 for the known RED (exit 1),
and DREAMING_SHORTCUT_REFERENCE_RECORD=1 for an off-camera-paired recording.
The separate reported_diff.py covers the actual diff key handlers.
"""
import json
import os
from pathlib import Path
import re
import tempfile
from time import monotonic

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


TITLE = "Browse matching files in a diff"
CLARIFICATION = "Enter opens the first match and Shift+Enter opens the last."


def inspect(page, baseline, narrow):
    page.wait_for_function("performance.getEntriesByName('dreaming:chat-readback').length > 0")
    writes = []
    page.on("request", lambda request: writes.append(request.method)
            if request.method != "GET" else None)
    draft = page.locator("#objective")
    draft.fill("Keep the local draft β")
    draft.evaluate("e => e.setSelectionRange(3, 9, 'backward')")
    if narrow:
        page.locator("#toggle-nav").click()
    launcher = page.locator("#app-settings-open")
    launcher.click()
    settings = page.get_by_role("dialog", name="Settings")
    section = settings.get_by_role("button", name="Keyboard shortcuts", exact=True)
    if narrow:
        section.click()
    else:
        section.focus()
        page.keyboard.press("Enter")
    search = settings.get_by_role("searchbox", name="Search shortcuts")
    expect(search).to_be_focused()
    rows = settings.locator(".shortcut-row:visible")
    expect(rows).to_have_count(12)
    before = rows.filter(has_text=TITLE)
    expect(before).to_have_count(1)
    if baseline:
        expect(before).not_to_contain_text(CLARIFICATION)
    search.fill("shift enter diff")
    expect(rows).to_have_count(0 if baseline else 1)
    if not baseline:
        expect(rows.first).to_contain_text(TITLE)
        expect(rows.first).to_contain_text("Find a file in this diff")
        expect(rows.first).to_contain_text(CLARIFICATION)
        assert rows.first.evaluate("el => el.scrollWidth <= el.clientWidth + 1"), "Clipped row"
    page.keyboard.press("Enter")
    expect(search).to_be_focused()
    expect(settings).to_be_visible()
    timecode = monotonic()
    page.wait_for_timeout(400)  # Hold the observation in the evidence recording.
    page.keyboard.press("Escape")
    expect(settings).to_have_count(0)
    expect(draft).to_have_value("Keep the local draft β")
    assert draft.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == [3, 9, "backward"]
    assert not writes, "The reference issued a write"
    return timecode


def run(args):
    assert re.fullmatch(r"[0-9a-f]{40}", args.revision), "An exact revision is required"
    baseline = os.getenv("DREAMING_SHORTCUT_REFERENCE_BASELINE") == "1"
    record = os.getenv("DREAMING_SHORTCUT_REFERENCE_RECORD") == "1"
    report = dict(revision=args.revision, profile=args.profile, status="INCOMPLETE",
                  driver=digest(Path(__file__)), host=digest(args.server),
                  assets={p.name: digest(p) for p in sorted(args.dist.iterdir()) if p.is_file()},
                  scope="Release WASM and paired Chromium; reference only, no native platform claim",
                  cases=[])
    with tempfile.TemporaryDirectory(prefix="dreaming-shortcut-reference-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root) as (origin, token):
                setup = browser.new_page()
                connect(setup, origin, token)
                cookies = setup.context.cookies(origin + "/api/v1/workspace")
                assert cookies, "Missing scoped pairing cookie"
                setup.close()
                for width, height in ((1280, 760), (320, 568)):
                    viewport = dict(width=width, height=height)
                    capture = {} if not record else dict(record_video_dir=root / "captures",
                                                          record_video_size=viewport)
                    context = browser.new_context(viewport=viewport, reduced_motion="reduce", **capture)
                    context.add_cookies(cookies)
                    page = context.new_page()
                    zero = monotonic()
                    renderer_errors = []
                    page.on("pageerror", lambda error: renderer_errors.append(error.name))
                    try:
                        page.goto(origin, wait_until="domcontentloaded")
                        expect(page.locator("#workspace")).to_be_visible()
                        expect(page.locator("#token")).to_have_count(0)
                        checked = inspect(page, baseline, width == 320)
                        assert not renderer_errors, "Renderer exception"
                        observed = dict(viewport=viewport, matches=0 if baseline else 1,
                                        clarification=not baseline, writes=0,
                                        draftAndSelectionPreserved=True)
                        # Publish an assertion timestamp only in video-enabled runs.
                        if record:
                            observed["seconds"] = round(checked - zero, 2)
                        report["cases"].append(observed)
                    finally:
                        context.close()
                        if page.video:
                            clip = args.out / f"reference-{width}.webm"
                            page.video.save_as(clip)
                            report.setdefault("videos", []).append(dict(file=clip.name, sha256=digest(clip)))
            report["status"] = "EXPECTED_RED" if baseline else "PASS"
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return 1 if baseline else 0


if __name__ == "__main__":
    try:
        raise SystemExit(run(options()))
    except Exception as failure:
        import traceback
        lines = [frame.lineno for frame in traceback.extract_tb(failure.__traceback__)
                 if frame.filename == __file__]
        print("Incomplete shortcut reference check:", type(failure).__name__, lines)
        raise SystemExit(2) from None
