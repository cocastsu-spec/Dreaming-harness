"""Real paired Chromium and controlled local chat; no live provider."""
import json
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from paired_relay import provider, send


PREFS = "dreaming.appearance.v1"
PROMPT = "Read a longer chat message " + "a" * 90
LEGACY = {"theme": "dark", "motion": "reduce"}


def px(locator):
    return locator.evaluate("e => parseFloat(getComputedStyle(e).fontSize)")


def exercise(page, origin, token, out):
    # A previously used browser keeps its old choices and gets Standard.
    page.goto(origin)
    page.evaluate("([key, prefs]) => localStorage.setItem(key, JSON.stringify(prefs))", [PREFS, LEGACY])
    connect(page, origin, token)
    send(page, PROMPT, "claude")
    root = page.locator("html")
    user = page.locator("#chat-history > .objective")
    answer = page.locator("#chat-history > .answer > p")
    label = page.locator("#chat-history > .answer > strong")
    draft = page.locator("#message")
    find = page.locator("#thread-find")
    expect(user).to_have_text(PROMPT)
    expect(answer).to_have_text("OK 字")
    expect(root).to_have_attribute("data-app-theme", "dark")
    expect(root).to_have_attribute("data-app-motion", "reduce")
    expect(root).to_have_attribute("data-app-chat-text", "standard")
    assert page.evaluate("key => JSON.parse(localStorage.getItem(key))", PREFS) == LEGACY
    assert px(user) == px(answer) == 15
    fixed = [px(label), px(draft), px(find)]
    original = answer.element_handle()
    draft.fill("Giữ nguyên β 😸 văn bản")
    draft.evaluate("e => e.setSelectionRange(2, 8, 'backward')")
    old_draft = draft.element_handle()
    requests = []
    page.on("request", lambda r: requests.append(r.method) if r.method != "GET" else None)

    launcher = page.locator("#app-settings-open")
    launcher.click()
    settings = page.get_by_role("dialog", name="Settings")
    group = settings.get_by_role("group", name="Chat text size")
    standard = group.get_by_role("radio", name="Standard")
    large = group.get_by_role("radio", name="Large")
    sample = page.locator("#settings-chat-text-sample")
    expect(standard).to_be_checked()
    assert px(sample) == 15
    large.click()
    expect(large).to_be_checked()
    expect(root).to_have_attribute("data-app-chat-text", "large")
    assert px(sample) == px(user) == px(answer) == 18
    assert [px(label), px(draft), px(find)] == fixed
    assert original.evaluate("e => e.isConnected")
    assert page.evaluate("key => JSON.parse(localStorage.getItem(key))", PREFS) == {
        **LEGACY, "chatTextSize": "large"
    }
    assert settings.evaluate("e => getComputedStyle(e, '::backdrop').animationName") == "none"
    page.locator("#settings-close").click()
    expect(launcher).to_be_focused()
    expect(draft).to_have_value("Giữ nguyên β 😸 văn bản")
    assert old_draft.evaluate("e => e.isConnected && e.selectionStart === 2 && e.selectionEnd === 8 && e.selectionDirection === 'backward'")
    assert not requests

    page.reload()
    expect(launcher).to_be_visible()
    page.locator("#chat-list .row").filter(has_text="Read a longer chat").click()
    expect(answer).to_have_text("OK 字")
    expect(root).to_have_attribute("data-app-chat-text", "large")
    assert px(user) == px(answer) == 18
    # Existing Find remains actionable, not just rendered.
    find.click()
    expect(page.locator("#thread-query")).to_be_focused()
    page.keyboard.press("Escape")
    expect(page.locator("#thread-search")).to_have_count(0)

    # Compact layout at 320 CSS pixels, plus a separate measured CSS-zoom
    # pass. This is neither a WebView2 nor a native OS-DPI measurement.
    page.set_viewport_size({"width": 320, "height": 650})
    page.emulate_media(reduced_motion="reduce")
    page.locator("#toggle-nav").click()
    launcher.click()
    large.scroll_into_view_if_needed()
    expect(large).to_be_checked()
    expect(large).to_be_in_viewport()
    assert settings.evaluate("e => e.scrollWidth <= e.clientWidth + 1")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")
    page.screenshot(path=out / "compact-large-settings.png", animations="disabled")
    standard.click()
    expect(root).to_have_attribute("data-app-chat-text", "standard")
    assert px(user) == px(answer) == 15
    page.locator("#settings-close").click()
    page.set_viewport_size({"width": 620, "height": 740})
    page.evaluate("document.documentElement.style.zoom = '1.5'")
    page.locator("#toggle-nav").click()
    launcher.click()
    large.click()
    expect(large).to_be_in_viewport()
    expect(large).to_be_checked()
    assert settings.evaluate("e => e.scrollWidth <= e.clientWidth + 1")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")
    assert settings.evaluate("e => getComputedStyle(e, '::backdrop').animationName") == "none"
    expect(page.locator("#settings-reset")).to_be_in_viewport()
    page.locator("#settings-reset").click()
    expect(standard).to_be_checked()
    expect(root).to_have_attribute("data-app-chat-text", "standard")
    assert page.evaluate("key => Object.keys(JSON.parse(localStorage.getItem(key))).sort().join(',')", PREFS) == "motion,theme"
    page.locator("#settings-close").click()
    assert not requests, requests

    return [
        "legacy two-field browser file retains theme/motion and current chat layout",
        "Large updates Settings preview plus actual user and assistant prose to 18px",
        "agent labels, Find and composer font sizes stay unchanged",
        "Settings retains exact live draft, backward selection and message DOM",
        "Large persists through reload and same saved chat",
        "Find still opens in the larger chat",
        "320px layout exposes usable text-size controls without sideways overflow",
        "150% CSS zoom keeps preference controls and Reset actionable",
        "system reduced motion stays active, and Reset returns original schema",
    ]


def main():
    args = options()
    errors = []
    fixture = provider("process")
    with tempfile.TemporaryDirectory(prefix="dreaming-reading-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(
            executable_path=args.chromium, headless=True, chromium_sandbox=True,
            args=["--disable-background-networking"], env=isolated(root),
        )
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                page = browser.new_page(viewport={"width": 1360, "height": 840})
                page.set_default_timeout(8000)
                page.on("pageerror", lambda error: errors.append(error.name))
                checks = exercise(page, origin, token, args.out)
            assert not errors, errors
            report = dict(candidate=args.revision, browser=browser.version, server=digest(args.server),
                          wasm=digest(args.dist / "dreaming_web_bg.wasm"), css=digest(args.dist / "app.css"),
                          fixture=digest(fixture), driver=digest(Path(__file__)), checks=checks, errors=errors)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
