"""Real device-preferences entry point in Chromium across short/narrow viewports.

This measures usable focus, scroll and reduced-motion styles, not latency or
Windows WebView2. No production settings, outbound network, or recording of
pairing data. Run with the usual browser.py arguments.
"""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def hit_focus(page, selector):
    focus = page.locator(selector)
    expect(focus).to_be_focused()
    assert focus.evaluate("""el => {
        const r = el.getBoundingClientRect();
        const x = r.left + r.width / 2, y = r.top + r.height / 2;
        return document.elementFromPoint(x, y) === el;
    }"""), f"{selector} focused but covered"


def test(page, width, height, theme, colors, out):
    page.set_viewport_size(dict(width=width, height=height))
    page.emulate_media(color_scheme=theme, forced_colors=colors, reduced_motion="no-preference")

    opener = page.get_by_role("button", name="Settings", exact=True)
    toggle = page.locator("#toggle-nav")
    if not opener.is_visible():
        toggle.click()
    # The added rail action must not break Settings, Profiles, or Cockpit
    # labels into orphan letters in the default 256px desktop rail.
    assert page.locator("#project-nav .rail-tools").evaluate("""bar =>
        bar.scrollWidth <= bar.clientWidth && [...bar.querySelectorAll("button")].every(
            b => getComputedStyle(b).whiteSpace === "nowrap" && b.scrollWidth <= b.clientWidth
        )""")
    opener.click()
    panel = page.get_by_role("dialog", name="Settings")
    expect(panel).to_be_visible()
    expect(panel.get_by_role("heading", name="Appearance")).to_be_visible()
    hit_focus(page, "#settings-close")
    expect(panel.get_by_role("group", name="Color theme")).to_be_visible()
    expect(panel.get_by_role("group", name="Motion")).to_be_visible()
    expect(panel.get_by_role("group", name="Chat text size")).to_be_visible()
    assert panel.evaluate("""el => {
        const r = el.getBoundingClientRect();
        return r.left >= 0 && r.right <= innerWidth && r.top >= 0 &&
            r.bottom <= innerHeight && el.scrollWidth <= el.clientWidth;
    }""")
    # Close, the active radio in each group, and Reset are all real tab
    # targets. Reverse Tab is a separate check for sticky header occlusion.
    controls = ["#settings-close"]
    if panel.locator("#settings-shortcuts-tab").count():
        controls.extend(["#settings-appearance-tab", "#settings-shortcuts-tab"])
    controls.extend(["input[name=app-theme]:checked", "input[name=app-motion]:checked",
                     "input[name=app-chat-text]:checked", "#settings-reset"])
    for selector in controls[1:]:
        page.keyboard.press("Tab")
        hit_focus(page, selector)
    for selector in reversed(controls[:-1]):
        page.keyboard.press("Shift+Tab")
        hit_focus(page, selector)

    # Select the visible label, not an incidental space or an invisible input.
    reduce = panel.locator(".settings-choice label").filter(has_text="Reduce motion")
    expect(reduce).to_be_visible()
    assert reduce.evaluate("""(el, minimum) =>
        el.getBoundingClientRect().height >= minimum""", 44 if width <= 720 else 36)
    reduce.click()
    expect(panel.get_by_role("radio", name="Reduce motion")).to_be_checked()
    assert panel.evaluate("""d => getComputedStyle(d, "::backdrop").animationName === 'none'""")
    assert panel.evaluate("""d => {
        const s = getComputedStyle(d);
        return s.opacity === '1' && s.transform === 'none' && s.animationName === 'none';
    }""")
    page.screenshot(path=out / f"settings-{width}x{height}-{theme}-{colors}.png",
                    animations="disabled")
    panel.get_by_role("button", name="Reset appearance").click()
    expect(panel.get_by_role("group", name="Motion").get_by_role(
        "radio", name="Follow system")).to_be_checked()
    panel.get_by_role("button", name="Close", exact=True).click()
    expect(panel).not_to_be_visible()
    # The owning launcher (rail or narrow overlay) gets focus back.
    assert page.evaluate("""() => document.activeElement.matches(
        '#app-settings-open, #toggle-nav')""")
    close_nav = page.locator("#close-nav")
    if close_nav.is_visible():
        close_nav.click()
    return dict(width=width, height=height, theme=theme, forcedColors=colors,
                keyboardFocusHits=2 * len(controls) - 1, touchTargetAndReducedMotion=True,
                closeRestoresFocus=True)


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-settings-layout-") as folder, sync_playwright() as pw:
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
                        for w, h, theme, colors in (
                            (1366, 768, "light", "none"), (320, 568, "dark", "none"),
                            (575, 320, "light", "none"), (690, 280, "dark", "active"),
                        )]
                assert not failures
            report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                          css=digest(args.dist / "app.css"), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          browser=browser.version, checks=runs)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
