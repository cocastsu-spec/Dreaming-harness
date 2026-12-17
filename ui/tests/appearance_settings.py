"""Exercise the actual paired Rust/WASM appearance UI in Chromium."""
import json
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


STORAGE = "dreaming.appearance.v1"


def theme(page, value):
    expected = {"dark": "rgb(24, 25, 31)", "light": "rgb(252, 252, 254)"}[value]
    assert page.locator("body").evaluate("e => getComputedStyle(e).backgroundColor") == expected


def exercise(page, origin, token):
    launcher = page.locator("#app-settings-open")
    settings = page.get_by_role("dialog", name="Settings")
    html = page.locator("html")
    page.goto(origin)
    expect(launcher).to_have_count(0)
    connect(page, origin, token)
    draft = page.locator("#objective")
    draft.fill("Không đổi bản nháp β")
    draft.evaluate("e => e.setSelectionRange(2, 8, 'backward')")
    old = draft.element_handle()
    writes = []
    page.on("request", lambda req: writes.append(req.method) if req.method != "GET" else None)
    page.emulate_media(color_scheme="light", reduced_motion="no-preference")
    launcher.click()
    close = settings.get_by_role("button", name="Close", exact=True)
    expect(close).to_be_focused()
    expect(settings).to_contain_text("These choices apply to this browser only.")
    theme(page, "light")

    # The theme is applied to the actual UI, not merely selected in the dialog.
    dark = settings.get_by_role("radio", name="Dark", exact=True)
    dark.click()
    expect(dark).to_be_checked()
    theme(page, "dark")
    page.emulate_media(color_scheme="dark")
    light = settings.get_by_role("radio", name="Light", exact=True)
    light.click()
    theme(page, "light")
    motion = settings.get_by_role("radio", name="Reduce motion", exact=True)
    motion.click()
    expect(motion).to_be_checked()
    expect(html).to_have_attribute("data-app-motion", "reduce")
    assert page.locator("html").evaluate("e => getComputedStyle(e).getPropertyValue('--hover-time').trim()") == "0ms"
    assert settings.evaluate("e => getComputedStyle(e, '::backdrop').animationName") == "none"
    assert page.evaluate(f"JSON.parse(localStorage.getItem('{STORAGE}'))") == {"theme": "light", "motion": "reduce"}
    page.keyboard.press("Alt+c")
    page.keyboard.press("Control+k")
    expect(settings).to_be_visible()
    expect(page.locator("#mission-search")).to_have_count(0)
    page.keyboard.press("Escape")
    expect(settings).to_have_count(0)
    expect(launcher).to_be_focused()
    expect(draft).to_have_value("Không đổi bản nháp β")
    assert old.evaluate("(e) => e.isConnected && e.selectionStart === 2 && e.selectionEnd === 8 && e.selectionDirection === 'backward'")

    # The other entry is actionable by mouse and closes the prior top layer.
    page.locator("#project-title").click()
    page.get_by_role("dialog", name="Project actions").get_by_role("button", name="Settings", exact=True).click()
    expect(settings).to_be_visible()
    expect(page.locator("#workspace-actions")).to_have_count(0)
    expect(light).to_be_checked()
    expect(motion).to_be_checked()
    settings.evaluate("d => d.close()")
    expect(settings).to_have_count(0)
    assert not writes, writes

    page.reload()
    expect(launcher).to_be_visible()
    theme(page, "light")
    expect(html).to_have_attribute("data-app-motion", "reduce")
    launcher.click()
    expect(light).to_be_checked()
    expect(motion).to_be_checked()
    page.locator("#settings-reset").click()
    expect(html).to_have_attribute("data-app-theme", "system")
    expect(html).to_have_attribute("data-app-motion", "system")
    theme(page, "dark")
    page.emulate_media(color_scheme="light", reduced_motion="reduce")
    theme(page, "light")
    assert page.locator("html").evaluate("e => getComputedStyle(e).getPropertyValue('--hover-time').trim()") == "0ms"
    assert settings.evaluate("e => getComputedStyle(e, '::backdrop').animationName") == "none"

    # Persisted values are accepted only from the finite trusted schema.
    page.evaluate(f"localStorage.setItem('{STORAGE}', JSON.stringify({{theme:'dark',motion:'system',project:'invalid'}}))")
    page.reload()
    expect(launcher).to_be_visible()
    theme(page, "light")
    expect(html).not_to_have_attribute("data-app-theme", "dark")
    return [
        "unpaired page exposes no Settings launcher",
        "direct Settings entry and dialog focus",
        "dark overrides light OS and light overrides dark OS",
        "reduced motion visibly disables animations",
        "theme and motion store only two finite preferences",
        "global shortcuts inert while Settings open",
        "close returns focus and leaves draft/selection intact",
        "Project actions Settings enters independently",
        "native dialog dismissal removes stale DOM",
        "same browser restores preferences on reload",
        "reset follows current OS appearance and reduced motion",
        "invalid stored preferences cannot change theme",
    ]


def unavailable_storage(browser, origin, token, errors):
    page = browser.new_page(viewport={"width": 1280, "height": 760})
    page.on("pageerror", lambda error: errors.append(error.name))
    page.add_init_script("Object.defineProperty(window, 'localStorage', { get() { throw new DOMException('Disabled for fixture', 'SecurityError'); } });")
    try:
        connect(page, origin, token)
        page.set_viewport_size({"width": 320, "height": 568})
        page.locator("#toggle-nav").click()
        page.locator("#app-settings-open").click()
        settings = page.get_by_role("dialog", name="Settings")
        expect(settings).to_be_visible()
        settings.get_by_role("radio", name="Dark", exact=True).click()
        theme(page, "dark")
        expect(page.locator("#settings-status")).to_have_text("Applied for this session. Permanent storage is unavailable.")
        settings.get_by_role("button", name="Close", exact=True).click()
        expect(page.locator("#project-title").or_(page.locator("#toggle-nav")).and_(page.locator(":focus"))).to_have_count(1)
        return "small viewport Settings and storage failure remain usable with explicit session-only notice"
    finally:
        page.close()


def main():
    args = options()
    errors = []
    with tempfile.TemporaryDirectory(prefix="dreaming-appearance-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (origin, token):
                page = browser.new_page(viewport={"width": 1280, "height": 760})
                page.on("pageerror", lambda error: errors.append(error.name))
                checks = exercise(page, origin, token)
                page.close()
                # One-time pairing credentials are not reused: launch a separate service.
            (root / "isolated-storage").mkdir()
            with service(args, root / "isolated-storage") as (origin, token):
                checks.append(unavailable_storage(browser, origin, token, errors))
            assert not errors, errors
            report = dict(revision=args.revision, server=digest(args.server),
                          wasm=digest(args.dist / "dreaming_web_bg.wasm"), css=digest(args.dist / "app.css"),
                          browser=browser.version, driver=digest(Path(__file__)), checks=checks, errors=errors)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
