"""Catch up on actual offscreen content. Linux Chromium, real paired Rust
service and WASM, synthetic stdio provider; no network or native model calls.
"""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_p20 import send, verify
from p20_provider import install_fixture


def pair(page, origin, code):
    # The rail is collapsed on a small screen; check the workspace itself.
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#token").wait_for()
    try:
        page.locator("#token").fill(code)
        page.get_by_role("button", name="Connect", exact=True).click()
        page.locator("#workspace").wait_for(timeout=8000)
    except Exception:
        raise AssertionError("Pairing did not open the workspace") from None


def check(args, pw, root, width):
    fixture = install_fixture(root)
    browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                 args=["--disable-background-networking"], env=isolated(root))
    context = browser.new_context(viewport={"width": width, "height": 650 if width == 320 else 720},
                                  color_scheme="dark" if width == 320 else "light")
    page = context.new_page()
    errors, writes = [], []
    page.on("pageerror", lambda _: errors.append(True))
    with service(args, root, process_fixture=fixture) as (origin, code):
        pair(page, origin, code)
        page.on("request", lambda r: writes.append(r.url.rsplit("/", 1)[-1]) if r.method == "POST" else None)
        page.keyboard.press("Alt+c")
        page.locator("#chat-model").fill("fixture")
        answers = page.locator("#chat-history .answer p")
        feed = page.locator("#feed")
        state = page.locator("#chat-controls .status")
        cue = page.get_by_role("button", name="New activity · Jump to latest")
        draft = page.locator("#message")
        send(page, "alpha")
        expect(state).to_have_attribute("data-state", "completed")
        verify(len(answers.first.inner_text()) == 49152, "Missing long history")
        expect(cue).to_have_count(0)

        def distance():
            return feed.evaluate("x => x.scrollHeight - x.scrollTop - x.clientHeight")

        def read_above():
            feed.focus()
            return feed.evaluate("x => { x.scrollTop -= 2700; return x.scrollTop }")

        send(page, "foreground")
        expect(state).to_have_attribute("data-state", "running")
        expect(answers.last).to_contain_text("[f02]")
        top = read_above()
        expect(answers.last).to_contain_text("[f19]")
        expect(state).to_have_attribute("data-state", "completed")
        expect(cue).to_be_visible()
        expect(feed).to_be_focused()
        verify(feed.evaluate("x => x.scrollTop") == top, "Stream moved the reader")
        below = answers.last.evaluate("x => x.getBoundingClientRect().top - x.closest('#feed').getBoundingClientRect().bottom")
        verify(below > 1500, "Test did not put the final answer offscreen")
        verify(cue.evaluate("""e => {
          const r = e.getBoundingClientRect();
          return r.left >= 0 && r.right <= innerWidth && r.height >= 30 &&
                 r.top >= document.querySelector('#feed').getBoundingClientRect().bottom &&
                 r.bottom <= document.querySelector('#chat-controls').getBoundingClientRect().top &&
                 e.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
        }"""), "Cue is obscured, cropped or covers the transcript")
        page.screenshot(path=args.out / f"catch-up-{width}.png")
        text = "Giữ bản nháp β\nKhông gửi lại"
        draft.fill(text)
        draft.evaluate("e => e.setSelectionRange(2, 11, 'backward')")
        focus_path = []
        if width == 320:
            cue.click()
        else:
            # Verify the actual adjacent controls, not an arbitrary tab count.
            # On old hosts without Rename the expected route has one less stop.
            projected = context.request.get(origin.rstrip("/") + "/api/v1/chat")
            verify(projected.status == 200, "Expected authorized chat capability readback")
            expected = [".provider-usage > summary"]
            capabilities = projected.json()
            if capabilities.get("threadArchiveV1") is True:
                archive = page.get_by_role("button", name="Archive chat", exact=True)
                expect(archive).to_be_visible()
                expect(archive).to_be_enabled()
                expected.append("#thread-archive")
            if capabilities.get("threadPinV1") is True:
                pin = page.get_by_role("button", name="Pin chat", exact=True)
                expect(pin).to_be_visible()
                expect(pin).to_be_enabled()
                expected.append("#thread-pin")
            if capabilities.get("threadRenameV1") is True:
                rename = page.get_by_role("button", name="Rename chat", exact=True)
                expect(rename).to_be_visible()
                expect(rename).to_be_enabled()
                expected.append("#thread-rename")
            expected.extend(["#thread-go", "#thread-jump", "#thread-find", "#chat-latest"])
            expect(draft).to_be_focused()
            for selector in expected:
                page.keyboard.press("Shift+Tab")
                target = page.locator(selector)
                expect(target).to_be_focused()
                expect(target).to_be_in_viewport()
                focus_path.append(selector)
            expect(cue).to_be_focused()
            page.keyboard.press("Enter")
        expect(cue).to_have_count(0)
        expect(feed).to_be_focused()
        expect(draft).to_have_value(text)
        verify(draft.evaluate("e => [e.selectionStart, e.selectionEnd, e.selectionDirection]") == [2, 11, "backward"],
               "Catch-up changed the draft selection")
        verify(distance() <= 1, "Not at the answer")
        verify(answers.last.evaluate("x=>x.getBoundingClientRect().bottom <= x.closest('#feed').getBoundingClientRect().bottom"),
               "Answer not visible")
        verify(writes == ["send", "send"], "Catch-up caused an extra command")
        read_above()
        expect(cue).to_have_count(0)  # scrolling alone isn't new content

        send(page, "background")
        expect(answers.last).to_contain_text("[b02]")
        read_above()
        expect(cue).to_be_visible()
        feed.evaluate("x => { x.scrollTop = x.scrollHeight }")
        expect(cue).to_have_count(0)
        expect(answers.last).to_contain_text("[b15]")
        verify(distance() <= 1, "Manual return did not resume following")
        read_above()
        expect(cue).to_be_visible()
        if width == 320:
            page.keyboard.press("Alt+c")
            expect(draft).to_be_editable()
            expect(page.locator("#chat-latest")).to_have_count(0)
            expect(draft).to_have_value("")
        else:
            context.clear_cookies()
            expect(page.locator("#token")).to_be_visible()
            expect(page.locator("#chat-history, #chat-latest")).to_have_count(0)
        verify(writes == ["send"] * 3 and not errors, "Unexpected write or page error")
        outcome = dict(width=width, top=top, answerBelowPx=below, commands=writes,
                       activation="pointer" if width == 320 else "keyboard",
                       focusPath=focus_path,
                       retired="new-chat" if width == 320 else "pairing-loss",
                       screenshot=digest(args.out / f"catch-up-{width}.png"),
                       browser=browser.version, fixture=digest(fixture))
    browser.close()
    return outcome


def main():
    args = options()
    rows = []
    with sync_playwright() as pw:
        for width in (1200, 320):
            with tempfile.TemporaryDirectory(prefix="catch-up-") as tmp:
                rows.append(check(args, pw, Path(tmp), width))
    report = dict(candidate=args.revision, profile=args.profile, nativeModel=False,
                  server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                  css=digest(args.dist / "app.css"), rows=rows)
    (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
