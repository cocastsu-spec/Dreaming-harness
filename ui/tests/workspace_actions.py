"""Project actions through the real paired Rust/WASM UI, no live providers.

Use browser.py options. Exercise pointer-only routes first. No pairing code,
full path or API body is written to the case record or screenshots.
"""
import json
from pathlib import Path
from urllib.parse import urlsplit
import tempfile

from playwright.sync_api import expect, sync_playwright

from accessibility import inspect
from browser import connect, digest, isolated, options, service


def exercise(page, out):
    inspections, writes = [], []
    page.on("request", lambda req: writes.append((req.method, urlsplit(req.url).path)) if req.method != "GET" else None)
    rail = page.get_by_role("button", name="Project actions", exact=True)
    crumb = page.locator("#project-title")
    dialog = page.get_by_role("dialog", name="Project actions")
    close = dialog.get_by_role("button", name="Close project actions")
    draft = page.locator("#objective")
    value = "Giữ bản nháp β"
    draft.fill(value)
    draft.evaluate("e => e.setSelectionRange(2, 8, 'backward')")
    original = draft.element_handle()

    def preserved():
        expect(draft).to_have_value(value)
        assert original.evaluate("""e => e.isConnected && e.selectionStart === 2 &&
            e.selectionEnd === 8 && e.selectionDirection === 'backward'""")

    def open_from(launcher):
        launcher.click()
        expect(close).to_be_focused()
        expect(dialog).to_contain_text("Dreaming demo β")
        expect(dialog).not_to_contain_text(value)
        expect(dialog).not_to_contain_text("Open project folder")
        expect(dialog).not_to_contain_text("Project knowledge")
        for expected in ("Quick switch", "Profiles", "Supervisor", "Cockpit", "Tasks", "Settings", "Worktrees"):
            expect(dialog.get_by_role("button", name=expected, exact=True)).to_be_visible()
        expect(dialog.get_by_role("button")).to_have_count(8)

    def choose(view):
        choice = dialog.get_by_role("button", name=view, exact=True)
        if view == "Worktrees":
            with page.expect_response(lambda r: urlsplit(r.url).path == "/api/v1/worktree-inventory") as read:
                choice.click()
            assert read.value.request.method == "POST" and read.value.ok
        else:
            choice.click()
        expect(dialog).to_have_count(0)
        if view == "Quick switch":
            search = page.locator("#search")
            expect(search).to_be_focused()
            clear = page.get_by_role("button", name="Clear search", exact=True)
            expect(clear).to_be_hidden()
            search.fill("Missing query β")
            expect(clear).to_be_visible()
            clear.click()
            expect(search).to_be_focused()
            expect(search).to_have_value("")
            expect(clear).to_be_hidden()
            page.get_by_role("button", name="Close search", exact=True).click()
        elif view == "Worktrees":
            worktrees = page.get_by_role("dialog", name="Worktrees")
            expect(worktrees).to_be_visible()
            expect(page.locator("#worktree-close")).to_be_focused()
            page.locator("#worktree-close").click()
            expect(worktrees).to_have_count(0)
        elif view == "Settings":
            settings = page.get_by_role("dialog", name="Settings")
            expect(settings).to_be_visible()
            expect(page.locator("#settings-close")).to_be_focused()
            page.locator("#settings-close").click()
            expect(settings).to_have_count(0)
        else:
            expect(page.locator("#detail-content")).to_have_accessible_name(view)
            expect(page.locator("#inspector .tabs [aria-pressed=true]")).to_be_focused()
        preserved()

    # Desktop rail and breadcrumb, with the same draft through every destination.
    for i, name in enumerate(("Quick switch", "Profiles", "Supervisor", "Cockpit", "Tasks", "Settings", "Worktrees")):
        launcher = crumb if i % 2 else rail
        open_from(launcher)
        if not i:
            inspect(page, dialog, "wide-actions", inspections)
            page.screenshot(path=out / "actions.png", animations="disabled",
                            mask=[page.locator("#workspace-path bdi")], mask_color="#808698")
        choose(name)
    page.get_by_role("button", name="Close details").click()
    page.locator("#toggle-rail").click()
    open_from(crumb)
    close.click()
    expect(crumb).to_be_focused()
    page.locator("#toggle-rail").click()
    preserved()

    # A narrow drawer and a second overlay should not compete for clicks or focus.
    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    page.set_viewport_size({"width": 320, "height": 568})
    page.locator("#toggle-nav").click()
    open_from(rail)
    inspect(page, dialog, "compact-actions", inspections)
    page.screenshot(path=out / "compact.png", animations="disabled",
                    mask=[page.locator("#workspace-path bdi")], mask_color="#808698")
    choose("Profiles")
    expect(page.locator("nav")).to_be_hidden()
    expect(page.locator("#mission-workspace[inert]")).to_have_count(1)
    page.get_by_role("button", name="Close details").click()
    page.locator("#toggle-nav").click()
    open_from(rail)
    choose("Quick switch")
    expect(page.locator("#toggle-nav")).to_be_focused()
    expect(page.locator("#mission-workspace[inert]")).to_have_count(0)

    # The dialog cannot dispatch even a visible command via app shortcuts.
    page.locator("#toggle-nav").click()
    open_from(rail)
    for key in ("Alt+c", "Control+k", "Control+Enter"):
        page.keyboard.press(key)
        expect(close).to_be_focused()
    page.keyboard.press("Escape")
    expect(rail).to_be_focused()
    preserved()
    page.locator("#close-nav").click()
    page.set_viewport_size({"width": 1280, "height": 760})
    open_from(crumb)
    page.set_viewport_size({"width": 320, "height": 568})
    close.click()
    expect(page.locator("#toggle-nav")).to_be_focused()
    page.set_viewport_size({"width": 1280, "height": 760})
    open_from(rail)
    dialog.evaluate("d => d.close()")
    expect(page.locator("#workspace-actions")).to_have_count(0)
    expect(rail).to_be_focused()
    preserved()

    # Do not treat a modified DOM id as a command to start a mission.
    open_from(rail)
    target = dialog.get_by_role("button", name="Tasks", exact=True)
    target.evaluate("b => b.dataset.id = 'start'")
    target.click()
    expect(dialog).to_be_visible()
    close.click()
    preserved()
    assert writes == [("POST", "/api/v1/worktree-inventory")], writes
    return inspections


def main():
    args = options()
    errors = []
    with tempfile.TemporaryDirectory(prefix="workspace-actions-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, args=["--disable-background-networking"],
                                     env=isolated(root))
        try:
            with service(args, root) as (origin, token):
                page = browser.new_page(viewport={"width": 1280, "height": 760})
                page.on("pageerror", lambda exc: errors.append(exc.name))
                page.set_default_timeout(5000)
                connect(page, origin, token)
                checks = exercise(page, args.out)
                assert not errors, errors
                result = dict(revision=args.revision, profile=args.profile, browser=browser.version,
                              server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                              css=digest(args.dist / "app.css"), driver=digest(Path(__file__)),
                              pageErrors=errors, navigationWrites=0, readOnlyInventoryRequests=1, controls=checks,
                              checks=["7 destinations from rail and breadcrumb including read-only worktree inventory", "clear search and refocus", "same draft DOM and backward selection",
                                      "collapsed sidebar", "compact inspector and palette focus",
                                      "shortcut isolation", "resize fallback", "native dialog close", "reject non-navigation id"])
                (args.out / "cases.json").write_text(json.dumps(result, indent=2) + "\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
