"""First-run navigation in the real owner browser. The second tab alone
sends one controlled prompt to create the first thread. No model involved.
"""
from playwright.sync_api import expect

from core_journey import main


def journey(page, origin, case):
    page.set_viewport_size({"width": 1280, "height": 800})
    keys = page.keyboard
    posts = []
    page.on("request", lambda r: posts.append(r.method) if r.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    for _ in range(150):
        if page.evaluate("performance.getEntriesByName('dreaming:chat-readback').length"):
            break
        page.wait_for_timeout(20)
    else:
        raise AssertionError("First chat read did not finish")
    query = page.locator("#search")
    actions = page.locator('[data-action="palette.start"]:visible')
    selected = page.locator('#matches [aria-selected=true]')
    draft = page.locator("#message")
    objective = page.locator("#objective")

    def open_menu():
        keys.press("Control+k")
        expect(query).to_be_focused()

    open_menu()
    expect(actions).to_have_count(3, timeout=1800)
    expect(selected).to_have_attribute("title", "New chat")
    expect(page.locator("#palette-title")).to_have_text("Actions")
    query.dispatch_event("keydown", {"key": "Enter", "isComposing": True, "bubbles": True})
    expect(query).to_be_focused()
    page.wait_for_timeout(600)
    keys.press("Enter")
    expect(draft).to_be_focused()
    text = "Giữ bản nháp của tôi β"
    draft.fill(text)
    draft.evaluate("e => e.setSelectionRange(3, 11, 'backward')")
    open_menu()
    query.fill("nonsense")
    expect(actions).to_have_count(0)
    keys.press("Enter")
    expect(query).to_be_focused()
    keys.press("Escape")
    expect(draft).to_be_focused()
    expect(draft).to_have_value(text)
    assert draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == [3, 11, "backward"]
    page.wait_for_timeout(450)
    case("empty-open", "Open Ctrl+K before any history and start composing; cancel unmatched lookup.",
         "Only explicit navigation focuses the editor. IME Enter and empty results do not act.",
         draftIntact=True, writes=list(posts))

    page.set_viewport_size({"width": 320, "height": 568})
    page.emulate_media(color_scheme="dark")
    open_menu()
    expect(actions).to_have_count(3)
    assert actions.evaluate_all("""rows=>rows.every(e=>{
        const r=e.getBoundingClientRect();
        return r.height>=44 && r.top>=0 && r.bottom<=innerHeight && r.left>=0 && r.right<=innerWidth
          && e.scrollWidth<=e.clientWidth && e.contains(document.elementFromPoint(r.left+r.width/2,r.top+r.height/2));
    })""")
    query.fill("project")
    expect(actions).to_have_count(1)
    page.wait_for_timeout(500)
    actions.click()
    expect(page.locator("#profiles-title")).to_be_visible()
    expect(draft).to_have_value(text)
    page.wait_for_timeout(500)
    # "New chat" must reveal the same draft, not focus behind an
    # inert mobile drawer. Exercise both independent routes to the picker.
    for source in ("inspector", "navigation"):
        if source == "inspector":
            open_menu()
        else:
            page.locator("#toggle-nav").click()
            page.locator('nav [data-action="palette"]').click()
            expect(query).to_be_focused()
        expect(selected).to_have_attribute("title", "New chat")
        keys.press("Enter")
        expect(draft).to_be_focused(timeout=1800)
        expect(draft).to_have_value(text)
        assert draft.evaluate("""e => {
            const r=e.getBoundingClientRect();
            return !e.closest('[inert]') && e.contains(document.elementFromPoint(
                r.left+r.width/2, r.top+r.height/2));
        }"""), source
        assert draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == [3, 11, "backward"]
    open_menu()
    keys.press("ArrowUp")
    expect(selected).to_have_attribute("title", "New mission")
    keys.press("Enter")
    expect(objective).to_be_focused()
    objective.fill("Không mất mục tiêu")
    open_menu()
    expect(actions).to_have_count(0)
    keys.press("Enter")
    expect(query).to_be_focused()
    keys.press("Escape")
    expect(objective).to_have_value("Không mất mục tiêu")
    objective.fill("")
    open_menu()
    keys.press("Enter")
    expect(draft).to_have_value(text)
    page.wait_for_timeout(500)
    assert not posts
    case("empty-drafts", "Open Profiles on a narrow screen, open eligible mission, return to New chat.",
         "Legible actions without launch. Existing chat and protected objective survive.", writes=list(posts))

    # A first chat appears in another tab while the owner highlights a
    # shortcut. Enter must not jump to that chat without a fresh choice.
    page.set_viewport_size({"width": 1280, "height": 800})
    page.emulate_media(color_scheme="light")
    open_menu()
    keys.press("ArrowDown")
    expect(selected).to_have_attribute("title", "Project profiles")
    other = page.context.new_page()
    try:
        other.goto(origin, wait_until="domcontentloaded")
        other.locator("#workspace").wait_for()
        other.keyboard.press("Alt+c")
        other.locator("#chat-provider").select_option("claude")
        other.locator("#chat-model").fill("fixture")
        other.locator("#message").fill("Sketch a timeline")
        other.keyboard.press("Control+Enter")
        expect(other.locator(".chat-state .status")).to_have_text("completed")
        expect(page.locator('#matches [data-action="palette.chat"]')).to_be_visible()
        expect(actions).to_have_count(0)
        expect(selected).to_have_count(0)
        keys.press("Enter")
        expect(query).to_be_focused()
        expect(draft).to_have_value(text)
        page.wait_for_timeout(500)
        keys.press("ArrowDown")
        expect(selected).to_have_attribute("data-action", "palette.chat")
        keys.press("Enter")
        expect(page.locator("#chat-history")).to_contain_text("Sketch a timeline")
        assert not posts
        case("empty-to-history", "In another paired tab create the first thread while Profiles is selected.",
             "No accidental retarget. Explicit navigation opens the real thread.", writes=list(posts))
    finally:
        other.close()


if __name__ == "__main__":
    main(journey, scope="6.1, 6.7")
