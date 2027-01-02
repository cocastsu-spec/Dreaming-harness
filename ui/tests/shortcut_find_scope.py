"""Paired Chromium: the shortcut reference describes the existing Find boundary.

One controlled stdio fixture seeds an already-settled chat off-camera. Its
displayed command is a protocol response, not a shell process or live model.
Set DREAMING_FIND_SCOPE_BASELINE=1 for the known RED (exit 1).
"""
import json
import os
from pathlib import Path
import re
import tempfile
from time import monotonic

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


ROW = "Find in the current chat"
SCOPE = ("Find searches displayed user messages and answers in the current settled direct chat, "
         "not tool output or unsent drafts.")
DRAFT = "unsent-fixture-draft β"


def prepare(browser, origin, token):
    setup = browser.new_page()
    try:
        connect(setup, origin, token)
        setup.keyboard.press("Alt+c")
        setup.locator("#chat-provider").select_option("codex")
        setup.locator("#chat-model").fill("fixture")
        message = setup.locator("#message")
        message.fill("allow")
        message.press("Control+Enter")
        # The fixed process_loopback child consumes this protocol receipt;
        # there is no actual command, model, private workspace, or shell.
        setup.locator('[data-action="chat.allow"]').click()
        expect(setup.locator(".chat-state .status")).to_have_text("completed")
        expect(setup.locator(".answer p")).to_have_text("OK 字")
        cookies = setup.context.cookies(origin + "/api/v1/workspace")
        assert cookies, "Missing scoped pairing cookie"
        return cookies
    finally:
        setup.close()


def inspect(page, origin, baseline, mark):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("#workspace")).to_be_visible()
    expect(page.locator("#token")).to_have_count(0)
    changes = []
    page.on("request", lambda request: changes.append(request.method)
            if request.method != "GET" else None)
    page.locator("#chat-list .row").filter(has_text="allow").click()
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    message = page.locator("#message")
    message.fill(DRAFT)
    message.evaluate("e => e.setSelectionRange(3, 9, 'backward')")

    settings_button = page.locator("#app-settings-open")
    settings_button.click()
    settings = page.get_by_role("dialog", name="Settings")
    settings.get_by_role("button", name="Keyboard shortcuts", exact=True).click()
    reference = settings.get_by_role("searchbox", name="Search shortcuts")
    rows = settings.locator(".shortcut-row:visible")
    expect(rows).to_have_count(12)
    expect(rows.filter(has_text=ROW)).to_have_count(1)
    reference.fill("visible answers")
    expect(rows).to_have_count(0 if baseline else 1)
    if not baseline:
        expect(rows.first).to_contain_text(ROW)
        expect(rows.first).to_contain_text(SCOPE)
    mark("reference", {"input": "visible answers", "matches": 0 if baseline else 1,
                       "scopeClarification": not baseline})
    page.keyboard.press("Escape")
    expect(settings_button).to_be_focused()

    # Show the controlled output before searching it. Its exclusion cannot be
    # explained by the command disclosure being collapsed.
    tool = page.locator("#chat-history details.tool").filter(has_text="Command test").last
    tool.locator(":scope > summary").click()
    expect(tool.locator("code")).to_be_visible()
    expect(tool.locator("code")).to_contain_text("fixture output")
    launch = page.get_by_role("button", name="Find in chat", exact=True)
    launch.click()
    query = page.locator("#thread-query")
    expect(query).to_be_focused()
    hit = page.locator("#thread-hit")
    count = page.locator("#thread-count")
    for value, parent in (("allow", "#chat-history > p.objective"),
                          ("OK 字", "#chat-history > .answer > p")):
        query.fill(value)
        expect(count).to_have_text("1/1")
        expect(page.locator(parent).locator("#thread-hit")).to_have_text(value)
    mark("positive", {"userText": True, "answerText": True})
    for value, name in (("fixture output", "tool-output"),
                        ("unsent-fixture-draft", "unsent-draft")):
        query.fill(value)
        expect(count).to_have_text("0/0")
        expect(hit).to_have_count(0)
        mark(name, {"matches": 0})
    page.keyboard.press("Escape")
    expect(launch).to_be_focused()
    expect(query).to_have_count(0)
    expect(message).to_have_value(DRAFT)
    assert message.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == [3, 9, "backward"]
    assert not changes, "Inspection unexpectedly made a write"
    mark("return", {"writes": 0, "draftAndSelectionPreserved": True})


def run(args):
    assert re.fullmatch(r"[0-9a-f]{40}", args.revision), "An exact revision is required"
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    baseline = os.getenv("DREAMING_FIND_SCOPE_BASELINE") == "1"
    report = dict(revision=args.revision, profile=args.profile, status="INCOMPLETE",
                  driver=digest(Path(__file__)), host=digest(args.server), fixture=digest(fixture),
                  assets={p.name: digest(p) for p in sorted(args.dist.iterdir()) if p.is_file()},
                  scope="Linux Chromium + WASM, loopback Rust and fixed stdio; no live provider or native app",
                  cases=[])
    with tempfile.TemporaryDirectory(prefix="dreaming-find-scope-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                cookies = prepare(browser, origin, token)
                viewport = dict(width=1280, height=800)
                context = browser.new_context(viewport=viewport, reduced_motion="reduce",
                                              record_video_dir=root / "capture", record_video_size=viewport)
                context.add_cookies(cookies)
                page = context.new_page()
                zero = monotonic()
                errors = []
                page.on("pageerror", lambda error: errors.append(error.name))

                def mark(case, witness):
                    report["cases"].append(dict(case=case, witness=witness, seconds=round(monotonic() - zero, 2)))
                    page.wait_for_timeout(320)

                try:
                    inspect(page, origin, baseline, mark)
                    assert not errors, "Renderer error"
                finally:
                    context.close()
                    clip = args.out / "find-scope.webm"
                    page.video.save_as(clip)
                    report["video"] = dict(file=clip.name, sha256=digest(clip), viewport=viewport)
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
        print("Incomplete Find scope check:", type(failure).__name__, lines)
        raise SystemExit(2) from None
