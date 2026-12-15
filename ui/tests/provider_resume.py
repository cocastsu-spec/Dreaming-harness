"""Direct, owner-triggered resume versus a changed native tip. No live account."""
from playwright.sync_api import expect

from core_journey import main, require


def check(page, origin, case):
    posts = []
    page.on("request", lambda req: posts.append(req.url.removeprefix(origin))
            if req.method == "POST" else None)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    status = page.locator(".chat-state .status")
    prompt = page.locator("#message")
    answers = page.locator(".answer p")

    def fresh(model):
        page.keyboard.press("Alt+c")
        page.locator("#chat-provider").select_option("codex")
        page.locator("#chat-model").fill(model)

    def send(text):
        prompt.fill(text)
        prompt.press("Control+Enter")

    def snapshot():
        res = page.context.request.get(origin + "/api/v1/chat")
        require(res.ok and not any(token in res.text() for token in (
            "directTip", "direct_tip", "nativeTip", '"tip"', "native%3A", "opaque%3A")),
            "Private native binding exposed")
        return res.json()["threads"][0]

    fresh("fixture")
    replies = ["OK β", "Hoàn tất β", "Once"]
    for i, request in enumerate(["answer-empty", "answer-tail", "answer-repeat"]):
        send(request)
        expect(answers).to_have_text(replies[:i+1])
        expect(status).to_have_text("completed")
        row = snapshot()
        if not i:
            current = row["id"]
        require(row["id"] == current, "Continuation silently switched chat")
    case("exact-tip", "Continue the same native fixture twice",
         "Three distinct replies in one chat, no internal turn IDs shown")

    fresh("fixture-tip-change")
    send("answer-empty")
    expect(answers).to_have_text("OK β")
    expect(status).to_have_text("completed")
    original = snapshot()
    send("Follow up only in the same conversation")
    expect(status).to_have_text("failed")
    expect(answers).to_have_text("OK β")
    expect(page.locator("#chat-history")).to_contain_text("Your follow-up was not sent.")
    retained = snapshot()
    require(retained["id"] == original["id"]
            and retained["messages"][:len(original["messages"])] == original["messages"],
            "Prior history changed")
    case("changed-tip", "Follow up after the fixture reports a different completed turn",
         "No new reply; the previous answer and unsent text remain readable")

    page.locator('[data-action="chat.reuse"]').click()
    expect(prompt).to_have_value("Follow up only in the same conversation")
    expect(page.locator("#chat-model")).to_have_value("")
    expect(page.get_by_role("button", name="Send message", exact=True)).to_be_disabled()
    prompt.press("Control+Enter")
    page.wait_for_timeout(400)
    require(posts == ["/api/v1/chat/send"] * 5, "Recovery triggered another request")
    case("fresh-draft", "Explicitly copy the unsent request and try the shortcut",
         "Only its text in a new draft; no new send, permission, or inherited model")


if __name__ == "__main__":
    main(check, scope="6.7.5")
