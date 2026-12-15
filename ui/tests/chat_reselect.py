"""A failed request never silently changes to a provider's default model."""
from playwright.sync_api import expect

from core_journey import main, require


def exercise(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    model = page.locator("#chat-model")
    effort = page.locator("#chat-effort")
    provider = page.locator("#chat-provider")
    send = page.get_by_role("button", name="Send message", exact=True)
    message = page.locator("#message")
    model.fill("fixture")
    model.press("Tab")
    effort.select_option("high")
    message.fill("disconnect")
    message.press("Control+Enter")
    expect(page.locator(".chat-state .status")).to_have_text("failed")
    expect(page.locator(".chat-state")).to_contain_text("fixture")
    expect(page.locator(".chat-state")).to_contain_text("high")
    requests = []
    page.on("request", lambda req: requests.append(req.method) if req.method != "GET" else None)
    page.keyboard.press("Alt+c")
    provider.select_option("claude")
    model.fill("manual-choice")
    model.press("Tab")
    effort.select_option("low")
    message.fill("Reserved draft")
    page.locator("#chat-list .row").first.click()
    expect(page.locator('[data-action="chat.reuse"]')).to_be_disabled()
    page.keyboard.press("Alt+c")
    expect(message).to_have_value("Reserved draft")
    expect(provider).to_have_value("claude")
    expect(model).to_have_value("manual-choice")
    expect(effort).to_have_value("low")
    message.fill("")
    page.locator("#chat-list .row").first.click()
    page.locator('[data-action="chat.reuse"]').click()
    expect(message).to_have_value("disconnect")
    expect(provider).to_have_value("codex")
    expect(model).to_have_value("")
    expect(effort).to_have_value("")
    expect(send).to_be_disabled(timeout=1500)
    review = page.locator("#request-settings")
    expect(review).to_contain_text("defaults")
    message.press("Control+Enter")
    page.wait_for_timeout(320)
    require(not requests, "Recovery sent or discovered without confirmation")
    case("no-hidden-default", "Draft from a disconnected custom-model task",
         "Editing is available but Send and its keyboard shortcut are both gated")
    page.set_viewport_size({"width": 320, "height": 568})
    message.fill("Revised task 🦀")
    message.evaluate("e=>e.setSelectionRange(0,7,'backward')")
    model.fill("fixture")
    model.press("Tab")
    effort.select_option("medium")
    expect(send).to_be_disabled()
    confirm = page.locator("[data-action='chat.confirm-settings']")
    confirm.focus()
    expect(confirm).to_be_in_viewport(ratio=.95)
    require(page.evaluate("document.documentElement.scrollWidth<=innerWidth"), "Too wide")
    confirm.press("Enter")
    expect(send).to_be_enabled()
    expect(review).to_have_count(0)
    expect(model).to_have_value("fixture")
    expect(effort).to_have_value("medium")
    expect(message).to_have_value("Revised task 🦀")
    require(not requests, "Confirmation sent the draft")
    case("explicit-settings", "Choose a model and effort, confirm with the keyboard",
         "No lookup, retry, profile or inherited edit access; only a new draft")
    page.wait_for_timeout(340)
    # A real operator-initiated command to an isolated, controlled disconnect.
    # Neither a unit-test projection nor disabled-button styling is enough.
    page.set_viewport_size({"width": 1280, "height": 800})
    message.fill("disconnect")
    with page.expect_request("**/api/v1/chat/send") as sent:
        send.click()
    body = sent.value.post_data_json
    require(set(body) == {"requestId", "projectId", "provider", "model", "effort", "prompt"},
            "A new draft retained an existing session or authority")
    require((body["provider"], body["model"], body["effort"]) == ("codex", "fixture", "medium"),
            "Send ignored the confirmed settings")
    expect(page.locator(".chat-state .status")).to_have_text("failed")
    expect(page.locator("#chat-list .row")).to_have_count(2)
    require(requests == ["POST"], "A request was implicitly repeated")
    case("explicit-send", "Send once to the controlled disconnect",
         "A second chat starts with the reviewed model and effort; no permission or replay")


if __name__ == "__main__":
    main(exercise, scope="6.7.5, 6.7.7")
