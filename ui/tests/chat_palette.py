"""Ctrl+K: real Rust host + WASM, two owner tabs, isolated stdio test binary."""
import json
import os
import tempfile
from pathlib import Path
from unicodedata import normalize

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def run(page, other, out):
    keys = page.keyboard
    title = 'Kiểm thử cửa sổ β <safe>'
    draft = 'Còn viết tiếp β\nGiữ nguyên dòng thứ hai'
    send = page.locator("#message")
    search = page.locator("#search")
    results = page.locator("#matches [role=option]:visible")
    selected = page.locator('#matches [aria-selected=true]')
    current = page.locator('#chat-list [aria-current=true]')
    state = page.locator(".chat-state .status")
    requests = []
    page.on("request", lambda r: requests.append(r.method) if r.url.endswith("/chat/send") else None)

    def begin(tab, provider, label):
        tab.keyboard.press("Alt+c")
        tab.locator("#chat-provider").select_option(provider)
        tab.locator("#chat-model").fill("fixture")
        tab.locator("#message").fill(label)
        tab.keyboard.press("Control+Enter")

    def check_draft():
        expect(send).to_be_focused()
        expect(send).to_have_value(draft)
        assert send.evaluate("e => [e.selectionStart, e.selectionEnd, e.selectionDirection]") == [2, 19, 'backward']

    # Direct chat is independently discoverable before any mission exists.
    begin(page, "claude", title)
    expect(state).to_have_text("completed")
    first = current.get_attribute("data-id")
    assert first
    send.fill(draft)
    send.evaluate("e => e.setSelectionRange(2, 19, 'backward')")
    keys.press("Control+k")
    expect(search).to_be_focused()
    search.fill(normalize("NFD", "CỬA SỔ"))
    expect(results).to_have_count(1, timeout=1500)
    expect(selected).to_have_attribute("data-id", first)
    expect(selected).to_have_attribute("title", title)
    expect(selected.locator("safe")).to_have_count(0)
    for phrase in ["OK 字", "Còn viết tiếp", "cửa số", "fixture", first]:
        search.fill(phrase)
        expect(results).to_have_count(0)
        keys.press("Enter")
        expect(search).to_be_focused()
    keys.press("Escape")
    check_draft()

    # Selecting the old row must not change meaning when a new one arrives.
    keys.press("Control+k")
    search.fill("kiểm")
    begin(other, "codex", "Kiểm tra bản vá")
    expect(other.locator(".approval")).to_be_visible()
    expect(results).to_have_count(2)
    expect(search).to_have_value("kiểm")
    expect(search).to_be_focused()
    expect(selected).to_have_attribute("data-id", first)
    keys.press("ArrowDown")
    second = selected.get_attribute("data-id")
    assert second and second != first
    search.fill("approval")
    expect(results).to_have_count(1)
    expect(selected).to_have_attribute("data-id", second)
    keys.press("Enter")
    expect(current).to_have_attribute("data-id", second)
    expect(page.locator(".approval")).to_be_visible()
    page.locator('[data-action="chat.decline"]').click()
    expect(state).to_have_text("completed")
    keys.press("Control+k")
    search.fill("cửa sổ")
    results.click()
    expect(current).to_have_attribute("data-id", first)
    check_draft()

    # A Mission sharing the chat's exact title stays distinct and selectable.
    keys.press("Alt+n")
    page.locator("#objective").fill(title)
    keys.press("Control+Enter")
    expect(page.locator("main .objective")).to_have_text(title)
    keys.press("Control+k")
    search.fill("cửa sổ")
    expect(results).to_have_count(2)
    expect(selected).to_have_attribute("data-id", first)
    page.screenshot(path=out / "switch.png")
    keys.press("ArrowUp")
    expect(selected).to_have_attribute("data-action", "mission")
    keys.press("Enter")
    expect(page.locator("main .objective")).to_have_text(title)
    page.set_viewport_size({"width": 340, "height": 620})
    page.emulate_media(color_scheme="dark")
    keys.press("Control+k")
    search.fill("cửa sổ")
    assert page.locator("#mission-search").evaluate("el => el.scrollWidth <= el.clientWidth")
    page.screenshot(path=out / "switch-narrow.png")
    keys.press("Enter")
    expect(current).to_have_attribute("data-id", first)
    check_draft()
    assert requests == ["POST"]
    keys.press("Control+k")
    expect(results).to_have_count(3)
    # Keep the modal open through the next real poll. A revoked owner
    # cannot keep filtering prior titles or navigating via stale results.
    search.fill("running")
    expect(results).to_have_count(0)
    expect(other.locator(".chat-state .status")).to_have_text("completed")
    other.locator("#message").fill("interrupt")
    other.keyboard.press("Control+Enter")
    expect(selected).to_have_attribute("data-id", second)
    expect(search).to_be_focused()
    page.context.clear_cookies()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#chat-list, #matches")).to_have_count(0)
    keys.press("Control+k")
    expect(search).to_have_count(0)


if __name__ == "__main__":
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="dreaming-palette-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        context = browser.new_context(viewport={"width": 1440, "height": 900})
        page, other = context.new_page(), context.new_page()
        errors = []
        for tab in [page, other]:
            tab.on("pageerror", lambda exc: errors.append(exc.name))
        with service(args, root, process_fixture=fixture) as (origin, token):
            connect(page, origin, token)
            other.goto(origin, wait_until="domcontentloaded")
            expect(other.locator("#updates")).to_have_attribute("data-channel", "connected")
            run(page, other, args.out)
            assert not errors
            report = dict(candidate=args.revision, profile=args.profile, browser=browser.version,
                          server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          css=digest(args.dist / "app.css"), fixture=digest(fixture), nativeModel=False,
                          checks=["direct only", "Unicode title, no body search", "draft selection",
                                  "concurrent chat arrival", "approval navigation", "same title distinct kind",
                                  "narrow keyboard", "no extra send", "owner reset"])
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        browser.close()
