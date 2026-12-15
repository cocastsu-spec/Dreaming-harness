"""Scoped message search. Real Chromium+WASM, synthetic Claude process, no live model."""
from playwright.sync_api import expect
from core_journey import main


def journey(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    keys = page.keyboard
    draft = page.locator("#message")
    feed = page.locator("#feed")
    query = page.locator("#thread-query")
    found = page.locator("#chat-history mark")
    launch = page.get_by_role("button", name="Find in chat", exact=True)
    reports = page.locator("#thread-count")
    text = ("Đối chiếu 💡: phiên bản đầu tiên <safe>\n" +
            ("a. Translate one sample, compare every byte.\n" * 1100) +
            "Cuối bản ghi: PHIÊN BẢN cuối và chữ 字.")
    note = "Câu hỏi chưa gửi\nDòng hai β"
    writes = []
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.locator("#workspace").wait_for()
    keys.press("Alt+c")
    expect(launch).to_have_count(0)
    page.locator("#chat-provider").select_option("claude")
    page.locator("#chat-model").fill("fixture")
    draft.fill(text)
    keys.press("Control+Enter")
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    expect(page.locator(".answer p")).to_have_text("OK 字")
    assert page.locator("#chat-history .objective").text_content() == text
    expect(launch).to_be_visible(timeout=1100)
    draft.fill(note)
    draft.evaluate("t=>t.setSelectionRange(2,10,'backward')")
    feed.evaluate("f=>f.scrollTop=Math.floor(f.scrollHeight/2)")
    origin_top = feed.evaluate("f=>f.scrollTop")
    assert origin_top > 2500
    launch.click()
    expect(query).to_be_focused()
    query.fill("phiên bản")
    expect(reports).to_have_text("1/2")
    expect(found).to_have_text("phiên bản")
    expect(found).to_be_in_viewport()
    query.dispatch_event("keydown", dict(key="Enter", isComposing=True, bubbles=True))
    expect(reports).to_have_text("1/2")
    page.wait_for_timeout(400)
    keys.press("Enter")
    expect(found).to_have_text("PHIÊN BẢN")
    expect(found).to_be_in_viewport()
    expect(reports).to_have_text("2/2")
    keys.press("Shift+Enter")
    expect(reports).to_have_text("1/2")
    page.wait_for_timeout(350)
    keys.press("Escape")
    expect(launch).to_be_focused()
    assert abs(feed.evaluate("f=>f.scrollTop") - origin_top) <= 1
    assert draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")==[2,10,'backward']
    expect(draft).to_have_value(note)
    assert page.locator("#chat-history .objective").text_content() == text
    case("reader", "Search a long message, next, previous, escape.",
         "Both literal matches revealed. Exact prior position, selection and unsent draft kept.",
         inputBytes=len(text.encode()), prior=origin_top)

    page.set_viewport_size({"width": 320, "height": 650})
    page.emulate_media(color_scheme="dark")
    feed.focus()
    keys.press("Control+f")
    expect(query).to_be_focused()
    for absent in ("fixture", "Câu hỏi", "Claude"):
        query.fill(absent)
        expect(reports).to_have_text("0/0")
        expect(found).to_have_count(0)
    query.fill("<safe>")
    expect(found).to_have_text("<safe>")
    expect(page.locator("#chat-history safe")).to_have_count(0)
    query.fill("字")
    expect(reports).to_have_text("1/2")
    page.get_by_role("button", name="Previous match").click()
    expect(page.locator(".answer p mark")).to_have_text("字")
    expect(found).to_be_in_viewport()
    assert page.locator("#thread-search").evaluate("s=>s.scrollWidth<=s.clientWidth")
    page.wait_for_timeout(450)
    page.get_by_role("button", name="Next match").click()
    expect(reports).to_have_text("1/2")
    assert writes == ["POST"]
    case("scope", "Search literal text and navigate both roles at 320 px.",
         "No interpreted tags, no model, provider label, draft or external results. No new commands.")
    keys.press("Alt+c")
    expect(query).to_have_count(0)
    expect(found).to_have_count(0)
    page.set_viewport_size({"width": 1280, "height": 800})
    page.locator("#chat-list .row").click()
    expect(draft).to_have_value(note)
    launch.click()
    expect(query).to_have_value("")
    query.fill("phiên bản")
    expect(found).to_have_count(1)
    page.context.clear_cookies()
    page.locator('button[data-action="refresh"]:visible').first.click()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#thread-search, #chat-history")).to_have_count(0)
    assert writes == ["POST"]
    case("retirement", "Change conversation, return, then lose owner pairing and refresh.",
         "No prior query or match survives a switch or loss of access.")


if __name__ == "__main__":
    main(journey, scope="6.1, 6.7")
