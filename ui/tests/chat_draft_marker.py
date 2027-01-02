"""Local draft markers exercise the real renderer with ordinary synthetic GETs.

No model is launched, no message is sent, and no authorization/boundary check
is performed. The only fixture replacement is the disposable chat snapshot.
"""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def run(page, origin, code):
    snapshot = None
    reads, posts = [], []
    endpoint = origin.rstrip("/")+"/api/v1/chat"

    def fixture(route):
        nonlocal snapshot
        assert route.request.method == "GET"
        if snapshot is None:
            response = route.fetch()
            assert response.ok
            snapshot = {
                "projectId":response.json()["projectId"], "providers":[],
                "threads":[
                    {"id":"one", "provider":"codex", "title":"First conversation",
                     "turnId":"one-turn", "status":"completed", "stopping":False, "messages":[]},
                    {"id":"two", "provider":"codex", "title":"Second conversation",
                     "turnId":"two-turn", "status":"completed", "stopping":False, "messages":[]},
                ]
            }
        reads.append(True)
        route.fulfill(status=200, json=snapshot)

    page.route(endpoint, fixture)
    connect(page, origin, code)
    first = page.get_by_role("button", name="First conversation", exact=True)
    second = page.get_by_role("button", name="Second conversation", exact=True)
    expect(first).to_be_visible()
    expect(second).to_be_visible()
    page.wait_for_function("performance.getEntriesByName('dreaming:chat-readback').length > 0")
    page.on("request", lambda req: posts.append(True) if req.method=="POST" else None)

    def badge(row, visible):
        expect(row).to_be_visible()
        if visible:
            expect(row).to_have_attribute("data-draft", "")
            expect(row).to_have_attribute("aria-description", "Codex · completed · Unsent draft")
            assert row.evaluate("e=>getComputedStyle(e,'::after').content") == '"Draft"'
        else:
            assert row.get_attribute("data-draft") is None
            assert "Unsent draft" not in (row.get_attribute("aria-description") or "")
            assert row.evaluate("e=>getComputedStyle(e,'::after').content") in ("none","normal")

    def select(row):
        before = page.evaluate("performance.getEntriesByName('dreaming:chat-readback').length")
        row.click()
        page.wait_for_function(
            "n=>performance.getEntriesByName('dreaming:chat-readback').length>n", arg=before,
        )
        expect(row).to_have_attribute("aria-current", "true")
        expect(page.locator("#message")).to_be_visible()

    badge(first, False)
    badge(second, False)
    select(first)
    draft = page.locator("#message")
    expect(draft).to_have_value("")
    first.evaluate("e=>window.firstRailRow=e")
    draft.evaluate("e=>window.originalComposer=e")
    old_reads = len(reads)
    text = "Draft riêng β 💡"
    draft.fill(text)
    badge(first, True)
    badge(second, False)
    expect(draft).to_be_focused()
    assert first.evaluate("e=>e===window.firstRailRow")
    assert draft.evaluate("e=>e===window.originalComposer")
    assert text not in first.evaluate("e=>e.outerHTML")
    assert len(reads) == old_reads, "typing caused a readback"
    draft.evaluate("e=>e.setSelectionRange(1, 4, 'backward')")

    select(second)
    expect(draft).to_have_value("")
    badge(first, True)
    badge(second, False)
    other = "Second unsent"
    draft.fill(other)
    badge(first, True)
    badge(second, True)
    select(first)
    expect(draft).to_have_value(text)
    assert draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == [1,4,"backward"]
    badge(first, True)
    badge(second, True)

    # Whitespace alone cannot be sent as a message. Its local value is still
    # retained by the composer; the rail no longer advertises unsent content.
    old_reads = len(reads)
    draft.fill(" \n\t")
    badge(first, False)
    badge(second, True)
    draft.fill("")
    expect(draft).to_have_value("")
    assert len(reads) == old_reads, "clearing caused a readback"

    select(second)
    expect(draft).to_have_value(other)
    badge(first, False)
    badge(second, True)
    draft.fill("")
    badge(second, False)

    # Archive V2's rail membership invalidation is a prerequisite of this
    # combined leaf. Change only the synthetic row's classification; its
    # stable ID, title, status and turn metadata stay exactly the same.
    select(first)
    membership_draft = "Ordinary draft before membership change β"
    draft.fill(membership_draft)
    badge(first, True)
    select(second)
    unaffected = "Different ordinary draft"
    draft.fill(unaffected)
    badge(second, True)

    snapshot["threads"][0]["supervisorFor"] = "fixture-mission"
    select(second)
    # Assert the physical row vanished, not just the accessible name or
    # CSS indicator. A stale ordinary button must not retain the marker.
    expect(page.locator('#chat-list button[data-id="one"]')).to_have_count(0)
    expect(page.locator("#chat-list button[data-draft]")).to_have_count(1)
    expect(draft).to_have_value(unaffected)
    badge(second, True)

    # Return the same synthetic ID to the ordinary rail. Its local draft
    # is still keyed to that ID, never to the presently selected chat.
    snapshot["threads"][0]["supervisorFor"] = None
    select(second)
    badge(first, True)
    badge(second, True)
    expect(draft).to_have_value(unaffected)
    select(first)
    expect(draft).to_have_value(membership_draft)
    draft.fill("")
    badge(first, False)
    badge(second, True)
    select(second)
    expect(draft).to_have_value(unaffected)
    draft.fill("")
    badge(second, False)

    page.locator('nav button[data-action="chat.new"]').click()
    expect(draft).to_have_value("")
    draft.fill("Separate new chat draft")
    badge(first, False)
    badge(second, False)
    assert not posts, "draft-only UI performed an unexpected POST"
    return ["owning-row-draft-only", "same-node-caret-preserved", "switch-retains-draft",
            "blank-clears-only-own-marker", "mounted-membership-removes-own-marker",
            "membership-restore-reprojects-own-draft-and-clear",
            "new-chat-draft-not-attributed-to-existing-rows"]


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-draft-marker-") as folder, sync_playwright() as pw:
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
                    "css":digest(args.dist/"app.css"), "browser":browser.version,
                    "scope":"synthetic ordinary GET snapshot, no send",
                    "cases":cases, "complete":True
                }, indent=2)+"\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
