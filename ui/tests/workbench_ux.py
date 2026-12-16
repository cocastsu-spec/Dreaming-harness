"""Observe Workbench labels, reflow focus ownership and the Start alert in real WASM.

Run with the usual browser.py options. Set DREAMING_RECORD_UX=1 to use the
existing paired-browser video helper. The base deliberately fails some probes.
"""
import json
import os
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def exercise(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    shell = page.locator("#workspace")
    expect(shell).to_be_visible()
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    posts = []
    page.on("request", lambda req: posts.append(req.url.split("?")[0].rsplit("/", 1)[-1]) if req.method == "POST" else None)
    results = {}
    draft = page.locator("#objective")
    panel = page.locator("#inspector")
    current_tab = panel.locator(".tabs [aria-pressed=true]")
    key = page.keyboard.press
    note = "Keep this Objective draft β"

    def probe(name, expected, observed):
        results[name] = {"expected": expected, "observed": observed}
        if case:
            page.wait_for_timeout(500)  # Review time, not a latency sample.
            case(name, name, str(expected), observed=observed)

    def viewport(width):
        page.set_viewport_size({"width": width, "height": 720})

    def active():
        return page.evaluate("""() => {
            const el = document.activeElement;
            return el.closest('#inspector .tabs') ? el.dataset.action :
                el.id || el.dataset.action || el.tagName.toLowerCase();
        }""")

    viewport(1120)
    page.locator("#toggle-inspector").click()
    expect(current_tab).to_be_focused()
    probe("named-workspace-and-details", [1, 1, 1], [
        page.get_by_role("navigation", name="Project, chats and missions", exact=True).count(),
        page.get_by_role("main", name="New mission", exact=True).count(),
        panel.get_by_role("region", name="Tasks", exact=True).count(),
    ])
    draft.fill(note)
    draft.evaluate("el => el.setSelectionRange(2, 8, 'backward')")
    original = draft.element_handle()
    baseline_scroll = page.evaluate("() => [window.scrollX, window.scrollY]")
    viewport(960)
    expect(page.locator("#mission-workspace[inert], #project-nav[inert]")).to_have_count(2)
    expect(current_tab).to_be_focused()
    probe("narrow-details-owns-focus", "tasks", active())
    viewport(1120)
    expect(page.locator("#mission-workspace[inert], #project-nav[inert]")).to_have_count(0)
    probe("widen-restores-draft-focus", "objective", active())
    assert original.evaluate("el => el.isConnected")
    expect(draft).to_have_value(note)
    assert draft.evaluate("el => [el.selectionStart, el.selectionEnd, el.selectionDirection]") == [2, 8, "backward"]
    assert page.evaluate("() => [window.scrollX, window.scrollY]") == baseline_scroll

    # Moving focus away and back deliberately claims the drawer. It must
    # not be undone when Details stops covering the composer.
    draft.focus()
    viewport(960)
    expect(current_tab).to_be_focused()
    key("Shift+Tab")
    expect(panel.get_by_role("button", name="Close details")).to_be_focused()
    key("Tab")
    expect(current_tab).to_be_focused()
    viewport(1120)
    expect(page.locator("#mission-workspace[inert]")).to_have_count(0)
    probe("claimed-details-keeps-focus", "tasks", active())

    draft.focus()
    key("Control+k")
    dialog = page.locator("#mission-search[open]")
    expect(dialog.locator("#search")).to_be_focused()
    viewport(960)
    expect(page.locator("#mission-workspace[inert]")).to_have_count(1)
    probe("native-search-dialog-keeps-focus-on-resize", "search", active())
    key("Escape")
    expect(current_tab).to_be_focused()
    key("Escape")
    expect(page.locator("#toggle-inspector")).to_be_focused()
    expect(draft).to_have_value(note)

    viewport(390)
    page.locator("#toggle-nav").click()
    expect(page.locator("#close-nav")).to_be_focused()
    viewport(1120)
    expect(shell).to_have_attribute("data-nav", "false")
    probe("project-drawer-hands-off-to-wide-toggle", "toggle-rail", active())

    # A peer's real command changes the workspace. This page must reject
    # Start inline on the stale draft, never send and never double-announce.
    peer = page.context.new_page()
    try:
        peer.goto(origin, wait_until="domcontentloaded")
        expect(peer.locator("#updates")).to_have_attribute("data-channel", "connected")
        peer.locator("#objective").fill("Peer local planning check")
        peer.keyboard.press("Control+Enter")
        expect(peer.locator("main .objective")).to_have_text("Peer local planning check")
        expect(page.locator("#updates[data-pending]")).to_be_visible()
        draft.focus()
        key("Control+Enter")
        alert = page.locator("#start-info [role=alert]")
        expect(alert).to_contain_text("Refresh the workspace")
        expect(page.locator("#notices [role=alert]")).to_have_count(0)
        probe("inline-alert-has-no-enclosing-live-region", False, alert.evaluate(
            """node => !!node.parentElement.closest('[role=status], [aria-live]:not([aria-live=off])')"""))
        expect(draft).to_be_focused()
        expect(draft).to_have_value(note)
        assert not posts, posts
    finally:
        peer.close()
    return results


def main():
    args = options()
    report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                  wasm=digest(args.dist / "dreaming_web_bg.wasm"), css=digest(args.dist / "app.css"),
                  driver=digest(Path(__file__)), cases=[], navigationPosts=0)
    with tempfile.TemporaryDirectory(prefix="workbench-ux-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (origin, token):
                if os.getenv("DREAMING_RECORD_UX") == "1":
                    from core_journey import record

                    def run(page, origin, case):
                        report["checks"] = exercise(page, origin, case)

                    record(args, browser, origin, token, root, report, run)
                    for row in report["cases"]:
                        check = report["checks"][row["id"]]
                        row["verdict"] = "PASS" if check["expected"] == check["observed"] else "FAIL"
                else:
                    context = browser.new_context(reduced_motion="reduce")
                    page = context.new_page()
                    errors = []
                    page.on("pageerror", lambda err: errors.append(err.name))
                    connect(page, origin, token)
                    report["checks"] = exercise(page, origin, None)
                    report["pageErrors"] = errors
            report["browser"] = browser.version
        finally:
            browser.close()
    (args.out / "workbench-ux.json").write_text(json.dumps(report, indent=2) + "\n")
    assert not report["pageErrors"], report["pageErrors"]
    failures = [key for key, v in report["checks"].items() if v["expected"] != v["observed"]]
    assert not failures, "Mismatched Workbench probes: " + ", ".join(failures)


if __name__ == "__main__":
    main()
