"""Focused checks of the real local release, not an accessibility certification.

Use browser.py's --revision, --profile, --server, --dist, --out and --chromium.
Only record counts. Do not trace pairing, input values, cookies or request bodies.
"""
import json
import re
import tempfile
from pathlib import Path
from urllib.parse import urlparse

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, refresh_readback, service


REFERENCES = r"""() => {
    const ids = Array.from(document.querySelectorAll('[id]'), e => e.id);
    const missing = [];
    for (const attribute of ['aria-controls', 'aria-labelledby', 'aria-describedby', 'aria-activedescendant']) {
        for (const el of document.querySelectorAll('[' + attribute + ']')) {
            for (const id of el.getAttribute(attribute).trim().split(/\s+/)) {
                if (!document.getElementById(id)) missing.push(attribute);
            }
        }
    }
    return {duplicate: ids.length - new Set(ids).size, missing};
}"""


def inspect(page, scope, name, checks):
    refs = page.evaluate(REFERENCES)
    assert refs == {"duplicate": 0, "missing": []}, (name, refs)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), name
    controls = scope.locator("button:visible, select:visible, textarea:visible, input:visible")
    count = controls.count()
    assert count, name
    for control in controls.all():
        expect(control).to_have_accessible_name(re.compile(r"\S"))
    # Clipping an icon button can still leave it in the accessibility tree.
    # Check bounds without scrolling, auto-centering or invoking a trial click.
    for control in scope.locator("button:visible").all():
        assert control.evaluate("""el => {
            const r = el.getBoundingClientRect();
            return r.width >= 24 && r.height >= 24 && r.left >= -1 &&
                   r.right <= innerWidth + 1 && el.scrollWidth <= el.clientWidth + 1;
        }"""), (name, control.get_attribute("data-action"))
    checks.append({"surface": name, "viewport": page.viewport_size, "named": count})


def exercise(page, checks):
    shell = page.locator("#workspace")
    composer = page.locator("#objective")
    draft = "Review local changes · dữ liệu thử"
    composer.fill(draft)
    sizes = ((1440, 900, "light"), (981, 640, "dark"), (980, 640, "light"),
             (721, 600, "dark"), (720, 600, "light"), (320, 568, "dark"))
    for width, height, theme in sizes:
        page.emulate_media(color_scheme=theme)
        page.set_viewport_size({"width": width, "height": height})
        composer.focus()
        inspect(page, shell, "draft-" + theme, checks)
        page.keyboard.press("Control+k")
        dialog = page.locator("#mission-search[open]")
        expect(dialog.locator("#search")).to_be_focused()
        inspect(page, dialog, "empty-switcher", checks)
        page.keyboard.press("Tab")
        expect(dialog.get_by_role("button", name="Close search")).to_be_focused()
        page.keyboard.press("Shift+Tab")
        expect(dialog.locator("#search")).to_be_focused()
        page.keyboard.press("Escape")
        expect(composer).to_be_focused()
        expect(composer).to_have_value(draft)
        if width <= 720:
            page.locator("header .mobile").click()
            inspect(page, page.locator("nav"), "drawer", checks)
            page.locator("nav [data-action=router]").focus()
            page.keyboard.press("Tab")
            assert page.evaluate("!!document.activeElement.closest('nav')"), "drawer leaked focus"
            page.locator("#close-nav").click()
            expect(page.locator("nav")).to_be_hidden()
        page.locator("header [data-action=supervisor]").click()
        panel = page.locator("aside")
        expect(panel.locator("#scope-mission")).to_be_disabled()
        inspect(page, panel, "supervisor-no-mission", checks)
        panel.locator("[data-action=profiles]").click()
        inspect(page, panel, "profiles", checks)
        if width <= 980:
            close = panel.locator("[data-action=inspect]")
            background = page.locator("#mission-workspace[inert], #project-nav[inert]")
            close.focus()
            page.keyboard.press("Shift+Tab")
            expect(panel.locator("button:visible:enabled").last).to_be_focused()
            page.keyboard.press("Tab")
            expect(close).to_be_focused()
            expect(background).to_have_count(2)
            # The exposed strip covers a real navigation control at small widths.
            # Clicking it must close just the foreground drawer.
            page.mouse.click(8, 24)
            expect(panel).to_have_count(0)
            expect(shell).to_have_attribute("data-nav", "false")
            expect(background).to_have_count(0)
            expect(page.locator("#toggle-inspector")).to_be_focused()
            expect(composer).to_have_value(draft)
            page.locator("header [data-action=supervisor]").click()
            panel.locator("[data-action=profiles]").click()
        panel.locator('[data-action="profile.create"]').click()
        editor = page.locator("#profile-editor[open]")
        expect(editor.locator("#new-id")).to_be_focused()
        inspect(page, editor, "new-profile", checks)
        page.keyboard.press("Escape")
        expect(panel.locator('[data-action="profile.create"]')).to_be_focused()
        page.keyboard.press("Escape")
        expect(page.locator("#toggle-inspector")).to_be_focused()
        expect(composer).to_have_value(draft)

    # Expire only this test context. A real denied GET must discard the draft
    # and workspace. Never capture or enter a credential in the failure state.
    page.context.clear_cookies()
    assert refresh_readback(page) in (401, 403)
    expect(shell).to_have_count(0)
    expect(page.locator("body")).not_to_contain_text(draft)
    token = page.locator("#token")
    expect(token).to_have_attribute("type", "password")
    expect(token).to_be_empty()
    inspect(page, page.locator(".connection"), "expired-session", checks)
    writes = []
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.get_by_role("button", name="Connect", exact=True).click()
    expect(token).to_be_focused()
    assert token.evaluate("el => el.validity.valueMissing && el.matches(':user-invalid')")
    with page.expect_response(lambda r: urlparse(r.url).path == "/api/v1/workspace") as denied:
        page.get_by_role("button", name="Try again").click()
    assert denied.value.status in (401, 403)
    expect(page.locator("#token:user-invalid")).to_have_count(0)
    expect(token).to_be_visible()
    expect(shell).to_have_count(0)
    assert not writes


def main():
    args = options()
    checks, failures = [], []
    with tempfile.TemporaryDirectory(prefix="dreaming-ux-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (url, code):
                page = browser.new_page()
                page.on("pageerror", lambda err: failures.append(err.name))
                connect(page, url, code)
                exercise(page, checks)
            assert not failures, failures
            result = dict(candidate=args.revision, browser=browser.version, profile=args.profile,
                          server=digest(args.server), css=digest(args.dist / "app.css"),
                          wasm=digest(args.dist / "dreaming_web_bg.wasm"), checks=checks,
                          session="expired; empty pairing blocked; GET retry denied; no writes")
            (args.out / "cases.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
