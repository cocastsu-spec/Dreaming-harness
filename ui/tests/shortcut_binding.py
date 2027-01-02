"""Live paired workspace: one device-local Quick switch preset, no provider."""
import json
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


PREFS = "dreaming.appearance.v1"
LEGACY = {"theme": "dark", "motion": "reduce", "chatTextSize": "large"}


def exercise(page, origin, token, out):
    page.goto(origin)
    page.evaluate("([key, prefs]) => localStorage.setItem(key, JSON.stringify(prefs))", [PREFS, LEGACY])
    expect(page.locator("#quick-switch-rail")).to_have_count(0)
    page.keyboard.press("F8")
    expect(page.locator("#mission-search")).to_have_count(0)
    connect(page, origin, token)
    writes = []
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)

    keyboard = page.keyboard
    rail = page.locator("#quick-switch-rail")
    header = page.locator("#quick-switch-header")
    overlay = page.locator("#mission-search")
    query = page.locator("#search")
    draft = page.locator("#objective")
    launcher = page.locator("#app-settings-open")
    settings = page.get_by_role("dialog", name="Settings")
    disclosure = page.locator("#quick-switch-remap > summary")
    group = settings.get_by_role("group", name="Quick switch shortcut")
    search = settings.get_by_role("searchbox", name="Search shortcuts")
    rows = page.locator("#settings-shortcut-list .shortcut-row:visible")
    reset = settings.get_by_role("button", name="Reset shortcut", exact=True)

    def saved():
        return page.evaluate("key => JSON.parse(localStorage.getItem(key))", PREFS)

    def open_editor():
        launcher.click()
        settings.get_by_role("button", name="Keyboard shortcuts", exact=True).click()
        expect(search).to_be_focused()
        disclosure.click()
        expect(group).to_be_visible()

    def close_settings():
        settings.get_by_role("button", name="Close", exact=True).click()
        expect(settings).to_have_count(0)

    # Unmodified F8 is not taken without explicit opt-in; old Ctrl+K
    # still opens and closes using the same trusted DOM entry point.
    rail.focus()
    keyboard.press("F8")
    expect(overlay).to_have_count(0)
    keyboard.press("Control+k")
    expect(query).to_be_focused()
    keyboard.press("Control+k")
    expect(overlay).to_have_count(0)
    expect(rail).to_be_focused()
    assert saved() == LEGACY
    old = draft.element_handle()
    draft.fill("Bản nháp Quick switch β")
    draft.evaluate("e => e.setSelectionRange(2, 8, 'backward')")

    # Use the existing default binding on the qualified paired fixture.
    # Negative chords must not open or close a palette, replace its query,
    # or move focus. Observe the actual delivered key before asserting.
    page.evaluate("""() => {
        window.defaultQuickSwitchKeys = [];
        window.defaultQuickSwitchWitness = e => {
            if (e.key.toLowerCase() === 'k') window.defaultQuickSwitchKeys.push({
                key: e.key, ctrl: e.ctrlKey, meta: e.metaKey,
                alt: e.altKey, shift: e.shiftKey, trusted: e.isTrusted,
                composing: e.isComposing, repeat: e.repeat, code: e.keyCode,
                altGraph: e.getModifierState('AltGraph'), prevented: e.defaultPrevented,
            });
        };
        document.addEventListener('keydown', window.defaultQuickSwitchWitness, true);
    }""")

    def seen(expected, emit):
        start = page.evaluate("window.defaultQuickSwitchKeys.length")
        emit()
        events = page.evaluate("i => window.defaultQuickSwitchKeys.slice(i)", start)
        assert len(events) == 1, events
        event = events[0]
        assert all(event[name] == value for name, value in expected.items()), event

    def negative_chords():
        for chord, ctrl, meta, alt, shift in (
            ("Control+Shift+k", True, False, False, True),
            ("Meta+Shift+k", False, True, False, True),
            ("Control+Alt+k", True, False, True, False),
            ("Meta+Alt+k", False, True, True, False),
            ("Control+Meta+k", True, True, False, False),
        ):
            yield lambda chord=chord: keyboard.press(chord), dict(
                ctrl=ctrl, meta=meta, alt=alt, shift=shift, trusted=True,
            )
        # Explicitly synthetic event-state tests, not native IME or a
        # physical AltGraph/CapsLock test. Require each reported flag.
        for init, expected, cancel in (
            ({"isComposing": True}, {"composing": True}, False),
            ({"keyCode": 229}, {"code": 229}, False),
            ({"modifierAltGraph": True}, {"altGraph": True}, False),
            ({"repeat": True}, {"repeat": True}, False),
            ({}, {"prevented": True}, True),
        ):
            def emit(init=init, cancel=cancel):
                page.evaluate("""([init, cancel]) => {
                    const e = new KeyboardEvent('keydown', {
                        key: 'k', ctrlKey: true, bubbles: true, cancelable: true, ...init,
                    });
                    if (cancel) e.preventDefault();
                    document.activeElement.dispatchEvent(e);
                }""", [init, cancel])
            yield emit, dict(trusted=False, ctrl=True, meta=False, **expected)

    def original_draft():
        expect(draft).to_have_value("Bản nháp Quick switch β")
        assert old.evaluate("""e => e.isConnected && e === document.querySelector('#objective')
            && e.selectionStart === 2 && e.selectionEnd === 8 && e.selectionDirection === 'backward'""")

    rail.focus()
    for emit, expected in negative_chords():
        seen(expected, emit)
        expect(overlay).to_have_count(0)
        expect(rail).to_be_focused()
        original_draft()

    seen(dict(trusted=True, ctrl=False, meta=True, alt=False, shift=False),
         lambda: keyboard.press("Meta+k"))
    expect(query).to_be_focused()
    query.fill("Keep this query β")
    query.evaluate("e => e.setSelectionRange(1, 6, 'backward')")
    old_query = query.element_handle()
    for emit, expected in negative_chords():
        seen(expected, emit)
        expect(overlay).to_be_visible()
        expect(query).to_be_focused()
        expect(query).to_have_value("Keep this query β")
        assert old_query.evaluate("""e => e.isConnected && e === document.querySelector('#search')
            && e.selectionStart === 1 && e.selectionEnd === 6 && e.selectionDirection === 'backward'""")
        original_draft()
    seen(dict(trusted=True, ctrl=False, meta=True, alt=False, shift=False),
         lambda: keyboard.press("Meta+k"))
    expect(overlay).to_have_count(0)
    expect(rail).to_be_focused()
    original_draft()

    # Synthetic uppercase K with Shift false checks the event matcher;
    # it is not proof of physical CapsLock or native keyboard behavior.
    def uppercase():
        page.evaluate("""() => document.activeElement.dispatchEvent(
            new KeyboardEvent('keydown', {
                key: 'K', ctrlKey: true, bubbles: true, cancelable: true,
            }))""")
    seen(dict(trusted=False, key="K", ctrl=True, meta=False, shift=False, alt=False), uppercase)
    expect(query).to_be_focused()
    keyboard.press("Control+k")
    expect(overlay).to_have_count(0)
    expect(rail).to_be_focused()
    original_draft()
    page.evaluate("""() => {
        document.removeEventListener('keydown', window.defaultQuickSwitchWitness, true);
        delete window.defaultQuickSwitchWitness;
        delete window.defaultQuickSwitchKeys;
    }""")

    open_editor()
    f8 = group.get_by_role("radio", name="F8", exact=True)
    off = group.get_by_role("radio", name="Off", exact=True)
    default = group.get_by_role("radio", name="Ctrl / Cmd + K (default)", exact=True)
    expect(default).to_be_checked()
    expect(reset).to_be_disabled()
    f8.click()
    expect(f8).to_be_checked()
    assert saved() == {**LEGACY, "quickSwitchKey": "f8"}
    keyboard.press("F8")
    expect(overlay).to_have_count(0)
    expect(settings).to_be_visible()
    search.fill("F8")
    expect(rows).to_have_count(1)
    expect(rows).to_contain_text("Quick switch chats and missions")
    expect(rows.locator("kbd")).to_have_text("F8")
    search.fill("Ctrl+K")
    expect(rows).to_have_count(0)
    close_settings()
    expect(rail).to_have_attribute("aria-keyshortcuts", "F8")
    expect(header).to_have_attribute("aria-keyshortcuts", "F8")
    expect(header).to_have_attribute("title", "Search chats and missions (F8)")

    # A real unmodified F8 does not act in a plain or contenteditable
    # field. The latter is an inert fixture, not a product editor.
    draft.focus()
    keyboard.press("F8")
    expect(draft).to_be_focused()
    expect(overlay).to_have_count(0)
    page.evaluate("""() => {
        window.repeatWitness = [];
        document.addEventListener('keydown', event => {
            if (event.key === 'F8') window.repeatWitness.push([event.isTrusted, event.repeat]);
        }, {capture: true});
    }""")
    keyboard.down("F8")
    rail.focus()
    keyboard.down("F8")
    expect(overlay).to_have_count(0)
    assert page.evaluate("window.repeatWitness") == [[True, False], [True, True]]
    keyboard.up("F8")
    page.evaluate("""() => {
        const e = document.createElement('div');
        e.id = 'fixture-editable';
        e.contentEditable = 'true';
        e.textContent = 'IME fixture';
        document.querySelector('#workspace').append(e);
        e.focus();
    }""")
    keyboard.press("F8")
    expect(page.locator("#fixture-editable")).to_be_focused()
    expect(overlay).to_have_count(0)
    page.locator("#fixture-editable").evaluate("e => e.remove()")
    rail.focus()
    for alternate in ("Shift+F8", "Alt+F8", "Control+k"):
        keyboard.press(alternate)
        expect(overlay).to_have_count(0)
    for composing in (False, True):
        rail.dispatch_event("keydown", {"key": "F8", "isComposing": composing})
        expect(overlay).to_have_count(0)
    keyboard.press("F8")
    expect(query).to_be_focused()
    keyboard.press("F8")
    expect(overlay).to_be_visible()  # does not take keys from the modal input
    keyboard.press("Escape")
    expect(overlay).to_have_count(0)
    expect(rail).to_be_focused()
    expect(draft).to_have_value("Bản nháp Quick switch β")
    assert old.evaluate("e => e.isConnected && e.selectionStart === 2 && e.selectionEnd === 8 && e.selectionDirection === 'backward'")

    page.locator("#project-actions").click()
    keyboard.press("F8")
    expect(overlay).to_have_count(0)
    expect(page.locator("#workspace-actions")).to_be_visible()
    keyboard.press("Escape")
    expect(page.locator("#workspace-actions")).to_have_count(0)

    open_editor()
    off.click()
    expect(off).to_be_checked()
    assert saved() == {**LEGACY, "quickSwitchKey": "off"}
    search.fill("Quick switch chats")
    expect(rows).to_have_count(1)
    expect(rows.locator("kbd")).to_have_text("Off")
    close_settings()
    expect(rail).not_to_have_attribute("aria-keyshortcuts", "F8")
    assert rail.get_attribute("aria-keyshortcuts") is None
    assert header.get_attribute("aria-keyshortcuts") is None
    expect(rail.locator("kbd")).to_be_hidden()
    rail.focus()
    keyboard.press("Control+k")
    keyboard.press("F8")
    expect(overlay).to_have_count(0)
    rail.click()
    expect(query).to_be_focused()
    keyboard.press("Escape")
    expect(overlay).to_have_count(0)
    assert not writes, writes

    page.reload()
    expect(rail).to_be_visible()
    assert rail.get_attribute("aria-keyshortcuts") is None
    rail.focus()
    keyboard.press("Control+k")
    expect(overlay).to_have_count(0)

    page.set_viewport_size({"width": 320, "height": 568})
    page.locator("#toggle-nav").click()
    open_editor()
    expect(off).to_be_checked()
    reset.click()
    expect(default).to_be_focused()
    expect(default).to_be_checked()
    assert saved() == LEGACY  # resetting the key does not reset Appearance
    assert settings.evaluate("e => e.scrollWidth <= e.clientWidth + 1")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")
    f8.click()
    expect(f8).to_be_in_viewport()
    page.screenshot(path=out / "quick-switch-preset-320.png", animations="disabled")
    settings.get_by_role("button", name="Appearance", exact=True).click()
    settings.get_by_role("button", name="Reset appearance", exact=True).click()
    assert saved() == {"theme": "system", "motion": "system", "quickSwitchKey": "f8"}
    close_settings()

    page.set_viewport_size({"width": 1280, "height": 760})
    page.reload()
    expect(rail).to_have_attribute("aria-keyshortcuts", "F8")
    rail.focus()
    keyboard.press("F8")
    expect(query).to_be_focused()
    keyboard.press("Escape")
    expect(overlay).to_have_count(0)
    assert not writes, writes
    return [
        "unpaired browser cannot use remapped command",
        "legacy preferences and default Ctrl+K behavior unchanged",
        "default Ctrl or Cmd alone toggles Quick switch; extra modifiers and dual Ctrl+Meta are ignored on delivered trusted keys",
        "synthetic composition, legacy229, AltGraph, repeat, and canceled events preserve query, focus, and draft; synthetic uppercase K remains accepted (not a native IME or CapsLock test)",
        "F8 is explicit, updates both launchers and searchable key reference",
        "F8 excluded from actual text/contenteditable fields, modifiers, a trusted repeat and synthetic IME events",
        "F8 opens only focused workspace and never captures inside palette input",
        "Project actions modal remains authoritative",
        "opening, closing and rebinding preserve original draft and backward selection",
        "Off removes both keyboard bindings but visible Quick switch and Escape still work",
        "Off and the active replacement F8 both persist across reload",
        "reset shortcut preserves appearance, Reset appearance preserves shortcut",
        "320px Settings keyboard focus/hit targets and no horizontal overflow",
    ]


def main():
    args = options()
    errors = []
    with tempfile.TemporaryDirectory(prefix="dreaming-quick-binding-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (origin, token):
                page = browser.new_page(viewport={"width": 1280, "height": 760})
                page.set_default_timeout(8000)
                page.on("pageerror", lambda error: errors.append(error.name))
                checks = exercise(page, origin, token, args.out)
            assert not errors, errors
            report = dict(candidate=args.revision, browser=browser.version, server=digest(args.server),
                          wasm=digest(args.dist / "dreaming_web_bg.wasm"), css=digest(args.dist / "app.css"),
                          driver=digest(Path(__file__)), checks=checks, errors=errors)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
