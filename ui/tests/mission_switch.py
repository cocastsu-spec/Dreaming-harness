"""Real paired Release regression for Mission→Mission switches, no providers."""
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from playwright.sync_api import expect, sync_playwright

from browser import connect, isolated, options, service


def verify(page):
    names = ("First <Lead> & β", "Second mission")
    status = page.locator("main .status").first
    for i, name in enumerate(names):
        if i:
            page.locator("nav [data-action=new]").click()
        page.locator("#objective").fill(name)
        page.locator("form.composer button.primary").click()
        expect(status).to_have_text("planning")
    page.locator("main [data-action=stop]").click()
    expect(status).to_have_text("stopped")
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")

    commands = []
    page.on("request", lambda req: commands.append(req.method)
            if urlparse(req.url).path == "/api/v1/commands" else None)
    page.evaluate("""() => {
        window.original = ['nav', 'header', 'nav .row'].map(s => document.querySelector(s));
    }""")
    for i in (0, 1, 0, 1):
        page.locator("nav .row").filter(has_text=names[i]).click()
        expect(page.locator("main .objective")).to_have_text(names[i])
        assert page.evaluate("""() => original.every(el => el.isConnected)"""), "Rebuilt the rail or header"
        expect(page.locator("nav .row[aria-current=true]")).to_have_attribute("title", names[i])
        expect(page.locator("#mission-title")).to_have_text(names[i])
        expect(page.locator("#mission-title > *")).to_have_count(0)
        expect(page.locator("#feed")).to_be_focused()
        expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
        expect(status).to_have_text(("planning", "stopped")[i])
        expect(page.locator("main [data-action=stop]")).to_have_count(1 - i)
    assert not commands
    assert page.evaluate("""() => ['handler', 'dom-commit'].every(k =>
        performance.getEntriesByName('dreaming:' + k).length === 1)""")
    # Local changes keep the project list and keyboard focus intact even
    # when crossing the draft boundary or choosing a search result.
    page.locator("nav [data-action=new]").click()
    expect(page.locator("nav .row[aria-current=true]")).to_have_count(0)
    expect(page.locator("#objective")).to_be_focused()
    expect(page.locator("#mission-title")).to_have_text("New mission")
    assert page.evaluate("original.every(el => el.isConnected)"), "Rebuilt the rail for New"
    page.keyboard.press("Control+k")
    page.locator("#search").fill(names[0])
    page.keyboard.press("Enter")
    expect(page.locator("#mission-search, #objective")).to_have_count(0)
    expect(page.locator("main .objective")).to_have_text(names[0])
    expect(page.locator("nav .row[aria-current=true]")).to_have_attribute("title", names[0])
    expect(page.locator("#feed")).to_be_focused()
    assert page.evaluate("original.every(el => el.isConnected)"), "Rebuilt the rail on Enter"
    assert not commands
    # The full path must still work from a modal when the project is folded.
    page.locator("details.project summary").click()
    page.locator("nav [data-action=palette]").click()
    page.locator("#matches button").filter(has_text=names[0]).click()
    expect(page.locator("#mission-search")).to_have_count(0)
    expect(page.locator("nav .row[aria-current=true]")).to_be_visible()
    expect(page.locator("#mission-title")).to_have_text(names[0])
    # A real second tab changes the revision. The older tab must preserve
    # the hint when navigating and only apply authoritative state on refresh.
    peer = page.context.new_page()
    try:
        peer.goto(page.url, wait_until="domcontentloaded")
        peer.locator("nav .row").filter(has_text=names[0]).click()
        peer.locator("main [data-action=stop]").click()
        expect(peer.locator("main .status").first).to_have_text("stopped")
        pending = page.locator("#updates[data-pending]")
        expect(pending).to_contain_text("Workspace changed")
        for name in reversed(names):
            page.locator("nav .row").filter(has_text=name).click()
            expect(page.locator("#mission-title")).to_have_text(name)
            expect(pending).to_contain_text("Workspace changed")
        expect(status).to_have_text("planning")
        page.locator("header [data-action=refresh]").click()
        expect(status).to_have_text("stopped")
        expect(page.locator("main [data-action=stop]")).to_have_count(0)
        expect(pending).to_have_count(0)
        assert not commands
    finally:
        peer.close()


def main():
    args = options()
    with TemporaryDirectory() as d, sync_playwright() as pw, service(args, Path(d)) as (origin, code):
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, env=isolated(Path(d)),
                                     args=["--disable-background-networking"])
        try:
            context = browser.new_context(viewport={"width": 1440, "height": 900})
            page = context.new_page()
            connect(page, origin, code)
            verify(page)
            print("PASS", args.revision, browser.version, "Mission switch, heading, focus, Stop, folded search")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
