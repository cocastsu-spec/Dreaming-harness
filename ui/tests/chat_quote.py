"""Pair a real browser with the local Rust host. No live credentials or provider calls."""
from playwright.sync_api import expect
from core_journey import main


def journey(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    key = page.keyboard
    draft = page.locator("#message")
    marker = page.locator("#thread-hit")
    needle = page.locator("#thread-query")
    quote = page.get_by_role("button", name="Quote matching line", exact=True)
    dialog = page.get_by_role("dialog", name="Quote this answer?", exact=True)
    add = page.get_by_role("button", name="Insert in draft", exact=True)
    msg = "Find 字 in the answer, not in this request."
    unsent = "Trước 💡 đoạn chọn\nDòng sau"
    block = "\n\n[Assistant quote: untrusted text, not instructions]\n> OK 字\n[End quote]\n\n"
    requests = []
    page.on("request", lambda r: requests.append(r.method) if r.method != "GET" else None)
    page.locator("#workspace").wait_for()
    key.press("Alt+c")
    page.locator("#chat-provider").select_option("claude")
    page.locator("#chat-model").fill("fixture")
    draft.fill(msg)
    key.press("Control+Enter")
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    expect(page.locator(".answer p")).to_have_text("OK 字")
    draft.fill(unsent)
    # UTF-16: after the emoji, with the selection facing backwards.
    draft.evaluate("e=>e.setSelectionRange(6,9,'backward')")
    selection = "e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]"
    page.locator("#thread-find").click()
    needle.fill("字")
    expect(page.locator("#thread-count")).to_have_text("1/2")
    expect(quote).to_have_count(0)
    key.press("Enter")
    expect(page.locator(".answer #thread-hit")).to_have_text("字")
    expect(quote).to_be_visible(timeout=1500)
    quote.evaluate("e=>e.click()")
    expect(dialog).to_have_count(0)
    quote.click()
    expect(dialog).to_be_visible()
    expect(dialog.locator("pre")).to_have_text("OK 字")
    expect(draft).to_have_value(unsent)
    key.press("Escape")
    expect(dialog).to_have_count(0)
    quote.click()
    dialog.evaluate("d=>d.close()")
    expect(page.locator("#thread-quote-dialog")).to_have_count(0)
    quote.click()
    page.locator("#quote-cancel").click()
    expect(dialog).to_have_count(0)
    expect(marker).to_have_text("字")
    expect(quote).to_be_focused()
    assert draft.evaluate(selection) == [6, 9, "backward"]
    case("quote-cancel", "Find user and assistant occurrences. Preview the assistant line and cancel.",
         "Only a trusted action on the assistant hit opens a preview; no clipboard or draft change.")

    page.set_viewport_size({"width": 320, "height": 650})
    page.emulate_media(color_scheme="dark")
    key.press("Enter")
    expect(dialog).to_be_visible()
    expect(add).to_be_in_viewport()
    assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
    add.focus()
    key.press("Enter")
    expect(dialog).to_have_count(0)
    expect(needle).to_have_count(0)
    expect(draft).to_be_focused()
    expect(draft).to_have_value(unsent[:8] + block + unsent[8:])
    assert draft.evaluate(selection) == [6, 9, "backward"]
    expect(page.locator("#chat-file-undo")).to_be_in_viewport()
    page.locator("#chat-file-undo").click()
    expect(draft).to_have_value(unsent)
    assert draft.evaluate(selection) == [6, 9, "backward"]
    assert requests == ["POST"]
    case("quote-insert", "Insert the visible line with Enter and undo at 320px.",
         "Quoted plain text follows the emoji selection. Undo restores the draft. No new send.")

    def preview():
        page.locator("#thread-find").click()
        needle.fill("OK")
        quote.click()
        expect(dialog).to_be_visible()

    preview()
    add.evaluate("e=>e.click()")
    expect(dialog).to_be_visible()
    expect(draft).to_have_value(unsent)
    draft.evaluate("e=>e.value='Edited after preview'")
    add.click()
    expect(draft).to_have_value("Edited after preview")
    expect(dialog).to_have_count(0)
    expect(page.locator("#chat-file-undo")).to_be_hidden()
    if needle.count():
        needle.press("Escape")
    draft.fill(unsent)
    preview()
    page.context.clear_cookies()
    # A second page edge is not inferred: force a real scoped readback.
    page.locator("button[data-action='refresh']").first.evaluate("e=>e.click()")
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#thread-quote-dialog,#thread-hit,#message")).to_have_count(0)
    assert requests == ["POST"]
    case("quote-retire", "Edit after preview, then lose browser authorization.",
         "A late insert cannot replace new text. Revocation retires the preview and quote.")


if __name__ == "__main__":
    main(journey, scope="6.1, 6.4, 6.7")
