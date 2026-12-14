"""Cross-provider regression with real paired Rust host and inert child. No approved action."""
from playwright.sync_api import expect

from core_journey import main, require


def exercise(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    status = page.locator(".chat-state .status")
    message = page.locator("#message")
    provider = page.locator("#chat-provider")
    model = page.locator("#chat-model")
    effort = page.locator("#chat-effort")
    expect(provider).to_have_value("codex")
    model.fill("fixture")
    model.press("Tab")
    effort.select_option("high")
    message.fill("deny")
    message.press("Control+Enter")
    decline = page.locator("[data-action='chat.decline']")
    expect(decline).to_be_visible()
    decline.click()
    expect(status).to_have_text("completed")
    page.keyboard.press("Alt+c")
    provider.select_option("claude")
    model.fill("leave-behind")
    model.press("Tab")
    effort.select_option("low")
    page.locator("#chat-list .row").first.click()
    expect(status).to_have_text("completed")
    case("recipient-other", "Set unrelated provider and model in New chat, reopen Codex",
         "Codex conversation selected; no implicit reroute")

    held = []
    send = "**/api/v1/chat/send"
    page.route(send, lambda route: held.append(route))
    message.fill("interrupt")
    with page.expect_request(send):
        message.press("Control+Enter")
    expect(page.locator("#chat-pending")).to_have_text("Sending…")
    draft = "A separate unsent note 🦀"
    message.fill(draft)
    message.evaluate("e=>e.setSelectionRange(2,6,'backward')")
    held.pop().continue_()
    page.unroute(send)
    expect(status).to_have_text("running")
    page.locator("[data-action='chat.interrupt']").click()
    expect(status).to_have_text("interrupted")
    expect(message).to_have_value(draft)
    actions = []
    page.on("request", lambda r: actions.append(r.method) if r.method != "GET" else None)
    copy = page.locator("[data-action='chat.recover']")
    expect(copy).to_be_enabled()
    receipt = page.locator("#draft-recipient")
    expect(receipt).to_contain_text("Codex · fixture · high")
    expect(receipt).to_contain_text("Read-only draft")
    page.set_viewport_size({"width": 320, "height": 568})
    copy.focus()
    expect(copy).to_be_in_viewport(ratio=.95)
    require(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "Recipient too wide")
    page.wait_for_timeout(300)
    copy.press("Enter")
    page.set_viewport_size({"width": 1370, "height": 900})
    expect(provider).to_be_visible()
    expect(message).to_have_value(draft)
    require(message.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")==[2,6,"backward"],
            "Lost selection")
    actual = [provider.input_value(), model.input_value(), effort.input_value()]
    require(actual == ["codex","fixture","high"], "Unsent Codex text inherited unrelated recipient/settings")
    require(not actions, "Copy sent a command")
    case("recipient-copy", "Stop the task and recover a pending follow-up",
         "Draft only, original recipient/model/effort, no grant and no send")
    page.wait_for_timeout(350)


if __name__ == "__main__":
    main(exercise, scope="6.7.5, 6.7.7")
