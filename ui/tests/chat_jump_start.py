"""L1-059 on paired release Rust/WASM with the process_loopback stdio fixture."""
import os
from urllib.parse import urlsplit

from playwright.sync_api import expect

from core_journey import main, require, visible


def journey(page, origin, case):
    red = os.environ.get("DREAMING_EXPECT_START_OF_TRANSCRIPT_RED") == "1"
    page.goto(origin, wait_until="domcontentloaded")
    page.locator('nav button[data-action="chat.new"]').click()
    draft = page.locator("#message")
    pick = page.locator("#thread-jump")
    jump = page.locator("#thread-go")
    feed = page.locator("#feed")
    start = pick.locator('option[value="oldest"]')
    first = page.locator("#chat-history > p.objective").first
    expect(pick).to_have_count(0)
    page.locator("#chat-provider").select_option("claude")
    page.locator("#chat-model").fill("fixture")

    changes = []

    def note(request):
        if request.method != "GET":
            changes.append(urlsplit(request.url).path)

    page.on("request", note)
    for i in [1, 2]:
        draft.fill(f"Request {i} starts here.\n" + "The attached demo document has numbered rows.\n" * 100)
        draft.press("Control+Enter")
        expect(page.locator("#chat-controls .status")).to_have_text("completed")
        expect(page.locator("#chat-history .answer")).to_have_count(i)
    require(changes == ["/api/v1/chat/send", "/api/v1/chat/send"], "Unexpected setup mutations")
    changes.clear()

    if red:
        expect(pick.locator('option[value="0"]')).to_have_text("Request 1")
        expect(pick.locator('option[value="latest"]')).to_have_text("Latest message")
        expect(start).to_have_count(0)
        require(feed.evaluate("e => e.scrollTop") > 1200, "The baseline transcript was not genuinely long")
        require(not changes, "The baseline read created a write")
        case("baseline-exact-start-missing", "Inspect the populated Jump menu in the parent",
             "A long transcript has numbered requests and Latest, but no exact start destination.")
        return

    expect(start).to_have_text("Start of transcript")
    expect(pick).to_have_value("latest")
    body = "A draft stays exactly as written β"
    draft.fill(body)
    draft.evaluate("e => e.setSelectionRange(2, 13, 'backward')")

    def same_draft():
        expect(draft).to_have_value(body)
        require(draft.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]")
                == [2, 13, "backward"], "The jump changed the draft selection")
        require(not changes, "Local navigation sent a write")

    def at_start():
        expect(feed).to_be_focused()
        require(feed.evaluate("e => e.scrollTop") == 0, "Did not reach exact start of feed")
        expect(first).to_contain_text("Request 1 starts here.")
        require(first.evaluate("""e => {
            const top = e.getBoundingClientRect().top;
            const f = document.getElementById('feed').getBoundingClientRect();
            return top >= f.top - 1 && top < f.bottom &&
                   document.scrollingElement.scrollTop === 0;
        }"""), "The original first log is not visible, or the document scrolled")
        same_draft()

    before = feed.evaluate("e => e.scrollTop")
    require(before > 1200, "The target was already at the start")
    pick.select_option("oldest")
    require(feed.evaluate("e => e.scrollTop") == before, "Selecting the option moved the feed")
    jump.click()
    at_start()
    case("pointer-exact-start", "Choose Start of transcript, then click the existing Jump",
         "No scroll until activation; feed reaches pixel zero and its first request is visible.",
         scrollTop=0, writes=len(changes))

    for width, height, zoom, key in [(320, 650, 1, "Enter"), (560, 620, 1.5, "Space")]:
        page.set_viewport_size({"width": width, "height": height})
        page.evaluate("z => document.documentElement.style.zoom = z", zoom)
        pick.select_option("latest")
        jump.click()
        expect(page.locator("#chat-history .answer").last).to_be_in_viewport()
        before = feed.evaluate("e => e.scrollTop")
        require(before > 1200, "Latest no longer moves to the bottom")
        for control in [pick, jump]:
            visible(control)
        pick.focus()
        page.keyboard.press("Home")
        page.keyboard.press("ArrowDown")
        expect(pick).to_have_value("oldest")
        require(feed.evaluate("e => e.scrollTop") == before, "Browsing choices moved the transcript")
        page.keyboard.press("Tab")
        expect(jump).to_be_focused()
        page.keyboard.press(key)
        at_start()
        require(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "Small reader overflowed")
        case(f"keyboard-start-{key.lower()}", f"Use the native selector and Tab then {key}",
             "The visible keyboard control reaches the same exact start without sending or moving the draft.",
             width=width, cssZoom=zoom, scrollTop=0, writes=len(changes))

    page.evaluate("document.documentElement.style.zoom = 1")
    page.set_viewport_size({"width": 1370, "height": 900})
    pick.select_option("latest")
    jump.click()
    pick.select_option("oldest")
    before = feed.evaluate("e => e.scrollTop")
    turn = pick.get_attribute("data-turn")
    pick.evaluate("e => e.setAttribute('data-turn','different-test-turn')")
    jump.click()
    require(feed.evaluate("e => e.scrollTop") == before, "A stale destination scrolled the feed")
    pick.evaluate("(e, turn) => e.setAttribute('data-turn',turn)", turn)
    page.locator("#thread-find").click()
    expect(pick).to_be_disabled()
    expect(jump).to_be_disabled()
    page.locator('[data-action="chat.close-find"]').click()
    expect(jump).to_be_enabled()
    jump.click()
    at_start()
    case("exact-turn-and-find-guard", "Reject a mismatched turn; open and close Find",
         "A stale target is inert, Find owns navigation while open, and exact start still works after close.",
         writes=len(changes))

    page.context.clear_cookies()
    page.locator('header [data-action="refresh"]').click()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#thread-jump,#thread-go,#chat-history")).to_have_count(0)
    require(not changes, "A read-only action changed project state")
    case("owner-bound", "Remove local pairing, then use the existing Refresh",
         "No private reader or oldest control remains once the real service refuses the workspace read.",
         writes=len(changes))


if __name__ == "__main__":
    main(journey, scope="L1-059 settled direct chat only")
