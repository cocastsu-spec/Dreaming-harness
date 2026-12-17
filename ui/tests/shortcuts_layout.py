"""Open and search the genuine Settings shortcut pane at compact sizes.

Tests accessible discovery, layout, focus and pane continuity; does not
measure switch latency and does not run Windows-only bindings.
"""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from settings_layout import hit_focus


def test(page, width, height, theme, colors, out):
    page.set_viewport_size(dict(width=width, height=height))
    page.emulate_media(color_scheme=theme, forced_colors=colors, reduced_motion="no-preference")
    opener = page.get_by_role("button", name="Settings", exact=True)
    if not opener.is_visible():
        page.locator("#toggle-nav").click()
    opener.click()
    panel = page.get_by_role("dialog", name="Settings")
    nav = panel.get_by_role("navigation", name="Settings sections")
    expect(nav).to_be_visible()
    assert nav.evaluate("""el => getComputedStyle(el).position !== 'fixed' &&
        el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().width <= innerWidth""")
    name = f"shortcuts-{width}x{height}-{theme}-{colors}"
    hit_focus(page, "#settings-close")
    page.keyboard.press("Tab")
    hit_focus(page, "#settings-appearance-tab")
    page.keyboard.press("Tab")
    hit_focus(page, "#settings-shortcuts-tab")
    page.keyboard.press("Enter")
    field = panel.get_by_role("searchbox", name="Search shortcuts")
    expect(field).to_be_focused()
    hit_focus(page, "#settings-shortcut-search")
    pane = panel.locator("#settings-shortcuts-pane")
    assert pane.evaluate("""el => [el, el.parentElement].every(node => {
        const s = getComputedStyle(node);
        return s.opacity === '1' && s.transform === 'none' &&
            s.animationName === 'none' && s.transitionDuration === '0s';
    })""")
    rows = pane.locator(".shortcut-row:visible")
    expect(rows).to_have_count(12)
    field.fill("ctrl+k")
    expect(rows).to_have_count(1)
    expect(rows).to_contain_text("Quick switch chats and missions")
    assert rows.evaluate("""row => row.scrollWidth <= row.clientWidth &&
        [...row.children].every(cell => cell.scrollWidth <= cell.clientWidth)""")
    page.keyboard.press("Tab")
    hit_focus(page, "#settings-shortcut-clear")
    assert pane.locator("#settings-shortcut-clear").evaluate("""(el, minimum) =>
        el.getBoundingClientRect().height >= minimum""", 44 if width <= 720 else 36)
    page.screenshot(path=out / f"{name}.png", animations="disabled")
    page.keyboard.press("Enter")
    hit_focus(page, "#settings-shortcut-search")
    expect(field).to_have_value("")
    expect(rows).to_have_count(12)
    field.fill("no suitable shortcut here")
    expect(pane.get_by_text("No matching shortcuts.")).to_be_visible()
    expect(rows).to_have_count(0)
    panel.locator("#settings-appearance-tab").click()
    expect(field).to_be_hidden()
    hit_focus(page, "#settings-appearance-tab")
    assert panel.evaluate("""el => {
        const r = el.getBoundingClientRect();
        return r.left >= 0 && r.right <= innerWidth && r.top >= 0 &&
            r.bottom <= innerHeight && el.scrollWidth <= el.clientWidth;
    }""")
    page.keyboard.press("Escape")
    expect(panel).not_to_be_visible()
    close_nav = page.locator("#close-nav")
    if close_nav.is_visible():
        close_nav.click()
    return dict(width=width, height=height, colorScheme=theme, forcedColors=colors,
                keyboardFocusHits=7, searchAndClearWork=True, firstPanelStyleReady=True)


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-shortcuts-layout-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, env=isolated(root),
                                     args=["--disable-background-networking"])
        try:
            with service(args, root) as (origin, token):
                page = browser.new_page()
                failures = []
                page.on("pageerror", lambda error: failures.append(error.name))
                connect(page, origin, token)
                runs = [test(page, w, h, theme, colors, args.out)
                        for w, h, theme, colors in [
                            (1366, 768, "light", "none"), (320, 568, "dark", "none"),
                            (575, 320, "light", "none"), (690, 280, "dark", "active"),
                        ]]
                assert not failures
            report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                          css=digest(args.dist / "app.css"), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          browser=browser.version, checks=runs)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
