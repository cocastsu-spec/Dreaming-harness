"""Combined reading-size and Quick Switch journey on the real paired app.

Uses Chromium CSS zoom, not Windows DPI or measured interaction latency.
"""
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from palette_duplicate_labels import BLIND_ROLES, TITLE, seed


def exercise(page, out):
    older = seed(page, "Fixture earlier turn", TITLE)
    newer = seed(page, "Fixture newer turn", TITLE)
    assert older != newer
    field = page.locator("#message")
    draft = "Giữ bản nháp lớn β 🦀"
    field.fill(draft)
    field.evaluate("e => e.setSelectionRange(2, 8, 'backward')")
    writes = []
    page.on("request", lambda req: writes.append(urlsplit(req.url).path)
            if req.method != "GET" and urlsplit(req.url).path.startswith("/api/v1/") else None)
    page.locator("#app-settings-open").click()
    settings = page.get_by_role("dialog", name="Settings")
    settings.get_by_role("radio", name="Large", exact=True).click()
    expect(page.locator("html")).to_have_attribute("data-app-chat-text", "large")
    settings.get_by_role("button", name="Close", exact=True).click()

    page.set_viewport_size({"width": 620, "height": 740})
    page.evaluate("document.documentElement.style.zoom = '1.5'")
    page.emulate_media(reduced_motion="reduce")
    assert page.locator("#chat-history .answer > p").evaluate(
        "el => getComputedStyle(el).fontSize === '18px'")

    def search():
        field.focus()
        page.keyboard.press("Control+k")
        dialog = page.locator("#mission-search")
        expect(dialog).to_be_visible()
        query = dialog.get_by_role("combobox")
        expect(query).to_be_focused()
        query.fill(TITLE)
        rows = page.locator(BLIND_ROLES)
        expect(rows).to_have_count(2)
        assert dialog.evaluate("""d => {
            const r = d.getBoundingClientRect();
            return r.left >= 0 && r.right <= innerWidth && r.top >= 0 &&
                r.bottom <= innerHeight && d.scrollWidth <= d.clientWidth &&
                getComputedStyle(d, "::backdrop").animationName === 'none';
        }""")
        for row in rows.all():
            caption = row.locator(".palette-chat-caption")
            expect(caption).to_be_in_viewport(ratio=0.95)
            assert caption.evaluate("""el => getComputedStyle(el).fontSize === '12px' &&
                el.scrollWidth <= el.clientWidth""")

    search()
    page.screenshot(path=out / "reading-and-palette-at-150-percent-css.png", animations="disabled")
    selected = page.locator("#matches [aria-selected=true]")
    expect(selected).to_contain_text("Current chat")
    page.keyboard.press("ArrowDown")
    expect(selected).to_contain_text("Earlier chat")
    page.keyboard.press("Enter")
    expect(page.locator("#chat-list [aria-current=true]")).to_have_attribute("data-id", older)
    expect(field).to_have_value("")
    search()
    expect(selected).to_contain_text("Most recent turn")
    page.keyboard.press("Enter")
    expect(page.locator("#chat-list [aria-current=true]")).to_have_attribute("data-id", newer)
    expect(field).to_be_focused()
    expect(field).to_have_value(draft)
    assert field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == [2,8,"backward"]
    assert writes == []
    return dict(cssZoom=1.5, readingPx=18, quickSwitchCaptionPx=12,
                keyboardSwitchAndBack=True, draftAndSelectionPreserved=True,
                noWrites=True, reducedMotion=True)


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="dreaming-reading-palette-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, env=isolated(root),
                                     args=["--disable-background-networking"])
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                page = browser.new_page(viewport=dict(width=1366, height=768))
                errors = []
                page.on("pageerror", lambda error: errors.append(error.name))
                connect(page, origin, token)
                check = exercise(page, args.out)
                assert not errors
            report = dict(candidate=args.revision, browser=browser.version, check=check,
                          host=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          css=digest(args.dist / "app.css"), fixture=digest(fixture))
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
