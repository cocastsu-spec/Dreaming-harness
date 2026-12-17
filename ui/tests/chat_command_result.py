"""Paired release-browser proof of a reversible local result jump.

Use the existing embedded_chat test binary (DREAMING_HISTORY_FIXTURE) and
the release assets, server and Chromium arguments used by reported_diff.py.
DREAMING_EXPECT_COMMAND_RESULT_RED=1 checks the gap on the unmodified parent.
The fixture history is produced by controlled provider messages, not mocked HTTP.
"""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_journey import record, require


def exercise(page, origin, case):
    expect_red = os.environ.get("DREAMING_EXPECT_COMMAND_RESULT_RED") == "1"
    writes = []
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    chat = page.locator("#chat-list .row")
    expect(chat).to_have_count(1)
    chat.click()
    feed = page.locator("#feed")
    results = page.locator("#chat-history details.tool[data-kind=result]")
    expect(results).to_have_count(58)
    expect(page.locator("#command-report")).to_contain_text("54 succeeded")
    expect(page.locator("#command-report")).to_contain_text("4 failed")
    button = page.locator("#chat-command-result")
    target = results.last
    summary = target.locator(":scope > summary")
    expect(summary).to_contain_text("#58 · completed")
    url = origin.rstrip("/") + "/api/v1/chat"
    response = page.context.request.get(url)
    require(response.status == 200, "No paired chat readback")
    before = response.json()
    require(before["workspaceWriteAvailable"] is False, "Unexpected edit permission")
    thread, = before["threads"]
    raw = [m["text"].removeprefix("Result\n") for m in thread["messages"]
           if m["role"] == "tool" and m["text"].startswith("Result\n")][-1]
    require(raw.startswith("#58 · completed · exit 0 · "), "Wrong controlled receipt")
    require(target.locator("code").text_content() == raw, "Stored receipt bytes changed")
    if expect_red:
        expect(button).to_have_count(0)
        expect(page.locator("#chat-failure")).to_be_visible()
        require(not writes, "Baseline proof caused a write")
        case("result-pointer-gap", "Reopen settled workspace review on the product parent",
             "An actual #58 receipt exists, but only a failure has a direct button", receipt=58)
        return

    message = page.locator("#message")
    draft = "Bản nháp β: giữ nguyên con trỏ"
    message.fill(draft)
    message.evaluate("e=>{ window.resultDraft=e; e.setSelectionRange(1,8,'backward') }")
    opened = page.locator("#chat-history details.tool[data-kind=result][open]")

    def selection():
        expect(message).to_have_value(draft)
        require(message.evaluate("""e=>[e===window.resultDraft,e.selectionStart,
                    e.selectionEnd,e.selectionDirection]""") == [True, 1, 8, "backward"],
                "The explicit read replaced or moved the draft selection")

    def open_result():
        expect(summary).to_be_focused()
        expect(opened).to_have_count(1)
        expect(target.locator("code")).to_be_visible()
        expect(summary).to_be_in_viewport(ratio=.98)
        expect(button).to_have_accessible_name("Back · Esc")
        require(target.locator("code").text_content() == raw, "Receipt output was rewritten")
        expect(target.locator("a,button,mark")).to_have_count(0)

    for width, height, zoom in ((1370, 900, 1), (320, 568, 1), (690, 460, 1.5)):
        page.set_viewport_size(dict(width=width, height=height))
        page.evaluate("z=>document.documentElement.style.zoom=z", zoom)
        button.scroll_into_view_if_needed()
        expect(button).to_have_accessible_name("Show latest result")
        require(button.evaluate("""(e, narrow) => {
            const r=e.getBoundingClientRect(), hit=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);
            return (hit===e || e.contains(hit)) && (!narrow || r.height>=44);
        }""", width <= 720), "Result control is not a usable compact pointer target")
        feed.evaluate("e=>e.scrollTop=300")
        origin_top = feed.evaluate("e=>e.scrollTop")
        require(origin_top > 0, "The reader origin is not actually scrolled")
        if width == 320:
            button.focus()
            page.keyboard.press("Enter")
        else:
            button.click()
        open_result()
        if width == 1370:
            button.click()
        else:
            page.keyboard.press("Escape")
        expect(button).to_be_focused()
        expect(button).to_have_accessible_name("Show latest result")
        expect(opened).to_have_count(0)
        require(abs(feed.evaluate("e=>e.scrollTop") - origin_top) <= 1, "Wrong return scroll")
        selection()
        case(f"result-jump-{width}", "Open the visible latest result, read it and go Back",
             "Only actual #58 opens, summary is visible, original scroll/focus/caret return",
             width=width, zoom=zoom, receipt=58)

    page.set_viewport_size(dict(width=1370, height=900))
    page.evaluate("document.documentElement.style.zoom=1")
    for attr in ("data-id", "data-result-thread"):
        original = button.get_attribute(attr)
        require(bool(original), "Result button lacks a scoped binding")
        button.evaluate("(e,n)=>e.setAttribute(n,'different-test-scope')", attr)
        button.click()
        expect(button).not_to_have_attribute("data-reader-top", re.compile(".+"))
        expect(opened).to_have_count(0)
        button.evaluate("(e,a)=>e.setAttribute(a[0],a[1])", [attr, original])
    case("result-scope", "Activate deliberately mismatched turn and thread buttons",
         "Neither mismatch opens or scrolls a receipt")

    summary.click()
    button.click()
    open_result()
    page.keyboard.press("Escape")
    expect(button).to_be_focused()
    expect(opened).to_have_count(1)
    expect(target).to_have_attribute("open", "")
    summary.click()
    button.click()
    open_result()
    failure = page.locator("#chat-failure")
    failure.click()
    expect(opened).to_have_count(1)
    expect(opened.locator("summary")).to_contain_text("#47 · failed")
    expect(page.locator("#failure-nav [role=status]")).to_have_text("Failure 4 of 4")
    expect(button).to_have_accessible_name("Show latest result")
    page.keyboard.press("Escape")
    expect(failure).to_be_focused()
    expect(opened).to_have_count(0)
    selection()
    case("result-coexistence", "Return from an already open receipt, then use Show last failure",
         "Previously open row is preserved; only the real #47 failure becomes the active target")

    button.click()
    page.keyboard.press("Alt+c")
    expect(button).to_have_count(0)
    chat.click()
    expect(button).to_have_accessible_name("Show latest result")
    expect(opened).to_have_count(0)
    require(not writes and page.context.request.get(url).json()["threads"] == before["threads"],
            "Local reading submitted a request or changed persisted history")
    case("result-navigation", "Switch to New chat during review and reopen the settled chat",
         "The result target retires; no mutation, permission or provider action", writes=len(writes))


def main():
    args = options()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "Use a full revision")
    fixture = Path(os.environ["DREAMING_HISTORY_FIXTURE"]).resolve(strict=True)
    require(fixture.stem.startswith("embedded_chat-"), "Use cargo's embedded_chat test executable")
    report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                  fixture=digest(fixture), driver=digest(Path(__file__)),
                  assets={name: digest(args.dist / name) for name in
                          ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")},
                  mode="Real paired Chromium and release Rust/WASM; controlled offline history, not Windows/provider",
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-command-result-") as folder, sync_playwright() as pw:
        owner = Path(folder).resolve()
        seed = subprocess.run([fixture, "--review-many-failures"], cwd=owner, env=isolated(owner),
                              check=True, capture_output=True, timeout=25)
        root = Path(json.loads(seed.stdout.splitlines()[-1])["review"]).resolve(strict=True)
        require(root.parent == owner, "Unexpected temporary fixture location")
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root) as (origin, token):
                record(args, browser, origin, token, root, report, exercise)
            if os.environ.get("DREAMING_EXPECT_COMMAND_RESULT_RED") == "1":
                report["cases"][0]["verdict"] = "EXPECTED_RED"
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
