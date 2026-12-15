"""Correlated direct answer rendering under a fixed, tool-free stdio fixture."""
from playwright.sync_api import expect

from core_journey import main, require, visible


def check(page, origin, case):
    sends = []
    page.on("request", lambda req: sends.append(True) if req.method == "POST"
            and req.url == origin + "/api/v1/chat/send" else None)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    status = page.locator(".chat-state .status")
    message = page.locator("#message")
    answer = page.locator(".answer p")

    def verify(prompt, expected, state):
        expect(status).to_have_text(state)
        expect(answer).to_have_count(1)
        expect(answer).to_have_text(expected)
        visible(answer)
        response = page.context.request.get(origin + "/api/v1/chat")
        require(response.ok and "PRIVATE-" not in response.text(), "Exposed unrelated text")
        row = next(t for t in response.json()["threads"]
                   if any(m["role"] == "user" and m["text"] == prompt for m in t["messages"]))
        chunks = [m["text"] for m in row["messages"] if m["role"] == "assistant"]
        require(chunks == [expected] and row["status"] == state and not row["approval"],
                "Delivered answer diverged from persisted history")

    def submit(prompt, expected, state="completed"):
        page.keyboard.press("Alt+c")
        page.locator("#chat-provider").select_option("codex")
        page.locator("#chat-model").fill("fixture")
        message.fill(prompt)
        message.press("Control+Enter")
        verify(prompt, expected, state)
        page.wait_for_timeout(450)

    submit("answer-empty", "OK β")
    case("answer-empty", "Send an empty delta before the full response",
         "The nonempty final answer is visible once")
    submit("answer-tail", "Hoàn tất β")
    case("answer-tail", "Stream a prefix and interleave unrelated events",
         "Only the matching final contributes its exact missing UTF-8 suffix")
    submit("answer-terminal", "đồng bộ 👋")
    case("answer-terminal", "Receive the last bytes in the full terminal snapshot",
         "Only the missing UTF-8 tail of the visible same-item answer is appended")
    submit("answer-repeat", "Once")
    case("answer-repeat", "Replay an identical final for a single item",
         "One answer in both the renderer and server history")
    submit("answer-conflict", "visible", "failed")
    case("answer-conflict", "Supply a contradictory completion",
         "Failed, not completed; no extra bytes and no automatic replay")
    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").filter(has_text="answer-tail").click()
    verify("answer-tail", "Hoàn tất β", "completed")
    require(len(sends) == 5, "Duplicate or automatic send")
    case("answer-reopen", "Reload, then reopen the UTF-8 answer",
         "The exact text survived with only five requested sends in all")


if __name__ == "__main__":
    main(check, scope="6.7.5")
