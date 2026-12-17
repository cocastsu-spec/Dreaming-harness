"""Authenticated detail-tab transitions on a disposable project; use browser.py CLI."""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def exercise(page, width):
    """A tab switch should not remove the activated button or retain old panel fields."""
    page.set_viewport_size(dict(width=width, height=800))
    draft = page.locator("#objective")
    note = "Keep the local draft β"
    draft.fill(note)
    draft.evaluate("el => el.setSelectionRange(2, 9, 'backward')")
    prior = draft.element_handle()
    page.locator("#toggle-inspector").click()
    expect(page.locator("#detail-tab-tasks")).to_be_focused()
    rows = []
    for name, key in [("profiles", "Enter"), ("router", "click"), ("supervisor", "Space"), ("tasks", "click")]:
        target = page.locator("#detail-tab-" + name)
        before = target.element_handle()
        body = page.locator("#detail-content").element_handle()
        if key == "click":
            target.click()
        else:
            target.focus()
            page.keyboard.press(key)
        expect(target).to_be_focused()
        expect(page.locator("#inspector .tabs [aria-pressed=true]")).to_have_count(1)
        expect(target).to_have_attribute("aria-pressed", "true")
        expect(page.locator("#detail-content")).to_have_attribute("aria-labelledby", "detail-tab-" + name)
        assert not body.evaluate("el => el.isConnected"), "Old detail content retained"
        assert prior.evaluate("el => el.isConnected"), "Composer was remounted"
        assert before.evaluate("el => el.isConnected && document.activeElement === el"), name
        if width <= 980:
            expect(page.locator("#mission-workspace[inert], #project-nav[inert]")).to_have_count(2)
        expect(draft).to_have_value(note)
        assert draft.evaluate("el => [el.selectionStart,el.selectionEnd,el.selectionDirection]") == [2, 9, "backward"]
        rows.append(dict(width=width, tab=name, input=key))
    page.keyboard.press("Escape")
    expect(page.locator("#toggle-inspector")).to_be_focused()
    expect(page.locator("#inspector,#mission-workspace[inert],#project-nav[inert]")).to_have_count(0)
    return rows


def main():
    args = options()
    with tempfile.TemporaryDirectory() as tmp, sync_playwright() as pw:
        root = Path(tmp)
        with service(args, root) as (origin, code):
            browser = pw.chromium.launch(
                executable_path=args.chromium, headless=True, chromium_sandbox=True,
                args=["--disable-background-networking"], env=isolated(root))
            try:
                page = browser.new_page()
                errors, posts, rows = [], [], []
                page.on("pageerror", lambda _: errors.append(True))
                connect(page, origin, code)
                expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
                page.on("request", lambda req: posts.append(True) if req.method == "POST" else None)
                for width in [1440, 840, 390]:
                    rows.extend(exercise(page, width))
                assert not errors and not posts
                report = dict(revision=args.revision, build=digest(args.dist / "dreaming_web_bg.wasm"),
                              server=digest(args.server), css=digest(args.dist / "app.css"),
                              browser=browser.version, checks=rows, posts=len(posts), errors=len(errors))
                (args.out / "details-switch.json").write_text(json.dumps(report, indent=2))
            finally:
                browser.close()


if __name__ == "__main__":
    main()
