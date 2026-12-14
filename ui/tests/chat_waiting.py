"""Pending decisions guide navigation, never approval. Two paired tabs, controlled CLI."""
import json
import os
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def run(page, peer, out):
    message = page.locator("#message")
    cue = page.locator("#chat-awaiting")
    search = page.locator("#search")
    options = page.locator("#matches [role=option]")
    keys = page.keyboard
    writes = []
    page.on("request", lambda r: writes.append(r.url.rsplit("/", 1)[1]) if r.method == "POST" else None)

    def start(tab, provider, title):
        tab.keyboard.press("Alt+c")
        tab.locator("#chat-provider").select_option(provider)
        tab.locator("#chat-model").fill("fixture")
        tab.locator("#message").fill(title)
        tab.keyboard.press("Control+Enter")
        if provider == "codex":
            expect(tab.locator(".approval")).to_be_visible()
        else:
            expect(tab.locator(".chat-state .status")).to_have_text("completed")

    def check_cue(count):
        expect(cue).to_be_visible(timeout=2500)
        expect(cue).to_have_accessible_name(f"Review pending chat approvals: {count}")
        expect(cue.locator("#waiting-count")).to_have_text(str(count))

    start(page, "claude", "approval is just a word in this title")
    expect(cue).to_be_hidden()
    page.locator("#toggle-rail").click()
    expect(page.locator("nav")).to_be_hidden()
    draft = "Cần xem lại phần này\nnhưng chưa gửi."
    message.fill(draft)
    message.evaluate("el=>el.setSelectionRange(5,14,'backward')")
    start(peer, "codex", "Check the current project")
    check_cue(1)
    expect(message).to_be_focused()
    page.screenshot(path=out / "collapsed.png")
    keys.press("Alt+a")
    expect(search).to_be_focused()
    expect(options).to_have_count(1)
    expect(options.first).to_have_attribute("title", "Check the current project")
    expect(page.locator("#matches .approval-actions")).to_have_count(0)
    keys.press("Escape")
    expect(message).to_be_focused()
    assert message.evaluate("el=>[el.selectionStart,el.selectionEnd,el.selectionDirection]") == [5, 14, "backward"]
    expect(message).to_have_value(draft)
    cue.click()
    expect(search).to_be_focused()
    # A second request must not steal the selected identity; resolving the
    # selected request in another tab must not silently navigate or submit.
    start(peer, "codex", "allow")
    expect(options).to_have_count(2)
    expect(page.locator('#matches [aria-selected=true]')).to_have_attribute("title", "Check the current project")
    check_cue(2)
    page.screenshot(path=out / "queue.png")
    peer.locator('#chat-list .row[title="Check the current project"]').click()
    peer.locator('[data-action="chat.decline"]').click()
    expect(options).to_have_count(1)
    expect(options.first).to_have_attribute("title", "allow")
    check_cue(1)
    expect(search).to_be_focused()
    expect(page.locator("#matches [aria-selected=true]")).to_have_count(0)
    keys.press("Enter")
    expect(search).to_be_focused()
    assert writes == ["send"]
    # Losing the selection stays sticky on later refreshes as well.
    start(peer, "claude", "Another chat finished")
    expect(page.locator('#chat-list [title="Another chat finished"] i')).to_have_attribute("data-state", "completed")
    expect(page.locator("#matches [aria-selected=true]")).to_have_count(0)
    keys.press("Enter")
    expect(search).to_be_focused()
    keys.press("ArrowDown")
    expect(page.locator("#matches [aria-selected=true]")).to_have_attribute("title", "allow")
    search.fill("allow")
    keys.press("Enter")
    expect(page.locator(".approval")).to_be_visible()
    assert writes == ["send"]
    page.locator('[data-action="chat.allow"]').click()
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    expect(cue).to_be_hidden()
    assert writes == ["send", "approval"]
    start(peer, "codex", "Stop this request")
    check_cue(1)
    page.set_viewport_size({"width": 340, "height": 650})
    page.emulate_media(color_scheme="dark")
    expect(cue).to_be_in_viewport(ratio=1)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    page.screenshot(path=out / "narrow.png")
    cue.click()
    expect(options).to_have_count(1)
    options.first.click()
    expect(page.locator(".approval")).to_be_visible()
    page.locator('[data-action="chat.interrupt"]').click()
    expect(cue).to_be_hidden()
    expect(page.locator(".approval")).to_have_count(0)
    assert writes == ["send", "approval", "interrupt"]
    start(peer, "codex", "Do not retain this review")
    check_cue(1)
    keys.press("Alt+a")
    expect(options).to_have_count(1)
    # A workspace revision can represent a grant change. Invalidate first;
    # only a real workspace readback can bring these titles back.
    peer.keyboard.press("Alt+n")
    peer.locator("#objective").fill("A separate mission")
    peer.keyboard.press("Control+Enter")
    expect(peer.locator("main .objective")).to_have_text("A separate mission")
    expect(cue).to_be_hidden()
    expect(options).to_have_count(0)
    expect(page.locator("#no-matches")).to_have_text("Refresh to check pending requests.")
    keys.press("Enter")
    expect(search).to_be_focused()
    keys.press("Escape")
    page.locator('header [data-action="refresh"]').click()
    check_cue(1)
    keys.press("Alt+a")
    expect(options).to_have_count(1)
    page.context.clear_cookies()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#chat-awaiting, #matches, #chat-list")).to_have_count(0)
    keys.press("Alt+a")
    expect(page.locator("#search")).to_have_count(0)
    assert writes == ["send", "approval", "interrupt"]


if __name__ == "__main__":
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="dreaming-waiting-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        with service(args, root, process_fixture=fixture) as (origin, token):
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                         args=["--disable-background-networking"], env=isolated(root))
            context = browser.new_context(viewport={"width": 1330, "height": 760})
            page, peer = context.new_page(), context.new_page()
            errors = []
            for tab in (page, peer):
                tab.on("pageerror", lambda exc: errors.append(exc.name))
            connect(page, origin, token)
            peer.goto(origin, wait_until="domcontentloaded")
            expect(peer.locator("#updates")).to_have_attribute("data-channel", "connected")
            run(page, peer, args.out)
            assert not errors
            result = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                          wasm=digest(args.dist / "dreaming_web_bg.wasm"), css=digest(args.dist / "app.css"),
                          fixture=digest(fixture), browser=browser.version, nativeModel=False,
                          checks=["collapsed live count", "title not authority", "keyboard draft and selection",
                                  "two requests", "peer decline", "explicit approval only", "mobile", "Stop", "sticky deselection", "revision invalidation", "session reset"])
            (args.out / "cases.json").write_text(json.dumps(result, indent=2) + "\n")
            browser.close()
