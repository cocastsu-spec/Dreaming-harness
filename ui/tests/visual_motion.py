"""Real WASM/loopback: press a visible action, inspect first-frame styles, then
verify motion preferences. Not a frame-latency or Windows/WebView2 benchmark.
Run with the standard browser.py arguments against a clean, pinned build.
"""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def check(page, mode, colors):
    page.emulate_media(reduced_motion=mode, forced_colors=colors)
    motion = mode == "no-preference" and colors == "none"
    page.set_viewport_size(dict(width=1200, height=760))
    page.evaluate("""() => {
        window.motionEvents = [];
        document.addEventListener("animationstart", event => {
            window.motionEvents.push([event.animationName, event.pseudoElement]);
        }, {signal: (window.motionObserver = new AbortController()).signal});
    }""")

    # Navigate back up from the last project action in landscape. Visibility
    # alone is insufficient: the sticky title can cover an otherwise focused row.
    page.locator("#project-actions").click()
    page.set_viewport_size(dict(width=575, height=320))
    for key in ["Tab"] * 5 + ["Shift+Tab"] * 5:
        page.keyboard.press(key)
        assert page.evaluate("""() => {
            const el = document.activeElement;
            const rect = el.getBoundingClientRect();
            return el.matches("#workspace-actions button") &&
                el.contains(document.elementFromPoint(rect.x + rect.width/2, rect.y + rect.height/2));
        }"""), key
    page.locator('[data-action="workspace.close"]').click()
    page.set_viewport_size(dict(width=1200, height=760))
    # Let the app render normally, without disabling animations for clicks.
    page.locator("nav [data-action=profiles]").click()
    panel = page.locator("#detail-content")
    expect(panel.get_by_role("heading", name="Agent profiles")).to_be_visible()
    page.locator("#detail-tab-tasks").click()
    expect(panel.get_by_role("heading", name="Tasks")).to_be_visible()
    # The tab marker can animate, but never make the controls or their
    # contents fade in, move under the pointer, or resize while opening.
    tab = page.locator("#detail-tab-tasks")
    expect(tab).to_have_attribute("aria-pressed", "true")
    marker = tab.evaluate("el=>getComputedStyle(el,'::after').animationName")
    assert marker == ("mark-current" if motion else "none")
    assert panel.evaluate("""el => [el, el.parentElement].every(node => {
       const style = getComputedStyle(node);
       return style.opacity === '1' && style.transform === 'none'
           && style.animationName === 'none' && style.transitionDuration === '0s';
    })""")
    page.locator("#inspector [data-action=inspect]").click()
    page.locator("nav .find").click()
    search = page.locator("#mission-search")
    expect(search.locator("#search")).to_be_focused()
    backdrop = search.evaluate("el=>getComputedStyle(el,'::backdrop').animationName")
    assert backdrop == ("backdrop-in" if motion else "none")
    if motion:
        page.wait_for_function("""() => ['backdrop-in','mark-current'].every(name =>
            window.motionEvents.some(([animation]) => animation === name))""", timeout=2000)
    search.locator('[aria-label="Close search"]').click()
    page.set_viewport_size(dict(width=320, height=568))
    button = page.get_by_role("button", name="Start mission", exact=True)
    expect(button.locator("span")).to_be_visible()
    expect(button).to_be_in_viewport(ratio=1)
    assert button.evaluate("el=>el.clientHeight >= 42 && el.scrollWidth <= el.clientWidth")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    button.hover()
    duration = button.locator(".icon").evaluate("el=>getComputedStyle(el).transitionDuration")
    assert (duration != "0s") == motion
    page.locator("#objective").fill("Check the active project")
    held = []
    page.route("**/api/v1/commands", lambda route: held.append(route), times=1)
    button.click()
    busy = page.locator("#busy")
    expect(busy).to_have_text("Waiting for the server…")
    try:
        indicator = busy.evaluate("el=>getComputedStyle(el,'::before').animationName")
        assert indicator == ("pending-turn" if motion else "none")
        if motion:
            page.wait_for_function("""() =>
                window.motionEvents.some(([name])=>name === 'pending-turn')""", timeout=2000)
        assert len(held) == 1
    finally:
        for route in held:
            route.continue_()  # The genuine Rust host processes the original command once.
    expect(page.locator("main .objective")).to_have_text("Check the active project")
    expect(page.locator("#busy")).to_be_empty()
    events = page.evaluate("() => { window.motionObserver.abort(); return window.motionEvents; }")
    if not motion:
        assert not events
    page.locator(".run-controls .stop").click()
    expect(page.locator("main .status").first).to_have_text("stopped")
    page.locator(".run-controls .next-mission").click()
    expect(page.locator("#objective")).to_be_focused()
    return dict(reducedMotion=mode, forcedColors=colors, marker=marker, backdrop=backdrop,
                arrowDuration=duration, pending=indicator, animationEvents=events)


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-motion-") as home, sync_playwright() as pw:
        root = Path(home)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     env=isolated(root), args=["--disable-background-networking"])
        try:
            with service(args, root) as (origin, code):
                page = browser.new_page()
                failures = []
                page.on("pageerror", lambda error: failures.append(error.name))
                connect(page, origin, code)
                runs = [check(page, mode, colors) for mode, colors in
                        [("no-preference", "none"), ("reduce", "none"), ("no-preference", "active")]]
                assert not failures
            report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                          css=digest(args.dist / "app.css"), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          browser=browser.version, checks=runs)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
