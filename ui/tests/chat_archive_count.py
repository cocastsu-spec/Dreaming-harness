"""Mounted archive count, ordinary synthetic readbacks against local Rust/WASM.

Only the renderer's GET /api/v1/chat is supplied with disposable snapshots.
Pairing uses the service normally. No provider, archive mutation, or permission
test; this is a projected-UI regression, not server/runtime/Windows evidence.
"""
import json
import tempfile
from pathlib import Path
from time import monotonic

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def row(name, archived, supervisor=None):
    return {"id":name, "provider":"codex", "title":name, "turnId":"turn-"+name,
            "status":"completed", "stopping":False, "messages":[],
            "archived":archived, "supervisorFor":supervisor}


def run(page, origin, code):
    fixture = None
    hold = False
    paused = []
    posts = []

    def readback(route):
        nonlocal fixture
        assert route.request.method == "GET"
        if fixture is None:
            real = route.fetch()
            assert real.ok
            # Project identity comes only from this disposable service.
            fixture = {"projectId":real.json()["projectId"], "providers":[],
                       "threadArchiveV1":True,
                       "threads":[row("Current", False), row("Archive one", True),
                                  row("Archive two", True), row("Internal", True, "mission")]}
        if hold:
            paused.append(route)
        else:
            route.fulfill(status=200, json=fixture)

    def wait_for_readback():
        until = monotonic() + 5
        while not paused:
            if monotonic() >= until:
                raise AssertionError("No ordinary chat readback")
            page.wait_for_timeout(10)
        assert len(paused) == 1

    def release(status=200):
        nonlocal hold
        hold = False
        assert len(paused) == 1
        paused.pop().fulfill(status=status, json=fixture if status==200 else {})

    def trigger(control):
        nonlocal hold
        assert not paused
        hold = True
        control.click()
        wait_for_readback()

    page.route(origin.rstrip("/")+"/api/v1/chat", readback)
    connect(page, origin, code)
    toggle = page.get_by_role("button", name="Archived chats", exact=True)
    badge = page.locator("#chat-archive-count")
    group = page.locator("#chat-archived-list")
    current = page.get_by_role("button", name="Current", exact=True)
    expect(badge).to_have_text("(2)")
    expect(badge).to_be_visible()
    expect(toggle).to_have_attribute("aria-description", "2 in this list")
    expect(group).to_be_hidden()
    page.on("request", lambda r: posts.append(True) if r.method=="POST" else None)

    toggle.click()
    expect(group.get_by_role("button")).to_have_count(2)
    expect(group).to_be_visible()
    trigger(current)
    # Capture DOM AFTER the explicit selection and BEFORE the delayed reply.
    toggle.focus()
    toggle.evaluate("e => window.archiveToggle = e")
    group.evaluate("e => window.archiveList = e")
    release(500)
    expect(page.locator("#chat-error")).to_contain_text("HTTP 500")
    expect(badge).to_be_hidden()
    expect(toggle).not_to_have_attribute("aria-description", "2 in this list")
    assert toggle.get_attribute("aria-description") is None
    expect(toggle).to_be_focused()
    expect(group).to_be_visible()
    assert toggle.evaluate("e => e===window.archiveToggle")
    assert group.evaluate("e => e===window.archiveList")

    trigger(page.locator("#chat-error button[data-action='chat.refresh']"))
    archived = group.get_by_role("button", name="Archived chat: Archive one", exact=True)
    archived.focus()
    release()
    expect(badge).to_be_visible()
    expect(badge).to_have_text("(2)")
    expect(toggle).to_have_attribute("aria-description", "2 in this list")
    expect(page.locator("#chat-error")).to_have_text("")
    expect(archived).to_be_focused()
    expect(group).to_be_visible()
    assert toggle.evaluate("e => e===window.archiveToggle")
    assert group.evaluate("e => e===window.archiveList")

    # The same rows can arrive with a changed disclosure capability. Do not
    # let a stale disclosure persist, and retain rail focus where possible.
    trigger(current)
    toggle.focus()
    fixture["threadArchiveV1"] = False
    release()
    expect(toggle).to_have_count(0)
    expect(group).to_have_count(0)
    expect(page.locator("#project-actions")).to_be_focused()

    trigger(current)
    current.focus()
    fixture["threadArchiveV1"] = True
    release()
    expect(badge).to_have_text("(2)")
    expect(toggle).to_have_attribute("aria-description", "2 in this list")
    expect(group).to_be_visible()
    expect(current).to_be_focused()

    # No identity or term changes: only membership in the synthetic ordinary
    # list changes. The count and its rows must be updated together.
    trigger(current)
    current.focus()
    fixture["threads"][3]["supervisorFor"] = None
    release()
    expect(badge).to_have_text("(3)")
    expect(toggle).to_have_attribute("aria-description", "3 in this list")
    expect(group.get_by_role("button")).to_have_count(3)
    expect(current).to_be_focused()

    trigger(current)
    for item in fixture["threads"]:
        item["archived"] = False
    release()
    expect(badge).to_have_text("(0)")
    expect(toggle).to_have_attribute("aria-description", "0 in this list")
    expect(group).to_contain_text("No archived chats")
    expect(group.get_by_role("button")).to_have_count(0)
    assert not posts and not paused
    return ["mounted-error-same-row-recovery", "same-rows-capability-withdraw-restore",
            "same-rows-membership-change", "zero-archive-rows"]


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-archive-count-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
            chromium_sandbox=True, args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (origin, code):
                page = browser.new_page(viewport={"width":1280, "height":850})
                cases = run(page, origin, code)
                (args.out/"cases.json").write_text(json.dumps({
                    "candidate":args.revision, "profile":args.profile,
                    "server":digest(args.server), "wasm":digest(args.dist/"dreaming_web_bg.wasm"),
                    "browser":browser.version, "source":"synthetic ordinary GET projection",
                    "cases":cases, "complete":True
                }, indent=2)+"\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
