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



def finder_checks(page, panel):
    """Trusted, local navigation only. Existing preference changes happen elsewhere."""
    finder = panel.get_by_role("searchbox", name="Find settings", exact=True)
    results = panel.locator("#settings-find-results")
    rows = results.locator("[data-setting-result]:visible")
    count = panel.locator("#settings-find-count")
    clear = panel.get_by_role("button", name="Clear settings search", exact=True)
    shortcuts = panel.locator("#settings-shortcuts-tab")
    appearance = panel.locator("#settings-appearance-tab")
    shortcut_query = panel.get_by_role("searchbox", name="Search shortcuts", exact=True)

    def preferences():
        # The browser route uses localStorage, not a native storage adapter.
        # Include hidden radios to detect an incidental Quick switch change.
        return panel.evaluate("""modal => ({
            storage: localStorage.getItem('dreaming.appearance.v1'),
            appearance: ['data-app-theme', 'data-app-motion', 'data-app-chat-text']
                .map(k => document.documentElement.getAttribute(k)),
            radios: [...modal.querySelectorAll('input[type=radio]')]
                .map(r => [r.name, r.value, r.checked])
        })""")

    initial = preferences()
    # The earlier explicit motion selection must still be in force; a
    # finder result named Reset appearance must not silently undo it.
    assert initial["appearance"][1] == "reduce"
    expect(finder).to_have_value("")
    expect(results).to_be_hidden()
    expect(clear).to_be_hidden()
    assert panel.locator("#bug-report-guide, #settings-find-bug-report").count() == 0

    writes = []

    def observe(request):
        if request.method != "GET":
            writes.append(request.method)

    page.on("request", observe)
    page.evaluate("""() => {
        const modal = document.getElementById('app-settings');
        const records = [];
        const listener = event => {
            if (event.type === 'input' && event.target.id === 'settings-find-input') {
                records.push({type: 'input', id: event.target.id, trusted: event.isTrusted});
            } else if (event.type === 'click') {
                const button = event.target.closest('button[data-action^="settings.find."]');
                if (button) records.push({type: 'click', id: button.id, trusted: event.isTrusted});
            }
        };
        modal.addEventListener('click', listener, true);
        modal.addEventListener('input', listener, true);
        window.__settingsFinderTest = {modal, records, listener};
    }""")

    def records(kind):
        return page.evaluate(
            "kind => window.__settingsFinderTest.records.filter(r => r.type === kind)", kind
        )

    def unchanged():
        assert not writes, writes
        assert preferences() == initial
        expect(panel).to_be_visible()

    def search(text, unicode_insert=False):
        finder.click()
        hit_focus(page, "#settings-find-input")
        before = len(records("input"))
        if unicode_insert:
            # A browser text insertion, not a Windows/native IME claim.
            page.keyboard.insert_text(text)
        else:
            page.keyboard.type(text)
        expect(finder).to_have_value(text)
        expect(results).to_be_visible()
        inputs = records("input")[before:]
        assert inputs and all(row["trusted"] for row in inputs), inputs

    def click_witness(before, id, trusted):
        assert records("click")[before:] == [{
            "type": "click", "id": id, "trusted": trusted
        }]

    def clear_with_keyboard():
        page.keyboard.press("Tab")
        hit_focus(page, "#settings-find-clear")
        before = len(records("click"))
        page.keyboard.press("Space")
        click_witness(before, "settings-find-clear", True)
        hit_focus(page, "#settings-find-input")
        expect(finder).to_have_value("")
        expect(results).to_be_hidden()
        expect(clear).to_be_hidden()
        unchanged()

    reached = []

    def choose(text, result_id, caption, target, key, reverse=False, unicode_insert=False):
        search(text, unicode_insert)
        expect(rows).to_have_count(1)
        expect(count).to_have_text("1 matching setting")
        result = results.get_by_role("button", name=f"Go to {caption}", exact=True)
        expect(result).to_be_visible()
        expect(result).to_have_attribute("id", result_id)
        page.keyboard.press("Tab")
        hit_focus(page, "#settings-find-clear")
        page.keyboard.press("Tab")
        hit_focus(page, "#" + result_id)
        if reverse:
            page.keyboard.press("Shift+Tab")
            hit_focus(page, "#settings-find-clear")
            page.keyboard.press("Shift+Tab")
            hit_focus(page, "#settings-find-input")
            page.keyboard.press("Tab")
            hit_focus(page, "#settings-find-clear")
            page.keyboard.press("Tab")
            hit_focus(page, "#" + result_id)
        before = len(records("click"))
        page.keyboard.press(key)
        click_witness(before, result_id, True)
        if target == "#quick-switch-remap > summary":
            # This compound summary contains the existing <small> key label.
            # A hit on that descendant is a hit on the focused summary,
            # not an obscuring overlay. Other/old controls keep hit_focus.
            summary = panel.locator(target)
            expect(summary).to_be_focused()
            assert summary.evaluate("""el => {
                const r = el.getBoundingClientRect();
                const hit = document.elementFromPoint(
                    r.left + r.width / 2, r.top + r.height / 2);
                return hit === el || (hit !== null && el.contains(hit));
            }"""), "Quick switch summary focused but covered"
        else:
            hit_focus(page, target)
        reached.append(dict(result=result_id, focus=target, activation=key,
                            unicodeTextInsertion=unicode_insert))
        expect(finder).to_have_value("")
        expect(results).to_be_hidden()
        expect(clear).to_be_hidden()
        unchanged()

    try:
        # The existing reference has its own query and preset. A finder
        # navigation must not clear it or use the query as a command.
        shortcuts.click()
        hit_focus(page, "#settings-shortcut-search")
        shortcut_query.fill("waiting")
        expect(shortcut_query).to_have_value("waiting")
        appearance.click()
        hit_focus(page, "#settings-appearance-tab")
        unchanged()

        search("theme")
        expect(rows).to_have_count(1)
        expect(count).to_have_text("1 matching setting")
        # Scripted activation of a real visible result and an actual hidden
        # result is untrusted, unlike the keyboard clicks observed below.
        # This is not a simulated trusted pointer or a forged UI pass.
        for result_id in ["settings-find-theme", "settings-find-motion"]:
            before = len(records("click"))
            page.locator("#" + result_id).evaluate("button => button.click()")
            click_witness(before, result_id, False)
            expect(finder).to_have_value("theme")
            hit_focus(page, "#settings-find-input")
            expect(results).to_be_visible()
            expect(rows).to_have_count(1)
            unchanged()
        clear_with_keyboard()

        search("bug report")
        expect(rows).to_have_count(0)
        expect(count).to_have_text("0 matching settings")
        expect(panel.locator("#settings-find-empty")).to_be_visible()
        clear_with_keyboard()

        # Every current browser result goes to its exact existing control.
        # This is the source-derived catalog, not whatever matches happen
        # to appear on the candidate page.
        choose(" DARK ", "settings-find-theme", "Color theme",
               "#settings-theme-target", "Enter")
        choose("reduce motion", "settings-find-motion", "Motion",
               "#settings-motion-target", "Space", reverse=True)
        choose("cỡ chữ", "settings-find-chat-text", "Chat text size",
               "#settings-chat-text-target", "Enter", unicode_insert=True)
        choose("F8", "settings-find-quick-switch", "Customize Quick switch",
               "#quick-switch-remap > summary", "Space")
        expect(shortcuts).to_have_attribute("aria-pressed", "true")
        expect(panel.locator("#quick-switch-remap")).to_have_attribute("open", "")
        expect(shortcut_query).to_have_value("waiting")

        choose("keyboard arrows", "settings-find-shortcuts", "Keyboard shortcuts",
               "#settings-shortcut-search", "Enter")
        expect(shortcut_query).to_have_value("waiting")
        choose("runtime", "settings-find-environment", "UI environment",
               "#settings-ui-environment > summary", "Space")
        expect(appearance).to_have_attribute("aria-pressed", "true")
        expect(panel.locator("#settings-ui-environment")).to_have_attribute("open", "")
        choose("reset appearance", "settings-find-reset", "Reset appearance",
               "#settings-reset", "Enter")
        expect(panel.get_by_role("radio", name="Reduce motion")).to_be_checked()
        unchanged()

        # Keep the original layout and touch-target oracle intact after
        # exercising the finder; we never infer a Windows result here.
        assert panel.evaluate("""el => {
            const r = el.getBoundingClientRect();
            return r.left >= 0 && r.right <= innerWidth && r.top >= 0 &&
                r.bottom <= innerHeight && el.scrollWidth <= el.clientWidth;
        }""")
        return dict(
            resultTargets=reached, trustedResultClicks=len(reached), syntheticRefusals=2,
            keyboardClearCases=2, reverseResultTraversal=True,
            noMatchingDesktopGuide=True, shortcutQueryRetained=True,
            noPreferenceOrRequestMutation=True,
        )
    finally:
        page.remove_listener("request", observe)
        page.evaluate("""() => {
            const Test = window.__settingsFinderTest;
            if (Test) {
                Test.modal.removeEventListener('click', Test.listener, true);
                Test.modal.removeEventListener('input', Test.listener, true);
                delete window.__settingsFinderTest;
            }
        }""")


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
    # Fixed source-derived browser sequence. The existing UI environment
    # disclosure and the new finder are native tab stops. The hidden
    # result buttons, desktop guide and negative-tabindex legends are not.
    # Reverse Tab preserves the original sticky-header occlusion oracle.
    controls = ["#settings-close", "#settings-appearance-tab", "#settings-shortcuts-tab",
                "#settings-find-input", "input[name=app-theme]:checked",
                "input[name=app-motion]:checked", "input[name=app-chat-text]:checked",
                "#settings-ui-environment > summary", "#settings-reset"]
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
    finder = finder_checks(page, panel)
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
                closeRestoresFocus=True, finder=finder)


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
