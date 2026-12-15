"""Paused notification, not a network retry. Real paired Rust/WASM, controlled stdio."""
from playwright.sync_api import expect

from core_journey import main, require, visible


def check(page, origin, case):
    sends = []
    page.on("request", lambda req: sends.append(True) if req.method == "POST"
            and req.url == origin + "/api/v1/chat/send" else None)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    status = page.locator(".chat-state .status")
    notice = page.locator("#reported-retry")
    stop = page.locator('[data-action="chat.interrupt"]')
    message = page.locator("#message")
    rows = page.locator("#chat-list .row")

    def snapshot():
        response = page.context.request.get(origin + "/api/v1/chat")
        require(response.ok and "PRIVATE-" not in response.text(), "Exposed provider error")
        return response.json()["threads"]

    def begin():
        page.keyboard.press("Alt+c")
        page.locator("#chat-provider").select_option("codex")
        page.locator("#chat-model").fill("fixture")
        message.fill("retry-pause")
        message.press("Control+Enter")
        expect(notice).to_have_text("Codex says it will retry.")
        visible(notice)
        visible(stop)
        expect(notice.locator("button,a,[data-action]")).to_have_count(0)
        expect(status).to_have_text("running")
        first = snapshot()[0]
        require(first.get("retryReported") is True and len(first["messages"]) == 1
                and first["messages"][0]["role"] == "user", "Unexpected message or retry state")
        return first

    begin()
    page.wait_for_timeout(700)
    require(len(sends) == 1, "Automatic resend")
    case("retry-explicit", "Send to the paused stdio fixture",
         "One inert notice for duplicate reports; no extra message, approval or send")

    page.keyboard.press("Alt+c")
    message.fill("Unsent draft β")
    expect(notice).to_have_count(0)
    rows.click()
    page.set_viewport_size({"width": 375, "height": 667})
    visible(notice)
    visible(stop)
    page.wait_for_timeout(650)
    require(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "Narrow overflow")
    case("retry-scope", "Switch drafts, return, inspect narrow view",
         "Only this active chat shows it, alongside Stop")

    stop.click()
    expect(status).to_have_text("interrupted")
    expect(notice).to_have_count(0)
    require("retryReported" not in snapshot()[0], "Late retry after Stop")
    page.set_viewport_size({"width": 1370, "height": 900})
    page.keyboard.press("Alt+c")
    expect(message).to_have_value("Unsent draft β")
    page.reload(wait_until="domcontentloaded")
    rows.click()
    expect(status).to_have_text("interrupted")
    expect(notice).to_have_count(0)
    require(len(sends) == 1, "Replayed turn on reload")
    case("retry-stop", "Stop, recover the other draft and reload",
         "No notice after late frame or reload, no replay")

    begin()
    page.context.clear_cookies()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#chat-history, #reported-retry")).to_have_count(0)
    require(page.context.request.get(origin + "/api/v1/chat").status == 401, "Unauthenticated read")
    require(len(sends) == 2, "Unexpected send")
    page.wait_for_timeout(550)
    case("retry-revoke", "Clear the paired browser cookie during the next pause",
         "HTTP 401; no private history or notice; two explicit sends in all")


if __name__ == "__main__":
    main(check, scope="6.7.5")
