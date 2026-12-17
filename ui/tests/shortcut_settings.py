"""Real paired Chromium Settings shortcut reference; labels do not dispatch."""
import json
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def exercise(page, origin, token):
    connect(page, origin, token)
    writes = []
    draft = page.locator("#objective")
    draft.fill("Superseded by nothing β")
    draft.evaluate("e => e.setSelectionRange(2, 7, 'backward')")
    old = draft.element_handle()
    page.on("request", lambda req: writes.append(req.method) if req.method != "GET" else None)
    launcher = page.locator("#app-settings-open")
    launcher.click()
    settings = page.get_by_role("dialog", name="Settings")
    appearance = settings.get_by_role("button", name="Appearance", exact=True)
    shortcuts = settings.get_by_role("button", name="Keyboard shortcuts", exact=True)
    search = settings.get_by_role("searchbox", name="Search shortcuts")
    clear = settings.get_by_role("button", name="Clear", exact=True)
    count = page.locator("#settings-shortcut-count")
    rows = page.locator("#settings-shortcut-list .shortcut-row:visible")
    expect(appearance).to_have_attribute("aria-pressed", "true")
    expect(page.locator("#settings-close")).to_be_focused()
    shortcuts.focus()
    page.keyboard.press("Enter")
    expect(search).to_be_focused()
    expect(shortcuts).to_have_attribute("aria-pressed", "true")
    expect(appearance).to_have_attribute("aria-pressed", "false")
    expect(page.locator("#settings-appearance-pane")).to_be_hidden()
    expect(page.locator("#settings-reset")).to_be_hidden()
    expect(rows).to_have_count(12)
    expect(count).to_have_text("12 shortcuts")
    expect(settings).not_to_contain_text("Open a project folder")
    expect(settings).to_contain_text("Native Windows shortcuts are not shown.")

    search.fill(" Ctrl+K ")
    expect(rows).to_have_count(1)
    expect(rows).to_contain_text("Quick switch chats and missions")
    expect(clear).to_be_visible()
    clear.focus()
    page.keyboard.press("Space")
    expect(search).to_be_focused()
    expect(search).to_have_value("")
    expect(count).to_have_text("12 shortcuts")
    expect(clear).to_be_hidden()

    search.fill("command enter")
    expect(rows).to_have_count(2)
    expect(rows.nth(0)).to_contain_text("Send a chat message")
    expect(rows.nth(1)).to_contain_text("Start a mission")
    search.fill("Ctrl+O")
    expect(rows).to_have_count(0)
    expect(page.locator("#settings-shortcut-empty")).to_be_visible()
    page.keyboard.press("Control+k")
    page.keyboard.press("Alt+n")
    expect(search).to_be_focused()
    expect(page.locator("#mission-search")).to_have_count(0)
    expect(settings).to_be_visible()

    appearance.click()
    expect(appearance).to_be_focused()
    expect(page.locator("#settings-appearance-pane")).to_be_visible()
    expect(page.locator("#settings-shortcuts-pane")).to_be_hidden()
    expect(page.locator("#settings-reset")).to_be_visible()
    shortcuts.click()
    expect(search).to_have_value("Ctrl+O")
    page.keyboard.press("Escape")
    expect(settings).to_have_count(0)
    expect(launcher).to_be_focused()
    expect(draft).to_have_value("Superseded by nothing β")
    assert old.evaluate("e => e.isConnected && e.selectionStart === 2 && e.selectionEnd === 7 && e.selectionDirection === 'backward'")

    # Prove the documented Quick switch binding through the live entry point.
    page.keyboard.press("Control+k")
    expect(page.locator("#search")).to_be_focused()
    page.keyboard.press("Control+k")
    expect(page.locator("#mission-search")).to_have_count(0)

    page.set_viewport_size({"width": 320, "height": 568})
    page.locator("#toggle-nav").click()
    launcher.click()
    shortcuts.click()
    expect(search).to_be_focused()
    expect(search).to_have_value("")
    search.fill("waiting")
    expect(rows).to_have_count(1)
    expect(rows).to_contain_text("Chats awaiting approval")
    expect(rows).to_contain_text("When the waiting indicator is present.")
    clear.click()
    expect(search).to_be_focused()
    page.locator("#settings-close").click()
    expect(settings).to_have_count(0)
    assert not writes, writes
    return [
        "keyboard activates shortcut section and search focus",
        "list contains only 12 actually available browser bindings and no native folder open",
        "punctuation and case tolerant key search",
        "Clear via Space resets query and restores search focus",
        "plain language alias Command Enter finds both scoped meanings",
        "native-only Ctrl+O has no browser match",
        "global navigation keys do not trigger while reference is open",
        "Appearance remains usable and query survives within the open modal",
        "Escape restores launcher without replacing or changing draft selection",
        "Ctrl+K genuinely opens and closes Quick switch outside the modal",
        "narrow viewport reference opens, filters, clears and closes",
    ]


def main():
    args = options()
    errors = []
    with tempfile.TemporaryDirectory(prefix="dreaming-shortcuts-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (origin, token):
                page = browser.new_page(viewport={"width": 1280, "height": 760})
                page.set_default_timeout(5000)
                page.on("pageerror", lambda error: errors.append(error.name))
                checks = exercise(page, origin, token)
            assert not errors, errors
            report = dict(candidate=args.revision, browser=browser.version, server=digest(args.server),
                          wasm=digest(args.dist / "dreaming_web_bg.wasm"), css=digest(args.dist / "app.css"),
                          driver=digest(Path(__file__)), checks=checks, errors=errors)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
